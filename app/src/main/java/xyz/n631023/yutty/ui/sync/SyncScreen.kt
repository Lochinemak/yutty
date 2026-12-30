package xyz.n631023.yutty.ui.sync

import android.app.PendingIntent
import android.content.Intent
import android.text.format.DateUtils
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.IntentSenderRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalResources
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import xyz.n631023.yutty.ui.files.FileIcons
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
import xyz.n631023.yutty.core.FfiException
import xyz.n631023.yutty.core.PullResult
import xyz.n631023.yutty.core.SyncProvider
import xyz.n631023.yutty.data.drive.DriveAuth
import xyz.n631023.yutty.data.S3Draft
import xyz.n631023.yutty.data.SyncOutcome
import xyz.n631023.yutty.data.SyncState
import xyz.n631023.yutty.data.WebDavDraft
import xyz.n631023.yutty.core.WebDavAuthType
import xyz.n631023.yutty.ui.common.SavedPasswordField

/** A user-facing message for a sync outcome. */
sealed interface SyncMessage {
    data class Res(val id: Int, val arg: String? = null) : SyncMessage
}

fun messageFor(result: PullResult): SyncMessage.Res = when (result) {
    is PullResult.Merged -> SyncMessage.Res(if (result.changed) R.string.sync_result_new else R.string.sync_result_merged)
    PullResult.Unchanged -> SyncMessage.Res(R.string.sync_result_merged)
    PullResult.Uploaded -> SyncMessage.Res(R.string.sync_result_uploaded)
    PullResult.NoFile -> SyncMessage.Res(R.string.sync_result_no_file)
    PullResult.OldFormat -> SyncMessage.Res(R.string.sync_result_old_format)
}

fun messageFor(reason: String?, detail: String?): SyncMessage.Res = when (reason) {
    "config" -> SyncMessage.Res(R.string.sync_error_config, detail)
    "credentials" -> SyncMessage.Res(R.string.sync_error_credentials, detail)
    "network" -> SyncMessage.Res(R.string.sync_error_network, detail)
    "password" -> SyncMessage.Res(R.string.sync_error_password)
    "lineage" -> SyncMessage.Res(R.string.sync_error_lineage)
    "rollback" -> SyncMessage.Res(R.string.sync_error_rollback)
    "selfcheck" -> SyncMessage.Res(R.string.sync_error_selfcheck, detail)
    "noFile" -> SyncMessage.Res(R.string.sync_error_gone)
    "locked" -> SyncMessage.Res(R.string.sync_error_locked)
    "precondition" -> SyncMessage.Res(R.string.sync_error_precondition)
    "busy" -> SyncMessage.Res(R.string.sync_error_busy)
    "signIn" -> SyncMessage.Res(R.string.sync_error_sign_in)
    "duplicate" -> SyncMessage.Res(R.string.sync_error_duplicate, detail)
    else -> SyncMessage.Res(R.string.sync_error_invalid, detail)
}

/** `null` when the outcome needs no message (a confirmation shows its own dialog). */
fun messageFor(outcome: SyncOutcome): SyncMessage.Res? = when (outcome) {
    is SyncOutcome.Done -> messageFor(outcome.result)
    is SyncOutcome.NeedsConfirmation -> null
}

/** Errors that only taking the store's copy resolves. */
fun SyncState.canAdopt() = lastResult == "error" && (errorReason == "lineage" || errorReason == "rollback")

fun Throwable.syncMessage(): SyncMessage.Res =
    if (this is FfiException.Sync) messageFor(reason, detail) else SyncMessage.Res(R.string.sync_error_invalid, message)

class SyncViewModel(private val graph: AppGraph) : ViewModel() {
    val state = graph.sync.state
    private val _draft = MutableStateFlow<S3Draft?>(null)
    val draft = _draft.asStateFlow()
    private val _webDav = MutableStateFlow(WebDavDraft())
    val webDav = _webDav.asStateFlow()

    /** The store the form shows; the saved one until the user picks another. */
    private val _store = MutableStateFlow(graph.sync.state.value.provider ?: SyncProvider.S3)
    val store = _store.asStateFlow()

    /** Drive's master password field: `null` keeps the saved one. */
    var driveMasterPassword by mutableStateOf<String?>(null)
        private set
    var driveHasPassword by mutableStateOf(false)
        private set

    /** Google needs the user: the screen launches these. */
    private val _authIntents = MutableSharedFlow<PendingIntent>(extraBufferCapacity = 1)
    val authIntents = _authIntents.asSharedFlow()
    var signingIn by mutableStateOf(false)
        private set
    /** Bumps on every save so the secret fields start empty again. */
    var generation by mutableStateOf(0)
        private set
    private val _messages = MutableSharedFlow<SyncMessage.Res>(extraBufferCapacity = 1)
    val messages = _messages.asSharedFlow()

    init {
        viewModelScope.launch {
            _webDav.value = graph.sync.webDavDraft()
            _draft.value = graph.sync.draft()
            driveHasPassword = graph.sync.driveHasPassword()
            graph.sync.state.value.provider?.let { _store.value = it }
        }
    }

    fun pickStore(p: SyncProvider) {
        _store.value = p
    }

    fun editDrivePassword(f: (String?) -> String?) {
        driveMasterPassword = f(driveMasterPassword)
    }

    /** Signs in (asking Google for a token, maybe through its UI), saves, syncs. */
    fun connectDrive(pickAccount: Boolean) = viewModelScope.launch {
        signingIn = true
        val account = if (pickAccount) null else graph.sync.state.value.driveAccount
        try {
            finishDrive(graph.driveAuth.token(account))
        } catch (e: DriveAuth.NeedsUser) {
            _authIntents.tryEmit(e.intent)
        } catch (e: Exception) {
            signingIn = false
            _messages.tryEmit(SyncMessage.Res(R.string.sync_drive_unavailable, e.message ?: e.javaClass.simpleName))
        }
    }

    /** Google's UI came back, whatever the result: the intent says why. */
    fun onAuthResult(data: Intent?) = viewModelScope.launch {
        try {
            finishDrive(graph.driveAuth.tokenFrom(data))
        } catch (e: DriveAuth.Cancelled) {
            signingIn = false
        } catch (e: Exception) {
            signingIn = false
            _messages.tryEmit(SyncMessage.Res(R.string.sync_drive_unavailable, e.message ?: e.javaClass.simpleName))
        }
    }

    private suspend fun finishDrive(token: String) {
        try {
            graph.sync.saveDrive(token, driveMasterPassword)
            driveMasterPassword = null
            driveHasPassword = graph.sync.driveHasPassword()
            generation++
        } catch (e: Exception) {
            _messages.tryEmit(e.syncMessage())
            return
        } finally {
            signingIn = false
        }
        run(force = true)
    }

    fun edit(transform: (S3Draft) -> S3Draft) {
        _draft.value = _draft.value?.let(transform)
    }

    fun saveAndSync() {
        val d = _draft.value ?: return
        viewModelScope.launch {
            graph.sync.save(d)
            // Show what is saved now: secrets become "saved", not "typed".
            _draft.value = graph.sync.draft()
            _webDav.value = graph.sync.webDavDraft()
            generation++
            run(force = true)
        }
    }

    fun editWebDav(transform: (WebDavDraft) -> WebDavDraft) {
        _webDav.value = transform(_webDav.value)
    }

    fun saveWebDavAndSync() = viewModelScope.launch {
        try {
            graph.sync.saveWebDav(_webDav.value)
        } catch (e: Exception) {
            _messages.tryEmit(e.syncMessage())
            return@launch
        }
        // Show what is saved now; the master password is shared by every store.
        _webDav.value = graph.sync.webDavDraft()
        _draft.value = graph.sync.draft()
        driveHasPassword = graph.sync.driveHasPassword()
        generation++
        run(force = true)
    }

    fun syncNow() = viewModelScope.launch { run(force = false) }

    private suspend fun run(force: Boolean) {
        if (!graph.sync.state.value.configured) return
        val msg = runCatching { graph.sync.sync(force) }.fold({ messageFor(it) }, { it.syncMessage() })
        msg?.let { _messages.tryEmit(it) }
    }

    fun setUpload(enabled: Boolean) = viewModelScope.launch {
        graph.sync.setUpload(enabled)
        if (enabled) run(force = false)
    }

    fun adopt() = viewModelScope.launch {
        val msg = runCatching { graph.sync.adoptRemote() }.fold({ SyncMessage.Res(R.string.sync_result_new) }, { it.syncMessage() })
        _messages.tryEmit(msg)
    }

    fun remove(onDone: () -> Unit) = viewModelScope.launch {
        graph.sync.clear()
        onDone()
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SyncScreen(
    graph: AppGraph,
    onBack: () -> Unit,
    onConflicts: () -> Unit = {},
    vm: SyncViewModel = viewModel { SyncViewModel(graph) },
) {
    val state by vm.state.collectAsStateWithLifecycle()
    val conflicts by graph.conflictCount.collectAsStateWithLifecycle()
    val draft by vm.draft.collectAsStateWithLifecycle()
    val store by vm.store.collectAsStateWithLifecycle()
    val webDav by vm.webDav.collectAsStateWithLifecycle()
    val snackbar = remember { SnackbarHostState() }
    val authLauncher = rememberLauncherForActivityResult(ActivityResultContracts.StartIntentSenderForResult()) { r ->
        vm.onAuthResult(r.data)
    }
    LaunchedEffect(vm) {
        vm.authIntents.collect { authLauncher.launch(IntentSenderRequest.Builder(it).build()) }
    }
    val resources = LocalResources.current
    var confirmRemove by rememberSaveable { mutableStateOf(false) }
    var confirmUpload by rememberSaveable { mutableStateOf(false) }
    var confirmAdopt by rememberSaveable { mutableStateOf(false) }
    LaunchedEffect(vm) {
        vm.messages.collect { m -> snackbar.showSnackbar(resources.getString(m.id, m.arg.orEmpty())) }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(stringResource(R.string.sync_title)) },
                navigationIcon = {
                    IconButton(onClick = onBack) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = stringResource(R.string.back))
                    }
                },
            )
        },
        snackbarHost = { SnackbarHost(snackbar) },
    ) { padding ->
        val d = draft ?: return@Scaffold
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
            Text(
                stringResource(R.string.sync_intro),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            AnimatedVisibility(state.configured) {
                StatusCard(state, onSync = vm::syncNow, onAdopt = { confirmAdopt = true })
            }
            AnimatedVisibility(conflicts > 0) {
                OutlinedButton(onClick = onConflicts, modifier = Modifier.fillMaxWidth()) {
                    Icon(FileIcons.Conflict, contentDescription = null, modifier = Modifier.size(18.dp))
                    Spacer(Modifier.width(8.dp))
                    Text(pluralStringResource(R.plurals.conflicts_count, conflicts, conflicts))
                }
            }
            AnimatedVisibility(state.configured) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f)) {
                        Text(stringResource(R.string.sync_upload), style = MaterialTheme.typography.bodyLarge)
                        Text(
                            stringResource(R.string.sync_upload_hint),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    Switch(
                        checked = state.uploadEnabled,
                        enabled = !state.running,
                        onCheckedChange = { on -> if (on) confirmUpload = true else vm.setUpload(false) },
                    )
                }
            }

            Text(stringResource(R.string.sync_store), style = MaterialTheme.typography.labelLarge)
            val stores = listOf(
                SyncProvider.S3 to R.string.sync_store_s3,
                SyncProvider.GOOGLE_DRIVE to R.string.sync_store_drive,
                SyncProvider.WEB_DAV to R.string.sync_store_webdav,
            )
            SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
                stores.forEachIndexed { i, (p, label) ->
                    SegmentedButton(
                        selected = store == p,
                        onClick = { vm.pickStore(p) },
                        shape = SegmentedButtonDefaults.itemShape(i, stores.size),
                        enabled = !state.running,
                        icon = {},
                    ) { Text(stringResource(label)) }
                }
            }
            if (store == SyncProvider.WEB_DAV) {
                WebDavForm(
                    w = webDav,
                    hasMasterPassword = webDav.hasMasterPassword || d.hasMasterPassword || vm.driveHasPassword,
                    generation = vm.generation,
                    enabled = !state.running,
                    edit = vm::editWebDav,
                    onSave = { vm.saveWebDavAndSync() },
                )
            } else if (store == SyncProvider.S3) {
                Field(R.string.sync_endpoint, d.endpoint, placeholder = R.string.sync_endpoint_hint, keyboard = KeyboardType.Uri,
                    supporting = if (d.endpoint.trim().startsWith("http://", ignoreCase = true)) R.string.sync_endpoint_cleartext else null,
                ) { v -> vm.edit { it.copy(endpoint = v) } }
                Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    Field(R.string.sync_region, d.region, Modifier.weight(1f), placeholder = null) { v -> vm.edit { it.copy(region = v) } }
                    Field(R.string.sync_bucket, d.bucket, Modifier.weight(1f)) { v -> vm.edit { it.copy(bucket = v) } }
                }
                Field(R.string.sync_prefix, d.prefix) { v -> vm.edit { it.copy(prefix = v) } }
                Field(R.string.sync_access_key, d.accessKeyId, keyboard = KeyboardType.Ascii) { v -> vm.edit { it.copy(accessKeyId = v) } }
                key(vm.generation) {
                    SecretField(R.string.sync_secret, d.newSecret, d.hasSecret) { f -> vm.edit { it.copy(newSecret = f(it.newSecret)) } }
                    SecretField(R.string.sync_session_token, d.newSessionToken, d.hasSessionToken) { f ->
                        vm.edit { it.copy(newSessionToken = f(it.newSessionToken)) }
                    }
                }
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f)) {
                        Text(stringResource(R.string.sync_path_style), style = MaterialTheme.typography.bodyLarge)
                        Text(
                            stringResource(R.string.sync_path_style_hint),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    Switch(checked = d.pathStyle, onCheckedChange = { v -> vm.edit { it.copy(pathStyle = v) } })
                }
                key(vm.generation) {
                    SecretField(R.string.sync_master_password, d.newMasterPassword, d.hasMasterPassword) { f ->
                        vm.edit { it.copy(newMasterPassword = f(it.newMasterPassword)) }
                    }
                }
                Button(onClick = vm::saveAndSync, enabled = !state.running, modifier = Modifier.fillMaxWidth()) {
                    Text(stringResource(R.string.sync_save_and_sync))
                }
            } else {
                Text(
                    stringResource(R.string.sync_drive_hint),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                val account = state.driveAccount.takeIf { state.provider == SyncProvider.GOOGLE_DRIVE }
                if (account != null) {
                    Text(stringResource(R.string.sync_drive_account, account), style = MaterialTheme.typography.bodyLarge)
                }
                key(vm.generation) {
                    // Switching stores keeps the saved master password.
                    SecretField(R.string.sync_master_password, vm.driveMasterPassword, vm.driveHasPassword || d.hasMasterPassword) { f ->
                        vm.editDrivePassword(f)
                    }
                }
                Button(
                    onClick = { vm.connectDrive(pickAccount = false) },
                    enabled = !state.running && !vm.signingIn,
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(stringResource(if (account == null) R.string.sync_drive_connect else R.string.sync_save_and_sync))
                }
                if (account != null) {
                    TextButton(onClick = { vm.connectDrive(pickAccount = true) }, enabled = !state.running && !vm.signingIn) {
                        Text(stringResource(R.string.sync_drive_switch))
                    }
                }
            }
            if (state.configured) {
                TextButton(onClick = { confirmRemove = true }) {
                    Text(stringResource(R.string.sync_remove), color = MaterialTheme.colorScheme.error)
                }
            }
        }
    }

    if (confirmUpload) {
        AlertDialog(
            onDismissRequest = { confirmUpload = false },
            text = { Text(stringResource(R.string.sync_upload_confirm)) },
            confirmButton = {
                TextButton(onClick = {
                    confirmUpload = false
                    vm.setUpload(true)
                }) { Text(stringResource(R.string.sync_upload_turn_on)) }
            },
            dismissButton = { TextButton(onClick = { confirmUpload = false }) { Text(stringResource(R.string.cancel)) } },
        )
    }

    if (confirmAdopt) {
        AlertDialog(
            onDismissRequest = { confirmAdopt = false },
            text = { Text(stringResource(R.string.sync_adopt_confirm)) },
            confirmButton = {
                TextButton(onClick = {
                    confirmAdopt = false
                    vm.adopt()
                }) { Text(stringResource(R.string.sync_adopt_action), color = MaterialTheme.colorScheme.error) }
            },
            dismissButton = { TextButton(onClick = { confirmAdopt = false }) { Text(stringResource(R.string.cancel)) } },
        )
    }

    if (confirmRemove) {
        AlertDialog(
            onDismissRequest = { confirmRemove = false },
            text = { Text(stringResource(R.string.sync_remove_confirm)) },
            confirmButton = {
                TextButton(onClick = {
                    confirmRemove = false
                    vm.remove(onBack)
                }) { Text(stringResource(R.string.edit_delete), color = MaterialTheme.colorScheme.error) }
            },
            dismissButton = { TextButton(onClick = { confirmRemove = false }) { Text(stringResource(R.string.cancel)) } },
        )
    }
}

@Composable
private fun WebDavForm(
    w: WebDavDraft,
    hasMasterPassword: Boolean,
    generation: Int,
    enabled: Boolean,
    edit: ((WebDavDraft) -> WebDavDraft) -> Unit,
    onSave: () -> Unit,
) {
    Text(
        stringResource(R.string.sync_webdav_hint),
        style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
    Field(
        R.string.sync_endpoint,
        w.endpoint,
        placeholder = R.string.sync_webdav_endpoint_hint,
        keyboard = KeyboardType.Uri,
        supporting = if (w.endpoint.trim().startsWith("http://", ignoreCase = true)) R.string.sync_endpoint_cleartext else null,
    ) { v -> edit { it.copy(endpoint = v) } }
    Text(stringResource(R.string.sync_webdav_auth), style = MaterialTheme.typography.labelLarge)
    val types = listOf(
        WebDavAuthType.BASIC to R.string.sync_webdav_auth_basic,
        WebDavAuthType.DIGEST to R.string.sync_webdav_auth_digest,
        WebDavAuthType.TOKEN to R.string.sync_webdav_auth_token,
    )
    SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
        types.forEachIndexed { i, (t, label) ->
            SegmentedButton(
                selected = w.authType == t,
                onClick = { edit { it.copy(authType = t) } },
                shape = SegmentedButtonDefaults.itemShape(i, types.size),
                icon = {},
            ) { Text(stringResource(label)) }
        }
    }
    key(generation) {
        if (w.authType == WebDavAuthType.TOKEN) {
            SecretField(R.string.sync_webdav_token, w.newToken, w.hasToken) { f -> edit { it.copy(newToken = f(it.newToken)) } }
        } else {
            Field(R.string.sync_webdav_username, w.username, keyboard = KeyboardType.Email) { v -> edit { it.copy(username = v) } }
            SecretField(R.string.sync_webdav_password, w.newPassword, w.hasPassword) { f -> edit { it.copy(newPassword = f(it.newPassword)) } }
        }
        SecretField(R.string.sync_master_password, w.newMasterPassword, hasMasterPassword) { f ->
            edit { it.copy(newMasterPassword = f(it.newMasterPassword)) }
        }
    }
    Button(onClick = onSave, enabled = enabled, modifier = Modifier.fillMaxWidth()) {
        Text(stringResource(R.string.sync_save_and_sync))
    }
}

@Composable
private fun StatusCard(state: SyncState, onSync: () -> Unit, onAdopt: () -> Unit) {
    val error = state.lastResult == "error"
    Card(
        colors = if (error) {
            CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.errorContainer)
        } else {
            CardDefaults.cardColors()
        },
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(16.dp)) {
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(
                    state.lastSuccessMs?.let {
                        val now = System.currentTimeMillis()
                        val ago = if (now - it < DateUtils.MINUTE_IN_MILLIS) {
                            stringResource(R.string.sync_just_now)
                        } else {
                            DateUtils.getRelativeTimeSpanString(it, now, DateUtils.MINUTE_IN_MILLIS).toString()
                        }
                        stringResource(R.string.sync_last, ago)
                    } ?: stringResource(R.string.sync_never),
                    style = MaterialTheme.typography.titleSmall,
                )
                val m = when (state.lastResult) {
                    "error" -> messageFor(state.errorReason, state.errorDetail)
                    "noFile" -> messageFor(PullResult.NoFile)
                    "oldFormat" -> messageFor(PullResult.OldFormat)
                    "uploaded" -> messageFor(PullResult.Uploaded)
                    "confirm" -> SyncMessage.Res(R.string.sync_result_confirm)
                    null -> null
                    else -> SyncMessage.Res(R.string.sync_result_merged)
                }
                if (m != null) Text(stringResource(m.id, m.arg.orEmpty()), style = MaterialTheme.typography.bodySmall)
                if (state.pendingChanges == true) {
                    Text(
                        stringResource(if (state.uploadEnabled) R.string.sync_pending else R.string.sync_pending_off),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.primary,
                    )
                }
                if (state.canAdopt() && !state.running) {
                    TextButton(onClick = onAdopt, contentPadding = PaddingValues(0.dp)) {
                        Text(stringResource(R.string.sync_adopt))
                    }
                }
            }
            Spacer(Modifier.width(12.dp))
            if (state.running) {
                CircularProgressIndicator(Modifier.size(24.dp), strokeWidth = 2.dp)
            } else {
                OutlinedButton(onClick = onSync) { Text(stringResource(R.string.sync_now)) }
            }
        }
    }
}

@Composable
private fun SecretField(label: Int, value: String?, hasStored: Boolean, update: ((String?) -> String?) -> Unit) {
    SavedPasswordField(
        newPassword = value,
        hasStored = hasStored,
        update = update,
        label = label,
        savedHint = R.string.sync_secret_saved,
        forgetLabel = R.string.sync_secret_forget,
        forgottenHint = R.string.sync_secret_forgotten,
    )
}

@Composable
private fun Field(
    label: Int,
    value: String,
    modifier: Modifier = Modifier.fillMaxWidth(),
    placeholder: Int? = null,
    supporting: Int? = null,
    keyboard: KeyboardType = KeyboardType.Text,
    onChange: (String) -> Unit,
) {
    OutlinedTextField(
        value = value,
        onValueChange = onChange,
        label = { Text(stringResource(label)) },
        placeholder = placeholder?.let { { Text(stringResource(it)) } },
        supportingText = supporting?.let { { Text(stringResource(it)) } },
        singleLine = true,
        keyboardOptions = KeyboardOptions(keyboardType = keyboard, autoCorrectEnabled = false),
        modifier = modifier,
    )
}
