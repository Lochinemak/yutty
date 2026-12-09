package xyz.n631023.yutty.session

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import xyz.n631023.yutty.core.ConnectStage
import xyz.n631023.yutty.core.FfiException
import xyz.n631023.yutty.core.HostKeyPrompt
import xyz.n631023.yutty.core.KiPrompt
import xyz.n631023.yutty.core.Prompts
import xyz.n631023.yutty.core.SecretKind

/**
 * Turns the native core's prompt callbacks into a [PendingPrompt] the UI
 * shows, and suspends until the user answers it.
 */
class PromptBroker(private val onStage: (ConnectStage, Hop?) -> Unit) : Prompts {
    @Volatile private var hop: Hop? = null

    private val _prompt = MutableStateFlow<PendingPrompt?>(null)
    val prompt: StateFlow<PendingPrompt?> = _prompt.asStateFlow()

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

    override fun stage(stage: ConnectStage) = onStage(stage, hop)

    override fun hop(index: UInt, total: UInt, host: String) {
        hop = Hop(index.toInt(), total.toInt(), host)
    }

    /** Drops a question nobody will answer any more. */
    fun clear() {
        _prompt.value = null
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

/** The human part of a native error, without the binding's `detail=` wrapper. */
fun FfiException.detailText(): String = when (this) {
    is FfiException.Network -> detail
    is FfiException.Protocol -> detail
    is FfiException.Key -> detail
    is FfiException.Io -> detail
    is FfiException.Vault -> detail
    is FfiException.Remote -> detail
    is FfiException.Sync -> detail
    is FfiException.Proxy -> detail
    is FfiException.JumpHost -> "$host: $detail"
    else -> message.orEmpty()
}
