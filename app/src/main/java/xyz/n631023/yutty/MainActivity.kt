package xyz.n631023.yutty

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import xyz.n631023.yutty.nav.YuttyNavHost
import xyz.n631023.yutty.ui.theme.YuttyTheme

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        val graph = (application as YuttyApplication).graph
        setContent {
            YuttyTheme {
                YuttyNavHost(graph)
            }
        }
    }
}
