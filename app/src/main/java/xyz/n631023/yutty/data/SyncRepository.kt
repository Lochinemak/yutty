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
import xyz.n631023.yutty.core.HttpHeader
import xyz.n631023.yutty.core.HttpRequest
import xyz.n631023.yutty.core.PasswordChange
import xyz.n631023.yutty.core.PullResult
import xyz.n631023.yutty.core.S3Settings
import xyz.n631023.yutty.core.S3SettingsInput
import xyz.n631023.yutty.core.SyncStep
import xyz.n631023.yutty.core.Vault
import xyz.n631023.yutty.core.WebDavAuthType
import xyz.n631023.yutty.core.WebDavSettings
import xyz.n631023.yutty.core.WebDavSettingsInput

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

/** The WebDAV form. Secrets: `null` keeps the saved value, `""` clears it. */
@Immutable
data class WebDavDraft(
    val endpoint: String = "",
    val authType: WebDavAuthType = WebDavAuthType.BASIC,
    val username: String = "",
    val newPassword: String? = null,
    val hasPassword: Boolean = false,
    val newToken: String? = null,
    val hasToken: Boolean = false,
    val newMasterPassword: String? = null,
    val hasMasterPassword: Boolean = false,
)

/**
 * Sync with S3, Google Drive or WebDAV: pull, and with write-back on, upload
 * this device's changes. Rust judges every response and decides every step;
 * for S3 and WebDAV it also builds and signs the requests, so the secrets
 * never reach the JVM after they are saved. For Drive this class sends the requests with a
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

    suspend fun webDavDraft(): WebDavDraft = withContext(Dispatchers.IO) {
        vault.await().webdavSettings()?.toDraft() ?: WebDavDraft()
    }

    /** Switches sync to WebDAV. Throws [FfiException.Sync] (`config`) for an unusable address. */
    suspend fun saveWebDav(d: WebDavDraft) = withContext(Dispatchers.IO) {
        val v = vault.await()
        v.saveWebdavSettings(
            WebDavSettingsInput(
                endpoint = d.endpoint.trim(),
                authType = d.authType,
                username = d.username.trim(),
                password = change(d.newPassword),
                token = change(d.newToken),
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
            val (reason, detail) = when (e.status) {
                423 -> "locked" to "the WebDAV server reported the file is locked (HTTP 423)"
                412 -> "precondition" to "the WebDAV server kept rejecting conditional writes (HTTP 412)"
                else -> "busy" to "another device kept writing"
            }
            failure = reason to detail
            throw FfiException.Sync(reason, detail)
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
            SyncProvider.WEB_DAV -> httpCycle(
                forceFirst,
                download = { force -> sendDav(v, v.webdavDownloadRequest(force)) },
                step = { r -> v.webdavSyncStep(r.status.toUShort(), r.body, r.etag, deviceName, appVersion, allowedDeletions) },
                upload = { req, body, _ ->
                    val resp = sendDav(v, req, body)
                    v.webdavUploadResult(resp.status.toUShort())
                    resp.status
                },
            )
            else -> httpCycle(
                forceFirst,
                download = { force -> send(v.s3DownloadRequest(force)) },
                step = { r -> v.s3SyncStep(r.status.toUShort(), r.body, r.etag, deviceName, appVersion, allowedDeletions) },
                upload = { req, body, conditional ->
                    val r = send(req, body)
                    v.s3UploadResult(r.status.toUShort(), r.body, conditional)
                    r.status
                },
            )
        }

    /** A cycle against a store Rust builds the requests for (S3, WebDAV). */
    private suspend fun httpCycle(
        forceFirst: Boolean,
        download: (force: Boolean) -> HttpResponse,
        step: (HttpResponse) -> SyncStep,
        /** Sends the upload and hands the response to Rust; returns its HTTP status. */
        upload: (HttpRequest, ByteArray, conditional: Boolean) -> Int,
    ): SyncOutcome {
        var force = forceFirst
        var uploads = 0
        var lastUploadStatus: Int? = null
        repeat(MAX_ROUNDS) {
            val read = download(force)
            // Key derivation is CPU-bound.
            val next = withContext(Dispatchers.Default) { step(read) }
            when (next) {
                is SyncStep.Done -> return SyncOutcome.Done(next.result)
                is SyncStep.ConfirmDeletions -> return SyncOutcome.NeedsConfirmation(DeletionConfirmation(next.items, next.token))
                SyncStep.Refetch -> force = true
                is SyncStep.Upload -> {
                    // The file about to be replaced (an upload is only ever
                    // built from a full download, never from a 304).
                    keepBackup(read.body)
                    if (uploads > 0) delay(jitter(uploads))
                    uploads++
                    lastUploadStatus = upload(next.request, next.body, next.conditional)
                    // Stored: read it back to verify. Retry: read what won.
                    force = true
                }
                is SyncStep.Put -> error("a Drive step in an HTTP cycle")
            }
        }
        throw NotConverged(lastUploadStatus)
    }

    /**
     * Sends a WebDAV request. A `401` carrying a Digest challenge is answered
     * once (Rust computes the response and keeps the nonce for the next
     * requests); a second `401` is the answer.
     */
    private fun sendDav(v: Vault, r: HttpRequest, upload: ByteArray? = null): HttpResponse {
        val first = send(r, upload)
        if (first.status != 401 || first.challenges.isEmpty()) return first
        val auth = v.webdavAuthorize(r.method, r.url, first.challenges) ?: return first
        val headers = r.headers.filterNot { it.name.equals("Authorization", ignoreCase = true) } + HttpHeader("Authorization", auth)
        return send(r.copy(headers = headers), upload)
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
                when (v.syncStatus().provider) {
                    SyncProvider.GOOGLE_DRIVE -> {
                        val account = v.driveSettings()?.account ?: throw FfiException.Sync("config", "Google Drive is not set up")
                        val read = DriveSession(account).read(null)
                        val file = read.download as? DriveDownload.File
                            ?: throw FfiException.Sync("noFile", "there is no vault in this Drive to use")
                        withContext(Dispatchers.Default) { v.driveAdoptRemote(file.bytes, file.checksum) }
                    }
                    SyncProvider.WEB_DAV -> {
                        val (status, body, etag) = sendDav(v, v.webdavDownloadRequest(true))
                        withContext(Dispatchers.Default) { v.webdavAdoptRemote(status.toUShort(), body, etag) }
                    }
                    else -> {
                        val (status, body, etag) = send(v.s3DownloadRequest(true))
                        withContext(Dispatchers.Default) { v.s3AdoptRemote(status.toUShort(), body, etag) }
                    }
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

    /** A response as the sync engine needs it. */
    private class HttpResponse(val status: Int, val body: ByteArray, val etag: String?, val challenges: List<String>) {
        operator fun component1() = status
        operator fun component2() = body
        operator fun component3() = etag
    }

    private fun send(r: HttpRequest, upload: ByteArray? = null): HttpResponse {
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
            val challenges = c.headerFields.entries
                .filter { (k, _) -> k != null && k.equals("WWW-Authenticate", ignoreCase = true) }
                .flatMap { it.value }
            return HttpResponse(status, body, c.getHeaderField("ETag"), challenges)
        } finally {
            c.disconnect()
        }
    }

    private class NotConverged(val status: Int? = null) : Exception()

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

        fun WebDavSettings.toDraft() = WebDavDraft(
            endpoint = endpoint,
            authType = authType,
            username = username,
            hasPassword = hasPassword,
            hasToken = hasToken,
            hasMasterPassword = hasMasterPassword,
        )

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
