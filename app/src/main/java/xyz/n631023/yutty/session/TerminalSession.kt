package xyz.n631023.yutty.session

import androidx.compose.ui.graphics.toArgb
import xyz.n631023.yutty.ui.theme.terminalTheme
import xyz.n631023.yutty.ui.theme.TerminalTheme
import android.os.Looper
import android.util.Log
import androidx.compose.runtime.Immutable
import androidx.compose.ui.graphics.Color
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.FlowPreview
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.debounce
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.launch
import org.connectbot.terminal.TerminalEmulator
import org.connectbot.terminal.TerminalEmulatorFactory
import xyz.n631023.yutty.core.AuthMethod
import xyz.n631023.yutty.core.ConnectRequest
import xyz.n631023.yutty.core.ConnectStage
import xyz.n631023.yutty.core.Core
import xyz.n631023.yutty.core.EnvVar
import xyz.n631023.yutty.core.FfiException
import xyz.n631023.yutty.core.HostKeyPrompt
import xyz.n631023.yutty.core.KiPrompt
import xyz.n631023.yutty.core.SecretKind
import xyz.n631023.yutty.core.SessionEvent
import xyz.n631023.yutty.core.SessionOptions
import xyz.n631023.yutty.core.SftpSession
import xyz.n631023.yutty.core.SnippetRecord
import xyz.n631023.yutty.core.snippetLineDelayMs
import xyz.n631023.yutty.core.snippetWrites
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withTimeoutOrNull
import xyz.n631023.yutty.core.SshSession
import xyz.n631023.yutty.core.Vault
import xyz.n631023.yutty.data.HostSummary
import xyz.n631023.yutty.data.LocalTerminal
import xyz.n631023.yutty.data.QuickTarget
import xyz.n631023.yutty.data.TerminalPrefs

@Immutable
sealed interface SessionState {
    /** [hop] is set on a route with jump hosts. */
    data class Connecting(val stage: ConnectStage, val hop: Hop? = null) : SessionState
    data object Connected : SessionState
    /** Waiting to reconnect after an unexpected drop. */
    data class Reconnecting(val attempt: Int, val of: Int, val secondsLeft: Int) : SessionState
    data class Ended(val reason: EndReason, val detail: String? = null) : SessionState
}

/** One step of a route through jump hosts; the target is `total - 1`. */
@Immutable
data class Hop(val index: Int, val total: Int, val hostname: String) {
    val isJump: Boolean get() = index < total - 1
}

enum class EndReason { Exited, Disconnected, Cancelled, HostKeyRejected, AuthFailed, Timeout, Network, Proxy, JumpHost, Error }

/** Something the connection is waiting on the user for. */
sealed interface PendingPrompt {
    data class HostKey(val prompt: HostKeyPrompt, val answer: CompletableDeferred<Boolean>) : PendingPrompt
    data class Secret(val kind: SecretKind, val label: String, val answer: CompletableDeferred<String?>) : PendingPrompt
    data class Interactive(
        val name: String,
        val instructions: String,
        val prompts: List<KiPrompt>,
        val answer: CompletableDeferred<List<String>?>,
    ) : PendingPrompt
}

/**
 * One terminal tab: the emulator, the SSH session behind it, and the coroutine
 * that pumps output from Rust into the emulator. Owned by [SessionRegistry],
 * so it survives the UI going away.
 */
class TerminalSession(
    val id: String,
    val host: HostSummary,
    private val core: CompletableDeferred<Core>,
    private val vault: CompletableDeferred<Vault>,
    private val prefs: TerminalPrefs,
    parent: CoroutineScope,
    initialEncoding: String = host.encoding,
    private val onEnded: (TerminalSession) -> Unit,
    private val onOsDetected: suspend (String, String) -> Unit = { _, _ -> },
    /** Where a local terminal starts (the app's files directory). */
    private val localHome: String = "/",
) {
    private val scope = CoroutineScope(parent.coroutineContext + SupervisorJob(parent.coroutineContext[Job]) + Dispatchers.Default)

    private val _state = MutableStateFlow<SessionState>(SessionState.Connecting(ConnectStage.CONNECTING))
    val state: StateFlow<SessionState> = _state.asStateFlow()

    private val prompts = PromptBroker { stage, hop ->
        if (_state.value is SessionState.Connecting) _state.value = SessionState.Connecting(stage, hop)
    }
    val prompt: StateFlow<PendingPrompt?> = prompts.prompt

    @Volatile private var ssh: SshSession? = null
    @Volatile private var manualDisconnect = false
    @Volatile private var wakeReconnect: CompletableDeferred<Unit>? = null
    private val size = MutableStateFlow<Pair<Int, Int>?>(null)

    @Volatile private var codec = TerminalCodec(initialEncoding)
    private val _encoding = MutableStateFlow(initialEncoding)

    /** `utf-8` or `gb18030`; switchable while connected. */
    val encoding: StateFlow<String> = _encoding.asStateFlow()
    private val paste = BracketedPasteTracker()
    private val snippetLock = kotlinx.coroutines.sync.Mutex()

    val emulator: TerminalEmulator = TerminalEmulatorFactory.create(
        looper = Looper.getMainLooper(),
        initialRows = 24,
        initialCols = 80,
        defaultForeground = terminalTheme(prefs.themeId).foreground,
        defaultBackground = terminalTheme(prefs.themeId).background,
        onKeyboardInput = { bytes -> ssh?.write(codec.encodeInput(bytes)) },
        onResize = { d -> size.value = d.columns to d.rows },
    ).also { applyTheme(terminalTheme(prefs.themeId), it) }

    @Volatile private var themeId = prefs.themeId

    /** Recolours the screen, scrollback included; programs' own colours stay. */
    fun setTheme(theme: TerminalTheme) {
        if (theme.id == themeId) return
        themeId = theme.id
        applyTheme(theme, emulator)
    }

    private fun applyTheme(theme: TerminalTheme, emulator: TerminalEmulator) {
        emulator.applyColorScheme(theme.ansiArgb, theme.foreground.toArgb(), theme.background.toArgb())
    }

    /**
     * Pastes [text] as terminals do: line breaks become CR, and the whole of
     * it is bracketed when the program asked for that, so a shell does not
     * run pasted lines one by one. A stray end marker inside cannot end the
     * bracket early.
     */
    fun paste(text: String) {
        if (text.isEmpty()) return
        var body = text.replace("\r\n", "\r").replace('\n', '\r')
        if (paste.on) body = "\u001b[200~" + body.replace("\u001b[201~", "") + "\u001b[201~"
        scope.launch {
            snippetLock.withLock { ssh?.write(codec.encodeText(body)) }
        }
    }

    /** Types [text] directly into the shell (e.g. a path or `cd` command from SFTP). */
    fun sendText(text: String) {
        if (text.isEmpty()) return
        scope.launch {
            snippetLock.withLock { ssh?.write(codec.encodeText(text)) }
        }
    }

    @OptIn(FlowPreview::class)
    fun start() {
        // The IME slides in over ~250 ms and the view re-measures every
        // frame; only the settled size is worth a window-change request.
        scope.launch {
            size.filterNotNull().distinctUntilChanged().debounce(150).collect { (c, r) ->
                ssh?.resize(c.toUInt(), r.toUInt())
            }
        }
        scope.launch { run() }
    }

    /** Skips the remaining auto-reconnect countdown and dials right away. */
    fun reconnectNow() {
        wakeReconnect?.complete(Unit)
    }

    private suspend fun run() {
        val quick = QuickTarget.fromId(host.id)
        val isLocal = host.protocol == LocalTerminal.PROTOCOL
        var attempt = 0
        while (scope.isActive && !manualDisconnect) {
            _state.value = SessionState.Connecting(ConnectStage.CONNECTING)
            val (cols, rows) = size.value ?: (80 to 24)
            // Address and saved secrets are resolved from the vault inside Rust.
            val options = SessionOptions(
                term = prefs.term,
                cols = cols.toUInt(),
                rows = rows.toUInt(),
                keepaliveSecs = prefs.keepaliveSecs.toUInt(),
                keepaliveMax = prefs.keepaliveMax.toUInt(),
                // A GB18030 host keeps its own locale: asking for UTF-8 would
                // make programs print what the terminal then misreads.
                env = if (codec.encoding == TerminalCodec.UTF8) listOf(EnvVar("LANG", "en_US.UTF-8")) else emptyList(),
            )
            val session = try {
                when {
                    isLocal -> core.await().openLocalShell(localHome, options)
                    // Typed in by hand: no saved secrets, so passwords are asked for.
                    quick != null -> core.await().connect(
                        ConnectRequest(
                            host = quick.hostname,
                            port = quick.port.toUShort(),
                            username = quick.username,
                            method = AuthMethod.AUTO,
                            term = options.term,
                            cols = options.cols,
                            rows = options.rows,
                            keepaliveSecs = options.keepaliveSecs,
                            keepaliveMax = options.keepaliveMax,
                            env = options.env,
                        ),
                        prompts,
                    )
                    else -> core.await().connectHost(vault.await(), host.id, options, prompts)
                }
            } catch (e: FfiException) {
                val reason = endReason(e)
                if (!isLocal && attempt > 0 && canAutoReconnect(reason) && attempt < MAX_RECONNECT_ATTEMPTS && prefs.reconnectSecs > 0 && !manualDisconnect) {
                    attempt++
                    waitForReconnect(attempt)
                    continue
                }
                end(reason, e.detailText())
                return
            }
            ssh = session
            attempt = 0
            size.value?.let { (c, r) -> session.resize(c.toUInt(), r.toUInt()) }
            _state.value = SessionState.Connected
            // As the desktop does after each login: learn the host's OS for its
            // icon. Best effort; a failure leaves the stored value alone.
            if (host.supported && quick == null) scope.launch {
                val os = runCatching { session.detectOs(host.icon.skipProbe) }.getOrNull() ?: return@launch
                runCatching { onOsDetected(host.id, os) }.onFailure { Log.w(TAG, "could not store detected OS") }
            }

            val firstOutput = CompletableDeferred<Unit>()
            val startup = (if (isLocal) prefs.localStartupCommand else session.startupCommand().orEmpty()).trim()
            if (startup.isNotEmpty()) {
                scope.launch {
                    withTimeoutOrNull(300) { firstOutput.await() }
                    if (ssh === session && !manualDisconnect) {
                        sendText("${startup.trimEnd('\r', '\n')}\r")
                    }
                }
            }

            var exit: UInt? = null
            while (true) {
                when (val ev = session.read()) {
                    is SessionEvent.Data -> {
                        firstOutput.complete(Unit)
                        paste.feed(ev.bytes)
                        emulator.writeInput(codec.decodeOutput(ev.bytes))
                    }
                    is SessionEvent.Exit -> exit = ev.code
                    SessionEvent.Closed -> break
                }
            }
            ssh = null
            session.destroy()
            val reason = if (exit != null) EndReason.Exited else EndReason.Disconnected
            if (!isLocal && canAutoReconnect(reason) && prefs.reconnectSecs > 0 && !manualDisconnect && scope.isActive) {
                attempt = 1
                waitForReconnect(attempt)
                continue
            }
            end(reason, exit?.toString())
            return
        }
        if (manualDisconnect && _state.value !is SessionState.Ended) {
            end(EndReason.Cancelled, null)
        }
    }

    private suspend fun waitForReconnect(attempt: Int) {
        val wake = CompletableDeferred<Unit>()
        wakeReconnect = wake
        try {
            var remaining = prefs.reconnectSecs.coerceAtLeast(1)
            while (remaining > 0 && !wake.isCompleted && !manualDisconnect && scope.isActive) {
                _state.value = SessionState.Reconnecting(attempt, MAX_RECONNECT_ATTEMPTS, remaining)
                withTimeoutOrNull(1_000L) { wake.await() }
                remaining--
            }
        } finally {
            wakeReconnect = null
        }
    }

    private fun end(reason: EndReason, detail: String?) {
        prompts.clear()
        _state.value = SessionState.Ended(reason, detail)
        Log.i(TAG, "session $id ended: $reason")
        onEnded(this)
    }

    /** Decodes from now on with [encoding] (`utf-8` or `gb18030`). */
    fun setEncoding(encoding: String) {
        if (encoding == codec.encoding) return
        codec = TerminalCodec(encoding)
        _encoding.value = encoding
    }

    /**
     * Types a snippet as the desktop does: one paste (bracketed when the
     * host asked for it), or line by line with a pause. Snippets queue
     * behind each other instead of interleaving.
     */
    fun runSnippet(snippet: SnippetRecord) {
        if (snippet.script) return
        scope.launch {
            snippetLock.withLock {
                val writes = snippetWrites(snippet, paste.on)
                writes.forEachIndexed { i, w ->
                    if (i > 0) delay(snippetLineDelayMs().toLong())
                    ssh?.write(codec.encodeText(w)) ?: return@withLock
                }
            }
        }
    }

    /** Asks the server to close; the reader loop then ends the session. */
    fun disconnect() {
        manualDisconnect = true
        wakeReconnect?.cancel()
        val s = ssh
        if (s == null) {
            scope.cancel()
            end(EndReason.Cancelled, null)
        } else {
            scope.launch { s.disconnect() }
        }
    }

    /**
     * Opens SFTP on this terminal's connection, so the file browser needs
     * no second login. `null` when the terminal is not connected.
     */
    suspend fun openSftp(): SftpSession? = ssh?.openSftp()

    fun release() {
        scope.cancel()
        try {
            emulator.close()
        } catch (_: IllegalStateException) {
            // already closed
        }
        ssh?.destroy()
        ssh = null
    }

    internal companion object {
        const val TAG = "YuttySession"
        const val MAX_RECONNECT_ATTEMPTS = 5

        internal fun canAutoReconnect(reason: EndReason): Boolean =
            reason == EndReason.Disconnected ||
                reason == EndReason.Network ||
                reason == EndReason.Timeout ||
                reason == EndReason.Proxy ||
                reason == EndReason.JumpHost

        internal fun endReason(e: FfiException): EndReason = when (e) {
            is FfiException.Cancelled -> EndReason.Cancelled
            is FfiException.HostKeyRejected -> EndReason.HostKeyRejected
            is FfiException.AuthFailed -> EndReason.AuthFailed
            is FfiException.Timeout -> EndReason.Timeout
            is FfiException.Network -> EndReason.Network
            is FfiException.Proxy -> EndReason.Proxy
            is FfiException.JumpHost -> EndReason.JumpHost
            else -> EndReason.Error
        }
    }
}
