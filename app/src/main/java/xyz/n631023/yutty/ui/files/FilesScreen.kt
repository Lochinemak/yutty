package xyz.n631023.yutty.ui.files

import xyz.n631023.yutty.ui.theme.MonoFamily
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.text.format.DateUtils
import android.text.format.Formatter
import android.webkit.MimeTypeMap
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContract
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.Crossfade
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalResources
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalView
import android.view.inputmethod.InputMethodManager
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import kotlinx.coroutines.launch
import xyz.n631023.yutty.data.HostSummary
import xyz.n631023.yutty.ui.common.endText
import xyz.n631023.yutty.ui.common.hopText
import xyz.n631023.yutty.ui.common.stageText
import xyz.n631023.yutty.AppGraph
import xyz.n631023.yutty.R
import xyz.n631023.yutty.core.ConnectStage
import xyz.n631023.yutty.core.RemoteKind
import xyz.n631023.yutty.session.ConflictChoice
import xyz.n631023.yutty.session.EndReason
import xyz.n631023.yutty.session.FileError
import xyz.n631023.yutty.session.FileItem
import xyz.n631023.yutty.session.FileSession
import xyz.n631023.yutty.session.RemotePath
import xyz.n631023.yutty.session.SessionState
import xyz.n631023.yutty.session.Transfer
import xyz.n631023.yutty.session.TransferDirection
import xyz.n631023.yutty.session.TransferStatus
import xyz.n631023.yutty.session.UploadConflict
import xyz.n631023.yutty.ui.terminal.PromptDialog

/**
 * Per navigation entry: the folders visited (for Back), and closing the
 * connection once the entry is gone for good. A ViewModel survives
 * rotation, so a configuration change never drops the connection.
 */
class FilesViewModel(val session: FileSession) : ViewModel() {
    val history = mutableStateListOf<RemotePath>()

    fun enter(dir: RemotePath) {
        val current = session.listing.value.dir
        if (current != null && current != dir) history += current
        session.open(dir)
    }

    fun back(): Boolean {
        val previous = history.removeLastOrNull() ?: return false
        session.open(previous)
        return true
    }

    override fun onCleared() = session.closeWhenIdle()
}

private sealed interface Dialog {
    data object NewFolder : Dialog
    data class Rename(val item: FileItem) : Dialog
    data class Delete(val item: FileItem) : Dialog
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun FilesScreen(
    graph: AppGraph,
    sessionId: String,
    onExit: () -> Unit,
    onReopen: (String) -> Unit,
    onOpenTerminal: (String) -> Unit = {},
) {
    val session = remember(sessionId) { graph.sessions.findFiles(sessionId) }
    if (session == null) {
        LaunchedEffect(Unit) { onExit() }
        return
    }
    val vm: FilesViewModel = viewModel(key = sessionId) { FilesViewModel(session) }
    val state by session.state.collectAsStateWithLifecycle()
    val listing by session.listing.collectAsStateWithLifecycle()
    val transfers by session.transfers.collectAsStateWithLifecycle()
    val prompt by session.prompt.collectAsStateWithLifecycle()
    val conflict by session.conflict.collectAsStateWithLifecycle()
    val context = LocalContext.current
    val resources = LocalResources.current
    val scope = rememberCoroutineScope()
    val snackbar = remember { SnackbarHostState() }
    var showHidden by rememberSaveable { mutableStateOf(false) }
    var menu by remember { mutableStateOf(false) }
    var actionsFor by remember { mutableStateOf<FileItem?>(null) }
    var dialog by remember { mutableStateOf<Dialog?>(null) }
    var pendingDownload by remember { mutableStateOf<FileItem?>(null) }

    val report: (FileError?) -> Unit = { e ->
        if (e != null) scope.launch { snackbar.showSnackbar(errorText(resources, e)) }
    }

    val createDocument = rememberLauncherForActivityResult(CreateDocument()) { uri ->
        val item = pendingDownload
        pendingDownload = null
        if (uri != null && item != null) session.download(item, uri)
    }
    val pickDocuments = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris ->
        if (uris.isNotEmpty()) session.upload(uris)
    }

    BackHandler(enabled = vm.history.isNotEmpty() && state is SessionState.Connected) { vm.back() }

    // Coming from a terminal, its keyboard is still up. The terminal owns
    // its own input connection, so ask the window, not Compose's controller.
    val view = LocalView.current
    val focusManager = LocalFocusManager.current
    LaunchedEffect(Unit) {
        focusManager.clearFocus(force = true)
        view.context.getSystemService(InputMethodManager::class.java)
            ?.hideSoftInputFromWindow(view.windowToken, 0)
    }

    Scaffold(
        topBar = {
            TopAppBar(
                navigationIcon = {
                    IconButton(onClick = onExit) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = stringResource(R.string.back))
                    }
                },
                title = {
                    Column {
                        Text(session.host.title, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        Text(
                            stringResource(if (session.viaTerminal) R.string.files_subtitle_shared else R.string.files_subtitle),
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                },
                actions = {
                    if (state is SessionState.Connected) {
                        IconButton(onClick = { pickDocuments.launch(arrayOf("*/*")) }) {
                            Icon(FileIcons.Upload, contentDescription = stringResource(R.string.files_upload))
                        }
                        IconButton(onClick = { dialog = Dialog.NewFolder }) {
                            Icon(FileIcons.NewFolder, contentDescription = stringResource(R.string.files_new_folder))
                        }
                        Box {
                            IconButton(onClick = { menu = true }) {
                                Icon(Icons.Filled.MoreVert, contentDescription = stringResource(R.string.more))
                            }
                            DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                                DropdownMenuItem(
                                    text = { Text(stringResource(R.string.files_show_hidden)) },
                                    trailingIcon = { Checkbox(checked = showHidden, onCheckedChange = null) },
                                    onClick = {
                                        showHidden = !showHidden
                                        menu = false
                                    },
                                )
                                DropdownMenuItem(
                                    text = { Text(stringResource(R.string.files_refresh)) },
                                    onClick = {
                                        session.refresh()
                                        menu = false
                                    },
                                )
                                val currentDir = listing.dir
                                val pairedTermId = session.terminalId
                                if (currentDir != null && pairedTermId != null && session.canSendToTerminal) {
                                    DropdownMenuItem(
                                        text = { Text(stringResource(R.string.files_open_in_terminal)) },
                                        onClick = {
                                            menu = false
                                            if (session.cdInTerminal(currentDir)) onOpenTerminal(pairedTermId)
                                        },
                                    )
                                }
                            }
                        }
                    }
                },
            )
        },
        snackbarHost = { SnackbarHost(snackbar) },
    ) { padding ->
        Column(Modifier.padding(padding).fillMaxSize()) {
            Crossfade(targetState = state is SessionState.Connected, label = "files-state", modifier = Modifier.weight(1f)) { connected ->
                if (connected) {
                    Browser(
                        listing = listing,
                        showHidden = showHidden,
                        onOpen = { item ->
                            if (item.isDir) vm.enter(item.path) else actionsFor = item
                        },
                        onMore = { actionsFor = it },
                        onCrumb = vm::enter,
                        onRefresh = session::refresh,
                    )
                } else {
                    StatusPane(
                        state = state,
                        host = session.host,
                        onReconnect = { onReopen(graph.sessions.openFiles(session.host).id) },
                        onClose = onExit,
                    )
                }
            }
            TransferPanel(transfers, onCancel = session::cancel, onClear = session::clearFinished)
        }
    }

    actionsFor?.let { item ->
        ModalBottomSheet(onDismissRequest = { actionsFor = null }) {
            Text(
                item.name,
                style = MaterialTheme.typography.titleMedium,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.padding(horizontal = 24.dp),
            )
            Text(
                details(context, item),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(horizontal = 24.dp, vertical = 4.dp),
            )
            if (!item.isDir) {
                SheetAction(FileIcons.Download, stringResource(R.string.files_download)) {
                    actionsFor = null
                    pendingDownload = item
                    createDocument.launch(item.name)
                }
            }
            SheetAction(FileIcons.Copy, stringResource(R.string.files_copy_path)) {
                actionsFor = null
                context.getSystemService(ClipboardManager::class.java)
                    ?.setPrimaryClip(ClipData.newPlainText("path", item.path.display))
                scope.launch { snackbar.showSnackbar(resources.getString(R.string.files_path_copied)) }
            }
            val pairedTermId = session.terminalId
            if (pairedTermId != null && session.canSendToTerminal) {
                if (item.isDir) {
                    SheetAction(FileIcons.Terminal, stringResource(R.string.files_open_in_terminal)) {
                        actionsFor = null
                        if (session.cdInTerminal(item.path)) onOpenTerminal(pairedTermId)
                    }
                }
                SheetAction(FileIcons.Paste, stringResource(R.string.files_insert_in_terminal)) {
                    actionsFor = null
                    if (session.insertPathInTerminal(item.path)) onOpenTerminal(pairedTermId)
                }
            }
            SheetAction(Icons.Filled.Edit, stringResource(R.string.files_rename)) {
                actionsFor = null
                dialog = Dialog.Rename(item)
            }
            SheetAction(Icons.Filled.Delete, stringResource(R.string.files_delete)) {
                actionsFor = null
                dialog = Dialog.Delete(item)
            }
            Spacer(Modifier.navigationBarsPadding().padding(bottom = 12.dp))
        }
    }

    when (val d = dialog) {
        Dialog.NewFolder -> NameDialog(
            title = stringResource(R.string.files_new_folder),
            initial = "",
            onDismiss = { dialog = null },
            onConfirm = { name ->
                dialog = null
                scope.launch { report(session.mkdir(name)) }
            },
        )
        is Dialog.Rename -> NameDialog(
            title = stringResource(R.string.files_rename),
            initial = d.item.name,
            onDismiss = { dialog = null },
            onConfirm = { name ->
                dialog = null
                if (name != d.item.name) scope.launch { report(session.rename(d.item, name)) }
            },
        )
        is Dialog.Delete -> AlertDialog(
            onDismissRequest = { dialog = null },
            title = { Text(stringResource(R.string.files_delete_title, d.item.name)) },
            text = {
                Text(
                    stringResource(
                        when {
                            d.item.kind == RemoteKind.DIR -> R.string.files_delete_folder
                            d.item.kind == RemoteKind.SYMLINK -> R.string.files_delete_link
                            else -> R.string.files_delete_file
                        },
                    ),
                )
            },
            confirmButton = {
                TextButton(onClick = {
                    dialog = null
                    scope.launch { report(session.delete(d.item)) }
                }) { Text(stringResource(R.string.files_delete), color = MaterialTheme.colorScheme.error) }
            },
            dismissButton = { TextButton(onClick = { dialog = null }) { Text(stringResource(R.string.cancel)) } },
        )
        null -> {}
    }

    conflict?.let { ConflictDialog(it) }
    prompt?.let { PromptDialog(it) }
}

@Composable
private fun Browser(
    listing: xyz.n631023.yutty.session.Listing,
    showHidden: Boolean,
    onOpen: (FileItem) -> Unit,
    onMore: (FileItem) -> Unit,
    onCrumb: (RemotePath) -> Unit,
    onRefresh: () -> Unit,
) {
    val context = LocalContext.current
    val visible = remember(listing.items, showHidden) {
        if (showHidden) listing.items else listing.items.filterNot { it.hidden }
    }
    val listState = rememberLazyListState()
    // A new folder starts at the top.
    LaunchedEffect(listing.dir) { listState.scrollToItem(0) }

    Column(Modifier.fillMaxSize()) {
        listing.dir?.let { Breadcrumbs(it, onCrumb) }
        AnimatedVisibility(listing.loading && listing.items.isNotEmpty(), enter = fadeIn(), exit = fadeOut()) {
            LinearProgressIndicator(Modifier.fillMaxWidth())
        }
        PullToRefreshBox(
            isRefreshing = false,
            onRefresh = onRefresh,
            modifier = Modifier.fillMaxSize(),
        ) {
            when {
                listing.error != null && listing.items.isEmpty() -> Centered(errorText(LocalResources.current, listing.error))
                listing.loading && listing.items.isEmpty() -> Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                    CircularProgressIndicator()
                }
                visible.isEmpty() -> Centered(stringResource(R.string.files_empty))
                else -> LazyColumn(state = listState, contentPadding = PaddingValues(bottom = 24.dp), modifier = Modifier.fillMaxSize()) {
                    listing.error?.let { e ->
                        item(key = "error", contentType = "error") {
                            Text(
                                errorText(LocalResources.current, e),
                                color = MaterialTheme.colorScheme.error,
                                style = MaterialTheme.typography.bodySmall,
                                modifier = Modifier.padding(horizontal = 20.dp, vertical = 8.dp),
                            )
                        }
                    }
                    items(visible, key = { it.path.key }, contentType = { "entry" }) { item ->
                        FileRow(item, context, onClick = { onOpen(item) }, onMore = { onMore(item) }, Modifier.animateItem())
                    }
                }
            }
        }
    }
}

@Composable
private fun Breadcrumbs(dir: RemotePath, onCrumb: (RemotePath) -> Unit) {
    val crumbs = remember(dir) { dir.ancestors() }
    val state = rememberLazyListState()
    LaunchedEffect(crumbs.size) { state.scrollToItem(crumbs.lastIndex.coerceAtLeast(0)) }
    LazyRow(
        state = state,
        contentPadding = PaddingValues(horizontal = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier.fillMaxWidth().padding(bottom = 4.dp),
    ) {
        itemsIndexed(crumbs, key = { _, p -> p.key }) { i, p ->
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (i > 0) {
                    Icon(
                        Icons.Filled.KeyboardArrowRight,
                        contentDescription = null,
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.size(16.dp),
                    )
                }
                val last = i == crumbs.lastIndex
                Text(
                    p.name,
                    style = MaterialTheme.typography.labelLarge,
                    color = if (last) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    modifier = Modifier
                        .clickable(enabled = !last) { onCrumb(p) }
                        .padding(horizontal = 6.dp, vertical = 6.dp),
                )
            }
        }
    }
}

@Composable
private fun FileRow(item: FileItem, context: Context, onClick: () -> Unit, onMore: () -> Unit, modifier: Modifier = Modifier) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = modifier
            .fillMaxWidth()
            .clickable(onClick = onClick)
            .padding(start = 20.dp, end = 4.dp, top = 8.dp, bottom = 8.dp),
    ) {
        val icon = when {
            item.kind == RemoteKind.SYMLINK && !item.isDir -> FileIcons.Link
            item.isDir -> FileIcons.Folder
            else -> FileIcons.File
        }
        Icon(
            icon,
            contentDescription = null,
            tint = if (item.isDir) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.size(28.dp),
        )
        Spacer(Modifier.width(16.dp))
        Column(Modifier.weight(1f)) {
            Text(
                item.name + if (item.kind == RemoteKind.SYMLINK) " →" else "",
                style = MaterialTheme.typography.bodyLarge,
                maxLines = 1,
                overflow = TextOverflow.MiddleEllipsis,
            )
            Text(
                details(context, item),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
            )
        }
        IconButton(onClick = onMore) {
            Icon(Icons.Filled.MoreVert, contentDescription = stringResource(R.string.more))
        }
    }
}

@Composable
private fun TransferPanel(transfers: List<Transfer>, onCancel: (Long) -> Unit, onClear: () -> Unit) {
    AnimatedVisibility(
        visible = transfers.isNotEmpty(),
        enter = expandVertically(MaterialTheme.motionScheme.defaultSpatialSpec()) + fadeIn(),
        exit = shrinkVertically(MaterialTheme.motionScheme.defaultSpatialSpec()) + fadeOut(),
    ) {
        Surface(
            tonalElevation = 3.dp,
            shape = RoundedCornerShape(topStart = 20.dp, topEnd = 20.dp),
            modifier = Modifier.fillMaxWidth(),
        ) {
            Column(Modifier.navigationBarsPadding().padding(bottom = 4.dp)) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    modifier = Modifier.fillMaxWidth().padding(start = 20.dp, end = 8.dp, top = 6.dp),
                ) {
                    val active = transfers.count { it.active }
                    Text(
                        if (active > 0) {
                            LocalResources.current.getQuantityString(R.plurals.files_transfers_active, active, active)
                        } else {
                            stringResource(R.string.files_transfers)
                        },
                        style = MaterialTheme.typography.titleSmall,
                        modifier = Modifier.weight(1f),
                    )
                    if (transfers.any { !it.active }) {
                        TextButton(onClick = onClear) { Text(stringResource(R.string.files_clear_finished)) }
                    }
                }
                LazyColumn(Modifier.heightIn(max = 220.dp)) {
                    items(transfers.asReversed(), key = { it.id }) { t -> TransferRow(t, onCancel = { onCancel(t.id) }, Modifier.animateItem()) }
                }
            }
        }
    }
}

@Composable
private fun TransferRow(t: Transfer, onCancel: () -> Unit, modifier: Modifier = Modifier) {
    val context = LocalContext.current
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = modifier.fillMaxWidth().padding(start = 20.dp, end = 4.dp, top = 4.dp, bottom = 4.dp),
    ) {
        Icon(
            if (t.direction == TransferDirection.Upload) FileIcons.Upload else FileIcons.Download,
            contentDescription = null,
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.size(20.dp),
        )
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(t.name, style = MaterialTheme.typography.bodyMedium, maxLines = 1, overflow = TextOverflow.MiddleEllipsis)
            val total = t.total
            when (val s = t.status) {
                TransferStatus.Running -> {
                    if (total != null && total > 0) {
                        LinearProgressIndicator(progress = { (t.done.toFloat() / total).coerceIn(0f, 1f) }, modifier = Modifier.fillMaxWidth())
                    } else {
                        LinearProgressIndicator(Modifier.fillMaxWidth())
                    }
                    Text(
                        if (total != null && total > 0) {
                            "${Formatter.formatShortFileSize(context, t.done)} / ${Formatter.formatShortFileSize(context, total)}"
                        } else {
                            Formatter.formatShortFileSize(context, t.done)
                        },
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                else -> Text(
                    statusText(s),
                    style = MaterialTheme.typography.labelSmall,
                    color = if (s is TransferStatus.Failed) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 2,
                )
            }
        }
        if (t.active) {
            IconButton(onClick = onCancel) { Icon(Icons.Filled.Close, contentDescription = stringResource(R.string.cancel)) }
        } else {
            Spacer(Modifier.width(48.dp))
        }
    }
}

@Composable
private fun statusText(s: TransferStatus): String = when (s) {
    TransferStatus.Queued -> stringResource(R.string.files_status_queued)
    TransferStatus.Running -> ""
    TransferStatus.Done -> stringResource(R.string.files_status_done)
    TransferStatus.Cancelled -> stringResource(R.string.files_status_cancelled)
    TransferStatus.Skipped -> stringResource(R.string.files_status_skipped)
    is TransferStatus.Failed -> errorText(LocalResources.current, s.error)
}

@Composable
private fun StatusPane(state: SessionState, host: HostSummary, onReconnect: () -> Unit, onClose: () -> Unit) {
    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
        Column(horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(14.dp)) {
            when (state) {
                is SessionState.Connecting -> {
                    CircularProgressIndicator()
                    hopText(state.hop, host)?.let {
                        Text(it, style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.primary)
                    }
                    Text(stageText(state.stage, opening = R.string.files_stage_opening))
                }
                is SessionState.Ended -> {
                    Text(endText(state, exitCode = false), style = MaterialTheme.typography.titleMedium)
                    Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        OutlinedButton(onClick = onClose) { Text(stringResource(R.string.close)) }
                        Button(onClick = onReconnect) { Text(stringResource(R.string.reconnect)) }
                    }
                }
                is SessionState.Reconnecting, SessionState.Connected -> {}
            }
        }
    }
}


@Composable
private fun Centered(text: String) {
    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
        Text(
            text,
            style = MaterialTheme.typography.bodyLarge,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.padding(32.dp),
        )
    }
}

@Composable
private fun SheetAction(icon: ImageVector, label: String, onClick: () -> Unit) {
    ListItem(
        headlineContent = { Text(label) },
        leadingContent = { Icon(icon, contentDescription = null) },
        colors = ListItemDefaults.colors(containerColor = Color.Transparent),
        modifier = Modifier.clickable(onClick = onClick).padding(horizontal = 8.dp),
    )
}

@Composable
private fun NameDialog(title: String, initial: String, onDismiss: () -> Unit, onConfirm: (String) -> Unit) {
    // Select the name without its extension, as desktop file managers do.
    val stem = initial.lastIndexOf('.').takeIf { it > 0 } ?: initial.length
    var field by remember { mutableStateOf(TextFieldValue(initial, TextRange(0, stem))) }
    val name = field.text.trim()
    val valid = name.isNotEmpty() && '/' !in name && name != "." && name != ".."
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(title) },
        text = {
            OutlinedTextField(
                value = field,
                onValueChange = { field = it },
                singleLine = true,
                isError = field.text.isNotEmpty() && !valid,
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
                keyboardActions = KeyboardActions(onDone = { if (valid) onConfirm(name) }),
                textStyle = MaterialTheme.typography.bodyLarge.copy(fontFamily = MonoFamily),
                modifier = Modifier.fillMaxWidth().focusRequester(focus),
            )
        },
        confirmButton = { TextButton(onClick = { onConfirm(name) }, enabled = valid) { Text(stringResource(R.string.ok)) } },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.cancel)) } },
    )
}

@Composable
private fun ConflictDialog(conflict: UploadConflict) {
    var all by remember(conflict) { mutableStateOf(false) }
    AlertDialog(
        onDismissRequest = {},
        title = { Text(stringResource(R.string.files_conflict_title, conflict.name)) },
        text = {
            Column {
                Text(stringResource(R.string.files_conflict_body))
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    modifier = Modifier.padding(top = 8.dp).clickable { all = !all },
                ) {
                    Checkbox(checked = all, onCheckedChange = { all = it })
                    Text(stringResource(R.string.files_conflict_all))
                }
            }
        },
        confirmButton = {
            TextButton(onClick = { conflict.answer.complete(ConflictChoice(replace = true, applyToAll = all)) }) {
                Text(stringResource(R.string.files_replace))
            }
        },
        dismissButton = {
            TextButton(onClick = { conflict.answer.complete(ConflictChoice(replace = false, applyToAll = all)) }) {
                Text(stringResource(R.string.files_skip))
            }
        },
    )
}

/** "4.2 MB · 3 Dec 14:02 · rw-r--r--" */
private fun details(context: Context, item: FileItem): String = buildList {
    if (!item.isDir) item.size?.let { add(Formatter.formatShortFileSize(context, it)) }
    item.modified?.let {
        add(DateUtils.formatDateTime(context, it, DateUtils.FORMAT_SHOW_DATE or DateUtils.FORMAT_SHOW_TIME or DateUtils.FORMAT_ABBREV_ALL))
    }
    item.mode?.let { add(modeString(it)) }
}.joinToString(" · ")

private fun errorText(resources: android.content.res.Resources, e: FileError): String = when (e) {
    FileError.NotFound -> resources.getString(R.string.files_error_not_found)
    FileError.PermissionDenied -> resources.getString(R.string.files_error_permission)
    FileError.Exists -> resources.getString(R.string.files_error_exists)
    FileError.Network -> resources.getString(R.string.files_error_network)
    is FileError.Other -> resources.getString(R.string.files_error_other, e.detail)
}

/** Save-as picker with the MIME type guessed from the file name. */
private class CreateDocument : ActivityResultContract<String, Uri?>() {
    override fun createIntent(context: Context, input: String): Intent {
        val ext = input.substringAfterLast('.', "").lowercase()
        val mime = MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext) ?: "application/octet-stream"
        return Intent(Intent.ACTION_CREATE_DOCUMENT)
            .addCategory(Intent.CATEGORY_OPENABLE)
            .setType(mime)
            .putExtra(Intent.EXTRA_TITLE, input)
    }

    override fun parseResult(resultCode: Int, intent: Intent?): Uri? = intent?.data
}
