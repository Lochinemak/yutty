package xyz.n631023.yutty.data

import androidx.compose.runtime.Immutable
import kotlinx.coroutines.flow.StateFlow
import xyz.n631023.yutty.core.HostIcon
import xyz.n631023.yutty.core.IconColorChoice
import xyz.n631023.yutty.core.IconSourceChoice

/** How a host signs in, as the editor shows it. */
enum class AuthMode { Auto, Password, Key, Identity }

/** What lists and the connect path need. Never carries secrets. */
@Immutable
data class HostSummary(
    val id: String,
    val label: String,
    val hostname: String,
    val port: Int,
    val username: String,
    val group: String?,
    /** `ssh` or another desktop protocol Yutty cannot open (telnet, rdp, …). */
    val protocol: String,
    val authMode: AuthMode,
    val hasPassword: Boolean,
    val hasKey: Boolean,
    /** Labels of the jump hosts in front of this host, closest first. */
    val jumpHosts: List<String> = emptyList(),
    /** `SOCKS5 host:port`, `HTTP host:port`, `command` or `missing`. */
    val proxy: String? = null,
    /** Terminal encoding from the host's charset: `utf-8` or `gb18030`. */
    val encoding: String = "utf-8",
    /** The icon: OS (detected or picked), glyph, colour. */
    val icon: HostIcon = HostIcon("", "", "", IconSourceChoice.Auto, IconColorChoice.Auto, false),
) {
    val supported: Boolean get() = protocol == "ssh"
    val title: String get() = label.ifBlank { hostname }
    val address: String
        get() = buildString {
            if (username.isNotBlank()) append(username).append('@')
            append(hostname)
            if (port != 22) append(':').append(port)
        }
}

/**
 * An edit in progress. Only fields the user touched are written back, so a
 * field another device changed meanwhile is not overwritten.
 */
@Immutable
data class HostDraft(
    val id: String?,
    val label: String = "",
    val hostname: String = "",
    val port: String = "22",
    val username: String = "",
    val group: String = "",
    val authMode: AuthMode = AuthMode.Auto,
    /** `null` keeps the stored password; empty clears it. */
    val newPassword: String? = null,
    val hasStoredPassword: Boolean = false,
    /** The saved key, for [AuthMode.Key]. */
    val keyId: String? = null,
    /** The saved identity, for [AuthMode.Identity]. */
    val identityId: String? = null,
    val iconSource: IconSourceChoice = IconSourceChoice.Auto,
    val iconColor: IconColorChoice = IconColorChoice.Auto,
    /** What detection found (empty before the first connection). */
    val detectedOs: String = "",
    /** The OS last picked by hand, offered first when switching to manual. */
    val manualOs: String = "",
    /** Host-level `Direct (no proxy)` override. */
    val directProxy: Boolean = false,
    /** Host-level command run automatically after login. */
    val startupCommand: String = "",
) {
    /** The sign-in choice, compared with the original to tell "unchanged". */
    val credential: Triple<AuthMode, String?, String?>
        get() = Triple(
            authMode,
            keyId.takeIf { authMode == AuthMode.Key },
            identityId.takeIf { authMode == AuthMode.Identity },
        )
}

/** A host group: `/`-separated [path], with host counts. */
@Immutable
data class GroupSummary(
    val path: String,
    val name: String,
    val parent: String?,
    /** Hosts directly in the group. */
    val hosts: Int,
    /** Hosts in the group and every subgroup. */
    val totalHosts: Int,
)

interface HostRepository {
    val hosts: StateFlow<List<HostSummary>>
    suspend fun draft(id: String): HostDraft?
    /** Writes only the fields that differ from [original]. Returns the host id. */
    suspend fun save(original: HostDraft, edited: HostDraft): String
    suspend fun delete(id: String)
    /** Stores the OS a connection found on the host; no write if unchanged. */
    suspend fun recordDetectedOs(id: String, os: String)
}
