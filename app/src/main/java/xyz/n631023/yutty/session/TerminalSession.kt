package xyz.n631023.yutty.session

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
import xyz.n631023.yutty.core.ConnectStage
import xyz.n631023.yutty.core.Core
import xyz.n631023.yutty.core.EnvVar
import xyz.n631023.yutty.core.FfiException
import xyz.n631023.yutty.core.HostKeyPrompt
import xyz.n631023.yutty.core.KiPrompt
import xyz.n631023.yutty.core.Prompts
import xyz.n631023.yutty.core.SecretKind
import xyz.n631023.yutty.core.SessionEvent
import xyz.n631023.yutty.core.SessionOptions
import xyz.n631023.yutty.core.SshSession
import xyz.n631023.yutty.core.Vault
import xyz.n631023.yutty.data.HostSummary
import xyz.n631023.yutty.data.TerminalPrefs

@Immutable
sealed interface SessionState {
    data class Connecting(val stage: ConnectStage) : SessionState
    data object Connected : SessionState
    data class Ended(val reason: EndReason, val detail: String? = null) : SessionState
}

enum class EndReason { Exited, Disconnected, Cancelled, HostKeyRejected, AuthFailed, Timeout, Network, Error }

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
    private val onEnded: (TerminalSession) -> Unit,
) {
    private val scope = CoroutineScope(parent.coroutineContext + SupervisorJob(parent.coroutineContext[Job]) + Dispatchers.Default)

    private val _state = MutableStateFlow<SessionState>(SessionState.Connecting(ConnectStage.CONNECTING))
    val state: StateFlow<SessionState> = _state.asStateFlow()

    private val _prompt = MutableStateFlow<PendingPrompt?>(null)
    val prompt: StateFlow<PendingPrompt?> = _prompt.asStateFlow()

    @Volatile private var ssh: SshSession? = null
    private val size = MutableStateFlow<Pair<Int, Int>?>(null)

    val emulator: TerminalEmulator = TerminalEmulatorFactory.create(
        looper = Looper.getMainLooper(),
        initialRows = 24,
        initialCols = 80,
        defaultForeground = Color(0xFFE6E6E6),
        defaultBackground = Color(0xFF0E0F12),
        onKeyboardInput = { bytes -> ssh?.write(bytes) },
        onResize = { d -> size.value = d.columns to d.rows },
    )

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

    private suspend fun run() {
        val (cols, rows) = size.value ?: (80 to 24)
        // Address and saved secrets are resolved from the vault inside Rust.
        val options = SessionOptions(
            term = prefs.term,
            cols = cols.toUInt(),
            rows = rows.toUInt(),
            keepaliveSecs = prefs.keepaliveSecs.toUInt(),
            keepaliveMax = prefs.keepaliveMax.toUInt(),
            env = listOf(EnvVar("LANG", "en_US.UTF-8")),
        )
        val session = try {
            core.await().connectHost(vault.await(), host.id, options, PromptBridge())
        } catch (e: FfiException) {
            end(endReason(e), e.message)
            return
        }
        ssh = session
        size.value?.let { (c, r) -> session.resize(c.toUInt(), r.toUInt()) }
        _state.value = SessionState.Connected

        var exit: UInt? = null
        while (true) {
            when (val ev = session.read()) {
                is SessionEvent.Data -> emulator.writeInput(ev.bytes)
                is SessionEvent.Exit -> exit = ev.code
                SessionEvent.Closed -> break
            }
        }
        end(if (exit != null) EndReason.Exited else EndReason.Disconnected, exit?.toString())
    }

    private fun end(reason: EndReason, detail: String?) {
        _prompt.value = null
        _state.value = SessionState.Ended(reason, detail)
        Log.i(TAG, "session $id ended: $reason")
        onEnded(this)
    }

    /** Asks the server to close; the reader loop then ends the session. */
    fun disconnect() {
        val s = ssh
        if (s == null) {
            scope.cancel()
            end(EndReason.Cancelled, null)
        } else {
            scope.launch { s.disconnect() }
        }
    }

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

    private inner class PromptBridge : Prompts {
        override suspend fun confirmHostKey(prompt: HostKeyPrompt): Boolean =
            ask(CompletableDeferred<Boolean>()) { PendingPrompt.HostKey(prompt, it) }

        override suspend fun secret(kind: SecretKind, label: String): String? =
            ask(CompletableDeferred<String?>()) { PendingPrompt.Secret(kind, label, it) }

        override suspend fun keyboardInteractive(
            name: String,
            instructions: String,
            prompts: List<KiPrompt>,
        ): List<String>? = ask(CompletableDeferred<List<String>?>()) {
            PendingPrompt.Interactive(name, instructions, prompts, it)
        }

        override fun stage(stage: ConnectStage) {
            if (_state.value is SessionState.Connecting) _state.value = SessionState.Connecting(stage)
        }

        private suspend fun <T> ask(answer: CompletableDeferred<T>, make: (CompletableDeferred<T>) -> PendingPrompt): T {
            _prompt.value = make(answer)
            return try {
                answer.await()
            } finally {
                _prompt.value = null
            }
        }
    }

    private companion object {
        const val TAG = "YuttySession"

        fun endReason(e: FfiException): EndReason = when (e) {
            is FfiException.Cancelled -> EndReason.Cancelled
            is FfiException.HostKeyRejected -> EndReason.HostKeyRejected
            is FfiException.AuthFailed -> EndReason.AuthFailed
            is FfiException.Timeout -> EndReason.Timeout
            is FfiException.Network -> EndReason.Network
            else -> EndReason.Error
        }
    }
}
