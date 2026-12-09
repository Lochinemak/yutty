package xyz.n631023.yutty.ui.hosts

import androidx.compose.animation.scaleOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.fadeIn
import androidx.compose.animation.AnimatedVisibility
import kotlinx.coroutines.flow.update
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.ui.draw.rotate
import androidx.compose.animation.core.animateFloatAsState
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
    val sections: List<HostSection> = emptyList(),
    /** A search is on: every matching group is shown open. */
    val searching: Boolean = false,
    /** Groups the user opened; the rest start folded. */
    val expanded: Set<String> = emptySet(),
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

    /** Opened groups; kept while the app runs, so returning from a session keeps them. */
    private val expanded = MutableStateFlow<Set<String>>(emptySet())

    fun toggle(group: String) = expanded.update { if (group in it) it - group else it + group }

    val state: StateFlow<HostListState> = combine(graph.hosts.hosts, query, expanded) { hosts, q, open ->
        val needle = q.trim()
        val matching = if (needle.isEmpty()) {
            hosts
        } else {
            hosts.filter {
                it.title.contains(needle, true) || it.hostname.contains(needle, true) ||
                    it.username.contains(needle, true) || it.group.orEmpty().contains(needle, true)
            }
        }
        val sections = matching
            .groupBy { it.group }
            .toSortedMap(nullsLast(String.CASE_INSENSITIVE_ORDER))
            .map { (g, list) -> HostSection(g, list.sortedBy { it.title.lowercase() }) }
        HostListState(loaded = true, total = hosts.size, sections = sections, searching = needle.isNotEmpty(), expanded = open)
    }.flowOn(Dispatchers.Default)
        .stateIn(viewModelScope, SharingStarted.WhileSubscribed(5_000), HostListState())

    val sessions = graph.sessions.sessions

    fun connect(host: HostSummary): String = graph.sessions.open(host).id

    fun openFiles(host: HostSummary): String = graph.sessions.openFiles(host).id
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun HostListScreen(
    graph: AppGraph,
    onOpenSession: (String) -> Unit,
    onOpenFiles: (String) -> Unit,
    onEdit: (String?) -> Unit,
    onSettings: () -> Unit,
    onKeychain: () -> Unit,
    onSyncSettings: () -> Unit,
    onForwarding: () -> Unit,
    vm: HostListViewModel = viewModel { HostListViewModel(graph) },
) {
    val state by vm.state.collectAsStateWithLifecycle()
    val query by vm.query.collectAsStateWithLifecycle()
    val sessions by vm.sessions.collectAsStateWithLifecycle()
    val snackbar = remember { SnackbarHostState() }
    val scope = rememberCoroutineScope()
    val listState = rememberLazyListState()
    val scroll = TopAppBarDefaults.enterAlwaysScrollBehavior()
    val context = LocalContext.current
    val notifications = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {}
    val unsupportedText = stringResource(R.string.hosts_unsupported)
    val syncState by vm.sync.collectAsStateWithLifecycle()
    val pullState = rememberPullToRefreshState()
    var pulling by remember { mutableStateOf(false) }
    val resources = LocalResources.current

    val connect: (HostSummary) -> Unit = { host ->
        if (!host.supported) {
            scope.launch { snackbar.showSnackbar(unsupportedText.format(host.protocol)) }
        } else {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
                ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) !=
                PackageManager.PERMISSION_GRANTED
            ) {
                notifications.launch(Manifest.permission.POST_NOTIFICATIONS)
            }
            onOpenSession(vm.connect(host))
        }
    }
    val openFiles: (HostSummary) -> Unit = { host ->
        if (!host.supported) {
            scope.launch { snackbar.showSnackbar(unsupportedText.format(host.protocol)) }
        } else {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
                ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) !=
                PackageManager.PERMISSION_GRANTED
            ) {
                notifications.launch(Manifest.permission.POST_NOTIFICATIONS)
            }
            onOpenFiles(vm.openFiles(host))
        }
    }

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
                val grouped = state.sections.any { it.title != null }
                state.sections.forEach { section ->
                    val group = section.title
                    // Hosts outside any group are always shown; a group opens on tap.
                    val open = group == null || state.searching || group in state.expanded
                    if (group != null) {
                        item(key = "g:$group", contentType = "group") {
                            GroupRow(
                                name = group,
                                count = section.hosts.size,
                                open = open,
                                enabled = !state.searching,
                                onClick = { vm.toggle(group) },
                                modifier = Modifier.animateItem(),
                            )
                        }
                    } else if (grouped) {
                        item(key = "g:", contentType = "header") {
                            Text(
                                text = stringResource(R.string.hosts_ungrouped),
                                style = MaterialTheme.typography.labelLarge,
                                color = MaterialTheme.colorScheme.primary,
                                modifier = Modifier
                                    .animateItem()
                                    .padding(start = 20.dp, end = 20.dp, top = 16.dp, bottom = 4.dp),
                            )
                        }
                    }
                    if (!open) return@forEach
                    items(section.hosts, key = { it.id }, contentType = { "host" }) { host ->
                        HostRow(
                            host = host,
                            onClick = { connect(host) },
                            onFiles = { openFiles(host) },
                            onEdit = { onEdit(host.id) },
                            modifier = Modifier.animateItem(),
                        )
                    }
                }
            }
        }
    }
}

/** A folded or open group: its name, how many hosts it has, and a chevron. */
@Composable
private fun GroupRow(name: String, count: Int, open: Boolean, enabled: Boolean, onClick: () -> Unit, modifier: Modifier = Modifier) {
    val turn by animateFloatAsState(if (open) 90f else 0f, MaterialTheme.motionScheme.fastSpatialSpec(), label = "chevron")
    Surface(
        onClick = onClick,
        enabled = enabled,
        shape = RoundedCornerShape(16.dp),
        color = MaterialTheme.colorScheme.surfaceContainerLow,
        modifier = modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 4.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp)) {
            Box(
                contentAlignment = Alignment.Center,
                modifier = Modifier
                    .size(40.dp)
                    .clip(RoundedCornerShape(12.dp))
                    .background(MaterialTheme.colorScheme.primaryContainer),
            ) {
                Icon(FileIcons.Folder, contentDescription = null, tint = MaterialTheme.colorScheme.onPrimaryContainer, modifier = Modifier.size(22.dp))
            }
            Column(Modifier.weight(1f).padding(horizontal = 14.dp)) {
                Text(name, style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text(
                    pluralStringResource(R.plurals.hosts_group_count, count, count),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            if (enabled) {
                Icon(
                    Icons.AutoMirrored.Filled.KeyboardArrowRight,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.rotate(turn),
                )
            }
        }
    }
}

@Composable
private fun HostRow(host: HostSummary, onClick: () -> Unit, onFiles: () -> Unit, onEdit: () -> Unit, modifier: Modifier = Modifier) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = modifier
            .fillMaxWidth()
            .clickable(onClick = onClick)
            .alpha(if (host.supported) 1f else 0.5f)
            .padding(start = 16.dp, end = 4.dp, top = 10.dp, bottom = 10.dp),
    ) {
        Avatar(host.title, host.id, Modifier.sharedHostElement("avatar-${host.id}"))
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
        IconButton(onClick = onEdit) {
            Icon(Icons.Filled.Edit, contentDescription = stringResource(R.string.edit_title))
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
