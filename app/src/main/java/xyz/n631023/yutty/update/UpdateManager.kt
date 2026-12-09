package xyz.n631023.yutty.update

import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.SharedPreferences
import android.content.pm.PackageInstaller
import android.os.Build
import androidx.core.content.edit
import java.io.File
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** Where an update stands. */
sealed interface UpdateState {
    data object Idle : UpdateState
    data object Checking : UpdateState
    data class UpToDate(val checkedAt: Long) : UpdateState
    data class Available(val release: AppRelease) : UpdateState
    data class Downloading(val release: AppRelease, val done: Long, val total: Long) : UpdateState

    /** Downloaded; Android must first let Yutty install apps. */
    data class NeedsPermission(val release: AppRelease) : UpdateState

    /**
     * Handed to the system installer. [confirm] is the installer's own
     * screen, when it could not be opened directly.
     */
    data class Installing(val release: AppRelease, val confirm: Intent? = null) : UpdateState

    data class Failed(val release: AppRelease?, val step: Step, val reason: Reason, val detail: String) : UpdateState
}

enum class Step { CHECK, DOWNLOAD, INSTALL }

enum class Reason {
    /** Network or server trouble. */
    NETWORK,
    /** The release has no APK. */
    NO_APK,
    /** The download does not match the published checksum or size. */
    CORRUPT,
    /** The installed copy is signed with another key (a development build). */
    SIGNATURE,
    /** The installer refused for another reason. */
    INSTALLER,
}

/**
 * Checks GitHub Releases for a newer Yutty, downloads the APK, checks it
 * against the published SHA-256, and hands it to Android's package
 * installer. Lives as long as the process, so a download keeps going when
 * the user leaves Settings.
 */
class UpdateManager(context: Context, private val scope: CoroutineScope, val currentVersion: String) {
    private val app = context.applicationContext
    private lateinit var prefs: SharedPreferences
    private val dir = File(app.cacheDir, "updates")

    private val _state = MutableStateFlow<UpdateState>(UpdateState.Idle)
    val state: StateFlow<UpdateState> = _state.asStateFlow()

    private val _autoCheck = MutableStateFlow(true)
    /** Check once a day when Yutty starts. */
    val autoCheck: StateFlow<Boolean> = _autoCheck.asStateFlow()

    private var job: Job? = null
    private var quietCheck = false
    private var apk: File? = null

    init {
        scope.launch(Dispatchers.IO) {
            // Whatever was downloaded before is either installed by now or stale.
            dir.deleteRecursively()
            prefs = app.getSharedPreferences("updates", Context.MODE_PRIVATE)
            _autoCheck.value = prefs.getBoolean(KEY_AUTO, true)
            val last = prefs.getLong(KEY_LAST_CHECK, 0)
            if (_autoCheck.value && System.currentTimeMillis() - last > DAY_MS) check(quiet = true)
        }
    }

    fun setAutoCheck(on: Boolean) {
        _autoCheck.value = on
        scope.launch(Dispatchers.IO) { if (::prefs.isInitialized) prefs.edit { putBoolean(KEY_AUTO, on) } }
    }

    /**
     * Asks GitHub for the latest release. A [quiet] check (at start-up) says
     * nothing when it fails or finds nothing.
     */
    fun check(quiet: Boolean = false) {
        if (job?.isActive == true) {
            // A tap on "check" takes over from the silent start-up check.
            if (quietCheck && !quiet) job?.cancel() else return
        }
        quietCheck = quiet
        job = scope.launch(Dispatchers.IO) {
            if (!quiet) _state.value = UpdateState.Checking
            val result = runCatching { Releases.parse(get(Releases.LATEST_API)) }
            result.exceptionOrNull()?.let { if (it is CancellationException) throw it }
            val now = System.currentTimeMillis()
            if (::prefs.isInitialized) prefs.edit { putLong(KEY_LAST_CHECK, now) }
            val release = result.getOrNull()
            _state.value = when {
                release == null && quiet -> _state.value
                release == null -> UpdateState.Failed(null, Step.CHECK, Reason.NETWORK, describe(result.exceptionOrNull()))
                Releases.isNewer(release.version, currentVersion) -> UpdateState.Available(release)
                quiet -> _state.value
                else -> UpdateState.UpToDate(now)
            }
        }
    }

    /** Downloads [release]'s APK, verifies it, then installs it. */
    fun download(release: AppRelease) {
        val asset = release.apk ?: run {
            _state.value = UpdateState.Failed(release, Step.DOWNLOAD, Reason.NO_APK, "")
            return
        }
        job?.cancel()
        quietCheck = false
        job = scope.launch(Dispatchers.IO) {
            _state.value = UpdateState.Downloading(release, 0, asset.size)
            val file = try {
                val expected = asset.sha256 ?: release.sumsUrl?.let { Releases.sumFor(get(it), asset.name) }
                fetchApk(release, asset, expected)
            } catch (e: CancellationException) {
                _state.value = UpdateState.Available(release)
                throw e
            } catch (e: CorruptDownload) {
                _state.value = UpdateState.Failed(release, Step.DOWNLOAD, Reason.CORRUPT, e.message.orEmpty())
                return@launch
            } catch (e: Exception) {
                _state.value = UpdateState.Failed(release, Step.DOWNLOAD, Reason.NETWORK, describe(e))
                return@launch
            }
            apk = file
            install(release)
        }
    }

    fun cancel() {
        job?.cancel()
    }

    /** Back from the "install unknown apps" setting: carries on if it is now allowed. */
    fun onResume() {
        val s = _state.value
        if (s is UpdateState.NeedsPermission && app.packageManager.canRequestPackageInstalls()) {
            scope.launch(Dispatchers.IO) { install(s.release) }
        }
    }

    private fun install(release: AppRelease) {
        val file = apk?.takeIf { it.exists() } ?: run {
            _state.value = UpdateState.Available(release)
            return
        }
        if (!app.packageManager.canRequestPackageInstalls()) {
            _state.value = UpdateState.NeedsPermission(release)
            return
        }
        _state.value = UpdateState.Installing(release)
        try {
            val installer = app.packageManager.packageInstaller
            val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL).apply {
                setAppPackageName(app.packageName)
                setSize(file.length())
            }
            val id = installer.createSession(params)
            installer.openSession(id).use { session ->
                session.openWrite("base.apk", 0, file.length()).use { out ->
                    file.inputStream().use { it.copyTo(out) }
                    session.fsync(out)
                }
                val status = Intent(app, UpdateInstallReceiver::class.java).setPackage(app.packageName)
                // Mutable: the installer adds its result to this intent.
                val flags = PendingIntent.FLAG_UPDATE_CURRENT or
                    (if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) PendingIntent.FLAG_MUTABLE else 0)
                session.commit(PendingIntent.getBroadcast(app, id, status, flags).intentSender)
            }
        } catch (e: Exception) {
            _state.value = UpdateState.Failed(release, Step.INSTALL, Reason.INSTALLER, describe(e))
        }
    }

    /** The installer needs the user to confirm and could not show it itself. */
    internal fun onConfirmNeeded(confirm: Intent) {
        val s = _state.value
        if (s is UpdateState.Installing) _state.value = s.copy(confirm = confirm)
    }

    /** The installer's answer, other than success (which restarts Yutty). */
    internal fun onInstallResult(status: Int, message: String?) {
        val release = when (val s = _state.value) {
            is UpdateState.Installing -> s.release
            else -> return
        }
        _state.value = when (status) {
            PackageInstaller.STATUS_SUCCESS -> UpdateState.UpToDate(System.currentTimeMillis())
            // The user said no: offer it again.
            PackageInstaller.STATUS_FAILURE_ABORTED -> UpdateState.Available(release)
            PackageInstaller.STATUS_FAILURE_CONFLICT, PackageInstaller.STATUS_FAILURE_INCOMPATIBLE ->
                UpdateState.Failed(release, Step.INSTALL, Reason.SIGNATURE, message.orEmpty())
            else -> UpdateState.Failed(release, Step.INSTALL, Reason.INSTALLER, message.orEmpty())
        }
    }

    private class CorruptDownload(message: String) : IOException(message)

    private suspend fun fetchApk(release: AppRelease, asset: ApkAsset, sha256: String?): File = withContext(Dispatchers.IO) {
        dir.mkdirs()
        dir.listFiles()?.forEach { it.delete() }
        val part = File(dir, "${asset.name}.part")
        val conn = open(asset.url)
        try {
            if (conn.responseCode != HttpURLConnection.HTTP_OK) throw IOException("HTTP ${conn.responseCode}")
            val total = conn.contentLengthLong.takeIf { it > 0 } ?: asset.size
            val digest = MessageDigest.getInstance("SHA-256")
            var done = 0L
            var shown = 0L
            conn.inputStream.use { input ->
                part.outputStream().use { out ->
                    val buf = ByteArray(64 * 1024)
                    while (true) {
                        ensureActive()
                        val n = input.read(buf)
                        if (n < 0) break
                        out.write(buf, 0, n)
                        digest.update(buf, 0, n)
                        done += n
                        // Every 256 KiB is plenty for a progress bar.
                        if (done - shown >= 256 * 1024) {
                            shown = done
                            _state.value = UpdateState.Downloading(release, done, total)
                        }
                    }
                }
            }
            if (asset.size > 0 && done != asset.size) {
                throw CorruptDownload("$done / ${asset.size} bytes")
            }
            val actual = digest.digest().joinToString("") { "%02x".format(it) }
            if (sha256 != null && !actual.equals(sha256, ignoreCase = true)) throw CorruptDownload("SHA-256")
            File(dir, asset.name).also { part.renameTo(it) }
        } catch (e: Exception) {
            part.delete()
            throw e
        } finally {
            conn.disconnect()
        }
    }

    private fun get(url: String): String {
        val conn = open(url)
        try {
            if (conn.responseCode != HttpURLConnection.HTTP_OK) throw IOException("HTTP ${conn.responseCode}")
            return conn.inputStream.bufferedReader().use { it.readText() }
        } finally {
            conn.disconnect()
        }
    }

    private fun open(url: String): HttpURLConnection = (URL(url).openConnection() as HttpURLConnection).apply {
        connectTimeout = 15_000
        readTimeout = 30_000
        // Asset downloads redirect from github.com to its storage host (both https).
        instanceFollowRedirects = true
        setRequestProperty("User-Agent", "Yutty/$currentVersion")
        setRequestProperty("Accept", if (url.startsWith("https://api.github.com/")) "application/vnd.github+json" else "*/*")
    }

    private fun describe(e: Throwable?): String = when (e) {
        null -> ""
        is java.net.UnknownHostException -> "no connection"
        is java.net.SocketTimeoutException -> "timed out"
        else -> e.message ?: e.javaClass.simpleName
    }

    private companion object {
        const val KEY_AUTO = "auto_check"
        const val KEY_LAST_CHECK = "last_check"
        const val DAY_MS = 24L * 60 * 60 * 1000
    }
}
