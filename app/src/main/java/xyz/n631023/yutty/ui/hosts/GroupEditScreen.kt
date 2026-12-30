package xyz.n631023.yutty.ui.hosts

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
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
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Switch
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
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import xyz.n631023.yutty.AppGraph
import xyz.n631023.yutty.R
import xyz.n631023.yutty.core.GroupDefaultsInput
import xyz.n631023.yutty.core.GroupDefaultsRecord
import xyz.n631023.yutty.core.GroupEditProblem
import xyz.n631023.yutty.data.IdentitySummary
import xyz.n631023.yutty.ui.theme.MonoFamily

/**
 * Renames or moves a group and edits its SSH defaults (identity, username,
 * port, Direct no-proxy, startup command). Unknown desktop-only group fields
 * stay untouched.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun GroupEditScreen(graph: AppGraph, path: String, onDone: () -> Unit) {
    val groups by graph.vaultData.groups.collectAsStateWithLifecycle()
    val identities by graph.keychain.identities.collectAsStateWithLifecycle()
    val originalName = path.substringAfterLast('/')
    val originalParent = path.substringBeforeLast('/', "").ifEmpty { null }
    var name by rememberSaveable { mutableStateOf(originalName) }
    var parent by rememberSaveable { mutableStateOf(originalParent) }
    var problem by remember { mutableStateOf<GroupEditProblem?>(null) }
    var saving by remember { mutableStateOf(false) }
    var failed by remember { mutableStateOf<String?>(null) }
    val scope = rememberCoroutineScope()

    var originalDefaults by remember(path) { mutableStateOf<GroupDefaultsRecord?>(null) }
    var identityId by rememberSaveable { mutableStateOf<String?>(null) }
    var username by rememberSaveable { mutableStateOf("") }
    var portText by rememberSaveable { mutableStateOf("") }
    var directProxy by rememberSaveable { mutableStateOf(false) }
    var startupCommand by rememberSaveable { mutableStateOf("") }
    var defaultsLoaded by rememberSaveable(path) { mutableStateOf(false) }

    LaunchedEffect(path) {
        val d = runCatching { graph.vaultData.groupDefaults(path) }.getOrNull() ?: return@LaunchedEffect
        originalDefaults = d
        if (!defaultsLoaded) {
            identityId = d.identityId
            username = d.username.orEmpty()
            portText = d.port?.toString().orEmpty()
            directProxy = d.directProxy
            startupCommand = d.startupCommand.orEmpty()
            defaultsLoaded = true
        }
    }

    val parsedPort = portText.trim().let { if (it.isEmpty()) null else it.toIntOrNull() }
    val portInvalid = portText.trim().isNotEmpty() && (parsedPort == null || parsedPort !in 1..65535)

    val pathChanged = name.trim() != originalName || parent != originalParent
    val defaultsChanged = originalDefaults?.let { orig ->
        val effUser = if (identityId != null) null else username.trim().ifEmpty { null }
        val effCmd = startupCommand.trim().ifEmpty { null }
        identityId != orig.identityId ||
            effUser != orig.username ||
            parsedPort != orig.port?.toInt() ||
            directProxy != orig.directProxy ||
            effCmd != orig.startupCommand
    } ?: false
    val changed = pathChanged || defaultsChanged

    LaunchedEffect(name, parent, groups) {
        delay(120)
        problem = if (pathChanged) graph.vaultData.checkGroupEdit(path, name, parent) else null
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
                        enabled = changed && problem == null && !portInvalid && !saving,
                        onClick = {
                            saving = true
                            failed = null
                            scope.launch {
                                runCatching {
                                    val targetPath = if (pathChanged) {
                                        graph.vaultData.editGroup(path, name, parent)
                                    } else {
                                        path
                                    }
                                    if (defaultsChanged) {
                                        graph.vaultData.saveGroupDefaults(
                                            targetPath,
                                            GroupDefaultsInput(
                                                username = username.trim().ifEmpty { null },
                                                port = parsedPort?.toUShort(),
                                                identityId = identityId,
                                                directProxy = directProxy,
                                                startupCommand = startupCommand.trim().ifEmpty { null },
                                            ),
                                        )
                                    }
                                }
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
                isError = nameError != null && pathChanged,
                supportingText = nameError?.takeIf { pathChanged }?.let { { Text(it) } },
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
                modifier = Modifier.fillMaxWidth(),
            )
            ParentPicker(parent, parents) { parent = it }
            when (problem) {
                GroupEditProblem.IntoItself -> Text(stringResource(R.string.group_problem_into_itself), color = MaterialTheme.colorScheme.error)
                GroupEditProblem.NotFound -> Text(stringResource(R.string.group_problem_not_found), color = MaterialTheme.colorScheme.error)
                else -> {}
            }

            HorizontalDivider(Modifier.padding(vertical = 4.dp))
            Text(
                stringResource(R.string.group_defaults_title),
                style = MaterialTheme.typography.titleSmall,
                color = MaterialTheme.colorScheme.primary,
            )

            GroupIdentityPicker(identityId, identities) { identityId = it }

            if (identityId == null) {
                OutlinedTextField(
                    value = username,
                    onValueChange = { username = it },
                    label = { Text(stringResource(R.string.group_defaults_username)) },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
            }

            OutlinedTextField(
                value = portText,
                onValueChange = { portText = it.filter(Char::isDigit).take(5) },
                label = { Text(stringResource(R.string.group_defaults_port)) },
                singleLine = true,
                isError = portInvalid,
                supportingText = if (portInvalid) {
                    { Text(stringResource(R.string.group_defaults_port_invalid)) }
                } else {
                    null
                },
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                modifier = Modifier.fillMaxWidth(),
            )

            Row(
                verticalAlignment = Alignment.CenterVertically,
                modifier = Modifier.fillMaxWidth(),
            ) {
                Column(Modifier.weight(1f).padding(end = 12.dp)) {
                    Text(stringResource(R.string.group_defaults_direct_proxy), style = MaterialTheme.typography.bodyLarge)
                    Text(
                        stringResource(R.string.group_defaults_direct_proxy_hint),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    originalDefaults?.proxy?.takeIf { !directProxy }?.let { p ->
                        Text(
                            stringResource(R.string.group_defaults_proxy_note, p),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.primary,
                        )
                    }
                }
                Switch(checked = directProxy, onCheckedChange = { directProxy = it })
            }

            OutlinedTextField(
                value = startupCommand,
                onValueChange = { startupCommand = it },
                label = { Text(stringResource(R.string.group_defaults_startup)) },
                placeholder = { Text(stringResource(R.string.group_defaults_startup_hint)) },
                singleLine = true,
                textStyle = MaterialTheme.typography.bodyMedium.copy(fontFamily = MonoFamily),
                modifier = Modifier.fillMaxWidth(),
            )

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

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun GroupIdentityPicker(
    selectedId: String?,
    identities: List<IdentitySummary>,
    onSelect: (String?) -> Unit,
) {
    var open by remember { mutableStateOf(false) }
    val none = stringResource(R.string.group_defaults_identity_none)
    val label = selectedId?.let { id -> identities.firstOrNull { it.id == id }?.label ?: id } ?: none
    ExposedDropdownMenuBox(expanded = open, onExpandedChange = { open = it }) {
        OutlinedTextField(
            value = label,
            onValueChange = {},
            readOnly = true,
            singleLine = true,
            label = { Text(stringResource(R.string.group_defaults_identity)) },
            trailingIcon = { ExposedDropdownMenuDefaults.TrailingIcon(expanded = open) },
            modifier = Modifier.fillMaxWidth().menuAnchor(ExposedDropdownMenuAnchorType.PrimaryNotEditable),
        )
        ExposedDropdownMenu(expanded = open, onDismissRequest = { open = false }) {
            DropdownMenuItem(text = { Text(none) }, onClick = {
                open = false
                onSelect(null)
            })
            identities.forEach { ident ->
                DropdownMenuItem(
                    text = { Text(if (ident.username.isNotEmpty()) "${ident.label} (${ident.username})" else ident.label) },
                    onClick = {
                        open = false
                        onSelect(ident.id)
                    },
                )
            }
        }
    }
}
