package xyz.n631023.yutty.ui.hosts

import xyz.n631023.yutty.data.GroupSummary
import androidx.compose.animation.Crossfade
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.animation.shrinkHorizontally
import androidx.compose.animation.expandHorizontally
import androidx.compose.animation.scaleOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.fadeIn
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import android.Manifest
import android.content.pm.PackageManager
import android.os.Build
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.animateColorAsState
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
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExtendedFloatingActionButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import androidx.lifecycle.ViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewModelScope
import androidx.lifecycle.viewmodel.compose.viewModel
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.flowOn
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.launch
import androidx.compose.material3.SnackbarResult
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.material3.pulltorefresh.PullToRefreshDefaults
import androidx.compose.material3.pulltorefresh.rememberPullToRefreshState
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalResources
import xyz.n631023.yutty.core.PullResult
import xyz.n631023.yutty.data.SyncOutcome
import xyz.n631023.yutty.ui.sync.SyncMessage
import xyz.n631023.yutty.ui.sync.messageFor
import xyz.n631023.yutty.ui.sync.syncMessage
import xyz.n631023.yutty.AppGraph
import xyz.n631023.yutty.R
import xyz.n631023.yutty.data.HostSummary
import xyz.n631023.yutty.session.SessionState
import xyz.n631023.yutty.session.TerminalSession
import xyz.n631023.yutty.ui.common.routeText
import xyz.n631023.yutty.ui.common.sharedHostElement
import xyz.n631023.yutty.ui.files.FileIcons

@Immutable
data class HostSection(val title: String?, val hosts: List<HostSummary>)

@Immutable
data class HostListState(
    val loaded: Boolean = false,
    val total: Int = 0,
    /** Top-level groups; each opens its own page. */
    val groups: List<GroupSummary> = emptyList(),
    /** Hosts outside any group. */
    val ungrouped: List<HostSummary> = emptyList(),
    /** A search is on: matches from every group, by group path. */
    val searching: Boolean = false,
    val results: List<HostSection> = emptyList(),
)

class HostListViewModel(private val graph: AppGraph) : ViewModel() {
    val sync = graph.sync.state

    /** Pull-to-refresh: a message to show, or `null` when there is nothing to say. */
    suspend fun pull(): SyncMessage.Res? {
        if (!graph.sync.state.value.configured) return SyncMessage.Res(R.string.sync_not_set_up)
        return runCatching { graph.sync.sync() }.fold(
            { r ->
                when (r) {
                    is SyncOutcome.Done -> when (r.result) {
                        is PullResult.Merged, PullResult.Unchanged -> null
                        else -> messageFor(r.result)
                    }
                    is SyncOutcome.NeedsConfirmation -> null
                }
            },
            { it.syncMessage() },
        )
    }

    val query = MutableStateFlow("")

    val state: StateFlow<HostListState> = combine(graph.hosts.hosts, graph.vaultData.groups, query) { hosts, groups, q ->
        val needle = q.trim()
        if (needle.isEmpty()) {
            return@combine HostListState(
                loaded = true,
                total = hosts.size,
                groups = groups.filter { it.parent == null }.sortedBy { it.name.lowercase() },
                ungrouped = hosts.filter { it.group == null }.sortedBy { it.title.lowercase() },
            )
        }
        val results = hosts
            .filter {
                it.title.contains(needle, true) || it.hostname.contains(needle, true) ||
                    it.username.contains(needle, true) || it.group.orEmpty().contains(needle, true)
            }
            .groupBy { it.group }
            .toSortedMap(nullsLast(String.CASE_INSENSITIVE_ORDER))
            .map { (g, list) -> HostSection(g, list.sortedBy { it.title.lowercase() }) }
        HostListState(loaded = true, total = hosts.size, searching = true, results = results)
    }.flowOn(Dispatchers.Default)
        .stateIn(viewModelScope, SharingStarted.WhileSubscribed(5_000), HostListState())

    val sessions = graph.sessions.sessions
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun HostListScreen(
    graph: AppGraph,
    onOpenSession: (String) -> Unit,
    onOpenFiles: (String) -> Unit,
    onEdit: (String?) -> Unit,
    onOpenGroup: (String) -> Unit,
    onEditGroup: (String) -> Unit,
    onSettings: () -> Unit,
    onKeychain: () -> Unit,
    onSyncSettings: () -> Unit,
    onForwarding: () -> Unit,
    vm: HostListViewModel = viewModel { HostListViewModel(graph) },
) {
    val state by vm.state.collectAsStateWithLifecycle()
    val query by vm.query.collectAsStateWithLifecycle()
    // The one host whose edit button is showing, if any.
    var revealedHost by rememberSaveable { mutableStateOf<String?>(null) }
    val sessions by vm.sessions.collectAsStateWithLifecycle()
    val snackbar = remember { SnackbarHostState() }
    val scope = rememberCoroutineScope()
    val listState = rememberLazyListState()
    val scroll = TopAppBarDefaults.enterAlwaysScrollBehavior()
    val syncState by vm.sync.collectAsStateWithLifecycle()
    val pullState = rememberPullToRefreshState()
    var pulling by remember { mutableStateOf(false) }
    val resources = LocalResources.current

    val actions = rememberHostActions(graph, snackbar, onOpenSession, onOpenFiles)
    // The one group whose edit button is showing, if any.
    var revealedGroup by rememberSaveable { mutableStateOf<String?>(null) }

    Scaffold(
        modifier = Modifier.nestedScroll(scroll.nestedScrollConnection),
        topBar = {
            TopAppBar(
                title = { Text(stringResource(R.string.hosts_title)) },
                actions = {
                    IconButton(onClick = onForwarding) {
                        Icon(FileIcons.Forwarding, contentDescription = stringResource(R.string.forwarding_title))
                    }
                    IconButton(onClick = onKeychain) {
                        Icon(Icons.Filled.Lock, contentDescription = stringResource(R.string.keychain_title))
                    }
                    IconButton(onClick = onSettings) {
                        Icon(Icons.Filled.Settings, contentDescription = stringResource(R.string.settings_title))
                    }
                },
                scrollBehavior = scroll,
            )
        },
        floatingActionButton = {
            ExtendedFloatingActionButton(
                onClick = { onEdit(null) },
                icon = { Icon(Icons.Filled.Add, contentDescription = null) },
                text = { Text(stringResource(R.string.hosts_add)) },
                expanded = !listState.isScrollInProgress,
            )
        },
        snackbarHost = { SnackbarHost(snackbar) },
    ) { padding ->
        PullToRefreshBox(
            isRefreshing = syncState.running && pulling,
            onRefresh = {
                pulling = true
                scope.launch {
                    val msg = vm.pull()
                    pulling = false
                    when {
                        msg == null -> {}
                        msg.id == R.string.sync_not_set_up -> {
                            val r = snackbar.showSnackbar(resources.getString(msg.id), actionLabel = resources.getString(R.string.sync_set_up))
                            if (r == SnackbarResult.ActionPerformed) onSyncSettings()
                        }
                        else -> snackbar.showSnackbar(resources.getString(msg.id, msg.arg.orEmpty()))
                    }
                }
            },
            state = pullState,
            indicator = {
                PullToRefreshDefaults.Indicator(
                    state = pullState,
                    isRefreshing = syncState.running && pulling,
                    modifier = Modifier.align(Alignment.TopCenter).padding(top = padding.calculateTopPadding()),
                )
            },
            modifier = Modifier.fillMaxSize(),
        ) {
            LazyColumn(
                state = listState,
                contentPadding = PaddingValues(
                    top = padding.calculateTopPadding(),
                    bottom = padding.calculateBottomPadding() + 88.dp,
                ),
                modifier = Modifier.fillMaxSize(),
            ) {
                item(key = "search", contentType = "search") {
                    OutlinedTextField(
                        value = query,
                        onValueChange = { vm.query.value = it },
                        placeholder = { Text(stringResource(R.string.hosts_search)) },
                        leadingIcon = { Icon(Icons.Filled.Search, contentDescription = null) },
                        trailingIcon = {
                            AnimatedVisibility(query.isNotEmpty(), enter = fadeIn() + scaleIn(), exit = fadeOut() + scaleOut()) {
                                IconButton(onClick = { vm.query.value = "" }) {
                                    Icon(Icons.Filled.Close, contentDescription = stringResource(R.string.hosts_search_clear))
                                }
                            }
                        },
                        singleLine = true,
                        shape = RoundedCornerShape(28.dp),
                        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp),
                    )
                }
                if (sessions.isNotEmpty()) {
                    item(key = "sessions", contentType = "sessions") {
                        SessionStrip(sessions, onOpen = onOpenSession)
                    }
                }
                if (state.loaded && state.total == 0) {
                    item(key = "empty", contentType = "empty") { EmptyHosts() }
                }
                if (!state.searching) {
                    items(state.groups, key = { "g:${it.path}" }, contentType = { "group" }) { g ->
                        GroupRow(
                            group = g,
                            revealed = revealedGroup == g.path,
                            onReveal = { revealedGroup = if (revealedGroup == g.path) null else g.path },
                            onOpen = { onOpenGroup(g.path) },
                            onEdit = { onEditGroup(g.path) },
                            modifier = Modifier.animateItem(),
                        )
                    }
                    if (state.groups.isNotEmpty() && state.ungrouped.isNotEmpty()) {
                        item(key = "ungrouped", contentType = "header") { SectionLabel(stringResource(R.string.hosts_ungrouped), Modifier.animateItem()) }
                    }
                    items(state.ungrouped, key = { it.id }, contentType = { "host" }) { host ->
                        HostRow(
                            host = host,
                            revealed = revealedHost == host.id,
                            onReveal = { revealedHost = if (revealedHost == host.id) null else host.id },
                            onClick = { actions.connect(host) },
                            onFiles = { actions.openFiles(host) },
                            onEdit = { onEdit(host.id) },
                            modifier = Modifier.animateItem(),
                        )
                    }
                }
                if (state.searching) {
                    state.results.forEach { section ->
                        item(key = "r:${section.title}", contentType = "header") {
                            SectionLabel(section.title ?: stringResource(R.string.hosts_ungrouped), Modifier.animateItem())
                        }
                        items(section.hosts, key = { it.id }, contentType = { "host" }) { host ->
                            HostRow(
                                host = host,
                                revealed = revealedHost == host.id,
                                onReveal = { revealedHost = if (revealedHost == host.id) null else host.id },
                                onClick = { actions.connect(host) },
                                onFiles = { actions.openFiles(host) },
                                onEdit = { onEdit(host.id) },
                                modifier = Modifier.animateItem(),
                            )
                        }
                    }
                }
            }
        }
    }
}

/** A small heading inside the list. */
@Composable
internal fun SectionLabel(text: String, modifier: Modifier = Modifier) {
    Text(
        text = text,
        style = MaterialTheme.typography.labelLarge,
        color = MaterialTheme.colorScheme.primary,
        modifier = modifier.padding(start = 20.dp, end = 20.dp, top = 16.dp, bottom = 4.dp),
    )
}

/**
 * A group: tapping it opens its page. Tapping its folder icon shows an edit
 * button in place of the chevron, as a host's avatar does.
 */
@Composable
internal fun GroupRow(
    group: GroupSummary,
    revealed: Boolean,
    onReveal: () -> Unit,
    onOpen: () -> Unit,
    onEdit: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Surface(
        onClick = onOpen,
        shape = RoundedCornerShape(16.dp),
        color = MaterialTheme.colorScheme.surfaceContainerLow,
        modifier = modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 4.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(start = 12.dp, end = 4.dp, top = 6.dp, bottom = 6.dp)) {
            Box(
                contentAlignment = Alignment.Center,
                modifier = Modifier
                    .size(40.dp)
                    .clip(RoundedCornerShape(12.dp))
                    .background(MaterialTheme.colorScheme.primaryContainer)
                    .clickable(onClickLabel = stringResource(R.string.edit_title), onClick = onReveal),
            ) {
                Icon(FileIcons.Folder, contentDescription = null, tint = MaterialTheme.colorScheme.onPrimaryContainer, modifier = Modifier.size(22.dp))
            }
            Column(Modifier.weight(1f).padding(horizontal = 14.dp, vertical = 4.dp)) {
                Text(group.name, style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text(
                    pluralStringResource(R.plurals.hosts_group_count, group.totalHosts, group.totalHosts),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            Crossfade(revealed, label = "group-action") { shown ->
                if (shown) {
                    IconButton(onClick = onEdit) {
                        Icon(Icons.Filled.Edit, contentDescription = stringResource(R.string.group_edit_title))
                    }
                } else {
                    Box(Modifier.size(48.dp), contentAlignment = Alignment.Center) {
                        Icon(
                            Icons.AutoMirrored.Filled.KeyboardArrowRight,
                            contentDescription = null,
                            tint = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
            }
        }
    }
}

/**
 * One host. Its edit button stays hidden until the avatar is tapped, so the
 * list shows names, not a column of pencils; [revealed] says it is shown.
 */
@Composable
internal fun HostRow(
    host: HostSummary,
    revealed: Boolean,
    onReveal: () -> Unit,
    onClick: () -> Unit,
    onFiles: () -> Unit,
    onEdit: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = modifier
            .fillMaxWidth()
            .clickable(onClick = onClick)
            .alpha(if (host.supported) 1f else 0.5f)
            .padding(start = 16.dp, end = 4.dp, top = 10.dp, bottom = 10.dp),
    ) {
        Avatar(
            host.title,
            host.id,
            Modifier
                .sharedHostElement("avatar-${host.id}")
                .clip(RoundedCornerShape(13.dp))
                .clickable(onClickLabel = stringResource(R.string.edit_title), onClick = onReveal),
        )
        Spacer(Modifier.width(14.dp))
        Column(Modifier.weight(1f)) {
            Text(
                host.title,
                style = MaterialTheme.typography.titleMedium,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.sharedHostElement("title-${host.id}"),
            )
            Text(
                if (host.supported) host.address else "${host.protocol} · ${host.address}",
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            routeText(host)?.let {
                Text(
                    it,
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.primary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        if (host.supported) {
            IconButton(onClick = onFiles) {
                Icon(FileIcons.Folder, contentDescription = stringResource(R.string.files_title))
            }
        }
        AnimatedVisibility(
            revealed,
            enter = fadeIn() + expandHorizontally(expandFrom = Alignment.Start),
            exit = fadeOut() + shrinkHorizontally(shrinkTowards = Alignment.Start),
        ) {
            IconButton(onClick = onEdit) {
                Icon(Icons.Filled.Edit, contentDescription = stringResource(R.string.edit_title))
            }
        }
    }
}

private val avatarColors = listOf(
    Color(0xFF5B7FFF), Color(0xFF2EB67D), Color(0xFFE0A100), Color(0xFFE5484D),
    Color(0xFF8E4EC6), Color(0xFF12A5B8), Color(0xFFD9468F), Color(0xFF6E7B8B),
)

@Composable
fun Avatar(title: String, seed: String, modifier: Modifier = Modifier, size: Int = 44) {
    val color = avatarColors[(seed.hashCode() and Int.MAX_VALUE) % avatarColors.size]
    Box(
        contentAlignment = Alignment.Center,
        modifier = modifier
            .size(size.dp)
            .clip(RoundedCornerShape((size * 0.3f).dp))
            .background(color),
    ) {
        Text(
            title.trim().take(1).uppercase().ifEmpty { "?" },
            color = Color.White,
            fontWeight = FontWeight.SemiBold,
            style = MaterialTheme.typography.titleMedium,
        )
    }
}

@Composable
private fun SessionStrip(sessions: List<TerminalSession>, onOpen: (String) -> Unit) {
    Column(Modifier.padding(top = 8.dp)) {
        Text(
            stringResource(R.string.sessions_title),
            style = MaterialTheme.typography.labelLarge,
            color = MaterialTheme.colorScheme.primary,
            modifier = Modifier.padding(horizontal = 20.dp, vertical = 4.dp),
        )
        LazyRow(
            contentPadding = PaddingValues(horizontal = 16.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            items(sessions, key = { it.id }) { s -> SessionChip(s, onClick = { onOpen(s.id) }, Modifier.animateItem()) }
        }
    }
}

@Composable
private fun SessionChip(session: TerminalSession, onClick: () -> Unit, modifier: Modifier = Modifier) {
    val state by session.state.collectAsStateWithLifecycle()
    val dot by animateColorAsState(
        when (state) {
            is SessionState.Connected -> Color(0xFF2EB67D)
            is SessionState.Connecting -> Color(0xFFE0A100)
            is SessionState.Ended -> Color(0xFF8A8F98)
        },
        label = "session-dot",
    )
    Surface(
        onClick = onClick,
        shape = RoundedCornerShape(14.dp),
        color = MaterialTheme.colorScheme.secondaryContainer,
        modifier = modifier,
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
        ) {
            Box(Modifier.size(8.dp).clip(CircleShape).background(dot))
            Spacer(Modifier.width(8.dp))
            Text(session.host.title, style = MaterialTheme.typography.labelLarge, maxLines = 1)
        }
    }
}

@Composable
private fun EmptyHosts() {
    Column(
        horizontalAlignment = Alignment.CenterHorizontally,
        modifier = Modifier.fillMaxWidth().padding(top = 96.dp, start = 32.dp, end = 32.dp),
    ) {
        Text(stringResource(R.string.hosts_empty), style = MaterialTheme.typography.titleLarge)
        Spacer(Modifier.height(8.dp))
        Text(
            stringResource(R.string.hosts_empty_hint),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}
