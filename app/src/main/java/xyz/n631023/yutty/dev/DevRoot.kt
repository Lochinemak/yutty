package xyz.n631023.yutty.dev

import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.togetherWith
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue

/** M0 developer shell: diagnostics plus the terminal spike. */
@Composable
fun DevRoot() {
    var showTerminal by rememberSaveable { mutableStateOf(false) }
    BackHandler(enabled = showTerminal) { showTerminal = false }

    AnimatedContent(
        targetState = showTerminal,
        transitionSpec = {
            val dir = if (targetState) 1 else -1
            (slideInHorizontally(tween(260)) { it * dir / 4 } + fadeIn(tween(200)))
                .togetherWith(slideOutHorizontally(tween(260)) { -it * dir / 4 } + fadeOut(tween(160)))
        },
        label = "dev-root",
    ) { terminal ->
        if (terminal) {
            TerminalDemoScreen(onBack = { showTerminal = false })
        } else {
            DiagnosticsScreen(onOpenTerminal = { showTerminal = true })
        }
    }
}
