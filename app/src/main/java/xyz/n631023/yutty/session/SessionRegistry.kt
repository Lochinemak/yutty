package xyz.n631023.yutty.session

import android.content.Context
import android.content.Intent
import androidx.core.content.ContextCompat
import java.util.UUID
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import xyz.n631023.yutty.core.Core
import xyz.n631023.yutty.core.Vault
import xyz.n631023.yutty.data.ForwardRule
import xyz.n631023.yutty.data.HostSummary
import xyz.n631023.yutty.data.TerminalPrefs

/**
 * Process-wide list of open terminals and file browsers. Keeps the
 * foreground service running while at least one is alive or transferring, so Android does not kill connections
 * when the app is in the background.
 */
class SessionRegistry(
    private val context: Context,
    private val core: CompletableDeferred<Core>,
    private val vault: CompletableDeferred<Vault>,
    private val prefs: () -> TerminalPrefs,
    private val scope: CoroutineScope,
    /** The encoding the user picked for a host on this device, if any. */
    private val rememberedEncoding: (String) -> String? = { null },
    /** Called with a host ID and the OS a terminal connection found there. */
    private val onOsDetected: suspend (String, String) -> Unit = { _, _ -> },
    /** Called for every terminal opened (for the recent list). */
    private val onOpened: (HostSummary) -> Unit = {},
) {
    private val _sessions = MutableStateFlow<List<TerminalSession>>(emptyList())
    val sessions: StateFlow<List<TerminalSession>> = _sessions.asStateFlow()

    fun open(host: HostSummary): TerminalSession {
        val session = TerminalSession(
            id = UUID.randomUUID().toString(),
            host = host,
            core = core,
            vault = vault,
            prefs = prefs(),
            parent = scope,
            initialEncoding = rememberedEncoding(host.id) ?: host.encoding,
            onEnded = { refreshService() },
            onOsDetected = onOsDetected,
            localHome = context.filesDir.absolutePath,
        )
        onOpened(host)
        _sessions.update { it + session }
        session.start()
        refreshService()
        return session
    }

    fun find(id: String): TerminalSession? = _sessions.value.firstOrNull { it.id == id }

    private val _files = MutableStateFlow<List<FileSession>>(emptyList())
    val files: StateFlow<List<FileSession>> = _files.asStateFlow()

    /**
     * Opens a file browser for [host]. SFTP runs on a live terminal's
     * connection when there is one ([terminal], or any terminal connected to
     * the host), so there is no second login. A browser still open for the
     * same host and connection is reused.
     */
    fun openFiles(host: HostSummary, terminal: TerminalSession? = null): FileSession {
        val connected = { t: TerminalSession -> t.state.value is SessionState.Connected }
        val viaTerminal = terminal?.takeIf(connected)
            ?: _sessions.value.firstOrNull { it.host.id == host.id && connected(it) }
        _files.value.firstOrNull {
            it.host.id == host.id && it.state.value !is SessionState.Ended && it.viaTerminal == (viaTerminal != null)
        }?.let {
            it.keep()
            return it
        }
        val session = FileSession(
            id = UUID.randomUUID().toString(),
            host = host,
            core = core,
            vault = vault,
            prefs = prefs(),
            terminal = viaTerminal,
            context = context.applicationContext,
            parent = scope,
            onChanged = { s ->
                if (s.state.value is SessionState.Ended && !s.busy) {
                    _files.update { list -> list.filterNot { it === s } }
                }
                refreshService()
            },
        )
        _files.update { it + session }
        session.start()
        refreshService()
        return session
    }

    fun findFiles(id: String): FileSession? = _files.value.firstOrNull { it.id == id }

    private val _forwards = MutableStateFlow<Map<String, ForwardSession>>(emptyMap())

    /** Running (or most recently run) forwards, by rule id. */
    val forwards: StateFlow<Map<String, ForwardSession>> = _forwards.asStateFlow()

    /** Starts [rule] on a connection of its own, unless it is already running. */
    fun startForward(rule: ForwardRule, host: HostSummary?): ForwardSession {
        _forwards.value[rule.id]?.takeIf { it.state.value.live }?.let { return it }
        val session = ForwardSession(
            rule = rule,
            host = host,
            core = core,
            vault = vault,
            prefs = prefs(),
            parent = scope,
            onChanged = { refreshService() },
        )
        _forwards.update { it + (rule.id to session) }
        session.start()
        refreshService()
        return session
    }

    fun stopForward(ruleId: String) {
        _forwards.value[ruleId]?.stop()
    }

    /** Disconnects (if needed) and removes the tab. */
    fun close(id: String) {
        val s = find(id) ?: return
        _sessions.update { list -> list.filterNot { it.id == id } }
        if (s.state.value !is SessionState.Ended) s.disconnect()
        s.release()
        refreshService()
    }

    /** Terminals, file browsers (connected or transferring) and forwards. */
    val liveCount: Int
        get() = _sessions.value.count { it.state.value !is SessionState.Ended } +
            _files.value.count { it.state.value !is SessionState.Ended || it.busy } +
            _forwards.value.values.count { it.state.value.live }

    private fun refreshService() {
        val intent = Intent(context, SessionService::class.java)
        if (liveCount > 0) {
            ContextCompat.startForegroundService(context, intent.setAction(SessionService.ACTION_UPDATE))
        } else {
            context.stopService(intent)
        }
    }
}
