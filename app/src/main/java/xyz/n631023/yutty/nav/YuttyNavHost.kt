package xyz.n631023.yutty.nav

import xyz.n631023.yutty.ui.hosts.GroupEditScreen
import xyz.n631023.yutty.ui.hosts.GroupScreen
import androidx.compose.animation.SharedTransitionLayout
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.togetherWith
import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.expandVertically
import androidx.compose.animation.shrinkVertically
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material3.Badge
import xyz.n631023.yutty.update.UpdateState
import androidx.compose.material3.BadgedBox
import androidx.compose.material3.Icon
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.navigation3.runtime.NavBackStack
import androidx.navigation3.runtime.NavKey
import xyz.n631023.yutty.R
import xyz.n631023.yutty.ui.home.ConnectionsScreen
import xyz.n631023.yutty.ui.home.KnownHostsScreen
import xyz.n631023.yutty.ui.home.SnippetsScreen
import xyz.n631023.yutty.ui.home.VaultScreen
import xyz.n631023.yutty.ui.hosts.HostIcons
import androidx.lifecycle.viewmodel.navigation3.rememberViewModelStoreNavEntryDecorator
import androidx.navigation3.runtime.entryProvider
import androidx.navigation3.runtime.rememberNavBackStack
import androidx.navigation3.runtime.rememberSaveableStateHolderNavEntryDecorator
import androidx.navigation3.ui.NavDisplay
import xyz.n631023.yutty.AppGraph
import xyz.n631023.yutty.dev.DevRoot
import xyz.n631023.yutty.ui.forwarding.ForwardingScreen
import xyz.n631023.yutty.ui.files.FilesScreen
import xyz.n631023.yutty.ui.common.EmphasizedAccelerate
import xyz.n631023.yutty.ui.common.EmphasizedDecelerate
import xyz.n631023.yutty.ui.common.LocalSharedTransitionScope
import xyz.n631023.yutty.ui.common.NAV_ENTER_MS
import xyz.n631023.yutty.ui.common.NAV_EXIT_MS
import xyz.n631023.yutty.ui.hosts.HostEditScreen
import xyz.n631023.yutty.ui.hosts.HostListScreen
import xyz.n631023.yutty.ui.keychain.IdentityEditScreen
import xyz.n631023.yutty.ui.keychain.ImportKeyScreen
import xyz.n631023.yutty.ui.keychain.KeychainScreen
import xyz.n631023.yutty.ui.settings.LicensesScreen
import xyz.n631023.yutty.ui.settings.SettingsScreen
import xyz.n631023.yutty.ui.sync.DeletionConfirmationDialog
import xyz.n631023.yutty.ui.sync.ConflictsScreen
import xyz.n631023.yutty.ui.sync.SyncScreen
import xyz.n631023.yutty.ui.terminal.TerminalScreen

/** The bottom bar's tabs, each the root of its own back stack. */
private enum class Tab(val root: NavKey, val label: Int, val icon: String) {
    Vault(VaultRoute, R.string.tab_vault, "vault"),
    Connections(ConnectionsRoute, R.string.tab_connections, "square-terminal"),
    Settings(SettingsRoute, R.string.settings_title, "settings"),
}

/** Pages that keep the bottom bar; editors, terminals and file browsers cover it. */
private fun showsTabs(key: NavKey) = when (key) {
    VaultRoute, ConnectionsRoute, SettingsRoute, HostsRoute, is GroupRoute, KeychainRoute, ForwardingRoute,
    SnippetsRoute, KnownHostsRoute, SyncRoute, ConflictsRoute, LicensesRoute -> true
    else -> false
}

@Composable
fun YuttyNavHost(graph: AppGraph) {
    val backStack = rememberNavBackStack(VaultRoute)
    val pop: () -> Unit = { if (backStack.size > 1) backStack.removeAt(backStack.lastIndex) }
    val tab = Tab.entries.firstOrNull { it.root == backStack.firstOrNull() } ?: Tab.Vault
    // Each tab's pages, kept while another tab is showing.
    val stacks = remember { mutableMapOf<Tab, List<NavKey>>() }
    val select: (Tab) -> Unit = { next ->
        if (next == tab) {
            while (backStack.size > 1) backStack.removeAt(backStack.lastIndex)
        } else {
            stacks[tab] = backStack.toList()
            replace(backStack, stacks[next] ?: listOf(next.root))
        }
    }
    val terminals by graph.sessions.sessions.collectAsStateWithLifecycle()
    val files by graph.sessions.files.collectAsStateWithLifecycle()
    val open = terminals.size + files.size
    val update by graph.updates.state.collectAsStateWithLifecycle()
    val updateReady = update is UpdateState.Available

    Scaffold(
        contentWindowInsets = WindowInsets(0),
        bottomBar = {
            AnimatedVisibility(
                visible = backStack.lastOrNull()?.let(::showsTabs) == true,
                enter = expandVertically(),
                exit = shrinkVertically(),
            ) {
                NavigationBar {
                    Tab.entries.forEach { t ->
                        NavigationBarItem(
                            selected = t == tab,
                            onClick = { select(t) },
                            icon = {
                                BadgedBox(badge = {
                                    when {
                                        t == Tab.Connections && open > 0 -> Badge { Text(open.toString()) }
                                        // A new version is out: a dot on Settings.
                                        t == Tab.Settings && updateReady -> Badge()
                                    }
                                }) {
                                    Icon(HostIcons.ui(t.icon), contentDescription = null, modifier = Modifier.size(24.dp))
                                }
                            },
                            label = { Text(stringResource(t.label)) },
                        )
                    }
                }
            }
        },
    ) { bars ->
        SharedTransitionLayout {
            CompositionLocalProvider(LocalSharedTransitionScope provides this) {
                NavDisplay(
                    backStack = backStack,
                    onBack = pop,
                    modifier = Modifier.padding(bars).consumeWindowInsets(bars),
                    entryDecorators = listOf(
                        rememberSaveableStateHolderNavEntryDecorator(),
                        rememberViewModelStoreNavEntryDecorator(),
                    ),
                    sharedTransitionScope = this,
                    transitionSpec = {
                        (slideInHorizontally(tween(NAV_ENTER_MS, easing = EmphasizedDecelerate)) { it / 4 } +
                            fadeIn(tween(NAV_ENTER_MS / 2, delayMillis = 50)))
                            .togetherWith(
                                slideOutHorizontally(tween(NAV_ENTER_MS, easing = EmphasizedDecelerate)) { -it / 10 } +
                                    fadeOut(tween(NAV_EXIT_MS)),
                            )
                    },
                    popTransitionSpec = {
                        (slideInHorizontally(tween(NAV_ENTER_MS, easing = EmphasizedDecelerate)) { -it / 10 } +
                            fadeIn(tween(NAV_ENTER_MS / 2)))
                            .togetherWith(
                                slideOutHorizontally(tween(NAV_EXIT_MS, easing = EmphasizedAccelerate)) { it / 4 } +
                                    fadeOut(tween(NAV_EXIT_MS)),
                            )
                    },
                    predictivePopTransitionSpec = {
                        fadeIn(tween(NAV_ENTER_MS / 2))
                            .togetherWith(scaleOut(targetScale = 0.9f) + fadeOut())
                    },
                    entryProvider = entryProvider {
                        entry<VaultRoute> {
                            VaultScreen(
                                graph = graph,
                                onHosts = { backStack.add(HostsRoute) },
                                onKeychain = { backStack.add(KeychainRoute) },
                                onForwarding = { backStack.add(ForwardingRoute) },
                                onSnippets = { backStack.add(SnippetsRoute) },
                                onKnownHosts = { backStack.add(KnownHostsRoute) },
                            )
                        }
                        entry<ConnectionsRoute> {
                            ConnectionsScreen(
                                graph = graph,
                                onOpenTerminal = { backStack.add(TerminalRoute(it)) },
                                onOpenFiles = { backStack.add(FilesRoute(it)) },
                            )
                        }
                        entry<SnippetsRoute> { SnippetsScreen(graph = graph, onBack = pop) }
                        entry<KnownHostsRoute> { KnownHostsScreen(graph = graph, onBack = pop) }
                        entry<HostsRoute> {
                            HostListScreen(
                                graph = graph,
                                onOpenSession = { backStack.add(TerminalRoute(it)) },
                                onOpenFiles = { backStack.add(FilesRoute(it)) },
                                onEdit = { backStack.add(EditHostRoute(it)) },
                                onOpenGroup = { backStack.add(GroupRoute(it)) },
                                onEditGroup = { backStack.add(EditGroupRoute(it)) },
                                onSyncSettings = { replace(backStack, listOf(SettingsRoute, SyncRoute)) },
                                onBack = pop,
                            )
                        }
                        entry<GroupRoute> { key ->
                            GroupScreen(
                                graph = graph,
                                path = key.path,
                                onBack = pop,
                                onOpenGroup = { backStack.add(GroupRoute(it)) },
                                onEditGroup = { backStack.add(EditGroupRoute(it)) },
                                onEditHost = { backStack.add(EditHostRoute(it)) },
                                onOpenSession = { backStack.add(TerminalRoute(it)) },
                                onOpenFiles = { backStack.add(FilesRoute(it)) },
                            )
                        }
                        entry<EditGroupRoute> { key -> GroupEditScreen(graph = graph, path = key.path, onDone = pop) }
                        entry<EditHostRoute> { key ->
                            HostEditScreen(
                                graph = graph,
                                hostId = key.id,
                                onDone = pop,
                                onImportKey = { backStack.add(ImportKeyRoute) },
                                onNewIdentity = { backStack.add(EditIdentityRoute(null)) },
                            )
                        }
                        entry<KeychainRoute> {
                            KeychainScreen(
                                graph = graph,
                                onBack = pop,
                                onImportKey = { backStack.add(ImportKeyRoute) },
                                onEditIdentity = { backStack.add(EditIdentityRoute(it)) },
                            )
                        }
                        entry<SyncRoute> { SyncScreen(graph = graph, onBack = pop, onConflicts = { backStack.add(ConflictsRoute) }) }
                        entry<ConflictsRoute> { ConflictsScreen(graph = graph, onBack = pop) }
                        entry<ForwardingRoute> { ForwardingScreen(graph = graph, onBack = pop) }
                        entry<ImportKeyRoute> { ImportKeyScreen(graph = graph, onDone = pop) }
                        entry<EditIdentityRoute> { key ->
                            IdentityEditScreen(
                                graph = graph,
                                identityId = key.id,
                                onDone = pop,
                                onImportKey = { backStack.add(ImportKeyRoute) },
                            )
                        }
                        entry<TerminalRoute> { key ->
                            TerminalScreen(
                                graph = graph,
                                initialSessionId = key.sessionId,
                                onExit = pop,
                                onOpenFiles = { backStack.add(FilesRoute(it)) },
                            )
                        }
                        entry<FilesRoute> { key ->
                            FilesScreen(
                                graph = graph,
                                sessionId = key.sessionId,
                                onExit = pop,
                                onReopen = { id ->
                                    pop()
                                    backStack.add(FilesRoute(id))
                                },
                                onOpenTerminal = { termId ->
                                    val idx = backStack.indexOfLast { it == TerminalRoute(termId) }
                                    if (idx >= 0) {
                                        while (backStack.lastIndex > idx) backStack.removeAt(backStack.lastIndex)
                                    } else {
                                        pop()
                                        backStack.add(TerminalRoute(termId))
                                    }
                                },
                            )
                        }
                        entry<SettingsRoute> {
                            SettingsScreen(
                                graph = graph,
                                onBack = null,
                                onDiagnostics = { backStack.add(DiagnosticsRoute) },
                                onSync = { backStack.add(SyncRoute) },
                                onLicenses = { backStack.add(LicensesRoute) },
                            )
                        }
                        entry<DiagnosticsRoute> { DevRoot() }
                        entry<LicensesRoute> { LicensesScreen(onBack = pop) }
                    },
                )
            }
        }
        // Back on another tab's first page goes to the vault, as Android apps
        // do. Registered after NavDisplay so it is asked first.
        BackHandler(enabled = backStack.size == 1 && tab != Tab.Vault) { select(Tab.Vault) }
    }
    DeletionConfirmationDialog(graph)
}

/** Swaps the whole stack in one go (a tab switch). */
private fun replace(backStack: NavBackStack<NavKey>, keys: List<NavKey>) {
    backStack.addAll(keys)
    repeat(backStack.size - keys.size) { backStack.removeAt(0) }
}
