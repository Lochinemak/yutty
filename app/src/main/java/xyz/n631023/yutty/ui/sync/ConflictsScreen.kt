package xyz.n631023.yutty.ui.sync

import android.text.format.DateUtils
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
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Card
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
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
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalResources
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewModelScope
import androidx.lifecycle.viewmodel.compose.viewModel
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonPrimitive
import xyz.n631023.yutty.AppGraph
import xyz.n631023.yutty.R
import xyz.n631023.yutty.core.ConflictChoice
import xyz.n631023.yutty.core.ConflictKind
import xyz.n631023.yutty.core.ConflictRecord

class ConflictsViewModel(private val graph: AppGraph) : ViewModel() {
    private val _list = MutableStateFlow<List<ConflictRecord>?>(null)
    val list = _list.asStateFlow()
    private val _errors = MutableSharedFlow<Unit>(extraBufferCapacity = 1)
    val errors = _errors.asSharedFlow()

    init {
        // Reloads after every change to the vault, a sync included.
        viewModelScope.launch {
            graph.conflictCount.collect { _list.value = runCatching { graph.vaultData.conflictList() }.getOrDefault(emptyList()) }
        }
    }

    fun keep(conflict: ConflictRecord, choice: ConflictChoice) = viewModelScope.launch {
        runCatching { graph.vaultData.resolveConflict(conflict.key, choice.dot) }.onFailure { _errors.tryEmit(Unit) }
        _list.value = runCatching { graph.vaultData.conflictList() }.getOrDefault(emptyList())
    }
}

/** A JSON value as a person reads it: strings without quotes. */
fun displayValue(json: String): String = runCatching {
    val v = Json.parseToJsonElement(json)
    if (v is JsonPrimitive && v.isString) v.content else json
}.getOrDefault(json)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ConflictsScreen(graph: AppGraph, onBack: () -> Unit, vm: ConflictsViewModel = viewModel { ConflictsViewModel(graph) }) {
    val list by vm.list.collectAsStateWithLifecycle()
    val snackbar = remember { SnackbarHostState() }
    val resources = LocalResources.current
    var asking by remember { mutableStateOf<Pair<ConflictRecord, ConflictChoice>?>(null) }
    LaunchedEffect(vm) { vm.errors.collect { snackbar.showSnackbar(resources.getString(R.string.conflicts_changed)) } }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(stringResource(R.string.conflicts_title)) },
                navigationIcon = {
                    IconButton(onClick = onBack) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = stringResource(R.string.back))
                    }
                },
            )
        },
        snackbarHost = { SnackbarHost(snackbar) },
    ) { padding ->
        val items = list
        if (items == null) {
            CircularProgressIndicator(Modifier.padding(padding).padding(24.dp))
            return@Scaffold
        }
        LazyColumn(
            contentPadding = PaddingValues(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
            modifier = Modifier.fillMaxSize().padding(padding),
        ) {
            item(key = "intro") {
                Text(
                    stringResource(if (items.isEmpty()) R.string.conflicts_none else R.string.conflicts_intro),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            items(items, key = { it.key }) { c ->
                ConflictCard(c, Modifier.animateItem()) { choice -> asking = c to choice }
            }
        }
    }

    asking?.let { (c, choice) ->
        AlertDialog(
            onDismissRequest = { asking = null },
            text = { Text(stringResource(if (choice.deleted) R.string.conflicts_keep_deleted_confirm else R.string.conflicts_keep_confirm)) },
            confirmButton = {
                TextButton(onClick = {
                    asking = null
                    vm.keep(c, choice)
                }) { Text(stringResource(R.string.conflicts_keep)) }
            },
            dismissButton = { TextButton(onClick = { asking = null }) { Text(stringResource(R.string.cancel)) } },
        )
    }
}

@Composable
private fun collectionName(c: String?): String = when (c) {
    "hosts" -> stringResource(R.string.conflicts_kind_host)
    "keys" -> stringResource(R.string.conflicts_kind_key)
    "identities" -> stringResource(R.string.conflicts_kind_identity)
    "snippets" -> stringResource(R.string.snippets_title)
    "customGroups" -> stringResource(R.string.conflicts_kind_group)
    "portForwardingRules" -> stringResource(R.string.forwarding_title)
    else -> c.orEmpty()
}

@Composable
private fun ConflictCard(c: ConflictRecord, modifier: Modifier, onKeep: (ConflictChoice) -> Unit) {
    val title = when (c.kind) {
        ConflictKind.SETTING, ConflictKind.SETTING_STRUCTURE -> stringResource(R.string.conflicts_kind_setting, c.setting.orEmpty())
        else -> "${collectionName(c.collection)} · ${c.itemLabel ?: c.item.orEmpty()}"
    }
    val what = when (c.kind) {
        ConflictKind.FIELD -> c.field.orEmpty()
        ConflictKind.PRESENCE -> stringResource(R.string.conflicts_presence)
        ConflictKind.ENTRY_PRESENCE -> stringResource(R.string.conflicts_entry_presence)
        ConflictKind.POSITION, ConflictKind.ENTRY_POSITION -> stringResource(R.string.conflicts_position)
        ConflictKind.SETTING -> null
        ConflictKind.SETTING_STRUCTURE -> stringResource(R.string.conflicts_structure)
    }
    Card(modifier.fillMaxWidth()) {
        Column(Modifier.padding(top = 12.dp, bottom = 4.dp)) {
            Text(title, style = MaterialTheme.typography.titleSmall, modifier = Modifier.padding(horizontal = 16.dp))
            what?.let {
                Text(
                    it,
                    style = MaterialTheme.typography.bodySmall,
                    fontFamily = if (c.kind == ConflictKind.FIELD) FontFamily.Monospace else null,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(horizontal = 16.dp),
                )
            }
            c.choices.forEachIndexed { i, choice ->
                if (i > 0) HorizontalDivider(Modifier.padding(horizontal = 16.dp))
                ChoiceRow(c, choice) { onKeep(choice) }
            }
        }
    }
}

@Composable
private fun ChoiceRow(c: ConflictRecord, choice: ConflictChoice, onClick: () -> Unit) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier.fillMaxWidth().clickable(onClick = onClick).padding(horizontal = 16.dp, vertical = 10.dp),
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            val value = when {
                choice.deleted -> stringResource(R.string.conflicts_deleted)
                c.secret -> stringResource(R.string.conflicts_hidden)
                else -> choice.valueJson?.let(::displayValue).orEmpty()
            }
            choice.settingPath?.let {
                Text(it.joinToString("."), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.primary)
            }
            Text(
                value,
                style = MaterialTheme.typography.bodyMedium,
                fontFamily = if (choice.deleted || c.secret) null else FontFamily.Monospace,
                maxLines = 3,
                overflow = TextOverflow.Ellipsis,
            )
            val who = when {
                choice.thisDevice -> stringResource(R.string.conflicts_this_device)
                choice.device.length <= 16 -> choice.device
                else -> choice.device.take(12) + "…"
            }
            val now = System.currentTimeMillis()
            val at = if (now - choice.wallMs.toLong() < DateUtils.MINUTE_IN_MILLIS) {
                stringResource(R.string.sync_just_now)
            } else {
                DateUtils.getRelativeTimeSpanString(choice.wallMs.toLong(), now, DateUtils.MINUTE_IN_MILLIS).toString()
            }
            Text("$who · $at", style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        if (choice.selected) {
            Text(
                stringResource(R.string.conflicts_in_use),
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.primary,
                modifier = Modifier.padding(start = 8.dp),
            )
        }
    }
}
