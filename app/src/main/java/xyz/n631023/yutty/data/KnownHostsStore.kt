package xyz.n631023.yutty.data

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import xyz.n631023.yutty.core.Core
import xyz.n631023.yutty.core.KnownHostRecord

/** The server keys this device trusts. Only ever local: they are not synced. */
class KnownHostsStore(private val core: CompletableDeferred<Core>, private val scope: CoroutineScope) {
    private val state = MutableStateFlow<List<KnownHostRecord>?>(null)

    /** Sorted by host; `null` until first read. */
    val items: StateFlow<List<KnownHostRecord>?> = state.asStateFlow()

    /** Reads the list again (a connection may have trusted a new key). */
    fun reload() {
        scope.launch {
            val c = runCatching { core.await() }.getOrNull() ?: return@launch
            state.value = withContext(Dispatchers.IO) { c.knownHosts() }.sortedBy { it.host.lowercase() }
        }
    }

    fun forget(h: KnownHostRecord) {
        scope.launch {
            val c = core.await()
            withContext(Dispatchers.IO) { c.forgetKnownHost(h.host, h.port) }
            reload()
        }
    }
}
