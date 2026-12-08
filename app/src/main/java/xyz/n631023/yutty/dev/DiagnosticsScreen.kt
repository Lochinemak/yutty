package xyz.n631023.yutty.dev

import android.os.SystemClock
import android.util.Log
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewModelScope
import androidx.lifecycle.viewmodel.compose.viewModel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import xyz.n631023.yutty.R
import xyz.n631023.yutty.core.FfiException
import xyz.n631023.yutty.core.ProgressListener
import xyz.n631023.yutty.core.delayedEcho
import xyz.n631023.yutty.core.probeHostKey
import xyz.n631023.yutty.core.runWithListener
import xyz.n631023.yutty.core.runtime.NativeCore

@Immutable
data class DiagState(
    val core: String = "…",
    val asyncLog: String = "",
    val probeLog: String = "",
)

class DiagnosticsViewModel : ViewModel() {
    private val _state = MutableStateFlow(DiagState())
    val state: StateFlow<DiagState> = _state.asStateFlow()

    init {
        viewModelScope.launch {
            val v = runCatching { NativeCore.ensureLoaded() }.getOrElse { "load failed: $it" }
            _state.update { it.copy(core = v) }
        }
    }

    fun runAsyncChecks() {
        viewModelScope.launch {
            val log = StringBuilder()
            val t0 = SystemClock.elapsedRealtime()
            val echo = delayedEcho(50uL, "pong")
            log.appendLine("delayedEcho(50 ms) = $echo in ${SystemClock.elapsedRealtime() - t0} ms")

            val threads = mutableListOf<String>()
            val done = runWithListener(
                10u,
                object : ProgressListener {
                    override suspend fun onProgress(step: UInt): Boolean {
                        threads += Thread.currentThread().name
                        return step < 4u
                    }
                },
            )
            log.appendLine("runWithListener stopped after $done steps")
            log.appendLine("callback threads: ${threads.distinct()}")
            Log.i(TAG, log.toString())
            _state.update { it.copy(asyncLog = log.toString().trim()) }
        }
    }

    fun probe(host: String, port: String) {
        viewModelScope.launch {
            _state.update { it.copy(probeLog = "probing $host:$port …") }
            val p = port.toIntOrNull()?.takeIf { it in 1..65535 }
            val msg = if (p == null) {
                "invalid port"
            } else {
                val t0 = SystemClock.elapsedRealtime()
                try {
                    val info = probeHostKey(host, p.toUShort())
                    "${info.algorithm}\n${info.fingerprintSha256}\n" +
                        "${SystemClock.elapsedRealtime() - t0} ms"
                } catch (e: FfiException) {
                    "error: ${e.message ?: e::class.simpleName}"
                }
            }
            Log.i(TAG, "probe $host:$port -> $msg")
            _state.update { it.copy(probeLog = msg) }
        }
    }

    private companion object {
        const val TAG = "YuttyDiag"
    }
}

@Composable
fun DiagnosticsScreen(
    onOpenTerminal: () -> Unit,
    vm: DiagnosticsViewModel = viewModel(),
) {
    val state by vm.state.collectAsStateWithLifecycle()
    var host by rememberSaveable { mutableStateOf("10.0.2.2") }
    var port by rememberSaveable { mutableStateOf("22") }

    Surface(Modifier.fillMaxSize()) {
        Column(
            Modifier
                .safeDrawingPadding()
                .verticalScroll(rememberScrollState())
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(stringResource(R.string.diag_title), style = MaterialTheme.typography.headlineMedium)

            Section(stringResource(R.string.diag_core), state.core)

            Button(onClick = vm::runAsyncChecks) { Text(stringResource(R.string.diag_run_async)) }
            if (state.asyncLog.isNotEmpty()) Section(null, state.asyncLog)

            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(
                    value = host,
                    onValueChange = { host = it },
                    label = { Text(stringResource(R.string.diag_host)) },
                    singleLine = true,
                    modifier = Modifier.weight(2f),
                )
                OutlinedTextField(
                    value = port,
                    onValueChange = { port = it },
                    label = { Text(stringResource(R.string.diag_port)) },
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                    modifier = Modifier.weight(1f),
                )
            }
            Button(onClick = { vm.probe(host.trim(), port.trim()) }) {
                Text(stringResource(R.string.diag_probe))
            }
            if (state.probeLog.isNotEmpty()) Section(null, state.probeLog)

            FilledTonalButton(onClick = onOpenTerminal, modifier = Modifier.fillMaxWidth()) {
                Text(stringResource(R.string.diag_terminal))
            }
        }
    }
}

@Composable
private fun Section(title: String?, body: String) {
    Card(Modifier.fillMaxWidth()) {
        Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            if (title != null) Text(title, style = MaterialTheme.typography.labelLarge)
            Text(body, fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodySmall)
        }
    }
}
