package xyz.n631023.yutty

import android.content.Context
import android.os.Build
import android.provider.Settings
import java.io.File
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import xyz.n631023.yutty.core.Core
import xyz.n631023.yutty.core.Vault
import xyz.n631023.yutty.data.AppSettings
import xyz.n631023.yutty.data.HostRepository
import xyz.n631023.yutty.data.Keychain
import xyz.n631023.yutty.data.KnownHostsStore
import xyz.n631023.yutty.data.RecentConnections
import xyz.n631023.yutty.data.SyncRepository
import xyz.n631023.yutty.data.AppLock
import xyz.n631023.yutty.data.VaultRepository
import xyz.n631023.yutty.data.drive.DriveAuth
import xyz.n631023.yutty.data.VaultKey
import xyz.n631023.yutty.session.SessionRegistry
import xyz.n631023.yutty.update.UpdateManager

/** Hand-written dependency container: one per process. */
class AppGraph(context: Context, scope: CoroutineScope) {
    /** Created on an IO thread: constructing it loads the native library and reads files. */
    val core = CompletableDeferred<Core>()

    /** The local vault replica; opened on an IO thread (Keystore, file I/O). */
    val vault = CompletableDeferred<Vault>()

    val settings = AppSettings(context, scope)
    val lock = AppLock(context, scope)
    val driveAuth = DriveAuth(context.applicationContext)
    private val repository = VaultRepository(vault, scope)
    val hosts: HostRepository = repository
    val keychain: Keychain = repository
    val forwardingRules = repository.forwardingRules
    val snippets = repository.snippets
    val conflictCount = repository.conflicts
    val vaultData: VaultRepository = repository
    val knownHosts = KnownHostsStore(core, scope)
    val recents = RecentConnections(context, scope)
    val updates = UpdateManager(context, scope, BuildConfig.VERSION_NAME)
    val sync = SyncRepository(
        vault,
        repository,
        scope,
        backups = File(context.applicationContext.filesDir, "sync-backups"),
        deviceName = deviceName(context),
        appVersion = "Yutty ${BuildConfig.VERSION_NAME}",
        driveAuth = driveAuth,
    )
    val sessions = SessionRegistry(
        context, core, vault, { settings.terminal.value }, scope, settings::encodingFor,
        onOsDetected = repository::recordDetectedOs,
        onOpened = { recents.record(it) },
    )

    init {
        val app = context.applicationContext
        scope.launch(Dispatchers.IO) {
            runCatching { Core(app.filesDir.absolutePath) }
                .onSuccess { core.complete(it) }
                .onFailure { core.completeExceptionally(it) }
        }
        scope.launch(Dispatchers.IO) {
            runCatching {
                val key = VaultKey.dataKey(app)
                try {
                    Vault.open(File(app.filesDir, "vault.bin").absolutePath, key, VaultKey.installId(app))
                } finally {
                    key.fill(0)
                }
            }
                .onSuccess { vault.complete(it) }
                .onFailure { vault.completeExceptionally(it) }
        }
        // termlib's Terminal.kt initialises an slf4j logger in its static
        // initialiser, which scans the class path (~90 ms of disk reads).
        // Doing it here keeps that off the main thread and out of the
        // host-to-terminal transition.
        scope.launch(Dispatchers.Default) {
            try {
                Class.forName("org.connectbot.terminal.TerminalKt", true, app.classLoader)
            } catch (_: ReflectiveOperationException) {
                // Renamed by R8 or gone: the first terminal just loads it.
            }
        }
    }
}

/** What the desktop shows as "last synced by": the name the user gave the phone. */
private fun deviceName(context: Context): String =
    Settings.Global.getString(context.contentResolver, Settings.Global.DEVICE_NAME)?.takeIf { it.isNotBlank() }
        ?: "${Build.MANUFACTURER} ${Build.MODEL}"
