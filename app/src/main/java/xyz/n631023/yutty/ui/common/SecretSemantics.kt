package xyz.n631023.yutty.ui.common

import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.editableText
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString

/**
 * Compose's secure fields draw dots but still hand the real text to
 * accessibility services (only flagged as a password). Native password
 * fields do not. This shows those services one dot per character instead,
 * as Android's own password fields do.
 */
@Composable
fun Modifier.hideSecretFromAccessibility(state: TextFieldState): Modifier {
    val dots = "•".repeat(state.text.length)
    return this.semantics { editableText = AnnotatedString(dots) }
}
