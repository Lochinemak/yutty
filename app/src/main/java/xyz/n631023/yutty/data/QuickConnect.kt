package xyz.n631023.yutty.data

import xyz.n631023.yutty.core.HostIcon
import xyz.n631023.yutty.core.IconColorChoice
import xyz.n631023.yutty.core.IconSourceChoice

/** A server typed in by hand, not saved in the vault. */
data class QuickTarget(val username: String, val hostname: String, val port: Int) {
    val id: String get() = "$QUICK_PREFIX$username@$hostname:$port"

    fun toHost(): HostSummary = HostSummary(
        id = id,
        label = "$username@$hostname",
        hostname = hostname,
        port = port,
        username = username,
        group = null,
        protocol = "ssh",
        authMode = AuthMode.Auto,
        hasPassword = false,
        hasKey = false,
    )

    companion object {
        const val QUICK_PREFIX = "quick:"

        /** Back from a [QuickTarget.id]. */
        fun fromId(id: String): QuickTarget? {
            val rest = id.removePrefix(QUICK_PREFIX).takeIf { it != id } ?: return null
            val at = rest.lastIndexOf('@').takeIf { it > 0 } ?: return null
            val colon = rest.lastIndexOf(':').takeIf { it > at } ?: return null
            val port = rest.substring(colon + 1).toIntOrNull() ?: return null
            return QuickTarget(rest.substring(0, at), rest.substring(at + 1, colon), port)
        }

        /**
         * Reads what people type to reach a server: `ssh user@host -p 2222`,
         * `user@host:2222`, `ssh -l user -p 22 host`, `user@[::1]:22`. A
         * username is required. `null` when it is not such a command (then
         * the text is a search).
         */
        fun parse(input: String): QuickTarget? {
            val tokens = input.trim().split(Regex("\\s+")).filter { it.isNotEmpty() }.toMutableList()
            if (tokens.firstOrNull() == "ssh") tokens.removeAt(0)
            var user: String? = null
            var port: Int? = null
            var target: String? = null
            var i = 0
            while (i < tokens.size) {
                val t = tokens[i]
                when {
                    t == "-p" || t == "-l" -> {
                        val v = tokens.getOrNull(i + 1) ?: return null
                        if (t == "-p") port = validPort(v) ?: return null else user = v
                        i += 2
                        continue
                    }
                    t.startsWith("-p") && t.length > 2 -> port = validPort(t.substring(2)) ?: return null
                    t.startsWith("-l") && t.length > 2 -> user = t.substring(2)
                    t.startsWith("-") -> return null
                    target == null -> target = t
                    else -> return null
                }
                i++
            }
            var rest = target ?: return null
            val at = rest.lastIndexOf('@')
            if (at >= 0) {
                if (user == null) user = rest.substring(0, at)
                rest = rest.substring(at + 1)
            }
            var host = rest
            when {
                rest.startsWith("[") -> {
                    val close = rest.indexOf(']').takeIf { it > 1 } ?: return null
                    host = rest.substring(1, close)
                    val after = rest.substring(close + 1)
                    if (after.isNotEmpty()) {
                        if (!after.startsWith(":")) return null
                        if (port == null) port = validPort(after.substring(1)) ?: return null
                    }
                }
                rest.count { it == ':' } == 1 -> {
                    host = rest.substringBefore(':')
                    if (port == null) port = validPort(rest.substringAfter(':')) ?: return null
                }
            }
            val u = user?.takeIf { it.isNotEmpty() && it.none(Char::isWhitespace) } ?: return null
            if (host.isEmpty() || host.any { !(it.isLetterOrDigit() || it in ".-_:%") }) return null
            return QuickTarget(u, host, port ?: 22)
        }

        private fun validPort(s: String) = s.toIntOrNull()?.takeIf { it in 1..65535 }
    }
}

/** The phone's own shell, opened from the Connections tab. */
object LocalTerminal {
    const val ID = "local"
    const val PROTOCOL = "local"

    fun host(label: String) = HostSummary(
        id = ID,
        label = label,
        hostname = "localhost",
        port = 0,
        username = "",
        group = null,
        protocol = PROTOCOL,
        authMode = AuthMode.Auto,
        hasPassword = false,
        hasKey = false,
        icon = HostIcon("", "", "", IconSourceChoice.Glyph("terminal"), IconColorChoice.Auto, true),
    )
}

/** `ssh user@host -p port`, as the Connections tab shows a host. */
fun HostSummary.sshCommand(): String = buildString {
    append("ssh ")
    if (username.isNotBlank()) append(username).append('@')
    append(hostname)
    append(" -p ").append(port)
}
