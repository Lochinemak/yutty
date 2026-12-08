package xyz.n631023.yutty.core.runtime

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import xyz.n631023.yutty.core.coreVersion

/**
 * Owns the first touch of the native library. JNA registers `libyutty_ffi.so`
 * lazily on the first call into the generated bindings, which reads and maps
 * a multi-megabyte file; [ensureLoaded] makes sure that happens on an IO
 * thread, never on the main thread.
 */
object NativeCore {
    private val version: String by lazy { coreVersion() }

    suspend fun ensureLoaded(): String = withContext(Dispatchers.IO) { version }
}
