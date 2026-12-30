package xyz.n631023.yutty.ui.home

import androidx.compose.animation.animateColorAsState
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Search
import androidx.compose.material3.CenterAlignedTopAppBar
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.flow.StateFlow
import xyz.n631023.yutty.AppGraph
import xyz.n631023.yutty.R
import xyz.n631023.yutty.core.HostIcon
import xyz.n631023.yutty.data.HostSummary
import xyz.n631023.yutty.data.LocalTerminal
import xyz.n631023.yutty.data.QuickTarget
import xyz.n631023.yutty.data.sshCommand
import xyz.n631023.yutty.session.SessionState
import xyz.n631023.yutty.ui.common.endText
import xyz.n631023.yutty.ui.common.stageText
import xyz.n631023.yutty.ui.files.FileIcons
import xyz.n631023.yutty.ui.hosts.HostAvatar
import xyz.n631023.yutty.ui.hosts.HostIcons
import xyz.n631023.yutty.ui.hosts.rememberHostActions

/**
 * Starting points for a connection: a server typed in by hand, recent
 * connections, what is open now, and other ways in (a shell on the phone,
 * file transfer).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ConnectionsScreen(graph: AppGraph, onOpenTerminal: (String) -> Unit, onOpenFiles: (String) -> Unit) {
    val terminals by graph.sessions.sessions.collectAsStateWithLifecycle()
    val files by graph.sessions.files.collectAsStateWithLifecycle()
    val hosts by graph.hosts.hosts.collectAsStateWithLifecycle()
    val recentIds by graph.recents.ids.collectAsStateWithLifecycle()
    val snackbar = remember { SnackbarHostState() }
    val actions = rememberHostActions(graph, snackbar, onOpenTerminal, onOpenFiles)
    val focus = LocalFocusManager.current
    var query by rememberSaveable { mutableStateOf("") }
    var pickingSftp by rememberSaveable { mutableStateOf(false) }

    val byId = remember(hosts) { hosts.associateBy { it.id } }
    // Live icons: detection may update a host after it was opened.
    val icons = remember(hosts) { hosts.associate { it.id to it.icon } }
    val target = remember(query) { QuickTarget.parse(query) }
    // A typed server that is already saved opens as that host, with its credentials.
    val saved = remember(target, hosts) {
        target?.let { t -> hosts.firstOrNull { it.hostname.equals(t.hostname, true) && it.port == t.port && it.username == t.username } }
    }
    val recents = remember(recentIds, byId) { recentIds.mapNotNull { byId[it] ?: QuickTarget.fromId(it)?.toHost() } }
    val localLabel = stringResource(R.string.connections_local)

    val connectTyped = {
        (saved ?: target?.toHost())?.let {
            focus.clearFocus()
            query = ""
            actions.connect(it)
        }
    }

    Scaffold(
        topBar = {
            CenterAlignedTopAppBar(title = { Text(stringResource(R.string.tab_connections), fontWeight = FontWeight.SemiBold) })
        },
        snackbarHost = { SnackbarHost(snackbar) },
    ) { padding ->
        LazyColumn(
            verticalArrangement = Arrangement.spacedBy(16.dp),
            contentPadding = PaddingValues(
                start = 16.dp,
                end = 16.dp,
                top = padding.calculateTopPadding() + 4.dp,
                bottom = padding.calculateBottomPadding() + 24.dp,
            ),
            modifier = Modifier.fillMaxSize(),
        ) {
            item(key = "quick") {
                QuickBar(query, onChange = { query = it }, canConnect = target != null, onConnect = { connectTyped() })
            }
            if (query.isNotBlank()) {
                val q = query.trim().lowercase()
                val matches = hosts.filter {
                    it.title.lowercase().contains(q) || it.hostname.lowercase().contains(q) || it.address.lowercase().contains(q) ||
                        it.hostname.equals(target?.hostname, true)
                }.sortedByDescending { it === saved }
                item(key = "results") {
                    Section {
                        target?.takeIf { saved == null }?.let { t ->
                            HostCard(t.toHost(), icons[t.id] ?: t.toHost().icon, subtitle = stringResource(R.string.connections_quick)) {
                                connectTyped()
                            }
                        }
                        matches.forEach { h ->
                            HostCard(h, h.icon, subtitle = h.sshCommand()) {
                                focus.clearFocus()
                                actions.connect(h)
                            }
                        }
                        if (target == null && matches.isEmpty()) {
                            Hint(
                                stringResource(
                                    if ('@' !in query && query.trim().startsWith("ssh ")) R.string.connections_need_user else R.string.connections_no_match,
                                ),
                            )
                        }
                    }
                }
                return@LazyColumn
            }
            if (terminals.isNotEmpty() || files.isNotEmpty()) {
                item(key = "open") {
                    Section(title = stringResource(R.string.connections_open)) {
                        terminals.forEach { s ->
                            OpenCard(
                                host = s.host,
                                icon = icons[s.host.id] ?: s.host.icon,
                                state = s.state,
                                onClick = { onOpenTerminal(s.id) },
                                onClose = { graph.sessions.close(s.id) },
                            )
                        }
                        files.forEach { s ->
                            OpenCard(
                                host = s.host,
                                icon = icons[s.host.id] ?: s.host.icon,
                                state = s.state,
                                badge = FileIcons.Folder,
                                onClick = { onOpenFiles(s.id) },
                                onClose = null,
                            )
                        }
                    }
                }
            }
            if (recents.isNotEmpty()) {
                item(key = "recent") {
                    Section(
                        title = stringResource(R.string.connections_recent),
                        subtitle = stringResource(R.string.connections_recent_hint),
                        action = {
                            TextButton(onClick = { graph.recents.clear() }) { Text(stringResource(R.string.connections_recent_clear)) }
                        },
                    ) {
                        recents.forEach { h ->
                            HostCard(h, icons[h.id] ?: h.icon, subtitle = h.sshCommand()) { actions.connect(h) }
                        }
                    }
                }
            }
            item(key = "ways") {
                Section(title = stringResource(R.string.connections_ways), subtitle = stringResource(R.string.connections_ways_hint)) {
                    WayCard(HostIcons.ui("square-terminal"), stringResource(R.string.connections_local), stringResource(R.string.connections_local_hint)) {
                        actions.connect(LocalTerminal.host(localLabel))
                    }
                    WayCard(FileIcons.Folder, stringResource(R.string.connections_sftp), stringResource(R.string.connections_sftp_hint)) {
                        pickingSftp = true
                    }
                }
            }
        }
    }

    if (pickingSftp) {
        HostPicker(
            hosts = hosts.filter { it.supported },
            onPick = {
                pickingSftp = false
                actions.openFiles(it)
            },
            onDismiss = { pickingSftp = false },
        )
    }
}

/** The search / quick-connect field, with its Connect button. */
@Composable
private fun QuickBar(query: String, onChange: (String) -> Unit, canConnect: Boolean, onConnect: () -> Unit) {
    Surface(shape = RoundedCornerShape(28.dp), color = MaterialTheme.colorScheme.surfaceContainerHigh) {
        Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(start = 20.dp, end = 8.dp)) {
            Icon(Icons.Filled.Search, contentDescription = null, tint = MaterialTheme.colorScheme.onSurfaceVariant)
            Spacer(Modifier.width(12.dp))
            Box(Modifier.weight(1f).padding(vertical = 18.dp)) {
                if (query.isEmpty()) {
                    Text(
                        stringResource(R.string.connections_search_hint),
                        style = MaterialTheme.typography.bodyLarge,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                BasicTextField(
                    value = query,
                    onValueChange = onChange,
                    singleLine = true,
                    textStyle = MaterialTheme.typography.bodyLarge.copy(color = MaterialTheme.colorScheme.onSurface),
                    cursorBrush = SolidColor(MaterialTheme.colorScheme.primary),
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, imeAction = ImeAction.Go, autoCorrectEnabled = false),
                    keyboardActions = KeyboardActions(onGo = { if (canConnect) onConnect() }),
                    modifier = Modifier.fillMaxWidth(),
                )
            }
            if (query.isNotEmpty()) {
                IconButton(onClick = { onChange("") }) {
                    Icon(Icons.Filled.Close, contentDescription = stringResource(R.string.hosts_search_clear))
                }
            }
            TextButton(onClick = onConnect, enabled = canConnect) {
                Text(stringResource(R.string.connections_connect), style = MaterialTheme.typography.titleMedium)
            }
        }
    }
}

/** A rounded group of cards, with an optional heading. */
@Composable
private fun Section(
    title: String? = null,
    subtitle: String? = null,
    action: (@Composable () -> Unit)? = null,
    content: @Composable () -> Unit,
) {
    Surface(shape = RoundedCornerShape(24.dp), color = MaterialTheme.colorScheme.surfaceContainerLow, modifier = Modifier.fillMaxWidth()) {
        Column(verticalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.padding(12.dp)) {
            if (title != null) {
                Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(start = 8.dp, top = 4.dp)) {
                    Text(title, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f))
                    action?.invoke()
                }
            }
            if (subtitle != null) {
                Text(
                    subtitle,
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(start = 8.dp, end = 8.dp, bottom = 4.dp),
                )
            }
            content()
        }
    }
}

@Composable
private fun Card(onClick: () -> Unit, content: @Composable RowScope.() -> Unit) {
    Surface(
        onClick = onClick,
        shape = RoundedCornerShape(18.dp),
        color = MaterialTheme.colorScheme.surface,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(horizontal = 12.dp, vertical = 12.dp)) {
            content()
        }
    }
}

@Composable
private fun Hint(text: String) {
    Text(
        text,
        style = MaterialTheme.typography.bodyMedium,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.padding(8.dp),
    )
}

@Composable
private fun HostCard(host: HostSummary, icon: HostIcon, subtitle: String, onClick: () -> Unit) {
    Card(onClick) {
        HostAvatar(icon, size = 44)
        Spacer(Modifier.width(14.dp))
        Column(Modifier.weight(1f)) {
            Text(host.title, style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text(
                subtitle,
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

@Composable
private fun WayCard(icon: ImageVector, title: String, subtitle: String, onClick: () -> Unit) {
    Card(onClick) {
        Box(
            contentAlignment = Alignment.Center,
            modifier = Modifier
                .size(44.dp)
                .clip(RoundedCornerShape(13.dp))
                .background(MaterialTheme.colorScheme.secondaryContainer),
        ) {
            Icon(icon, contentDescription = null, tint = MaterialTheme.colorScheme.onSecondaryContainer, modifier = Modifier.size(22.dp))
        }
        Spacer(Modifier.width(14.dp))
        Column(Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.titleMedium)
            Text(subtitle, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

/** An open terminal or file browser: state dot and text, and a close button for terminals. */
@Composable
private fun OpenCard(
    host: HostSummary,
    icon: HostIcon,
    state: StateFlow<SessionState>,
    onClick: () -> Unit,
    onClose: (() -> Unit)?,
    badge: ImageVector? = null,
) {
    val s by state.collectAsStateWithLifecycle()
    val dot by animateColorAsState(
        when (s) {
            is SessionState.Connected -> Color(0xFF2EB67D)
            is SessionState.Connecting, is SessionState.Reconnecting -> Color(0xFFE0A100)
            is SessionState.Ended -> Color(0xFF8A8F98)
        },
        label = "connection-dot",
    )
    Card(onClick) {
        Box(contentAlignment = Alignment.BottomEnd) {
            HostAvatar(icon, size = 44)
            Box(
                Modifier
                    .size(14.dp)
                    .clip(CircleShape)
                    .background(MaterialTheme.colorScheme.surface)
                    .padding(2.dp)
                    .clip(CircleShape)
                    .background(dot),
            )
        }
        Spacer(Modifier.width(14.dp))
        Column(Modifier.weight(1f)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (badge != null) {
                    Icon(badge, contentDescription = stringResource(R.string.files_title), modifier = Modifier.size(16.dp))
                    Spacer(Modifier.width(6.dp))
                }
                Text(host.title, style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            Text(
                when (val st = s) {
                    is SessionState.Connected -> stringResource(R.string.connections_connected)
                    is SessionState.Connecting -> stageText(st.stage)
                    is SessionState.Reconnecting -> stringResource(R.string.terminal_reconnecting, st.secondsLeft, st.attempt, st.of)
                    is SessionState.Ended -> endText(st)
                },
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        if (onClose != null) {
            IconButton(onClick = onClose) {
                Icon(Icons.Filled.Close, contentDescription = stringResource(R.string.connections_close))
            }
        }
    }
}

/** Saved hosts to open in the file browser. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun HostPicker(hosts: List<HostSummary>, onPick: (HostSummary) -> Unit, onDismiss: () -> Unit) {
    var query by rememberSaveable { mutableStateOf("") }
    val q = query.trim().lowercase()
    val shown = remember(hosts, q) {
        hosts.filter { q.isEmpty() || it.title.lowercase().contains(q) || it.address.lowercase().contains(q) }
    }
    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(Modifier.padding(horizontal = 16.dp)) {
            Text(stringResource(R.string.connections_sftp_pick), style = MaterialTheme.typography.titleMedium)
            if (hosts.size > 6) {
                OutlinedTextField(
                    value = query,
                    onValueChange = { query = it },
                    leadingIcon = { Icon(Icons.Filled.Search, contentDescription = null) },
                    placeholder = { Text(stringResource(R.string.hosts_search)) },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth().padding(top = 8.dp),
                )
            }
        }
        LazyColumn(Modifier.fillMaxWidth().heightIn(max = 520.dp).padding(top = 8.dp)) {
            items(shown, key = { it.id }) { h ->
                Surface(onClick = { onPick(h) }, color = Color.Transparent) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 10.dp),
                    ) {
                        HostAvatar(h.icon, size = 40)
                        Spacer(Modifier.width(14.dp))
                        Column(Modifier.weight(1f)) {
                            Text(h.title, style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            Text(
                                h.address,
                                style = MaterialTheme.typography.bodyMedium,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 1,
                            )
                        }
                    }
                }
            }
        }
    }
}
