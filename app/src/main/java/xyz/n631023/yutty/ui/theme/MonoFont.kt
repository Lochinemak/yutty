package xyz.n631023.yutty.ui.theme

import android.content.Context
import android.graphics.Typeface
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.core.content.res.ResourcesCompat
import xyz.n631023.yutty.R

/**
 * The bundled monospace font (JetBrains Mono, OFL-1.1). The system's
 * `monospace` is not dependable: some vendor skins (ColorOS among them)
 * swap system fonts for a proportional one, and a terminal grid drawn in a
 * proportional face spreads every letter apart.
 */
val MonoFamily = FontFamily(
    Font(R.font.jetbrains_mono_regular, FontWeight.Normal),
    Font(R.font.jetbrains_mono_bold, FontWeight.Bold),
)

@Volatile private var terminalTypeface: Typeface? = null

/** The same font as a [Typeface], for the terminal view. Loaded once. */
fun terminalTypeface(context: Context): Typeface =
    terminalTypeface ?: (ResourcesCompat.getFont(context, R.font.jetbrains_mono_regular) ?: Typeface.MONOSPACE)
        .also { terminalTypeface = it }
