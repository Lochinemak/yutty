package xyz.n631023.yutty.ui.keychain

import android.content.ClipData
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.Person
import androidx.compose.material.icons.filled.Share
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExtendedFloatingActionButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.PrimaryTabRow
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Tab
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.ClipEntry
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.LocalResources
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewModelScope
import androidx.lifecycle.viewmodel.compose.viewModel
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.launch
import xyz.n631023.yutty.AppGraph
import xyz.n631023.yutty.R
import xyz.n631023.yutty.data.IdentitySummary
import xyz.n631023.yutty.data.KeySummary

class KeychainViewModel(private val graph: AppGraph) : ViewModel() {
    val keys = graph.keychain.keys
    val identities = graph.keychain.identities
    private val _errors = MutableSharedFlow<String>(extraBufferCapacity = 1)
    val errors = _errors.asSharedFlow()

    fun rename(id: String, label: String) = run { graph.keychain.renameKey(id, label) }
    fun delete(id: String) = run { graph.keychain.deleteKey(id) }

    private fun run(block: suspend () -> Unit) {
        viewModelScope.launch {
            try {
                block()
            } catch (e: Exception) {
                _errors.tryEmit(e.message ?: e.javaClass.simpleName)
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun KeychainScreen(
    graph: AppGraph,
    onBack: () -> Unit,
    onImportKey: () -> Unit,
    onEditIdentity: (String?) -> Unit,
    vm: KeychainViewModel = viewModel { KeychainViewModel(graph) },
) {
    val keys by vm.keys.collectAsStateWithLifecycle()
    val identities by vm.identities.collectAsStateWithLifecycle()
    val pager = rememberPagerState { 2 }
    val scope = rememberCoroutineScope()
    val snackbar = remember { SnackbarHostState() }
    var selected by rememberSaveable { mutableStateOf<String?>(null) }
    var renaming by rememberSaveable { mutableStateOf<String?>(null) }
    var deleting by rememberSaveable { mutableStateOf<String?>(null) }
    val resources = LocalResources.current

    androidx.compose.runtime.LaunchedEffect(vm) {
        vm.errors.collect { snackbar.showSnackbar(it) }
    }

    Scaffold(
        topBar = {
            Column {
                TopAppBar(
                    title = { Text(stringResource(R.string.keychain_title)) },
                    navigationIcon = {
                        IconButton(onClick = onBack) {
                            Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = stringResource(R.string.back))
                        }
                    },
                )
                PrimaryTabRow(selectedTabIndex = pager.currentPage) {
                    listOf(R.string.keychain_keys, R.string.keychain_identities).forEachIndexed { i, label ->
                        Tab(
                            selected = pager.currentPage == i,
                            onClick = { scope.launch { pager.animateScrollToPage(i) } },
                            text = { Text(stringResource(label)) },
                        )
                    }
                }
            }
        },
        floatingActionButton = {
            val onKeys = pager.currentPage == 0
            ExtendedFloatingActionButton(
                onClick = { if (onKeys) onImportKey() else onEditIdentity(null) },
                icon = { Icon(Icons.Filled.Add, contentDescription = null) },
                text = { Text(stringResource(if (onKeys) R.string.keychain_import else R.string.keychain_new_identity)) },
            )
        },
        snackbarHost = { SnackbarHost(snackbar) },
    ) { padding ->
        HorizontalPager(pager, modifier = Modifier.fillMaxSize().padding(padding)) { page ->
            if (page == 0) {
                ItemList(
                    empty = keys.isEmpty(),
                    emptyTitle = R.string.keychain_keys_empty,
                    emptyHint = R.string.keychain_keys_empty_hint,
                ) {
                    items(keys, key = { it.id }, contentType = { "key" }) { k ->
                        KeyRow(k, onClick = { selected = k.id }, Modifier.animateItem())
                    }
                }
            } else {
                val keyLabels = keys.associate { it.id to it.title }
                ItemList(
                    empty = identities.isEmpty(),
                    emptyTitle = R.string.keychain_identities_empty,
                    emptyHint = R.string.keychain_identities_empty_hint,
                ) {
                    items(identities, key = { it.id }, contentType = { "identity" }) { i ->
                        IdentityRow(i, i.keyId?.let(keyLabels::get), onClick = { onEditIdentity(i.id) }, Modifier.animateItem())
                    }
                }
            }
        }
    }

    val clipboard = LocalClipboard.current
    keys.firstOrNull { it.id == selected }?.let { k ->
        ModalBottomSheet(onDismissRequest = { selected = null }) {
            Column(Modifier.navigationBarsPadding().padding(bottom = 16.dp)) {
                Text(
                    k.title,
                    style = MaterialTheme.typography.titleLarge,
                    modifier = Modifier.padding(horizontal = 24.dp),
                )
                k.fingerprint?.let {
                    Text(
                        it,
                        style = MaterialTheme.typography.bodySmall,
                        fontFamily = FontFamily.Monospace,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.padding(horizontal = 24.dp, vertical = 4.dp),
                    )
                }
                Spacer(Modifier.height(8.dp))
                if (k.publicKey != null) {
                    SheetAction(Icons.Filled.Share, R.string.keychain_copy_public) {
                        selected = null
                        scope.launch {
                            clipboard.setClipEntry(ClipEntry(ClipData.newPlainText("public key", k.publicKey)))
                            snackbar.showSnackbar(resources.getString(R.string.keychain_copied))
                        }
                    }
                }
                SheetAction(Icons.Filled.Edit, R.string.keychain_rename) {
                    selected = null
                    renaming = k.id
                }
                SheetAction(
                    Icons.Filled.Delete,
                    R.string.edit_delete,
                    enabled = k.usedBy == 0,
                    supporting = if (k.usedBy > 0) R.string.keychain_delete_in_use else null,
                ) {
                    selected = null
                    deleting = k.id
                }
            }
        }
    }

    keys.firstOrNull { it.id == renaming }?.let { k ->
        var text by rememberSaveable(k.id) { mutableStateOf(k.label) }
        AlertDialog(
            onDismissRequest = { renaming = null },
            title = { Text(stringResource(R.string.keychain_rename)) },
            text = {
                OutlinedTextField(value = text, onValueChange = { text = it }, singleLine = true, modifier = Modifier.fillMaxWidth())
            },
            confirmButton = {
                TextButton(onClick = {
                    renaming = null
                    vm.rename(k.id, text)
                }) { Text(stringResource(R.string.edit_save)) }
            },
            dismissButton = { TextButton(onClick = { renaming = null }) { Text(stringResource(R.string.cancel)) } },
        )
    }

    keys.firstOrNull { it.id == deleting }?.let { k ->
        AlertDialog(
            onDismissRequest = { deleting = null },
            text = { Text(stringResource(R.string.keychain_delete_confirm, k.title)) },
            confirmButton = {
                TextButton(onClick = {
                    deleting = null
                    vm.delete(k.id)
                }) { Text(stringResource(R.string.edit_delete), color = MaterialTheme.colorScheme.error) }
            },
            dismissButton = { TextButton(onClick = { deleting = null }) { Text(stringResource(R.string.cancel)) } },
        )
    }
}

@Composable
private fun ItemList(
    empty: Boolean,
    emptyTitle: Int,
    emptyHint: Int,
    content: androidx.compose.foundation.lazy.LazyListScope.() -> Unit,
) {
    LazyColumn(contentPadding = PaddingValues(top = 8.dp, bottom = 96.dp), modifier = Modifier.fillMaxSize()) {
        if (empty) {
            item(key = "empty", contentType = "empty") {
                Column(
                    horizontalAlignment = Alignment.CenterHorizontally,
                    modifier = Modifier.fillMaxWidth().padding(top = 96.dp, start = 32.dp, end = 32.dp),
                ) {
                    Text(stringResource(emptyTitle), style = MaterialTheme.typography.titleLarge)
                    Spacer(Modifier.height(8.dp))
                    Text(
                        stringResource(emptyHint),
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        }
        content()
    }
}

@Composable
private fun Badge(icon: ImageVector) {
    Box(
        contentAlignment = Alignment.Center,
        modifier = Modifier
            .size(40.dp)
            .clip(RoundedCornerShape(12.dp))
            .background(MaterialTheme.colorScheme.secondaryContainer),
    ) {
        Icon(icon, contentDescription = null, tint = MaterialTheme.colorScheme.onSecondaryContainer)
    }
}

@Composable
private fun KeyRow(k: KeySummary, onClick: () -> Unit, modifier: Modifier = Modifier) {
    val notes = buildList {
        if (k.elsewhere) add(stringResource(R.string.keychain_elsewhere))
        if (k.hasPassphrase) add(stringResource(R.string.keychain_passphrase_saved))
        if (k.usedBy > 0) add(pluralStringResource(R.plurals.keychain_used_by, k.usedBy, k.usedBy))
    }
    ListItem(
        leadingContent = { Badge(Icons.Filled.Lock) },
        headlineContent = { Text(k.title, maxLines = 1, overflow = TextOverflow.Ellipsis) },
        supportingContent = {
            Column {
                Text(
                    listOfNotNull(k.typeText.ifBlank { null }, k.fingerprint?.removePrefix("SHA256:")?.take(16)).joinToString(" · "),
                    fontFamily = FontFamily.Monospace,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                if (notes.isNotEmpty()) Text(notes.joinToString(" · "), style = MaterialTheme.typography.labelMedium)
            }
        },
        colors = ListItemDefaults.colors(),
        modifier = modifier
            .clickable(onClick = onClick)
            .alpha(if (k.usable) 1f else 0.6f),
    )
}

@Composable
private fun IdentityRow(i: IdentitySummary, keyLabel: String?, onClick: () -> Unit, modifier: Modifier = Modifier) {
    val method = stringResource(
        when (i.method) {
            "key" -> R.string.keychain_method_key
            "certificate" -> R.string.keychain_method_certificate
            else -> R.string.keychain_method_password
        },
    )
    val notes = buildList {
        if (i.passwordElsewhere) add(stringResource(R.string.keychain_elsewhere))
        if (i.usedBy > 0) add(pluralStringResource(R.plurals.keychain_used_by, i.usedBy, i.usedBy))
    }
    ListItem(
        leadingContent = { Badge(Icons.Filled.Person) },
        headlineContent = { Text(i.title, maxLines = 1, overflow = TextOverflow.Ellipsis) },
        supportingContent = {
            Column {
                Text(
                    listOfNotNull(i.username.ifBlank { null }, method, keyLabel).joinToString(" · "),
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                if (notes.isNotEmpty()) Text(notes.joinToString(" · "), style = MaterialTheme.typography.labelMedium)
            }
        },
        modifier = modifier.clickable(onClick = onClick),
    )
}

@Composable
private fun SheetAction(
    icon: ImageVector,
    label: Int,
    enabled: Boolean = true,
    supporting: Int? = null,
    onClick: () -> Unit,
) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .fillMaxWidth()
            .clickable(enabled = enabled, onClick = onClick)
            .alpha(if (enabled) 1f else 0.5f)
            .padding(horizontal = 24.dp, vertical = 14.dp),
    ) {
        Icon(icon, contentDescription = null)
        Spacer(Modifier.width(20.dp))
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(stringResource(label), style = MaterialTheme.typography.bodyLarge)
            if (supporting != null) {
                Text(
                    stringResource(supporting),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}
