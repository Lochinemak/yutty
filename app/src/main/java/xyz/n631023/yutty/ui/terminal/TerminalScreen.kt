package xyz.n631023.yutty.ui.terminal

import android.content.res.Configuration
import androidx.compose.animation.expandVertically
import androidx.compose.animation.shrinkVertically
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.scaleOut
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Close
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.runtime.setValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.material3.RadioButton
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.DropdownMenu
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import org.connectbot.terminal.Terminal
import xyz.n631023.yutty.data.HostSummary
import xyz.n631023.yutty.ui.common.endText
import xyz.n631023.yutty.ui.common.hopText
import xyz.n631023.yutty.ui.common.stageText
import xyz.n631023.yutty.AppGraph
import xyz.n631023.yutty.R
import xyz.n631023.yutty.core.ConnectStage
import xyz.n631023.yutty.session.EndReason
import xyz.n631023.yutty.session.SessionState
import xyz.n631023.yutty.session.TerminalSession
import xyz.n631023.yutty.ui.common.sharedHostElement
import xyz.n631023.yutty.ui.files.FileIcons
import xyz.n631023.yutty.ui.hosts.Avatar

private val TerminalBg = Color(0xFF0E0F12)
private val TerminalFg = Color(0xFFE6E6E6)

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun TerminalScreen(graph: AppGraph, initialSessionId: String, onExit: () -> Unit, onOpenFiles: (String) -> Unit) {
    val sessions by graph.sessions.sessions.collectAsStateWithLifecycle()
    val prefs by graph.settings.terminal.collectAsStateWithLifecycle()
    val modifiers = remember { StickyModifiers() }
    val snippets by graph.snippets.collectAsStateWithLifecycle()
    var showSnippets by rememberSaveable { mutableStateOf(false) }

    LaunchedEffect(sessions.isEmpty()) { if (sessions.isEmpty()) onExit() }
    if (sessions.isEmpty()) return

    val start = sessions.indexOfFirst { it.id == initialSessionId }.coerceAtLeast(0)
    val pager = rememberPagerState(initialPage = start) { sessions.size }
    val current = sessions.getOrNull(pager.currentPage) ?: sessions.last()

    // Arming Ctrl on one tab must not leak to the next.
    LaunchedEffect(pager) { snapshotFlow { pager.currentPage }.collect { modifiers.clearTransients() } }

    Column(
        Modifier
            .fillMaxSize()
            .background(TerminalBg)
            .statusBarsPadding()
            .imePadding(),
    ) {
        // Landscape with the keyboard up leaves a few rows at most: give
        // them all to the terminal.
        val landscape = LocalConfiguration.current.orientation == Configuration.ORIENTATION_LANDSCAPE
        AnimatedVisibility(
            visible = !(landscape && WindowInsets.isImeVisible),
            enter = expandVertically(MaterialTheme.motionScheme.fastSpatialSpec()),
            exit = shrinkVertically(MaterialTheme.motionScheme.fastSpatialSpec()),
        ) {
            TopBar(
                current,
                page = pager.currentPage,
                pages = sessions.size,
                onBack = onExit,
                onFiles = { onOpenFiles(graph.sessions.openFiles(current.host, terminal = current).id) },
                onSnippets = { showSnippets = true },
                onEncoding = { enc ->
                    current.setEncoding(enc)
                    graph.settings.rememberEncoding(current.host.id, enc)
                },
            ) {
                graph.sessions.close(current.id)
            }
        }
        HorizontalPager(
            state = pager,
            key = { sessions.getOrNull(it)?.id ?: it },
            beyondViewportPageCount = 0,
            modifier = Modifier.weight(1f).fillMaxWidth(),
        ) { page ->
            val session = sessions.getOrNull(page) ?: return@HorizontalPager
            SessionPage(
                session = session,
                fontSizeSp = prefs.fontSizeSp,
                modifiers = modifiers,
                active = page == pager.currentPage,
                onReconnect = {
                    graph.sessions.close(session.id)
                    graph.sessions.open(session.host)
                },
                onClose = { graph.sessions.close(session.id) },
            )
        }
        AccessoryKeyBar(current.emulator, modifiers, Modifier.navigationBarsPadding())
    }
    if (showSnippets) {
        SnippetSheet(
            snippets,
            onRun = { s ->
                showSnippets = false
                current.runSnippet(s)
            },
            onDismiss = { showSnippets = false },
        )
    }
}

@Composable
private fun TopBar(
    session: TerminalSession,
    page: Int,
    pages: Int,
    onBack: () -> Unit,
    onFiles: () -> Unit,
    onSnippets: () -> Unit,
    onEncoding: (String) -> Unit,
    onClose: () -> Unit,
) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier.fillMaxWidth().padding(horizontal = 4.dp, vertical = 2.dp),
    ) {
        IconButton(onClick = onBack) {
            Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = stringResource(R.string.back), tint = TerminalFg)
        }
        Avatar(session.host.title, session.host.id, Modifier.sharedHostElement("avatar-${session.host.id}"), size = 28)
        Spacer(Modifier.width(10.dp))
        Column(Modifier.weight(1f)) {
            Text(
                session.host.title,
                color = TerminalFg,
                style = MaterialTheme.typography.titleSmall,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.sharedHostElement("title-${session.host.id}"),
            )
            Text(
                if (pages > 1) "${page + 1}/$pages · ${session.host.address}" else session.host.address,
                color = TerminalFg.copy(alpha = 0.6f),
                style = MaterialTheme.typography.labelSmall,
                maxLines = 1,
            )
        }
        val state by session.state.collectAsStateWithLifecycle()
        if (state is SessionState.Connected) {
            IconButton(onClick = onSnippets) {
                Icon(FileIcons.Snippet, contentDescription = stringResource(R.string.snippets_title), tint = TerminalFg)
            }
            IconButton(onClick = onFiles) {
                Icon(FileIcons.Folder, contentDescription = stringResource(R.string.files_title), tint = TerminalFg)
            }
        }
        val encoding by session.encoding.collectAsStateWithLifecycle()
        var menu by remember { mutableStateOf(false) }
        Box {
            IconButton(onClick = { menu = true }) {
                Icon(Icons.Filled.MoreVert, contentDescription = stringResource(R.string.more), tint = TerminalFg)
            }
            DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                Text(
                    stringResource(R.string.terminal_encoding),
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 4.dp),
                )
                for ((enc, label) in listOf("utf-8" to "UTF-8", "gb18030" to "GB18030")) {
                    DropdownMenuItem(
                        text = { Text(label) },
                        leadingIcon = { RadioButton(selected = encoding == enc, onClick = null) },
                        onClick = {
                            menu = false
                            onEncoding(enc)
                        },
                    )
                }
            }
        }
        IconButton(onClick = onClose) {
            Icon(Icons.Filled.Close, contentDescription = stringResource(R.string.close), tint = TerminalFg)
        }
    }
}

@Composable
private fun SessionPage(
    session: TerminalSession,
    fontSizeSp: Float,
    modifiers: StickyModifiers,
    active: Boolean,
    onReconnect: () -> Unit,
    onClose: () -> Unit,
) {
    val state by session.state.collectAsStateWithLifecycle()
    val prompt by session.prompt.collectAsStateWithLifecycle()
    val focus = remember { FocusRequester() }

    Box(Modifier.fillMaxSize()) {
        Terminal(
            terminalEmulator = session.emulator,
            modifier = Modifier.fillMaxSize(),
            initialFontSize = fontSizeSp.sp,
            backgroundColor = TerminalBg,
            foregroundColor = TerminalFg,
            keyboardEnabled = active && state is SessionState.Connected,
            showSoftKeyboard = active && state is SessionState.Connected,
            focusRequester = focus,
            modifierManager = modifiers,
        )
        AnimatedVisibility(
            visible = state !is SessionState.Connected,
            enter = fadeIn() + scaleIn(initialScale = 0.92f),
            exit = fadeOut() + scaleOut(targetScale = 0.96f),
            modifier = Modifier.align(Alignment.Center),
        ) {
            StatusCard(state, session.host, onReconnect, onClose)
        }
    }
    if (active) prompt?.let { PromptDialog(it) }
}

@Composable
private fun StatusCard(state: SessionState, host: HostSummary, onReconnect: () -> Unit, onClose: () -> Unit) {
    Surface(
        shape = RoundedCornerShape(20.dp),
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        tonalElevation = 6.dp,
        modifier = Modifier.padding(24.dp),
    ) {
        Column(
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(14.dp),
            modifier = Modifier.padding(horizontal = 28.dp, vertical = 22.dp),
        ) {
            when (state) {
                is SessionState.Connecting -> {
                    CircularProgressIndicator(Modifier.size(28.dp), strokeWidth = 3.dp)
                    hopText(state.hop, host)?.let {
                        Text(it, style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.primary)
                    }
                    Text(stageText(state.stage))
                }
                is SessionState.Ended -> {
                    Text(endText(state), style = MaterialTheme.typography.titleMedium)
                    Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        OutlinedButton(onClick = onClose) { Text(stringResource(R.string.close)) }
                        Button(onClick = onReconnect) { Text(stringResource(R.string.reconnect)) }
                    }
                }
                SessionState.Connected -> {}
            }
        }
    }
}

