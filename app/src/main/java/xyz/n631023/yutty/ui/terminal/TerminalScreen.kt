package xyz.n631023.yutty.ui.terminal

import androidx.core.view.WindowCompat
import androidx.compose.runtime.DisposableEffect
import androidx.compose.ui.platform.LocalView
import androidx.compose.foundation.layout.widthIn
import kotlinx.coroutines.launch
import android.content.ClipboardManager
import android.content.Context
import androidx.compose.animation.animateColorAsState
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.material3.LocalContentColor
import xyz.n631023.yutty.ui.theme.TerminalTheme
import xyz.n631023.yutty.ui.theme.terminalTheme
import androidx.compose.ui.platform.LocalContext
import xyz.n631023.yutty.ui.theme.terminalTypeface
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
import xyz.n631023.yutty.core.HostIcon
import xyz.n631023.yutty.ui.hosts.HostAvatar


@OptIn(ExperimentalLayoutApi::class)
@Composable
fun TerminalScreen(graph: AppGraph, initialSessionId: String, onExit: () -> Unit, onOpenFiles: (String) -> Unit) {
    val sessions by graph.sessions.sessions.collectAsStateWithLifecycle()
    val prefs by graph.settings.terminal.collectAsStateWithLifecycle()
    val theme = terminalTheme(prefs.themeId)
    val modifiers = remember { StickyModifiers() }
    val snippets by graph.snippets.collectAsStateWithLifecycle()
    val hostList by graph.hosts.hosts.collectAsStateWithLifecycle()
    // Live icons: detection may update a host after its tab opened.
    val icons = remember(hostList) { hostList.associate { it.id to it.icon } }
    var showSnippets by rememberSaveable { mutableStateOf(false) }
    val context = LocalContext.current

    LaunchedEffect(sessions.isEmpty()) { if (sessions.isEmpty()) onExit() }
    if (sessions.isEmpty()) return

    // A theme picked in Settings recolours sessions that are already open.
    LaunchedEffect(theme, sessions) { sessions.forEach { it.setTheme(theme) } }

    // System bar icons follow the terminal's background, not the app's
    // theme: dark icons on a dark terminal would vanish.
    val view = LocalView.current
    DisposableEffect(theme.isLight) {
        val window = (view.context as? android.app.Activity)?.window
        val bars = window?.let { WindowCompat.getInsetsController(it, view) }
        val wasLight = bars?.isAppearanceLightStatusBars
        val navWasLight = bars?.isAppearanceLightNavigationBars
        bars?.isAppearanceLightStatusBars = theme.isLight
        bars?.isAppearanceLightNavigationBars = theme.isLight
        onDispose {
            if (wasLight != null) bars.isAppearanceLightStatusBars = wasLight
            if (navWasLight != null) bars.isAppearanceLightNavigationBars = navWasLight
        }
    }

    val start = sessions.indexOfFirst { it.id == initialSessionId }.coerceAtLeast(0)
    val pager = rememberPagerState(initialPage = start) { sessions.size }
    val current = sessions.getOrNull(pager.currentPage) ?: sessions.last()
    val scope = androidx.compose.runtime.rememberCoroutineScope()

    // Arming Ctrl on one tab must not leak to the next.
    LaunchedEffect(pager) { snapshotFlow { pager.currentPage }.collect { modifiers.clearTransients() } }

    Column(
        Modifier
            .fillMaxSize()
            .background(theme.background)
            .statusBarsPadding()
            .imePadding(),
    ) {
        HorizontalPager(
            state = pager,
            key = { sessions.getOrNull(it)?.id ?: it },
            beyondViewportPageCount = 0,
            modifier = Modifier.weight(1f).fillMaxWidth(),
        ) { page ->
            val session = sessions.getOrNull(page) ?: return@HorizontalPager
            SessionPage(
                session = session,
                theme = theme,
                fontSizeSp = prefs.fontSizeSp,
                modifiers = modifiers,
                active = page == pager.currentPage,
                onReconnect = {
                    if (session.state.value is SessionState.Reconnecting) {
                        session.reconnectNow()
                    } else {
                        graph.sessions.close(session.id)
                        graph.sessions.open(session.host)
                    }
                },
                onClose = { graph.sessions.close(session.id) },
            )
        }
        // Landscape with the keyboard up leaves a few rows at most: give
        // them all to the terminal.
        val landscape = LocalConfiguration.current.orientation == Configuration.ORIENTATION_LANDSCAPE
        AnimatedVisibility(
            visible = !(landscape && WindowInsets.isImeVisible),
            enter = expandVertically(MaterialTheme.motionScheme.fastSpatialSpec()),
            exit = shrinkVertically(MaterialTheme.motionScheme.fastSpatialSpec()),
        ) {
            SessionBar(
                sessions = sessions,
                current = pager.currentPage,
                theme = theme,
                icons = icons,
                onBack = onExit,
                onSelect = { scope.launch { pager.animateScrollToPage(it) } },
                onFiles = { onOpenFiles(graph.sessions.openFiles(current.host, terminal = current).id) },
                onEncoding = { enc ->
                    current.setEncoding(enc)
                    graph.settings.rememberEncoding(current.host.id, enc)
                },
                onClose = { graph.sessions.close(current.id) },
            )
        }
        AccessoryKeyBar(
            current.emulator,
            modifiers,
            theme,
            onSnippets = { showSnippets = true },
            onPaste = {
                val clip = context.getSystemService(ClipboardManager::class.java)?.primaryClip
                val text = clip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(context)?.toString()
                if (!text.isNullOrEmpty()) current.paste(text)
            },
            modifier = Modifier.navigationBarsPadding(),
        )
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

/**
 * The strip under the terminal: back, one chip per open session (the
 * current one can be closed from its chip), files and the menu. Kept low so
 * the terminal gets the top of the screen, as in other mobile terminals.
 */
@Composable
private fun SessionBar(
    sessions: List<TerminalSession>,
    current: Int,
    theme: TerminalTheme,
    icons: Map<String, HostIcon>,
    onBack: () -> Unit,
    onSelect: (Int) -> Unit,
    onFiles: () -> Unit,
    onEncoding: (String) -> Unit,
    onClose: () -> Unit,
) {
    val session = sessions.getOrNull(current) ?: return
    val state by session.state.collectAsStateWithLifecycle()
    CompositionLocalProvider(LocalContentColor provides theme.foreground) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            modifier = Modifier.fillMaxWidth().background(theme.chrome).padding(horizontal = 4.dp, vertical = 4.dp),
        ) {
            IconButton(onClick = onBack) {
                Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = stringResource(R.string.back))
            }
            Row(
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically,
                modifier = Modifier.weight(1f).horizontalScroll(rememberScrollState()),
            ) {
                sessions.forEachIndexed { i, s ->
                    SessionChip(s, icons[s.host.id] ?: s.host.icon, selected = i == current, theme = theme, onClick = { onSelect(i) }, onClose = onClose)
                }
            }
            if (state is SessionState.Connected && session.host.supported) {
                IconButton(onClick = onFiles) {
                    Icon(FileIcons.Folder, contentDescription = stringResource(R.string.files_title))
                }
            }
            val encoding by session.encoding.collectAsStateWithLifecycle()
            var menu by remember { mutableStateOf(false) }
            Box {
                IconButton(onClick = { menu = true }) {
                    Icon(Icons.Filled.MoreVert, contentDescription = stringResource(R.string.more))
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
        }
    }
}

@Composable
private fun SessionChip(
    session: TerminalSession,
    icon: HostIcon,
    selected: Boolean,
    theme: TerminalTheme,
    onClick: () -> Unit,
    onClose: () -> Unit,
) {
    val state by session.state.collectAsStateWithLifecycle()
    val bg by animateColorAsState(if (selected) theme.accent.copy(alpha = 0.22f) else theme.cap, label = "chip")
    val dot = when (state) {
        SessionState.Connected -> theme.ansi[2]
        is SessionState.Connecting, is SessionState.Reconnecting -> theme.ansi[3]
        is SessionState.Ended -> theme.ansi[1]
    }
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .height(36.dp)
            .clip(RoundedCornerShape(18.dp))
            .background(bg)
            .clickable(onClick = onClick)
            .padding(start = 6.dp, end = if (selected) 2.dp else 12.dp),
    ) {
        Box(contentAlignment = Alignment.BottomEnd) {
            HostAvatar(
                icon,
                if (selected) Modifier.sharedHostElement("avatar-${session.host.id}") else Modifier,
                size = 24,
            )
            Box(Modifier.size(8.dp).clip(CircleShape).background(theme.chrome).padding(1.5.dp).clip(CircleShape).background(dot))
        }
        Spacer(Modifier.width(8.dp))
        Text(
            session.host.title,
            style = MaterialTheme.typography.labelLarge,
            fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier
                .widthIn(max = 160.dp)
                .then(if (selected) Modifier.sharedHostElement("title-${session.host.id}") else Modifier),
        )
        if (selected) {
            IconButton(onClick = onClose, modifier = Modifier.size(32.dp)) {
                Icon(Icons.Filled.Close, contentDescription = stringResource(R.string.close), modifier = Modifier.size(18.dp))
            }
        }
    }
}

@Composable
private fun SessionPage(
    session: TerminalSession,
    theme: TerminalTheme,
    fontSizeSp: Float,
    modifiers: StickyModifiers,
    active: Boolean,
    onReconnect: () -> Unit,
    onClose: () -> Unit,
) {
    val state by session.state.collectAsStateWithLifecycle()
    val prompt by session.prompt.collectAsStateWithLifecycle()
    val focus = remember { FocusRequester() }

    Box(Modifier.fillMaxSize().background(theme.background)) {
        Terminal(
            terminalEmulator = session.emulator,
            // Text kept off the screen's edges, which phones round and
            // gesture over.
            modifier = Modifier.fillMaxSize().padding(start = 8.dp, end = 4.dp, top = 6.dp),
            typeface = terminalTypeface(LocalContext.current),
            initialFontSize = fontSizeSp.sp,
            backgroundColor = theme.background,
            foregroundColor = theme.foreground,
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
                is SessionState.Reconnecting -> {
                    CircularProgressIndicator(Modifier.size(28.dp), strokeWidth = 3.dp)
                    Text(
                        stringResource(R.string.terminal_reconnecting, state.secondsLeft, state.attempt, state.of),
                        style = MaterialTheme.typography.titleMedium,
                    )
                    Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        OutlinedButton(onClick = onClose) { Text(stringResource(R.string.close)) }
                        Button(onClick = onReconnect) { Text(stringResource(R.string.reconnect)) }
                    }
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

