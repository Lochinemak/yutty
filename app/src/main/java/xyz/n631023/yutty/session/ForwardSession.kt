package xyz.n631023.yutty.session

import android.util.Log
import androidx.compose.runtime.Immutable
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.NonCancellable
import xyz.n631023.yutty.core.ConnectStage
import xyz.n631023.yutty.core.Core
import xyz.n631023.yutty.core.FfiException
import xyz.n631023.yutty.core.ForwardEnd
import xyz.n631023.yutty.core.PortForward
import xyz.n631023.yutty.core.Vault
import xyz.n631023.yutty.data.ForwardRule
import xyz.n631023.yutty.data.HostSummary
import xyz.n631023.yutty.data.TerminalPrefs

@Immutable
sealed interface ForwardState {
    data class Connecting(val stage: ConnectStage, val hop: Hop?) : ForwardState
    data class Active(val port: Int, val open: Int, val total: Long) : ForwardState
    /** Waiting to try again after the connection dropped. */
    data class Retrying(val attempt: Int, val of: Int) : ForwardState
    data class Stopped(val reason: EndReason?, val detail: String? = null) : ForwardState

    val live: Boolean get() = this !is Stopped
}

/**
 * One running port-forwarding rule: its own SSH connection, a listener, and
 * (when the rule asks for it) a bounded reconnect loop like the desktop's.
 */
class ForwardSession(
    val rule: ForwardRule,
    val host: HostSummary?,
    private val core: CompletableDeferred<Core>,
    private val vault: CompletableDeferred<Vault>,
    private val prefs: TerminalPrefs,
    parent: CoroutineScope,
    private val onChanged: (ForwardSession) -> Unit,
) {
    private val scope = CoroutineScope(parent.coroutineContext + SupervisorJob(parent.coroutineContext[Job]) + Dispatchers.Default)

    private val _state = MutableStateFlow<ForwardState>(ForwardState.Connecting(ConnectStage.CONNECTING, null))
    val state: StateFlow<ForwardState> = _state.asStateFlow()

    private val prompts = PromptBroker { stage, hop ->
        if (_state.value is ForwardState.Connecting) set(ForwardState.Connecting(stage, hop))
    }
    val prompt: StateFlow<PendingPrompt?> = prompts.prompt

    @Volatile private var forward: PortForward? = null
    private var job: Job? = null

    fun start() {
        job = scope.launch { run() }
    }

    private suspend fun run() {
        var attempt = 0
        while (scope.isActive) {
            set(ForwardState.Connecting(ConnectStage.CONNECTING, null))
            val f = try {
                core.await().startForward(
                    vault.await(),
                    rule.id,
                    prefs.keepaliveSecs.toUInt(),
                    prefs.keepaliveMax.toUInt(),
                    prompts,
                )
            } catch (e: FfiException) {
                val reason = TerminalSession.endReason(e)
                if (attempt > 0 && retryable(reason) && attempt < MAX_ATTEMPTS) {
                    attempt++
                    set(ForwardState.Retrying(attempt, MAX_ATTEMPTS))
                    delay(RETRY_DELAY_MS)
                    continue
                }
                stopped(reason, e.detailText())
                return
            }
            forward = f
            attempt = 0
            val ticker = scope.launch {
                while (isActive) {
                    set(ForwardState.Active(f.port().toInt(), f.activeConnections().toInt(), f.totalConnections().toLong()))
                    delay(1000)
                }
            }
            val end = f.ended()
            ticker.cancel()
            forward = null
            f.destroy()
            when (end) {
                ForwardEnd.Stopped -> {
                    stopped(null, null)
                    return
                }
                ForwardEnd.ConnectionLost -> {
                    if (rule.autoReconnect && scope.isActive) {
                        attempt = 1
                        set(ForwardState.Retrying(attempt, MAX_ATTEMPTS))
                        delay(RETRY_DELAY_MS)
                        continue
                    }
                    stopped(EndReason.Disconnected, null)
                    return
                }
                is ForwardEnd.Failed -> {
                    stopped(EndReason.Error, end.detail)
                    return
                }
            }
        }
    }

    /** Closes the listener and the connection. */
    fun stop() {
        val f = forward
        if (f == null) {
            // Connecting or waiting to retry: nothing to close but the attempt.
            job?.cancel()
            stopped(null, null)
        } else {
            scope.launch(NonCancellable) { f.stop() }
        }
    }

    private fun stopped(reason: EndReason?, detail: String?) {
        prompts.clear()
        set(ForwardState.Stopped(reason, detail))
        Log.i(TAG, "forward ${rule.id} stopped: $reason")
    }

    /** [onChanged] hears only about starting and stopping, not stats ticks. */
    private fun set(s: ForwardState) {
        val before = _state.value
        if (before is ForwardState.Stopped) return
        _state.value = s
        if (before.live != s.live) onChanged(this)
    }

    /** Cancels everything; for process teardown only. */
    suspend fun release() = withContext(NonCancellable) {
        forward?.stop()
    }

    private companion object {
        const val TAG = "YuttyForward"
        // The desktop's policy: five tries, three seconds apart.
        const val MAX_ATTEMPTS = 5
        const val RETRY_DELAY_MS = 3000L

        fun retryable(r: EndReason) =
            r == EndReason.Network || r == EndReason.Timeout || r == EndReason.Proxy || r == EndReason.JumpHost
    }
}
