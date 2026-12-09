package xyz.n631023.yutty.ui.hosts

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.addPathNodes
import androidx.compose.ui.unit.dp
import xyz.n631023.yutty.R
import xyz.n631023.yutty.core.HostIcon
import xyz.n631023.yutty.core.IconColorChoice
import xyz.n631023.yutty.core.IconSourceChoice

/**
 * How a host's icon looks: an OS logo on its brand colour, or a generic
 * glyph, optionally on a colour the user picked. The rules for which one
 * applies are in docs/protocol/host-icons.md and are resolved in Rust;
 * this file only holds the pictures and colours.
 */
object HostIcons {
    /** The shared palette (Tailwind 600 shades; amber is 700). */
    val palette: Map<String, Color> = linkedMapOf(
        "blue" to Color(0xFF2563EB), "green" to Color(0xFF16A34A), "red" to Color(0xFFDC2626),
        "amber" to Color(0xFFB45309), "purple" to Color(0xFF9333EA), "cyan" to Color(0xFF0891B2),
        "orange" to Color(0xFFEA580C), "slate" to Color(0xFF475569), "violet" to Color(0xFF7C3AED),
        "pink" to Color(0xFFDB2777), "rose" to Color(0xFFE11D48), "lime" to Color(0xFF65A30D),
        "teal" to Color(0xFF0D9488), "sky" to Color(0xFF0284C7), "indigo" to Color(0xFF4F46E5),
        "zinc" to Color(0xFF52525B),
    )

    /** Each glyph's colour when the user picked none. */
    private val glyphColors = mapOf(
        "server" to "blue", "terminal" to "slate", "database" to "cyan", "cloud" to "sky", "router" to "orange",
        "shield" to "green", "code" to "violet", "box" to "amber", "globe" to "teal", "cpu" to "indigo",
        "hard-drive" to "zinc", "network" to "lime", "wifi" to "purple", "lock" to "rose", "key" to "amber",
        "monitor" to "sky", "container" to "teal", "activity" to "red", "zap" to "orange", "server-cog" to "slate",
    )

    /** Brand colours (mostly Simple Icons'; a few darkened so white reads on them). */
    private val brandColors = mapOf(
        "linux" to 0xFF333333, "ubuntu" to 0xFFE95420, "debian" to 0xFFA81D33, "centos" to 0xFF262577,
        "rocky" to 0xFF10B981, "fedora" to 0xFF3C6EB4, "arch" to 0xFF1793D1, "alpine" to 0xFF0D597F,
        "amazon" to 0xFFFF9900, "opensuse" to 0xFF73BA25, "redhat" to 0xFFEE0000, "almalinux" to 0xFF1E3A5F,
        "oracle" to 0xFFC74634, "kali" to 0xFF557C94, "alinux" to 0xFFFF6A00, "openeuler" to 0xFF002FA7,
        "macos" to 0xFF333333, "freebsd" to 0xFFAB2B28, "windows" to 0xFF0078D4, "cisco" to 0xFF1BA0D7,
        "juniper" to 0xFF84B135, "huawei" to 0xFFCF0A2C, "h3c" to 0xFFD7001B, "hpe" to 0xFF01A982,
        "mikrotik" to 0xFF293239, "fortinet" to 0xFFEE3124, "paloalto" to 0xFFF04E23, "zyxel" to 0xFF1E5BA8,
        "ruijie" to 0xFFE60012,
    ).mapValues { Color(it.value) }

    /** Names of OS ids, as their makers write them. */
    val osNames = mapOf(
        "linux" to "Linux", "ubuntu" to "Ubuntu", "debian" to "Debian", "centos" to "CentOS", "rocky" to "Rocky Linux",
        "fedora" to "Fedora", "arch" to "Arch Linux", "alpine" to "Alpine", "amazon" to "Amazon Linux",
        "opensuse" to "openSUSE", "redhat" to "Red Hat", "almalinux" to "AlmaLinux", "oracle" to "Oracle Linux",
        "kali" to "Kali", "alinux" to "Alibaba Cloud Linux", "openeuler" to "openEuler", "macos" to "macOS",
        "freebsd" to "FreeBSD", "windows" to "Windows", "cisco" to "Cisco", "juniper" to "Juniper", "huawei" to "Huawei",
        "h3c" to "H3C", "hpe" to "HPE", "mikrotik" to "MikroTik", "fortinet" to "Fortinet", "paloalto" to "Palo Alto",
        "zyxel" to "Zyxel", "ruijie" to "Ruijie",
    )

    val glyphNames = mapOf(
        "server" to R.string.icon_glyph_server, "terminal" to R.string.icon_glyph_terminal,
        "database" to R.string.icon_glyph_database, "cloud" to R.string.icon_glyph_cloud,
        "router" to R.string.icon_glyph_router, "shield" to R.string.icon_glyph_shield,
        "code" to R.string.icon_glyph_code, "box" to R.string.icon_glyph_box, "globe" to R.string.icon_glyph_globe,
        "cpu" to R.string.icon_glyph_cpu, "hard-drive" to R.string.icon_glyph_hard_drive,
        "network" to R.string.icon_glyph_network, "wifi" to R.string.icon_glyph_wifi,
        "lock" to R.string.icon_glyph_lock, "key" to R.string.icon_glyph_key, "monitor" to R.string.icon_glyph_monitor,
        "container" to R.string.icon_glyph_container, "activity" to R.string.icon_glyph_activity,
        "zap" to R.string.icon_glyph_zap, "server-cog" to R.string.icon_glyph_server_cog,
    )

    /** Four panes, drawn here: Simple Icons has no Windows mark. */
    private const val WINDOWS = "M3 3h8.5v8.5H3zM12.5 3H21v8.5h-8.5zM3 12.5h8.5V21H3zM12.5 12.5H21V21h-8.5z"

    private val vectors = HashMap<String, ImageVector>()

    private fun cached(key: String, build: () -> ImageVector): ImageVector =
        synchronized(vectors) { vectors.getOrPut(key, build) }

    fun glyph(id: String): ImageVector =
        cached("glyph:$id") { stroked(id, HostIconArt.glyphs[id] ?: HostIconArt.glyphs.getValue("server")) }

    /** An app chrome icon (tabs, the vault page), drawn like the glyphs. */
    fun ui(name: String): ImageVector = cached("ui:$name") { stroked(name, HostIconArt.ui.getValue(name)) }

    private fun stroked(name: String, paths: List<String>): ImageVector {
        val b = ImageVector.Builder(name, 24.dp, 24.dp, 24f, 24f)
        for (d in paths) {
            b.addPath(
                addPathNodes(d),
                stroke = SolidColor(Color.Black),
                strokeLineWidth = 2f,
                strokeLineCap = StrokeCap.Round,
                strokeLineJoin = StrokeJoin.Round,
            )
        }
        return b.build()
    }

    /** The OS's mark, or a stand-in for the few without one. */
    fun logo(os: String): ImageVector = when {
        os == "windows" -> cached("logo:windows") { filled("windows", WINDOWS) }
        os in HostIconArt.logos -> cached("logo:$os") { filled(os, HostIconArt.logos.getValue(os)) }
        // Linux distributions without a mark get Tux, network gear a router.
        os in setOf("amazon", "oracle", "openeuler") -> logo("linux")
        else -> glyph("router")
    }

    private fun filled(name: String, d: String) =
        ImageVector.Builder(name, 24.dp, 24.dp, 24f, 24f).addPath(addPathNodes(d), fill = SolidColor(Color.Black)).build()

    fun hasArt(os: String) = os in brandColors

    fun brandColor(os: String): Color = brandColors[os] ?: Color(0xFF475569)

    fun glyphColor(id: String): Color = palette.getValue(glyphColors[id] ?: "blue")

    /** The picked colour, or `null` for automatic. */
    fun color(choice: IconColorChoice): Color? = when (choice) {
        IconColorChoice.Auto -> null
        is IconColorChoice.Palette -> palette[choice.id] ?: palette.getValue("blue")
        is IconColorChoice.Custom -> parseHex(choice.hex)
    }

    /** `#rrggbb`, or `null`. */
    fun parseHex(hex: String): Color? =
        hex.takeIf { it.length == 7 && it[0] == '#' }?.drop(1)?.toLongOrNull(16)?.let { Color(0xFF000000 or it) }

    /** What to draw: the picture and its background. */
    data class Look(val vector: ImageVector, val background: Color?)

    /**
     * [source] and [os] as the list shows them. A `null` background means
     * the theme's primary colour (nothing known about the host).
     */
    fun look(source: IconSourceChoice, os: String, color: IconColorChoice): Look {
        val picked = color(color)
        return when {
            source is IconSourceChoice.Glyph -> Look(glyph(source.id), picked ?: glyphColor(source.id))
            hasArt(os) -> Look(logo(os), picked ?: brandColor(os))
            else -> Look(glyph("server"), picked)
        }
    }

    fun look(icon: HostIcon): Look = look(icon.source, icon.os, icon.color)
}

/** A host's icon in a rounded square [size] dp wide. */
@Composable
fun HostAvatar(icon: HostIcon, modifier: Modifier = Modifier, size: Int = 44) {
    HostAvatar(HostIcons.look(icon), modifier, size)
}

@Composable
fun HostAvatar(look: HostIcons.Look, modifier: Modifier = Modifier, size: Int = 44) {
    val bg = look.background ?: MaterialTheme.colorScheme.primary
    val fg = if (look.background == null) MaterialTheme.colorScheme.onPrimary else Color.White
    Box(
        contentAlignment = Alignment.Center,
        modifier = modifier
            .size(size.dp)
            .clip(RoundedCornerShape((size * 0.3f).dp))
            .background(bg),
    ) {
        Icon(
            look.vector,
            contentDescription = null,
            tint = fg,
            modifier = Modifier.size((size * 0.5f).dp),
        )
    }
}
