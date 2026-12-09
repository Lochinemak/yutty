package xyz.n631023.yutty.data

import androidx.compose.runtime.Immutable
import xyz.n631023.yutty.core.ForwardingProblem
import xyz.n631023.yutty.core.ForwardingRule
import xyz.n631023.yutty.core.ForwardingType

/** A port-forwarding rule as the desktop saved it. */
@Immutable
data class ForwardRule(
    val id: String,
    val label: String,
    val type: ForwardingType?,
    val localPort: Int?,
    val bindAddress: String,
    val remoteHost: String?,
    val remotePort: Int?,
    val hostId: String?,
    val autoReconnect: Boolean,
    /** Set when the rule cannot be started as saved. */
    val problem: ForwardingProblem?,
) {
    /** `127.0.0.1:8080 → db:5432`, the way the rule reads. */
    val summary: String
        get() {
            val here = "$bindAddress:${localPort ?: "?"}"
            val there = "${remoteHost ?: "?"}:${remotePort ?: "?"}"
            return when (type) {
                ForwardingType.LOCAL -> "$here → $there"
                ForwardingType.REMOTE -> "$here ← $there"
                ForwardingType.DYNAMIC -> "SOCKS5 $here"
                null -> here
            }
        }
}

fun ForwardingRule.toRule() = ForwardRule(
    id = id,
    label = label,
    type = kind,
    localPort = localPort?.toInt(),
    bindAddress = bindAddress,
    remoteHost = remoteHost,
    remotePort = remotePort?.toInt(),
    hostId = hostId,
    autoReconnect = autoReconnect,
    problem = problem,
)
