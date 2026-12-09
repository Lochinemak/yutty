package xyz.n631023.yutty.ui.terminal

import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.Box
import androidx.compose.material3.Icon
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import xyz.n631023.yutty.R
import xyz.n631023.yutty.ui.files.FileIcons
import xyz.n631023.yutty.ui.theme.TerminalTheme
import xyz.n631023.yutty.ui.theme.MonoFamily
import androidx.compose.animation.animateColorAsState
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import org.connectbot.terminal.ModifierManager
import org.connectbot.terminal.TerminalEmulator
import org.connectbot.terminal.VTermKey

/**
 * Sticky Ctrl/Alt shared with termlib: a tap arms the modifier for the next
 * key, from this bar or from the soft keyboard; termlib clears it after use.
 */
@Stable
class StickyModifiers : ModifierManager {
    var ctrl by mutableStateOf(false)
    var alt by mutableStateOf(false)

    override fun isCtrlActive() = ctrl
    override fun isAltActive() = alt
    override fun isShiftActive() = false
    override fun clearTransients() {
        ctrl = false
        alt = false
    }

    val mask: Int
        get() = (if (alt) MOD_ALT else 0) or (if (ctrl) MOD_CTRL else 0)

    private companion object {
        const val MOD_ALT = 2
        const val MOD_CTRL = 4
    }
}

private sealed interface AccessoryKey {
    val label: String

    data class Special(override val label: String, val key: Int) : AccessoryKey
    data class Char(override val label: String, val ch: kotlin.Char = label[0]) : AccessoryKey
    data object Ctrl : AccessoryKey { override val label = "Ctrl" }
    data object Alt : AccessoryKey { override val label = "Alt" }
}

private val keys: List<AccessoryKey> = listOf(
    AccessoryKey.Special("Esc", VTermKey.ESCAPE),
    AccessoryKey.Special("Tab", VTermKey.TAB),
    AccessoryKey.Ctrl,
    AccessoryKey.Alt,
    AccessoryKey.Special("←", VTermKey.LEFT),
    AccessoryKey.Special("↓", VTermKey.DOWN),
    AccessoryKey.Special("↑", VTermKey.UP),
    AccessoryKey.Special("→", VTermKey.RIGHT),
    AccessoryKey.Char("|"),
    AccessoryKey.Char("/"),
    AccessoryKey.Char("-"),
    AccessoryKey.Char("~"),
    AccessoryKey.Special("Home", VTermKey.HOME),
    AccessoryKey.Special("End", VTermKey.END),
    AccessoryKey.Special("PgUp", VTermKey.PAGEUP),
    AccessoryKey.Special("PgDn", VTermKey.PAGEDOWN),
)

/**
 * The row above the soft keyboard. Keys go through libvterm's key encoder,
 * so arrows honour application-cursor mode (vim, less, …).
 */
@Composable
fun AccessoryKeyBar(
    emulator: TerminalEmulator,
    modifiers: StickyModifiers,
    theme: TerminalTheme,
    onSnippets: () -> Unit,
    onPaste: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val haptics = LocalHapticFeedback.current
    Surface(color = theme.chrome, contentColor = theme.foreground, modifier = modifier.fillMaxWidth()) {
        Row(
            horizontalArrangement = Arrangement.spacedBy(5.dp),
            verticalAlignment = Alignment.CenterVertically,
            modifier = Modifier
                .horizontalScroll(rememberScrollState())
                .padding(horizontal = 6.dp, vertical = 5.dp),
        ) {
            IconCap(FileIcons.Snippet, stringResource(R.string.snippets_title), theme) {
                haptics.performHapticFeedback(HapticFeedbackType.KeyboardTap)
                onSnippets()
            }
            IconCap(FileIcons.Paste, stringResource(R.string.paste), theme) {
                haptics.performHapticFeedback(HapticFeedbackType.KeyboardTap)
                onPaste()
            }
            keys.forEach { key ->
                val armed = when (key) {
                    AccessoryKey.Ctrl -> modifiers.ctrl
                    AccessoryKey.Alt -> modifiers.alt
                    else -> false
                }
                KeyCap(key.label, armed, theme) {
                    haptics.performHapticFeedback(HapticFeedbackType.KeyboardTap)
                    when (key) {
                        AccessoryKey.Ctrl -> modifiers.ctrl = !modifiers.ctrl
                        AccessoryKey.Alt -> modifiers.alt = !modifiers.alt
                        is AccessoryKey.Special -> {
                            emulator.dispatchKey(modifiers.mask, key.key)
                            modifiers.clearTransients()
                        }
                        is AccessoryKey.Char -> {
                            emulator.dispatchCharacter(modifiers.mask, key.ch.code)
                            modifiers.clearTransients()
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun KeyCap(label: String, armed: Boolean, theme: TerminalTheme, onClick: () -> Unit) {
    val bg by animateColorAsState(if (armed) theme.accent else theme.cap, label = "keycap")
    val fg = if (armed) theme.background else theme.foreground
    Surface(
        onClick = onClick,
        color = bg,
        contentColor = fg,
        shape = RoundedCornerShape(8.dp),
        modifier = Modifier.height(38.dp).defaultMinSize(minWidth = 40.dp),
    ) {
        Box(contentAlignment = Alignment.Center, modifier = Modifier.padding(horizontal = 10.dp)) {
            Text(label, fontFamily = MonoFamily, fontSize = 14.sp)
        }
    }
}

@Composable
private fun IconCap(icon: ImageVector, label: String, theme: TerminalTheme, onClick: () -> Unit) {
    Surface(
        onClick = onClick,
        color = theme.cap,
        contentColor = theme.accent,
        shape = RoundedCornerShape(8.dp),
        modifier = Modifier.size(width = 44.dp, height = 38.dp),
    ) {
        Box(contentAlignment = Alignment.Center) {
            Icon(icon, contentDescription = label, modifier = Modifier.size(20.dp))
        }
    }
}
