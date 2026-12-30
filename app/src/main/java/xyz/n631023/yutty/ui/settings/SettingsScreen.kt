package xyz.n631023.yutty.ui.settings

import androidx.compose.ui.unit.sp
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.ui.draw.clip
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.animation.animateColorAsState
import xyz.n631023.yutty.ui.theme.TerminalThemes
import xyz.n631023.yutty.ui.theme.TerminalTheme
import xyz.n631023.yutty.ui.theme.MonoFamily
import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Slider
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import androidx.fragment.app.FragmentActivity
import androidx.compose.material3.Switch
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.runtime.remember
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import xyz.n631023.yutty.ui.common.authenticate
import xyz.n631023.yutty.ui.common.canLock
import xyz.n631023.yutty.AppGraph
import xyz.n631023.yutty.R

class SettingsViewModel(private val graph: AppGraph) : ViewModel() {
    val terminal = graph.settings.terminal
    fun setFontSize(v: Float) = graph.settings.update { it.copy(fontSizeSp = v) }
    fun setTheme(id: String) = graph.settings.update { it.copy(themeId = id) }
    fun setKeepalive(secs: Int) = graph.settings.update { it.copy(keepaliveSecs = secs) }
    fun setReconnect(secs: Int) = graph.settings.update { it.copy(reconnectSecs = secs) }
    fun setLocalStartupCommand(cmd: String) = graph.settings.update { it.copy(localStartupCommand = cmd) }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SettingsScreen(
    graph: AppGraph,
    /** `null` when Settings is a tab, with nothing to go back to. */
    onBack: (() -> Unit)?,
    onDiagnostics: () -> Unit,
    onLicenses: () -> Unit,
    onSync: () -> Unit,
    vm: SettingsViewModel = viewModel { SettingsViewModel(graph) },
) {
    val prefs by vm.terminal.collectAsStateWithLifecycle()

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(stringResource(R.string.settings_title)) },
                navigationIcon = {
                    if (onBack != null) {
                        IconButton(onClick = onBack) {
                            Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = stringResource(R.string.back))
                        }
                    }
                },
            )
        },
    ) { padding ->
        LazyColumn(contentPadding = padding, modifier = Modifier.fillMaxSize()) {
            item(key = "sync") { Link(stringResource(R.string.sync_settings_row), onSync) }
            item(key = "lock") { AppLockSection(graph) }
            item(key = "font") {
                Section(stringResource(R.string.settings_font)) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Slider(
                            value = prefs.fontSizeSp,
                            onValueChange = { vm.setFontSize((it * 2).toInt() / 2f) },
                            valueRange = 8f..22f,
                            modifier = Modifier.weight(1f),
                        )
                        Text("%.1f".format(prefs.fontSizeSp), fontFamily = MonoFamily,
                            modifier = Modifier.padding(start = 12.dp))
                    }
                }
            }
            item(key = "theme") {
                Section(stringResource(R.string.terminal_theme)) {
                    Row(
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                        modifier = Modifier.horizontalScroll(rememberScrollState()).padding(top = 10.dp),
                    ) {
                        TerminalThemes.forEach { t ->
                            ThemeSwatch(t, selected = t.id == prefs.themeId) { vm.setTheme(t.id) }
                        }
                    }
                }
            }
            item(key = "keepalive") {
                Section(stringResource(R.string.settings_keepalive)) {
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        listOf(0, 15, 30, 60).forEach { secs ->
                            FilterChip(
                                selected = prefs.keepaliveSecs == secs,
                                onClick = { vm.setKeepalive(secs) },
                                label = { Text(if (secs == 0) stringResource(R.string.settings_keepalive_off) else "${secs}s") },
                            )
                        }
                    }
                }
            }
            item(key = "reconnect") {
                Section(stringResource(R.string.settings_reconnect)) {
                    Row(
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        modifier = Modifier.horizontalScroll(rememberScrollState()),
                    ) {
                        listOf(0, 5, 15, 30, 60).forEach { secs ->
                            FilterChip(
                                selected = prefs.reconnectSecs == secs,
                                onClick = { vm.setReconnect(secs) },
                                label = { Text(if (secs == 0) stringResource(R.string.settings_keepalive_off) else "${secs}s") },
                            )
                        }
                    }
                }
            }
            item(key = "local_startup") {
                Section(stringResource(R.string.settings_local_startup)) {
                    OutlinedTextField(
                        value = prefs.localStartupCommand,
                        onValueChange = vm::setLocalStartupCommand,
                        singleLine = true,
                        placeholder = { Text(stringResource(R.string.settings_local_startup_hint)) },
                        textStyle = MaterialTheme.typography.bodyMedium.copy(fontFamily = MonoFamily),
                        modifier = Modifier.fillMaxWidth().padding(top = 6.dp),
                    )
                }
            }
            item(key = "divider") { HorizontalDivider(Modifier.padding(top = 16.dp)) }
            item(key = "diag") { Link(stringResource(R.string.settings_diagnostics), onDiagnostics) }
            item(key = "licenses") { Link(stringResource(R.string.settings_licenses), onLicenses) }
            item(key = "updates") { UpdateSection(graph.updates) }
        }
    }
}

@Composable
private fun Section(title: String, content: @Composable () -> Unit) {
    Column(Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 12.dp)) {
        Text(title, style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.primary)
        content()
    }
}

/** A small screen in the theme's colours: a prompt and its ANSI colours. */
@Composable
private fun ThemeSwatch(theme: TerminalTheme, selected: Boolean, onClick: () -> Unit) {
    val border by animateColorAsState(
        if (selected) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.outlineVariant,
        label = "swatch",
    )
    Column(horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Column(
            verticalArrangement = Arrangement.spacedBy(6.dp),
            modifier = Modifier
                .size(width = 112.dp, height = 72.dp)
                .clip(RoundedCornerShape(12.dp))
                .border(if (selected) 2.dp else 1.dp, border, RoundedCornerShape(12.dp))
                .background(theme.background)
                .clickable(onClick = onClick)
                .padding(10.dp),
        ) {
            Row {
                Text("$ ", color = theme.ansi[2], fontFamily = MonoFamily, fontSize = 12.sp)
                Text("ls -la", color = theme.foreground, fontFamily = MonoFamily, fontSize = 12.sp)
            }
            Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                for (i in 1..6) {
                    Box(Modifier.size(10.dp).clip(CircleShape).background(theme.ansi[i]))
                }
            }
        }
        Text(
            theme.name,
            style = MaterialTheme.typography.labelMedium,
            color = if (selected) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

@Composable
private fun Link(text: String, onClick: () -> Unit) {
    Text(
        text,
        style = MaterialTheme.typography.bodyLarge,
        modifier = Modifier.fillMaxWidth().clickable(onClick = onClick).padding(horizontal = 20.dp, vertical = 16.dp),
    )
}

private val licenses = listOf(
    "ConnectBot termlib" to "Apache-2.0",
    "libvterm" to "MIT",
    "russh" to "Apache-2.0",
    "russh-sftp" to "Apache-2.0",
    "Material icons (file browser glyphs)" to "Apache-2.0",
    "Tokio" to "MIT",
    "RustCrypto (aes-gcm, pbkdf2, sha2, hmac)" to "MIT / Apache-2.0",
    "aws-lc-rs" to "ISC / Apache-2.0",
    "serde, serde_json" to "MIT / Apache-2.0",
    "UniFFI" to "MPL-2.0",
    "JNA" to "Apache-2.0 / LGPL-2.1",
    "JetBrains Mono (terminal font)" to "OFL-1.1",
    "Dracula, Nord, Gruvbox, Solarized (colour schemes)" to "MIT",
    "Jetpack Compose, AndroidX" to "Apache-2.0",
    "Kotlin, kotlinx.coroutines, kotlinx.serialization" to "Apache-2.0",
)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun LicensesScreen(onBack: () -> Unit) {
    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(stringResource(R.string.settings_licenses)) },
                navigationIcon = {
                    IconButton(onClick = onBack) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = stringResource(R.string.back))
                    }
                },
            )
        },
    ) { padding ->
        LazyColumn(contentPadding = PaddingValues(top = padding.calculateTopPadding(), bottom = 24.dp)) {
            items(licenses, key = { it.first }) { (name, license) ->
                Column(Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 10.dp)) {
                    Text(name, style = MaterialTheme.typography.bodyLarge)
                    Text(license, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
        }
    }
}

@Composable
private fun AppLockSection(graph: AppGraph) {
    val lock by graph.lock.state.collectAsStateWithLifecycle()
    val activity = LocalActivity.current as FragmentActivity
    val title = stringResource(R.string.lock_prompt)
    var unavailable by remember { mutableStateOf(false) }
    Section(stringResource(R.string.lock_setting)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(
                stringResource(if (unavailable) R.string.lock_unavailable else R.string.lock_setting_hint),
                style = MaterialTheme.typography.bodySmall,
                color = if (unavailable) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.weight(1f),
            )
            Switch(
                checked = lock.enabled,
                onCheckedChange = { on ->
                    when {
                        !on -> graph.lock.setEnabled(false)
                        !canLock(activity) -> unavailable = true
                        // Turning it on proves the user can get back in.
                        else -> authenticate(activity, title, graph.lock) { ok -> if (ok) graph.lock.setEnabled(true) }
                    }
                },
            )
        }
        AnimatedVisibility(lock.enabled) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                listOf(0L to R.string.lock_immediately, 60_000L to R.string.lock_after_1m, 300_000L to R.string.lock_after_5m).forEach { (ms, label) ->
                    FilterChip(selected = lock.timeoutMs == ms, onClick = { graph.lock.setTimeout(ms) }, label = { Text(stringResource(label)) })
                }
            }
        }
    }
}

