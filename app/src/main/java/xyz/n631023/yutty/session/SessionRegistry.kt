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
import xyz.n631023.yutty.data.HostSummary
import xyz.n631023.yutty.data.TerminalPrefs

/**
 * Process-wide list of open terminals. Keeps the foreground service running
 * while at least one session is alive, so Android does not kill connections
 * when the app is in the background.
 */
class SessionRegistry(
    private val context: Context,
    private val core: CompletableDeferred<Core>,
    private val vault: CompletableDeferred<Vault>,
    private val prefs: () -> TerminalPrefs,
    private val scope: CoroutineScope,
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
            onEnded = { refreshService() },
        )
        _sessions.update { it + session }
        session.start()
        refreshService()
        return session
    }

    fun find(id: String): TerminalSession? = _sessions.value.firstOrNull { it.id == id }

    /** Disconnects (if needed) and removes the tab. */
    fun close(id: String) {
        val s = find(id) ?: return
        _sessions.update { list -> list.filterNot { it.id == id } }
        if (s.state.value !is SessionState.Ended) s.disconnect()
        s.release()
        refreshService()
    }

    val liveCount: Int get() = _sessions.value.count { it.state.value !is SessionState.Ended }

    private fun refreshService() {
        val intent = Intent(context, SessionService::class.java)
        if (liveCount > 0) {
            ContextCompat.startForegroundService(context, intent.setAction(SessionService.ACTION_UPDATE))
        } else {
            context.stopService(intent)
        }
    }
}
