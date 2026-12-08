package xyz.n631023.yutty.ui.keychain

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
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalResources
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.KeyboardType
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
import xyz.n631023.yutty.AppGraph
import xyz.n631023.yutty.R
import xyz.n631023.yutty.data.IdentityDraft
import xyz.n631023.yutty.ui.common.SavedPasswordField

class IdentityEditViewModel(private val graph: AppGraph, private val identityId: String?) : ViewModel() {
    private val _draft = MutableStateFlow<IdentityDraft?>(if (identityId == null) IdentityDraft(id = null) else null)
    val draft = _draft.asStateFlow()
    val keys = graph.keychain.keys
    var showErrors by mutableStateOf(false)
        private set
    private val _errors = MutableSharedFlow<String>(extraBufferCapacity = 1)
    val errors = _errors.asSharedFlow()

    /** Keys that existed when the user went to import one. */
    private var keysBeforeImport: Set<String>? = null

    init {
        if (identityId != null) {
            viewModelScope.launch { _draft.value = graph.keychain.identityDraft(identityId) ?: IdentityDraft(id = null) }
        }
        // Coming back from importing a key selects the key just imported.
        viewModelScope.launch {
            keys.collect { list ->
                val before = keysBeforeImport ?: return@collect
                val added = list.firstOrNull { it.id !in before } ?: return@collect
                keysBeforeImport = null
                edit { it.copy(useKey = true, keyId = added.id) }
            }
        }
    }

    fun edit(transform: (IdentityDraft) -> IdentityDraft) {
        _draft.value = _draft.value?.let(transform)
    }

    fun beforeImport() {
        keysBeforeImport = keys.value.mapTo(HashSet()) { it.id }
    }

    fun save(onDone: () -> Unit) {
        val d = _draft.value ?: return
        if (validate(d) != null) {
            showErrors = true
            return
        }
        viewModelScope.launch {
            try {
                graph.keychain.saveIdentity(d)
                onDone()
            } catch (e: Exception) {
                _errors.tryEmit(e.message ?: e.javaClass.simpleName)
            }
        }
    }

    fun delete(onDone: () -> Unit) {
        val id = identityId ?: return
        viewModelScope.launch {
            try {
                graph.keychain.deleteIdentity(id)
                onDone()
            } catch (e: Exception) {
                _errors.tryEmit(e.message ?: e.javaClass.simpleName)
            }
        }
    }

    companion object {
        fun validate(d: IdentityDraft): Int? = when {
            d.username.isBlank() -> R.string.identity_username_required
            d.useKey && d.keyId == null -> R.string.edit_key_required
            else -> null
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun IdentityEditScreen(
    graph: AppGraph,
    identityId: String?,
    onDone: () -> Unit,
    onImportKey: () -> Unit,
    vm: IdentityEditViewModel = viewModel { IdentityEditViewModel(graph, identityId) },
) {
    val draft by vm.draft.collectAsStateWithLifecycle()
    val keys by vm.keys.collectAsStateWithLifecycle()
    val snackbar = remember { SnackbarHostState() }
    val resources = LocalResources.current
    val scope = rememberCoroutineScope()
    LaunchedEffect(vm) { vm.errors.collect { snackbar.showSnackbar(it) } }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(stringResource(if (identityId == null) R.string.identity_new else R.string.identity_title)) },
                navigationIcon = {
                    IconButton(onClick = onDone) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = stringResource(R.string.back))
                    }
                },
                actions = {
                    val d = draft
                    if (identityId != null && d != null) {
                        IconButton(
                            onClick = {
                                if (d.usedBy > 0) {
                                    scope.launch {
                                        snackbar.showSnackbar(resources.getString(R.string.keychain_delete_in_use))
                                    }
                                } else {
                                    vm.delete(onDone)
                                }
                            },
                        ) {
                            Icon(Icons.Filled.Delete, contentDescription = stringResource(R.string.edit_delete))
                        }
                    }
                    TextButton(onClick = { vm.save(onDone) }, enabled = draft != null) {
                        Text(stringResource(R.string.edit_save))
                    }
                },
            )
        },
        snackbarHost = { SnackbarHost(snackbar) },
    ) { padding ->
        val d = draft ?: return@Scaffold
        val error = if (vm.showErrors) IdentityEditViewModel.validate(d) else null
        Column(
            verticalArrangement = Arrangement.spacedBy(12.dp),
            modifier = Modifier
                .fillMaxSize()
                .padding(padding)
                .imePadding()
                .verticalScroll(rememberScrollState())
                .padding(16.dp),
        ) {
            OutlinedTextField(
                value = d.label,
                onValueChange = { v -> vm.edit { it.copy(label = v) } },
                label = { Text(stringResource(R.string.identity_label)) },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
            OutlinedTextField(
                value = d.username,
                onValueChange = { v -> vm.edit { it.copy(username = v) } },
                label = { Text(stringResource(R.string.identity_username)) },
                singleLine = true,
                isError = error == R.string.identity_username_required,
                supportingText = if (error == R.string.identity_username_required) {
                    { Text(stringResource(error)) }
                } else {
                    null
                },
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Ascii, autoCorrectEnabled = false),
                modifier = Modifier.fillMaxWidth(),
            )
            Text(stringResource(R.string.edit_auth), style = MaterialTheme.typography.labelLarge)
            val modes = listOf(false to R.string.edit_auth_password, true to R.string.edit_auth_key)
            SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
                modes.forEachIndexed { i, (useKey, label) ->
                    SegmentedButton(
                        selected = d.useKey == useKey,
                        onClick = { vm.edit { it.copy(useKey = useKey) } },
                        shape = SegmentedButtonDefaults.itemShape(i, modes.size),
                    ) { Text(stringResource(label)) }
                }
            }
            if (d.useKey) {
                KeyPicker(
                    keys = keys,
                    selected = d.keyId,
                    onSelect = { id -> vm.edit { it.copy(keyId = id) } },
                    onImport = {
                        vm.beforeImport()
                        onImportKey()
                    },
                    isError = error == R.string.edit_key_required,
                    supporting = if (error == R.string.edit_key_required) stringResource(error) else null,
                )
            }
            // A key identity can still carry a password (keyboard-interactive, sudo).
            SavedPasswordField(
                newPassword = d.newPassword,
                hasStored = d.hasStoredPassword,
                update = { f -> vm.edit { it.copy(newPassword = f(it.newPassword)) } },
            )
        }
    }
}
