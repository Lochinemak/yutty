package xyz.n631023.yutty.data

import android.util.Log
import androidx.compose.runtime.Immutable
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import kotlin.random.Random
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.FlowPreview
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.debounce
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import xyz.n631023.yutty.core.DeletionRecord
import xyz.n631023.yutty.core.DriveDownload
import xyz.n631023.yutty.core.SyncProvider
import xyz.n631023.yutty.data.drive.DriveApi
import xyz.n631023.yutty.data.drive.DriveAuth
import xyz.n631023.yutty.core.FfiException
import xyz.n631023.yutty.core.HttpRequest
import xyz.n631023.yutty.core.PasswordChange
import xyz.n631023.yutty.core.PullResult
import xyz.n631023.yutty.core.S3Settings
import xyz.n631023.yutty.core.S3SettingsInput
import xyz.n631023.yutty.core.SyncStep
import xyz.n631023.yutty.core.Vault

/** What the sync screen and the host list show. */
@Immutable
data class SyncState(
    val configured: Boolean = false,
    val provider: SyncProvider? = null,
    /** The Google account, when the store is Drive. */
    val driveAccount: String? = null,
    val running: Boolean = false,
    /** Write-back: this device's changes are uploaded. */
    val uploadEnabled: Boolean = false,
    /** This device has changes the store lacks (as of the last read); `null` before any read. */
    val pendingChanges: Boolean? = null,
    val lastSuccessMs: Long? = null,
    /** `merged`, `unchanged`, `uploaded`, `noFile`, `oldFormat`, `confirm` or `error`. */
    val lastResult: String? = null,
    /**
     * For errors: `config`, `credentials`, `network`, `password`, `invalid`,
     * `lineage`, `rollback`, `selfcheck`, `noFile`, `busy`, `duplicate`,
     * `signIn` (Google needs the user).
     */
    val errorReason: String? = null,
    val errorDetail: String? = null,
    /** An upload is waiting for the user to accept these deletions. */
    val confirmation: DeletionConfirmation? = null,
)

@Immutable
data class DeletionConfirmation(val items: List<DeletionRecord>, val token: String)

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
 * Sync with S3 or Google Drive: pull, and with write-back on, upload this
 * device's changes. Rust judges every response and decides every step; for
 * S3 it also builds and signs the requests, so the secret key never reaches
 * the JVM after it is saved. For Drive this class sends the requests with a
 * token from Play services. The master password stays in Rust either way.
 * The loop follows docs/protocol/sync-cycle.md §3: download, merge, upload
 * where needed, then download again to verify.
 */
class SyncRepository(
    private val vault: CompletableDeferred<Vault>,
    private val data: VaultRepository,
    private val scope: CoroutineScope,
    private val backups: File,
    private val deviceName: String?,
    private val appVersion: String,
    private val driveAuth: DriveAuth,
    private val drive: DriveApi = DriveApi(),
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
        // Local edits go out on their own, a moment after the last one.
        scope.launch {
            @OptIn(FlowPreview::class)
            data.localChanges.debounce(AUTO_SYNC_DELAY_MS).collect {
                val s = _state.value
                if (s.configured && s.uploadEnabled && s.confirmation == null) {
                    runCatching { sync() }
                }
            }
        }
    }

    private fun publish(v: Vault, running: Boolean = false, confirmation: DeletionConfirmation? = null) {
        val s = v.syncStatus()
        _state.value = SyncState(
            configured = s.configured,
            provider = s.provider,
            driveAccount = if (s.provider == SyncProvider.GOOGLE_DRIVE) v.driveSettings()?.account else null,
            running = running,
            uploadEnabled = s.uploadEnabled,
            pendingChanges = s.pendingChanges,
            lastSuccessMs = s.lastSuccessMs,
            lastResult = s.lastResult,
            errorReason = s.lastErrorReason,
            errorDetail = s.lastError,
            confirmation = confirmation,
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

    /** Whether a master password is saved for Drive (the form shows "saved"). */
    suspend fun driveHasPassword(): Boolean = withContext(Dispatchers.IO) {
        vault.await().driveSettings()?.hasMasterPassword == true
    }

    /**
     * Switches sync to Drive under the account [token] belongs to, which
     * Google just issued, and returns that account.
     */
    suspend fun saveDrive(token: String, masterPassword: String?): String = withContext(Dispatchers.IO) {
        val account = drive.email(token) ?: throw FfiException.Sync("credentials", "Google did not say which account this is")
        val v = vault.await()
        v.saveDriveSettings(account, change(masterPassword))
        publish(v)
        account
    }

    suspend fun clear() = withContext(Dispatchers.IO) {
        val v = vault.await()
        v.clearSync()
        publish(v)
    }

    suspend fun setUpload(enabled: Boolean) = withContext(Dispatchers.IO) {
        val v = vault.await()
        v.setSyncUpload(enabled)
        publish(v)
    }

    /**
     * The user accepted the deletions: upload them. Runs in the app's scope,
     * since the dialog that asked goes away as soon as the cycle starts.
     */
    fun confirmDeletions(token: String) {
        scope.launch { runCatching { sync(allowedDeletions = token) } }
    }

    /** The user declined the deletions: they stay on this device, nothing is uploaded. */
    fun dismissConfirmation() {
        _state.update { it.copy(confirmation = null) }
    }

    /**
     * Runs one sync cycle. Returns how it ended, or throws
     * [FfiException.Sync] (already recorded in [state]). When an upload
     * would delete several entries, ends with [SyncOutcome.NeedsConfirmation]
     * and sets [SyncState.confirmation]; run again with its token to go on.
     * Concurrent calls wait for the running one.
     */
    suspend fun sync(force: Boolean = false, allowedDeletions: String? = null): SyncOutcome = lock.withLock {
        val v = vault.await()
        _state.update { it.copy(running = true, confirmation = null) }
        var confirmation: DeletionConfirmation? = null
        // A failure Rust never saw is not in its status record.
        var failure: Pair<String, String>? = null
        try {
            withContext(Dispatchers.IO) {
                val outcome = cycle(v, force, allowedDeletions)
                if (outcome is SyncOutcome.NeedsConfirmation) confirmation = outcome.confirmation
                outcome
            }
        } catch (e: DriveApi.Refused) {
            val msg = e.message.orEmpty()
            failure = "credentials" to msg
            throw FfiException.Sync("credentials", msg)
        } catch (e: IOException) {
            Log.w(TAG, "sync request failed: ${e.javaClass.simpleName}")
            val msg = e.message ?: e.javaClass.simpleName
            failure = "network" to msg
            throw FfiException.Sync("network", msg)
        } catch (e: NotConverged) {
            failure = "busy" to "another device kept writing"
            throw FfiException.Sync("busy", "another device kept writing")
        } catch (e: DriveAuth.NeedsUser) {
            failure = "signIn" to "Google needs you to sign in again"
            throw FfiException.Sync("signIn", "Google needs you to sign in again")
        } catch (e: SecurityException) {
            val msg = e.message.orEmpty()
            failure = "credentials" to msg
            throw FfiException.Sync("credentials", msg)
        } finally {
            failure?.let { (reason, detail) -> runCatching { v.recordSyncFailure(reason, detail) } }
            // Whatever merged is shown, even when a later round failed.
            data.reload()
            publish(v, confirmation = confirmation)
        }
    }

    private suspend fun cycle(v: Vault, forceFirst: Boolean, allowedDeletions: String?): SyncOutcome =
        when (v.syncStatus().provider) {
            SyncProvider.GOOGLE_DRIVE -> driveCycle(v, forceFirst, allowedDeletions)
            else -> s3Cycle(v, forceFirst, allowedDeletions)
        }

    private suspend fun s3Cycle(v: Vault, forceFirst: Boolean, allowedDeletions: String?): SyncOutcome {
        var force = forceFirst
        var uploads = 0
        repeat(MAX_ROUNDS) {
            val (status, body, etag) = send(v.s3DownloadRequest(force))
            // Key derivation is CPU-bound.
            val step = withContext(Dispatchers.Default) {
                v.s3SyncStep(status.toUShort(), body, etag, deviceName, appVersion, allowedDeletions)
            }
            when (step) {
                is SyncStep.Done -> return SyncOutcome.Done(step.result)
                is SyncStep.ConfirmDeletions -> return SyncOutcome.NeedsConfirmation(DeletionConfirmation(step.items, step.token))
                SyncStep.Refetch -> force = true
                is SyncStep.Upload -> {
                    // The file about to be replaced (an upload is only ever
                    // built from a full download, never from a 304).
                    keepBackup(body)
                    if (uploads > 0) delay(jitter(uploads))
                    uploads++
                    val (putStatus, putBody, _) = send(step.request, step.body)
                    v.s3UploadResult(putStatus.toUShort(), putBody, step.conditional)
                    // Stored: read it back to verify. Retry: read what won.
                    force = true
                }
                is SyncStep.Put -> error("a Drive step in an S3 cycle")
            }
        }
        throw NotConverged()
    }

    /** A file read from Drive, with what to pass to the vault. */
    private class DriveRead(val download: DriveDownload, val id: String?, val bytes: ByteArray?)

    private suspend fun driveCycle(v: Vault, forceFirst: Boolean, allowedDeletions: String?): SyncOutcome {
        val account = v.driveSettings()?.account ?: throw FfiException.Sync("config", "Google Drive is not set up")
        val session = DriveSession(account)
        var force = forceFirst
        var uploads = 0
        repeat(MAX_ROUNDS) {
            val read = session.read(if (force) null else v.driveKnownChecksum())
            val step = withContext(Dispatchers.Default) {
                v.driveSyncStep(read.download, deviceName, appVersion, allowedDeletions)
            }
            when (step) {
                is SyncStep.Done -> return SyncOutcome.Done(step.result)
                is SyncStep.ConfirmDeletions -> return SyncOutcome.NeedsConfirmation(DeletionConfirmation(step.items, step.token))
                SyncStep.Refetch -> force = true
                is SyncStep.Put -> {
                    val id = read.id ?: throw FfiException.Sync("noFile", "the sync file is gone")
                    read.bytes?.let(::keepBackup)
                    if (uploads > 0) delay(jitter(uploads))
                    uploads++
                    val (status, body) = session.call { token -> drive.update(token, id, step.body) }
                    v.driveUploadResult(status.toUShort(), body)
                    // Drive cannot refuse a stale write: read it back to see
                    // whether ours is what the store now holds.
                    force = true
                }
                is SyncStep.Upload -> error("an S3 step in a Drive cycle")
            }
        }
        throw NotConverged()
    }

    /** One token for a cycle, renewed once when Drive rejects it. */
    private inner class DriveSession(private val account: String) {
        private var token: String? = null

        suspend fun <T> call(block: (String) -> T): T {
            val t = token ?: driveAuth.token(account).also { token = it }
            return try {
                block(t)
            } catch (e: DriveApi.Unauthorized) {
                driveAuth.forget(t)
                val fresh = driveAuth.token(account).also { token = it }
                try {
                    block(fresh)
                } catch (e2: DriveApi.Unauthorized) {
                    throw FfiException.Sync("credentials", "Google rejected the token")
                }
            }
        }

        /** `known`: skip the download when the checksum still matches. */
        suspend fun read(known: String?): DriveRead {
            val found = call { drive.find(it) } ?: return DriveRead(DriveDownload.Missing, null, null)
            if (known != null && found.md5 == known) return DriveRead(DriveDownload.Unchanged, found.id, null)
            val bytes = call { drive.download(it, found.id) } ?: return DriveRead(DriveDownload.Missing, null, null)
            return DriveRead(DriveDownload.File(bytes, found.md5, found.others.toUInt()), found.id, bytes)
        }
    }

    /**
     * Recovery from a `lineage` or `rollback` error: this device takes the
     * store's copy and drops its own changes the store does not have.
     */
    suspend fun adoptRemote() = lock.withLock {
        val v = vault.await()
        _state.update { it.copy(running = true) }
        try {
            withContext(Dispatchers.IO) {
                if (v.syncStatus().provider == SyncProvider.GOOGLE_DRIVE) {
                    val account = v.driveSettings()?.account ?: throw FfiException.Sync("config", "Google Drive is not set up")
                    val read = DriveSession(account).read(null)
                    val file = read.download as? DriveDownload.File
                        ?: throw FfiException.Sync("noFile", "there is no vault in this Drive to use")
                    withContext(Dispatchers.Default) { v.driveAdoptRemote(file.bytes, file.checksum) }
                } else {
                    val (status, body, etag) = send(v.s3DownloadRequest(true))
                    withContext(Dispatchers.Default) { v.s3AdoptRemote(status.toUShort(), body, etag) }
                }
            }
        } finally {
            data.reload()
            publish(v)
        }
    }

    /**
     * Keeps the last few files this device replaced on the store, as they
     * were (still encrypted, restorable on the desktop). Excluded from
     * Android backup with the rest of the app's files.
     */
    private fun keepBackup(body: ByteArray) {
        runCatching {
            backups.mkdirs()
            val existing = backups.listFiles { f -> f.name.endsWith(".json") }.orEmpty().sortedBy { it.name }
            if (existing.lastOrNull()?.readBytes()?.contentEquals(body) == true) return
            val name = "netcatty-vault-${System.currentTimeMillis()}.json"
            val tmp = File(backups, "$name.tmp")
            tmp.outputStream().use { it.write(body); it.fd.sync() }
            tmp.renameTo(File(backups, name))
            (existing + File(backups, name)).sortedBy { it.name }.dropLast(KEEP_BACKUPS).forEach { it.delete() }
        }.onFailure { Log.w(TAG, "could not keep a backup: ${it.javaClass.simpleName}") }
    }

    private fun send(r: HttpRequest, upload: ByteArray? = null): Triple<Int, ByteArray, String?> {
        val c = URL(r.url).openConnection() as HttpURLConnection
        try {
            c.requestMethod = r.method
            c.connectTimeout = 20_000
            c.readTimeout = 60_000
            c.instanceFollowRedirects = false
            c.useCaches = false
            r.headers.forEach { c.setRequestProperty(it.name, it.value) }
            if (upload != null) {
                c.doOutput = true
                c.setFixedLengthStreamingMode(upload.size)
                c.outputStream.use { it.write(upload) }
            }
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

    private class NotConverged : Exception()

    private companion object {
        const val TAG = "YuttySync"
        const val MAX_BODY = 128 shl 20
        /** Downloads per cycle: up to three uploads, each verified. */
        const val MAX_ROUNDS = 7
        const val AUTO_SYNC_DELAY_MS = 3_000L
        const val KEEP_BACKUPS = 10

        /** Full jitter, as the desktop does between its rounds. */
        fun jitter(round: Int) = Random.nextLong(0, minOf(180L, 30L shl round) + 1)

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

/** How a sync cycle ended. */
sealed interface SyncOutcome {
    data class Done(val result: PullResult) : SyncOutcome
    data class NeedsConfirmation(val confirmation: DeletionConfirmation) : SyncOutcome
}
