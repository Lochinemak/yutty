package xyz.n631023.yutty.ui.hosts

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExposedDropdownMenu
import androidx.compose.material3.ExposedDropdownMenuAnchorType
import androidx.compose.material3.ExposedDropdownMenuBox
import androidx.compose.material3.ExposedDropdownMenuDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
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
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import xyz.n631023.yutty.AppGraph
import xyz.n631023.yutty.R
import xyz.n631023.yutty.core.GroupEditProblem

/**
 * Renames a group or moves it under another parent. Rust checks every
 * change against the desktop's rules as it is typed, and the save rewrites
 * the group, its subgroups and their hosts the way the desktop would.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun GroupEditScreen(graph: AppGraph, path: String, onDone: () -> Unit) {
    val groups by graph.vaultData.groups.collectAsStateWithLifecycle()
    val originalName = path.substringAfterLast('/')
    val originalParent = path.substringBeforeLast('/', "").ifEmpty { null }
    var name by rememberSaveable { mutableStateOf(originalName) }
    var parent by rememberSaveable { mutableStateOf(originalParent) }
    var problem by remember { mutableStateOf<GroupEditProblem?>(null) }
    var saving by remember { mutableStateOf(false) }
    var failed by remember { mutableStateOf<String?>(null) }
    val scope = rememberCoroutineScope()

    val changed = name.trim() != originalName || parent != originalParent
    LaunchedEffect(name, parent, groups) {
        delay(120)
        problem = graph.vaultData.checkGroupEdit(path, name, parent)
    }
    // Anywhere but inside itself.
    val parents = remember(groups, path) {
        groups.map { it.path }.filter { it != path && !it.startsWith("$path/") }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(stringResource(R.string.group_edit_title)) },
                navigationIcon = {
                    IconButton(onClick = onDone) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = stringResource(R.string.back))
                    }
                },
                actions = {
                    TextButton(
                        enabled = changed && problem == null && !saving,
                        onClick = {
                            saving = true
                            scope.launch {
                                runCatching { graph.vaultData.editGroup(path, name, parent) }
                                    .onSuccess { onDone() }
                                    .onFailure {
                                        saving = false
                                        failed = it.message
                                    }
                            }
                        },
                    ) { Text(stringResource(R.string.group_save)) }
                },
            )
        },
    ) { padding ->
        Column(
            verticalArrangement = Arrangement.spacedBy(16.dp),
            modifier = Modifier
                .fillMaxSize()
                .padding(padding)
                .imePadding()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 20.dp, vertical = 12.dp),
        ) {
            val nameError = when (problem) {
                GroupEditProblem.EmptyName -> stringResource(R.string.group_problem_empty)
                GroupEditProblem.InvalidName -> stringResource(R.string.group_problem_invalid)
                is GroupEditProblem.Exists -> stringResource(R.string.group_problem_exists, (problem as GroupEditProblem.Exists).path)
                else -> null
            }
            OutlinedTextField(
                value = name,
                onValueChange = { name = it },
                label = { Text(stringResource(R.string.group_name)) },
                singleLine = true,
                isError = nameError != null && changed,
                supportingText = nameError?.takeIf { changed }?.let { { Text(it) } },
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
                modifier = Modifier.fillMaxWidth(),
            )
            ParentPicker(parent, parents) { parent = it }
            when (problem) {
                GroupEditProblem.IntoItself -> Text(stringResource(R.string.group_problem_into_itself), color = MaterialTheme.colorScheme.error)
                GroupEditProblem.NotFound -> Text(stringResource(R.string.group_problem_not_found), color = MaterialTheme.colorScheme.error)
                else -> {}
            }
            failed?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            Text(
                stringResource(R.string.group_sync_note),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ParentPicker(selected: String?, options: List<String>, onSelect: (String?) -> Unit) {
    var open by remember { mutableStateOf(false) }
    val none = stringResource(R.string.group_parent_none)
    ExposedDropdownMenuBox(expanded = open, onExpandedChange = { open = it }) {
        OutlinedTextField(
            value = selected ?: none,
            onValueChange = {},
            readOnly = true,
            singleLine = true,
            label = { Text(stringResource(R.string.group_parent)) },
            trailingIcon = { ExposedDropdownMenuDefaults.TrailingIcon(expanded = open) },
            modifier = Modifier.fillMaxWidth().menuAnchor(ExposedDropdownMenuAnchorType.PrimaryNotEditable),
        )
        ExposedDropdownMenu(expanded = open, onDismissRequest = { open = false }) {
            DropdownMenuItem(text = { Text(none) }, onClick = {
                open = false
                onSelect(null)
            })
            options.forEach { p ->
                DropdownMenuItem(text = { Text(p) }, onClick = {
                    open = false
                    onSelect(p)
                })
            }
        }
    }
}
