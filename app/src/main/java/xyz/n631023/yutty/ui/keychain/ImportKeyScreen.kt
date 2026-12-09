package xyz.n631023.yutty.ui.keychain

import android.net.Uri
import android.provider.OpenableColumns
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedSecureTextField
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalResources
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewModelScope
import androidx.lifecycle.viewmodel.compose.viewModel
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.FlowPreview
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.debounce
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.flatMapLatest
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import xyz.n631023.yutty.ui.common.hideSecretFromAccessibility
import xyz.n631023.yutty.AppGraph
import xyz.n631023.yutty.R
import xyz.n631023.yutty.data.KeyStatus

/** Private keys are a few KiB; anything much larger is the wrong file. */
private const val MAX_KEY_BYTES = 64 * 1024

/** `InputStream.readNBytes` needs API 33. */
private fun readAtMost(input: java.io.InputStream, limit: Int): ByteArray {
    val out = java.io.ByteArrayOutputStream()
    val buf = ByteArray(8192)
    while (out.size() < limit) {
        val n = input.read(buf, 0, minOf(buf.size, limit - out.size()))
        if (n < 0) break
        out.write(buf, 0, n)
    }
    buf.fill(0)
    return out.toByteArray()
}

class ImportKeyViewModel(private val graph: AppGraph) : ViewModel() {
    val label = TextFieldState()
    val key = TextFieldState()
    val passphrase = TextFieldState()
    var savePassphrase by mutableStateOf(true)
    var saving by mutableStateOf(false)
        private set

    /** One-off messages: a string resource ID. */
    private val _notices = MutableSharedFlow<Int>(extraBufferCapacity = 1)
    val notices = _notices.asSharedFlow()

    @OptIn(FlowPreview::class, ExperimentalCoroutinesApi::class)
    val status = combine(
        snapshotFlow { key.text.toString() },
        snapshotFlow { passphrase.text.toString() },
    ) { k, p -> k to p }
        .distinctUntilChanged()
        .debounce(200)
        .flatMapLatest { (k, p) ->
            flow {
                if (k.isNotBlank()) emit(KeyStatus.Checking)
                emit(graph.keychain.check(k, p))
            }
        }
        .stateIn(viewModelScope, SharingStarted.WhileSubscribed(5_000), KeyStatus.Empty)

    fun load(context: android.content.Context, uri: Uri) {
        viewModelScope.launch {
            val r = context.contentResolver
            val loaded = withContext(Dispatchers.IO) {
                runCatching {
                    val name = r.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
                        if (c.moveToFirst()) c.getString(0) else null
                    }
                    val bytes = r.openInputStream(uri)?.use { readAtMost(it, MAX_KEY_BYTES + 1) } ?: ByteArray(0)
                    name to bytes
                }.getOrNull()
            }
            when {
                loaded == null -> _notices.tryEmit(R.string.import_file_unreadable)
                loaded.second.size > MAX_KEY_BYTES -> _notices.tryEmit(R.string.import_file_too_large)
                else -> {
                    key.setTextAndPlaceCursorAtEnd(loaded.second.toString(Charsets.UTF_8))
                    loaded.second.fill(0)
                    if (label.text.isBlank() && loaded.first != null) {
                        label.setTextAndPlaceCursorAtEnd(loaded.first!!.substringBeforeLast('.').ifBlank { loaded.first!! })
                    }
                }
            }
        }
    }

    fun import(onDone: () -> Unit) {
        val s = status.value as? KeyStatus.Valid ?: return
        if (saving) return
        saving = true
        viewModelScope.launch {
            try {
                val (_, reused) = graph.keychain.import(
                    label = label.text.toString().ifBlank { s.comment },
                    privateKey = key.text.toString(),
                    passphrase = passphrase.text.toString().takeIf { s.encrypted },
                    savePassphrase = savePassphrase,
                )
                if (reused) _notices.tryEmit(R.string.import_reused)
                onDone()
            } catch (_: Exception) {
                _notices.tryEmit(R.string.import_invalid)
            } finally {
                saving = false
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ImportKeyScreen(
    graph: AppGraph,
    onDone: () -> Unit,
    vm: ImportKeyViewModel = viewModel { ImportKeyViewModel(graph) },
) {
    val status by vm.status.collectAsStateWithLifecycle()
    val context = LocalContext.current
    val resources = LocalResources.current
    val snackbar = remember { SnackbarHostState() }
    val pick = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri != null) vm.load(context, uri)
    }
    LaunchedEffect(vm) {
        vm.notices.collect { snackbar.showSnackbar(resources.getString(it)) }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(stringResource(R.string.import_title)) },
                navigationIcon = {
                    IconButton(onClick = onDone) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = stringResource(R.string.back))
                    }
                },
                actions = {
                    TextButton(onClick = { vm.import(onDone) }, enabled = status is KeyStatus.Valid && !vm.saving) {
                        Text(stringResource(R.string.import_save))
                    }
                },
            )
        },
        snackbarHost = { SnackbarHost(snackbar) },
    ) { padding ->
        Column(
            verticalArrangement = Arrangement.spacedBy(12.dp),
            modifier = Modifier
                .fillMaxSize()
                .padding(padding)
                .imePadding()
                .verticalScroll(rememberScrollState())
                .padding(16.dp)
                .animateContentSize(),
        ) {
            OutlinedTextField(
                state = vm.label,
                label = { Text(stringResource(R.string.import_label)) },
                lineLimits = TextFieldLineLimits.SingleLine,
                modifier = Modifier.fillMaxWidth(),
            )
            OutlinedTextField(
                state = vm.key,
                label = { Text(stringResource(R.string.import_key)) },
                placeholder = { Text(stringResource(R.string.import_key_hint)) },
                lineLimits = TextFieldLineLimits.MultiLine(minHeightInLines = 6, maxHeightInLines = 12),
                textStyle = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Ascii, autoCorrectEnabled = false),
                isError = status is KeyStatus.Invalid,
                supportingText = { StatusLine(status) },
                modifier = Modifier.fillMaxWidth(),
            )
            OutlinedButton(onClick = { pick.launch(arrayOf("*/*")) }) {
                Text(stringResource(R.string.import_file))
            }

            val protected = status is KeyStatus.NeedsPassphrase || status is KeyStatus.WrongPassphrase ||
                (status as? KeyStatus.Valid)?.encrypted == true
            AnimatedVisibility(protected) {
                Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    OutlinedSecureTextField(
                        state = vm.passphrase,
                        label = { Text(stringResource(R.string.import_passphrase)) },
                        isError = status is KeyStatus.WrongPassphrase,
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, autoCorrectEnabled = false),
                        modifier = Modifier.fillMaxWidth().hideSecretFromAccessibility(vm.passphrase),
                    )
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Column(Modifier.weight(1f)) {
                            Text(stringResource(R.string.import_save_passphrase), style = MaterialTheme.typography.bodyLarge)
                            Text(
                                stringResource(R.string.import_save_passphrase_hint),
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                        Switch(checked = vm.savePassphrase, onCheckedChange = { vm.savePassphrase = it })
                    }
                }
            }
        }
    }
}

@Composable
private fun StatusLine(status: KeyStatus) {
    val error = MaterialTheme.colorScheme.error
    when (status) {
        KeyStatus.Empty -> Text(stringResource(R.string.import_key_hint))
        KeyStatus.Checking -> Text(stringResource(R.string.import_checking))
        KeyStatus.NeedsPassphrase -> Text(stringResource(R.string.import_needs_passphrase))
        KeyStatus.WrongPassphrase -> Text(stringResource(R.string.import_wrong_passphrase), color = error)
        is KeyStatus.Invalid -> Text(stringResource(R.string.import_invalid), color = error)
        is KeyStatus.Valid -> Text(
            "${status.type} · ${status.fingerprint}",
            fontFamily = FontFamily.Monospace,
            color = MaterialTheme.colorScheme.primary,
        )
    }
}
