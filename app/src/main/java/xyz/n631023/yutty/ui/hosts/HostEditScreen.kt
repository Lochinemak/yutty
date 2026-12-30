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
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import xyz.n631023.yutty.ui.theme.MonoFamily
import androidx.lifecycle.ViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewModelScope
import androidx.lifecycle.viewmodel.compose.viewModel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import xyz.n631023.yutty.data.HostSummary
import xyz.n631023.yutty.ui.common.proxyText
import xyz.n631023.yutty.AppGraph
import xyz.n631023.yutty.R
import xyz.n631023.yutty.data.AuthMode
import xyz.n631023.yutty.data.HostDraft
import xyz.n631023.yutty.ui.common.SavedPasswordField
import xyz.n631023.yutty.ui.keychain.IdentityPicker
import xyz.n631023.yutty.ui.keychain.KeyPicker
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.SizeTransform
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.togetherWith

class HostEditViewModel(private val graph: AppGraph, private val hostId: String?) : ViewModel() {
    private var original = HostDraft(id = hostId)
    private val _draft = MutableStateFlow<HostDraft?>(if (hostId == null) original else null)
    val draft = _draft.asStateFlow()
    var showErrors by mutableStateOf(false)
        private set
    val keys = graph.keychain.keys
    val identities = graph.keychain.identities

    /** What existed when the user went off to create a key or identity. */
    private var keysBefore: Set<String>? = null
    private var identitiesBefore: Set<String>? = null

    init {
        if (hostId != null) {
            viewModelScope.launch {
                val d = graph.hosts.draft(hostId) ?: HostDraft(id = null)
                original = d
                _draft.value = d
            }
        }
        // Coming back from creating one selects it.
        viewModelScope.launch {
            keys.collect { list ->
                val before = keysBefore ?: return@collect
                val added = list.firstOrNull { it.id !in before } ?: return@collect
                keysBefore = null
                edit { it.copy(authMode = AuthMode.Key, keyId = added.id) }
            }
        }
        viewModelScope.launch {
            identities.collect { list ->
                val before = identitiesBefore ?: return@collect
                val added = list.firstOrNull { it.id !in before } ?: return@collect
                identitiesBefore = null
                edit { it.copy(authMode = AuthMode.Identity, identityId = added.id) }
            }
        }
    }

    fun beforeImportKey() {
        keysBefore = keys.value.mapTo(HashSet()) { it.id }
    }

    fun beforeNewIdentity() {
        identitiesBefore = identities.value.mapTo(HashSet()) { it.id }
    }

    /** The sign-in choice was left as loaded (it may be one Yutty cannot pick, like key files). */
    fun credentialUnchanged(d: HostDraft) = d.id != null && d.credential == original.credential

    fun edit(transform: (HostDraft) -> HostDraft) {
        _draft.value = _draft.value?.let(transform)
    }

    fun save(onDone: () -> Unit) {
        val d = _draft.value ?: return
        if (validate(d, credentialUnchanged(d)) != null) {
            showErrors = true
            return
        }
        viewModelScope.launch {
            graph.hosts.save(original, d)
            onDone()
        }
    }

    fun delete(onDone: () -> Unit) {
        val id = hostId ?: return
        viewModelScope.launch {
            graph.hosts.delete(id)
            onDone()
        }
    }

    companion object {
        fun validate(d: HostDraft, credentialUnchanged: Boolean): Int? = when {
            d.hostname.isBlank() -> R.string.edit_hostname_required
            d.port.toIntOrNull()?.takeIf { it in 1..65535 } == null -> R.string.edit_port_invalid
            credentialUnchanged -> null
            d.authMode == AuthMode.Key && d.keyId == null -> R.string.edit_key_required
            d.authMode == AuthMode.Identity && d.identityId == null -> R.string.edit_identity_required
            else -> null
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun HostEditScreen(
    graph: AppGraph,
    hostId: String?,
    onDone: () -> Unit,
    onImportKey: () -> Unit,
    onNewIdentity: () -> Unit,
    vm: HostEditViewModel = viewModel { HostEditViewModel(graph, hostId) },
) {
    val draft by vm.draft.collectAsStateWithLifecycle()
    val keys by vm.keys.collectAsStateWithLifecycle()
    val identities by vm.identities.collectAsStateWithLifecycle()
    val hosts by graph.hosts.hosts.collectAsStateWithLifecycle()
    val saved = hosts.firstOrNull { it.id == hostId }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(stringResource(if (hostId == null) R.string.edit_new else R.string.edit_title)) },
                navigationIcon = {
                    IconButton(onClick = onDone) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = stringResource(R.string.back))
                    }
                },
                actions = {
                    if (hostId != null) {
                        IconButton(onClick = { vm.delete(onDone) }) {
                            Icon(Icons.Filled.Delete, contentDescription = stringResource(R.string.edit_delete))
                        }
                    }
                    TextButton(onClick = { vm.save(onDone) }, enabled = draft != null) {
                        Text(stringResource(R.string.edit_save))
                    }
                },
            )
        },
    ) { padding ->
        val d = draft ?: return@Scaffold
        val unchanged = vm.credentialUnchanged(d)
        val error = if (vm.showErrors) HostEditViewModel.validate(d, unchanged) else null
        Column(
            verticalArrangement = Arrangement.spacedBy(12.dp),
            modifier = Modifier
                .fillMaxSize()
                .padding(padding)
                .imePadding()
                .verticalScroll(rememberScrollState())
                .padding(16.dp),
        ) {
            Field(R.string.edit_label, d.label) { v -> vm.edit { it.copy(label = v) } }
            Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Field(
                    R.string.edit_hostname,
                    d.hostname,
                    Modifier.weight(2f),
                    isError = error == R.string.edit_hostname_required,
                    keyboard = KeyboardType.Uri,
                ) { v -> vm.edit { it.copy(hostname = v) } }
                Field(
                    R.string.edit_port,
                    d.port,
                    Modifier.weight(1f),
                    isError = error == R.string.edit_port_invalid,
                    keyboard = KeyboardType.Number,
                ) { v -> vm.edit { it.copy(port = v.filter(Char::isDigit).take(5)) } }
            }
            if (error == R.string.edit_hostname_required || error == R.string.edit_port_invalid) {
                Text(stringResource(error), color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall)
            }
            val identity = identities.firstOrNull { it.id == d.identityId }.takeIf { d.authMode == AuthMode.Identity }
            if (identity != null) {
                OutlinedTextField(
                    value = identity.username,
                    onValueChange = {},
                    enabled = false,
                    singleLine = true,
                    label = { Text(stringResource(R.string.edit_username)) },
                    supportingText = { Text(stringResource(R.string.edit_identity_username)) },
                    modifier = Modifier.fillMaxWidth(),
                )
            } else {
                Field(R.string.edit_username, d.username) { v -> vm.edit { it.copy(username = v) } }
            }
            Field(R.string.edit_group, d.group) { v -> vm.edit { it.copy(group = v) } }

            Text(stringResource(R.string.edit_auth), style = MaterialTheme.typography.labelLarge)
            val modes = listOf(
                AuthMode.Auto to R.string.edit_auth_auto,
                AuthMode.Password to R.string.edit_auth_password,
                AuthMode.Key to R.string.edit_auth_key,
                AuthMode.Identity to R.string.edit_auth_identity,
            )
            SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
                modes.forEachIndexed { i, (mode, label) ->
                    SegmentedButton(
                        selected = d.authMode == mode,
                        onClick = { vm.edit { it.copy(authMode = mode) } },
                        shape = SegmentedButtonDefaults.itemShape(i, modes.size),
                        icon = {},
                    ) { Text(stringResource(label), maxLines = 1) }
                }
            }
            AnimatedContent(
                targetState = d.authMode,
                transitionSpec = { fadeIn(tween(150)) togetherWith fadeOut(tween(90)) using SizeTransform(clip = false) },
                label = "auth-mode",
            ) { mode ->
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    when (mode) {
                        AuthMode.Auto, AuthMode.Password -> SavedPasswordField(
                            newPassword = d.newPassword,
                            hasStored = d.hasStoredPassword,
                            update = { f -> vm.edit { it.copy(newPassword = f(it.newPassword)) } },
                        )
                        AuthMode.Key -> KeyPicker(
                            keys = keys,
                            selected = d.keyId,
                            onSelect = { id -> vm.edit { it.copy(keyId = id) } },
                            onImport = {
                                vm.beforeImportKey()
                                onImportKey()
                            },
                            isError = error == R.string.edit_key_required,
                            supporting = when {
                                error == R.string.edit_key_required -> stringResource(error)
                                d.keyId == null && unchanged -> stringResource(R.string.edit_key_file_paths)
                                else -> null
                            },
                        )
                        AuthMode.Identity -> IdentityPicker(
                            identities = identities,
                            selected = d.identityId,
                            onSelect = { id -> vm.edit { it.copy(identityId = id) } },
                            onCreate = {
                                vm.beforeNewIdentity()
                                onNewIdentity()
                            },
                            isError = error == R.string.edit_identity_required,
                            supporting = if (error == R.string.edit_identity_required) stringResource(error) else null,
                        )
                    }
                }
            }
            HostIconEditor(d) { f -> vm.edit(f) }
            Row(
                verticalAlignment = Alignment.CenterVertically,
                modifier = Modifier.fillMaxWidth().padding(top = 4.dp),
            ) {
                Column(Modifier.weight(1f).padding(end = 12.dp)) {
                    Text(stringResource(R.string.group_defaults_direct_proxy), style = MaterialTheme.typography.bodyLarge)
                    Text(
                        stringResource(R.string.edit_direct_proxy_hint),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                Switch(checked = d.directProxy, onCheckedChange = { on -> vm.edit { it.copy(directProxy = on) } })
            }
            OutlinedTextField(
                value = d.startupCommand,
                onValueChange = { v -> vm.edit { it.copy(startupCommand = v) } },
                label = { Text(stringResource(R.string.group_defaults_startup)) },
                placeholder = { Text(stringResource(R.string.group_defaults_startup_hint)) },
                singleLine = true,
                textStyle = MaterialTheme.typography.bodyMedium.copy(fontFamily = MonoFamily),
                modifier = Modifier.fillMaxWidth(),
            )
            saved?.takeIf { it.jumpHosts.isNotEmpty() || (!d.directProxy && it.proxy != null) }?.let { RouteInfo(it, showProxy = !d.directProxy) }
        }
    }
}

/** Jump hosts and proxy, set on the desktop and shown read-only here. */
@Composable
private fun RouteInfo(host: HostSummary, showProxy: Boolean) {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp), modifier = Modifier.padding(top = 8.dp)) {
        Text(stringResource(R.string.edit_route), style = MaterialTheme.typography.labelLarge)
        if (host.jumpHosts.isNotEmpty()) {
            Text(stringResource(R.string.edit_route_jump_hosts, host.jumpHosts.joinToString(" → ")), style = MaterialTheme.typography.bodyMedium)
        }
        if (showProxy) {
            host.proxy?.let {
                Text(stringResource(R.string.edit_route_proxy, proxyText(it)), style = MaterialTheme.typography.bodyMedium)
            }
        }
        Text(
            stringResource(R.string.edit_route_read_only),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

@Composable
private fun Field(
    label: Int,
    value: String,
    modifier: Modifier = Modifier.fillMaxWidth(),
    isError: Boolean = false,
    keyboard: KeyboardType = KeyboardType.Text,
    onChange: (String) -> Unit,
) {
    OutlinedTextField(
        value = value,
        onValueChange = onChange,
        label = { Text(stringResource(label)) },
        singleLine = true,
        isError = isError,
        keyboardOptions = KeyboardOptions(keyboardType = keyboard, autoCorrectEnabled = false),
        modifier = modifier,
    )
}
