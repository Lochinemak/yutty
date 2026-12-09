package xyz.n631023.yutty.nav

import androidx.navigation3.runtime.NavKey
import kotlinx.serialization.Serializable

@Serializable data object HostsRoute : NavKey

@Serializable data class EditHostRoute(val id: String?) : NavKey

@Serializable data class TerminalRoute(val sessionId: String) : NavKey

@Serializable data object SettingsRoute : NavKey

@Serializable data object DiagnosticsRoute : NavKey

@Serializable data object LicensesRoute : NavKey

@Serializable data object KeychainRoute : NavKey

@Serializable data object ImportKeyRoute : NavKey

@Serializable data class EditIdentityRoute(val id: String?) : NavKey

@Serializable data object SyncRoute : NavKey

@Serializable data class FilesRoute(val sessionId: String) : NavKey

@Serializable data object ForwardingRoute : NavKey

@Serializable data object ConflictsRoute : NavKey

@Serializable data class GroupRoute(val path: String) : NavKey

@Serializable data class EditGroupRoute(val path: String) : NavKey

/** Tab roots. */
@Serializable data object VaultRoute : NavKey

@Serializable data object ConnectionsRoute : NavKey

@Serializable data object SnippetsRoute : NavKey

@Serializable data object KnownHostsRoute : NavKey
