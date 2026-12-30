package xyz.n631023.yutty.ui.hosts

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
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import xyz.n631023.yutty.AppGraph
import xyz.n631023.yutty.R
import xyz.n631023.yutty.core.GroupDefaultsRecord

/**
 * One group's page: its subgroups, then the hosts placed directly in it.
 * Leaves by itself if the group disappears (renamed here or by a sync).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun GroupScreen(
    graph: AppGraph,
    path: String,
    onBack: () -> Unit,
    onOpenGroup: (String) -> Unit,
    onEditGroup: (String) -> Unit,
    onEditHost: (String) -> Unit,
    onOpenSession: (String) -> Unit,
    onOpenFiles: (String) -> Unit,
) {
    val groups by graph.vaultData.groups.collectAsStateWithLifecycle()
    val hosts by graph.hosts.hosts.collectAsStateWithLifecycle()
    val identities by graph.keychain.identities.collectAsStateWithLifecycle()
    val group = groups.firstOrNull { it.path == path }
    val subgroups = remember(groups, path) { groups.filter { it.parent == path }.sortedBy { it.name.lowercase() } }
    val members = remember(hosts, path) { hosts.filter { it.group == path }.sortedBy { it.title.lowercase() } }
    var defaults by remember(path) { mutableStateOf<GroupDefaultsRecord?>(null) }
    var revealedHost by rememberSaveable { mutableStateOf<String?>(null) }
    var revealedGroup by rememberSaveable { mutableStateOf<String?>(null) }
    val snackbar = remember { SnackbarHostState() }
    val actions = rememberHostActions(graph, snackbar, onOpenSession, onOpenFiles)
    val scroll = TopAppBarDefaults.pinnedScrollBehavior()

    LaunchedEffect(path, groups, hosts) {
        defaults = runCatching { graph.vaultData.groupDefaults(path) }.getOrNull()
    }

    LaunchedEffect(groups.isNotEmpty(), group == null) {
        if (groups.isNotEmpty() && group == null) onBack()
    }

    Scaffold(
        modifier = Modifier.nestedScroll(scroll.nestedScrollConnection),
        topBar = {
            TopAppBar(
                title = {
                    Column {
                        Text(group?.name ?: path.substringAfterLast('/'), maxLines = 1, overflow = TextOverflow.Ellipsis)
                        group?.parent?.let {
                            Text(
                                it,
                                style = MaterialTheme.typography.labelMedium,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                },
                navigationIcon = {
                    IconButton(onClick = onBack) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = stringResource(R.string.back))
                    }
                },
                actions = {
                    IconButton(onClick = { onEditGroup(path) }) {
                        Icon(Icons.Filled.Edit, contentDescription = stringResource(R.string.group_edit_title))
                    }
                },
                scrollBehavior = scroll,
            )
        },
        snackbarHost = { SnackbarHost(snackbar) },
    ) { padding ->
        val summary = defaults?.let { d ->
            val directLabel = stringResource(R.string.group_defaults_direct_proxy)
            val idLabel = d.identityId?.let { id -> identities.firstOrNull { it.id == id }?.label ?: id }
            buildList {
                idLabel?.let { add(it) }
                if (idLabel == null) d.username?.let { add(it) }
                d.port?.let { add(":$it") }
                if (d.directProxy) add(directLabel) else d.proxy?.let { add(it) }
                d.startupCommand?.let { add(it) }
            }
        }.orEmpty()
        LazyColumn(contentPadding = PaddingValues(top = padding.calculateTopPadding(), bottom = 24.dp), modifier = Modifier.fillMaxSize()) {
            if (summary.isNotEmpty()) {
                item(key = "defaults", contentType = "defaults") {
                    Card(
                        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainerLow),
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 16.dp, vertical = 8.dp)
                            .clickable { onEditGroup(path) },
                    ) {
                        Column(
                            verticalArrangement = Arrangement.spacedBy(4.dp),
                            modifier = Modifier.padding(horizontal = 16.dp, vertical = 12.dp),
                        ) {
                            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                                Text(
                                    stringResource(R.string.group_defaults_title),
                                    style = MaterialTheme.typography.labelLarge,
                                    color = MaterialTheme.colorScheme.primary,
                                )
                            }
                            Text(
                                summary.joinToString(" · "),
                                style = MaterialTheme.typography.bodyMedium,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 2,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                }
            }
            items(subgroups, key = { "g:${it.path}" }, contentType = { "group" }) { g ->
                GroupRow(
                    group = g,
                    revealed = revealedGroup == g.path,
                    onReveal = { revealedGroup = if (revealedGroup == g.path) null else g.path },
                    onOpen = { onOpenGroup(g.path) },
                    onEdit = { onEditGroup(g.path) },
                    modifier = Modifier.animateItem(),
                )
            }
            if (subgroups.isNotEmpty() && members.isNotEmpty()) {
                item(key = "hosts", contentType = "header") { SectionLabel(stringResource(R.string.group_hosts), Modifier.animateItem()) }
            }
            items(members, key = { it.id }, contentType = { "host" }) { host ->
                HostRow(
                    host = host,
                    revealed = revealedHost == host.id,
                    onReveal = { revealedHost = if (revealedHost == host.id) null else host.id },
                    onClick = { actions.connect(host) },
                    onFiles = { actions.openFiles(host) },
                    onEdit = { onEditHost(host.id) },
                    modifier = Modifier.animateItem(),
                )
            }
            if (group != null && subgroups.isEmpty() && members.isEmpty()) {
                item(key = "empty", contentType = "empty") {
                    Text(
                        stringResource(R.string.group_empty),
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        textAlign = TextAlign.Center,
                        modifier = Modifier.fillMaxWidth().padding(32.dp),
                    )
                }
            }
        }
    }
}
