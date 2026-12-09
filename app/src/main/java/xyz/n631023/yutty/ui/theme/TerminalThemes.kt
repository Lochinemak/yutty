package xyz.n631023.yutty.ui.theme

import androidx.compose.runtime.Immutable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.graphics.toArgb

/**
 * A terminal colour scheme: default colours plus the 16 ANSI colours. The
 * screen's chrome (session bar, key bar) is derived from it so the terminal
 * and its controls read as one surface.
 */
@Immutable
class TerminalTheme(
    val id: String,
    val name: String,
    background: Long,
    foreground: Long,
    ansi: List<Long>,
) {
    init {
        require(ansi.size == 16) { "$id: 16 ANSI colours needed" }
    }

    val background = Color(background)
    val foreground = Color(foreground)
    val ansi: List<Color> = ansi.map { Color(it) }

    val isLight: Boolean = this.background.luminance() > 0.5f

    /** Bars around the terminal: a step off the background. */
    val chrome: Color = lerp(this.background, this.foreground, 0.06f)

    /** Key caps and chips. */
    val cap: Color = lerp(this.background, this.foreground, 0.14f)

    /** Secondary text in the chrome. */
    val muted: Color = this.foreground.copy(alpha = 0.62f)

    /** The highlight for armed keys and the current session: its blue. */
    val accent: Color = this.ansi[4]

    val ansiArgb: IntArray get() = IntArray(16) { ansi[it].toArgb() }
}

/** Colour values of the published schemes, under their authors' MIT licences. */
val TerminalThemes: List<TerminalTheme> = listOf(
    TerminalTheme(
        "yutty-night", "Yutty Night", 0xFF121626, 0xFFD5DBE8,
        listOf(
            0xFF1E2438, 0xFFF07178, 0xFF9CD38A, 0xFFF2C66D, 0xFF6CA6F5, 0xFFC792EA, 0xFF63D3C6, 0xFFC8CEDC,
            0xFF4A5372, 0xFFFF8A90, 0xFFB4E5A2, 0xFFFFD98A, 0xFF8DBBFF, 0xFFDAAEF5, 0xFF86E6DA, 0xFFF2F5FB,
        ),
    ),
    TerminalTheme(
        "dracula", "Dracula", 0xFF282A36, 0xFFF8F8F2,
        listOf(
            0xFF21222C, 0xFFFF5555, 0xFF50FA7B, 0xFFF1FA8C, 0xFFBD93F9, 0xFFFF79C6, 0xFF8BE9FD, 0xFFF8F8F2,
            0xFF6272A4, 0xFFFF6E6E, 0xFF69FF94, 0xFFFFFFA5, 0xFFD6ACFF, 0xFFFF92DF, 0xFFA4FFFF, 0xFFFFFFFF,
        ),
    ),
    TerminalTheme(
        "nord", "Nord", 0xFF2E3440, 0xFFD8DEE9,
        listOf(
            0xFF3B4252, 0xFFBF616A, 0xFFA3BE8C, 0xFFEBCB8B, 0xFF81A1C1, 0xFFB48EAD, 0xFF88C0D0, 0xFFE5E9F0,
            0xFF4C566A, 0xFFBF616A, 0xFFA3BE8C, 0xFFEBCB8B, 0xFF81A1C1, 0xFFB48EAD, 0xFF8FBCBB, 0xFFECEFF4,
        ),
    ),
    TerminalTheme(
        "gruvbox-dark", "Gruvbox Dark", 0xFF282828, 0xFFEBDBB2,
        listOf(
            0xFF282828, 0xFFCC241D, 0xFF98971A, 0xFFD79921, 0xFF458588, 0xFFB16286, 0xFF689D6A, 0xFFA89984,
            0xFF928374, 0xFFFB4934, 0xFFB8BB26, 0xFFFABD2F, 0xFF83A598, 0xFFD3869B, 0xFF8EC07C, 0xFFEBDBB2,
        ),
    ),
    TerminalTheme(
        "solarized-dark", "Solarized Dark", 0xFF002B36, 0xFF93A1A1,
        listOf(
            0xFF073642, 0xFFDC322F, 0xFF859900, 0xFFB58900, 0xFF268BD2, 0xFFD33682, 0xFF2AA198, 0xFFEEE8D5,
            0xFF002B36, 0xFFCB4B16, 0xFF586E75, 0xFF657B83, 0xFF839496, 0xFF6C71C4, 0xFF93A1A1, 0xFFFDF6E3,
        ),
    ),
    TerminalTheme(
        "solarized-light", "Solarized Light", 0xFFFDF6E3, 0xFF586E75,
        listOf(
            0xFF073642, 0xFFDC322F, 0xFF859900, 0xFFB58900, 0xFF268BD2, 0xFFD33682, 0xFF2AA198, 0xFFEEE8D5,
            0xFF002B36, 0xFFCB4B16, 0xFF586E75, 0xFF657B83, 0xFF839496, 0xFF6C71C4, 0xFF93A1A1, 0xFFFDF6E3,
        ),
    ),
    TerminalTheme(
        "classic", "Classic", 0xFF000000, 0xFFE5E5E5,
        listOf(
            0xFF000000, 0xFFCD0000, 0xFF00CD00, 0xFFCDCD00, 0xFF0000EE, 0xFFCD00CD, 0xFF00CDCD, 0xFFE5E5E5,
            0xFF7F7F7F, 0xFFFF0000, 0xFF00FF00, 0xFFFFFF00, 0xFF5C5CFF, 0xFFFF00FF, 0xFF00FFFF, 0xFFFFFFFF,
        ),
    ),
)

val DefaultTerminalTheme: TerminalTheme = TerminalThemes.first()

fun terminalTheme(id: String?): TerminalTheme = TerminalThemes.firstOrNull { it.id == id } ?: DefaultTerminalTheme
