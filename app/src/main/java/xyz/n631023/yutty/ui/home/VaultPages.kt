package xyz.n631023.yutty.ui.home

import android.content.ClipData
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Search
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalResources
import androidx.compose.ui.platform.ClipEntry
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.launch
import xyz.n631023.yutty.AppGraph
import xyz.n631023.yutty.R
import xyz.n631023.yutty.ui.terminal.SnippetRow
import xyz.n631023.yutty.ui.terminal.filterSnippets
import xyz.n631023.yutty.ui.theme.MonoFamily

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun Page(title: String, onBack: () -> Unit, snackbar: SnackbarHostState? = null, content: @Composable (Modifier) -> Unit) {
    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(title) },
                navigationIcon = {
                    IconButton(onClick = onBack) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = stringResource(R.string.back))
                    }
                },
            )
        },
        snackbarHost = { snackbar?.let { SnackbarHost(it) } },
    ) { padding -> content(Modifier.fillMaxSize().padding(padding)) }
}

/** The desktop's snippets, read-only here: tapping one copies its command. */
@Composable
fun SnippetsScreen(graph: AppGraph, onBack: () -> Unit) {
    val snippets by graph.snippets.collectAsStateWithLifecycle()
    var query by rememberSaveable { mutableStateOf("") }
    val shown = remember(snippets, query) { filterSnippets(snippets, query) }
    val snackbar = remember { SnackbarHostState() }
    val clipboard = LocalClipboard.current
    val resources = LocalResources.current
    val scope = rememberCoroutineScope()
    Page(stringResource(R.string.snippets_title), onBack, snackbar) { modifier ->
        LazyColumn(modifier) {
            if (snippets.size > 6) {
                item(key = "search") {
                    OutlinedTextField(
                        value = query,
                        onValueChange = { query = it },
                        leadingIcon = { Icon(Icons.Filled.Search, contentDescription = null) },
                        placeholder = { Text(stringResource(R.string.snippets_search)) },
                        singleLine = true,
                        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search, autoCorrectEnabled = false),
                        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp),
                    )
                }
            }
            if (shown.isEmpty()) {
                item(key = "empty") {
                    Text(
                        stringResource(if (snippets.isEmpty()) R.string.snippets_empty else R.string.snippets_no_match),
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.padding(20.dp),
                    )
                }
            }
            items(shown, key = { it.id }) { s ->
                SnippetRow(s, Modifier.animateItem()) {
                    scope.launch {
                        clipboard.setClipEntry(ClipEntry(ClipData.newPlainText(s.label, s.command)))
                        snackbar.showSnackbar(resources.getString(R.string.snippets_copied))
                    }
                }
            }
        }
    }
}

/** Server keys this device trusts; forgetting one makes the next connection ask again. */
@Composable
fun KnownHostsScreen(graph: AppGraph, onBack: () -> Unit) {
    val known by graph.knownHosts.items.collectAsStateWithLifecycle()
    LaunchedEffect(Unit) { graph.knownHosts.reload() }
    Page(stringResource(R.string.settings_known_hosts), onBack) { modifier ->
        LazyColumn(modifier) {
            if (known?.isEmpty() == true) {
                item(key = "empty") {
                    Text(
                        stringResource(R.string.settings_known_hosts_empty),
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.padding(20.dp),
                    )
                }
            }
            items(known.orEmpty(), key = { "${it.host}:${it.port}:${it.fingerprint}" }) { h ->
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    modifier = Modifier.animateItem().fillMaxWidth().padding(start = 20.dp, end = 8.dp, top = 6.dp, bottom = 6.dp),
                ) {
                    Column(Modifier.weight(1f)) {
                        Text(if (h.port.toInt() == 22) h.host else "${h.host}:${h.port}", style = MaterialTheme.typography.bodyLarge)
                        Text(
                            "${h.algorithm} ${h.fingerprint}",
                            fontFamily = MonoFamily,
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                        )
                    }
                    TextButton(onClick = { graph.knownHosts.forget(h) }) { Text(stringResource(R.string.settings_forget)) }
                }
            }
        }
    }
}
