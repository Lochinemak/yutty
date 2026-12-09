package xyz.n631023.yutty

import android.os.Build
import android.os.Bundle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.EnterTransition
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.fragment.app.FragmentActivity
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import xyz.n631023.yutty.nav.YuttyNavHost
import xyz.n631023.yutty.ui.common.LockScreen
import xyz.n631023.yutty.ui.theme.YuttyTheme

/** A FragmentActivity because the system unlock prompt needs one. */
class MainActivity : FragmentActivity() {
    private val graph get() = (application as YuttyApplication).graph

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        setContent {
            YuttyTheme {
                val lock by graph.lock.state.collectAsStateWithLifecycle()
                val focus = LocalFocusManager.current
                val keyboard = LocalSoftwareKeyboardController.current
                LaunchedEffect(lock.enabled) {
                    // Keep the app's contents out of the recent-apps preview.
                    if (Build.VERSION.SDK_INT >= 33) setRecentsScreenshotEnabled(!lock.enabled)
                }
                LaunchedEffect(lock.locked) {
                    // Typing must not reach a terminal behind the lock.
                    if (lock.locked) {
                        focus.clearFocus(force = true)
                        keyboard?.hide()
                    }
                }
                Box(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.surface)) {
                    if (lock.known) YuttyNavHost(graph)
                    // Appears at once (nothing may show through), fades away.
                    AnimatedVisibility(lock.locked, enter = EnterTransition.None, exit = fadeOut()) {
                        LockScreen(graph.lock, lock.attempt)
                    }
                }
            }
        }
    }

    override fun onStart() {
        super.onStart()
        graph.lock.onForeground()
    }

    override fun onStop() {
        super.onStop()
        // A rotation is not leaving the app.
        if (!isChangingConfigurations) graph.lock.onBackground()
    }
}
