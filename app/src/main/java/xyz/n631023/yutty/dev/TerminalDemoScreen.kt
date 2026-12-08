package xyz.n631023.yutty.dev

import android.os.Looper
import android.os.SystemClock
import android.util.Log
import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.metrics.performance.JankStats
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.connectbot.terminal.Terminal
import org.connectbot.terminal.TerminalEmulator
import org.connectbot.terminal.TerminalEmulatorFactory
import xyz.n631023.yutty.R

private const val TAG = "YuttyTerm"
private const val FLOOD_BYTES = 8 * 1024 * 1024
private const val CHUNK = 16 * 1024

/**
 * M0 spike for termlib: a local-echo terminal (to try IMEs) and a flood
 * generator that writes from a background thread while JankStats counts
 * janky frames.
 */
@Composable
fun TerminalDemoScreen(onBack: () -> Unit) {
    val scope = rememberCoroutineScope()
    var stats by remember { mutableStateOf("") }
    var floodJob by remember { mutableStateOf<Job?>(null) }
    val frames = remember { FrameCounter() }

    val emulator: TerminalEmulator = remember {
        lateinit var self: TerminalEmulator
        self = TerminalEmulatorFactory.create(
            looper = Looper.getMainLooper(),
            initialRows = 24,
            initialCols = 80,
            defaultForeground = Color(0xFFE6E6E6),
            defaultBackground = Color(0xFF101114),
            onKeyboardInput = { bytes ->
                // Local echo with CR -> CRLF so typed text and IME commits show up.
                val echoed = String(bytes, Charsets.UTF_8).replace("\r", "\r\n").toByteArray()
                self.writeInput(echoed)
            },
        )
        self.writeInput(
            "Yutty termlib spike — type here (try a CJK IME), or press Flood.\r\n".toByteArray(),
        )
        self
    }
    DisposableEffect(emulator) { onDispose { emulator.close() } }

    val window = LocalActivity.current?.window
    DisposableEffect(window) {
        val jank = window?.let { JankStats.createAndTrack(it) { f -> frames.record(f.isJank) } }
        onDispose { jank?.isTrackingEnabled = false }
    }

    Column(Modifier.fillMaxSize().safeDrawingPadding().imePadding()) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 4.dp)) {
            TextButton(onClick = onBack) { Text("←") }
            TextButton(
                enabled = floodJob?.isActive != true,
                onClick = {
                    frames.reset()
                    floodJob = scope.launch {
                        val r = withContext(Dispatchers.Default) { flood(emulator) }
                        val f = frames.snapshot()
                        stats = "%.1f MB in %d ms = %.1f MB/s · frames %d, janky %d"
                            .format(r.bytes / 1e6, r.millis, r.bytes / 1e3 / r.millis.coerceAtLeast(1), f.first, f.second)
                        Log.i(TAG, "flood: $stats")
                    }
                },
            ) { Text(stringResource(R.string.term_flood)) }
            TextButton(onClick = { emulator.clearScreen() }) { Text(stringResource(R.string.term_clear)) }
        }
        if (stats.isNotEmpty()) {
            Text(stats, fontFamily = FontFamily.Monospace, fontSize = 11.sp, modifier = Modifier.padding(horizontal = 12.dp))
        }
        Terminal(
            terminalEmulator = emulator,
            modifier = Modifier.weight(1f).fillMaxWidth(),
            initialFontSize = 12.sp,
            backgroundColor = Color(0xFF101114),
            foregroundColor = Color(0xFFE6E6E6),
            keyboardEnabled = true,
        )
    }
}

private data class FloodResult(val bytes: Int, val millis: Long)

private fun flood(emulator: TerminalEmulator): FloodResult {
    val sb = StringBuilder(CHUNK + 256)
    var written = 0
    var line = 0
    val t0 = SystemClock.elapsedRealtime()
    while (written < FLOOD_BYTES) {
        sb.setLength(0)
        while (sb.length < CHUNK) {
            val color = 31 + (line % 6)
            sb.append("\u001b[").append(color).append('m')
                .append(String.format("%07d", line))
                .append("\u001b[0m the quick brown fox · 宽字符测试 · ")
                .append("\u001b[38;2;").append(line % 256).append(';').append(128).append(';').append(255 - line % 256)
                .append("mtruecolor\u001b[0m 🐱\r\n")
            line++
        }
        val bytes = sb.toString().toByteArray()
        emulator.writeInput(bytes)
        written += bytes.size
    }
    return FloodResult(written, SystemClock.elapsedRealtime() - t0)
}

private class FrameCounter {
    private var total = 0
    private var janky = 0

    @Synchronized fun record(jank: Boolean) {
        total++
        if (jank) janky++
    }

    @Synchronized fun reset() {
        total = 0
        janky = 0
    }

    @Synchronized fun snapshot(): Pair<Int, Int> = total to janky
}
