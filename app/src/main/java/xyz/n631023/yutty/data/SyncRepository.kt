package xyz.n631023.yutty.data

import android.util.Log
import androidx.compose.runtime.Immutable
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import xyz.n631023.yutty.core.FfiException
import xyz.n631023.yutty.core.HttpRequest
import xyz.n631023.yutty.core.PasswordChange
import xyz.n631023.yutty.core.PullResult
import xyz.n631023.yutty.core.S3Settings
import xyz.n631023.yutty.core.S3SettingsInput
import xyz.n631023.yutty.core.Vault

/** What the sync screen and the host list show. */
@Immutable
data class SyncState(
    val configured: Boolean = false,
    val running: Boolean = false,
    val lastSuccessMs: Long? = null,
    /** `merged`, `unchanged`, `noFile`, `oldFormat` or `error`. */
    val lastResult: String? = null,
    /** For errors: `config`, `credentials`, `network`, `password`, `invalid`, `lineage`, `rollback`. */
    val errorReason: String? = null,
    val errorDetail: String? = null,
)

/** The S3 form. Secrets: `null` keeps the saved value, `""` clears it. */
@Immutable
data class S3Draft(
    val endpoint: String = "",
    val region: String = "",
    val bucket: String = "",
    val prefix: String = "",
    val accessKeyId: String = "",
    val pathStyle: Boolean = true,
    val newSecret: String? = null,
    val hasSecret: Boolean = false,
    val newSessionToken: String? = null,
    val hasSessionToken: Boolean = false,
    val newMasterPassword: String? = null,
    val hasMasterPassword: Boolean = false,
)

/**
 * Read-only sync from S3. Rust builds and signs the request and judges the
 * response; this class only moves bytes, so the secret key and the master
 * password never reach the JVM after they are saved.
 */
class SyncRepository(
    private val vault: CompletableDeferred<Vault>,
    private val data: VaultRepository,
    private val scope: CoroutineScope,
) {
    private val _state = MutableStateFlow(SyncState())
    val state: StateFlow<SyncState> = _state.asStateFlow()
    private val lock = Mutex()

    init {
        scope.launch(Dispatchers.IO) {
            runCatching {
                publish(vault.await())
                if (_state.value.configured) sync()
            }
        }
    }

    private fun publish(v: Vault, running: Boolean = false) {
        val s = v.syncStatus()
        _state.value = SyncState(
            configured = s.configured,
            running = running,
            lastSuccessMs = s.lastSuccessMs,
            lastResult = s.lastResult,
            errorReason = s.lastErrorReason,
            errorDetail = s.lastError,
        )
    }

    suspend fun draft(): S3Draft = withContext(Dispatchers.IO) {
        vault.await().s3Settings()?.toDraft() ?: S3Draft()
    }

    suspend fun save(d: S3Draft) = withContext(Dispatchers.IO) {
        val v = vault.await()
        v.saveS3Settings(
            S3SettingsInput(
                endpoint = d.endpoint.trim(),
                region = d.region.trim(),
                bucket = d.bucket.trim(),
                prefix = d.prefix.trim().ifBlank { null },
                accessKeyId = d.accessKeyId.trim(),
                forcePathStyle = d.pathStyle,
                secretAccessKey = change(d.newSecret),
                sessionToken = change(d.newSessionToken),
                masterPassword = change(d.newMasterPassword),
            ),
        )
        publish(v)
    }

    suspend fun clear() = withContext(Dispatchers.IO) {
        val v = vault.await()
        v.clearSync()
        publish(v)
    }

    /**
     * Downloads and merges the sync file. Returns the result, or throws
     * [FfiException.Sync] (already recorded in [state]). Concurrent calls
     * wait for the running one.
     */
    suspend fun sync(force: Boolean = false): PullResult = lock.withLock {
        val v = vault.await()
        _state.update { it.copy(running = true) }
        // A failure before Rust saw a response is not in its status record.
        var networkError: String? = null
        try {
            withContext(Dispatchers.IO) {
                val request = v.s3DownloadRequest(force)
                val (status, body, etag) = try {
                    send(request)
                } catch (e: IOException) {
                    Log.w(TAG, "sync request failed: ${e.javaClass.simpleName}")
                    val msg = e.message ?: e.javaClass.simpleName
                    networkError = msg
                    throw FfiException.Sync("network", msg)
                }
                // Key derivation is CPU-bound.
                val result = withContext(Dispatchers.Default) { v.applyS3Download(status.toUShort(), body, etag) }
                if (result is PullResult.Merged && result.changed) data.reload()
                result
            }
        } finally {
            publish(v)
            networkError?.let { msg ->
                _state.update { it.copy(lastResult = "error", errorReason = "network", errorDetail = msg) }
            }
        }
    }

    private fun send(r: HttpRequest): Triple<Int, ByteArray, String?> {
        val c = URL(r.url).openConnection() as HttpURLConnection
        try {
            c.requestMethod = r.method
            c.connectTimeout = 20_000
            c.readTimeout = 60_000
            c.instanceFollowRedirects = false
            c.useCaches = false
            r.headers.forEach { c.setRequestProperty(it.name, it.value) }
            val status = c.responseCode
            val stream = if (status >= 400) c.errorStream else c.inputStream
            val body = stream?.use { input ->
                val out = ByteArrayOutputStream()
                val buf = ByteArray(64 * 1024)
                while (true) {
                    val n = input.read(buf)
                    if (n < 0) break
                    out.write(buf, 0, n)
                    if (out.size() > MAX_BODY) throw IOException("sync file is larger than ${MAX_BODY / (1 shl 20)} MiB")
                }
                out.toByteArray()
            } ?: ByteArray(0)
            return Triple(status, body, c.getHeaderField("ETag"))
        } finally {
            c.disconnect()
        }
    }

    private companion object {
        const val TAG = "YuttySync"
        const val MAX_BODY = 128 shl 20

        fun change(v: String?) = when (v) {
            null -> PasswordChange.Keep
            "" -> PasswordChange.Clear
            else -> PasswordChange.Set(v)
        }

        fun S3Settings.toDraft() = S3Draft(
            endpoint = endpoint,
            region = region,
            bucket = bucket,
            prefix = prefix.orEmpty(),
            accessKeyId = accessKeyId,
            pathStyle = forcePathStyle,
            hasSecret = hasSecret,
            hasSessionToken = hasSessionToken,
            hasMasterPassword = hasMasterPassword,
        )
    }
}
