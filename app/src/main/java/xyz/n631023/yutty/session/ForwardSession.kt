package xyz.n631023.yutty.session

import android.util.Log
import androidx.compose.runtime.Immutable
import kotlin.random.Random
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
                    delay(retryDelayMs(attempt))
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
                        delay(retryDelayMs(attempt))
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

    internal companion object {
        const val TAG = "YuttyForward"
        // Capped exponential backoff (2s -> 4s -> 8s -> 16s -> 30s...) with
        // jitter so mobile network handoffs have time to recover without
        // hammering the server.
        const val MAX_ATTEMPTS = 8
        const val INITIAL_RETRY_DELAY_MS = 2_000L
        const val MAX_RETRY_DELAY_MS = 30_000L

        internal fun retryDelayMs(attempt: Int, jitter: Double = Random.nextDouble()): Long {
            val shift = (attempt - 1).coerceIn(0, 10)
            val base = (INITIAL_RETRY_DELAY_MS shl shift).coerceAtMost(MAX_RETRY_DELAY_MS)
            val factor = 0.8 + 0.4 * jitter.coerceIn(0.0, 1.0)
            return (base * factor).toLong().coerceIn(INITIAL_RETRY_DELAY_MS / 2, MAX_RETRY_DELAY_MS)
        }

        fun retryable(r: EndReason) =
            r == EndReason.Network || r == EndReason.Timeout || r == EndReason.Proxy || r == EndReason.JumpHost
    }
}
