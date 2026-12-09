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
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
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

@Composable
fun YuttyNavHost(graph: AppGraph) {
    val backStack = rememberNavBackStack(HostsRoute)
    val pop: () -> Unit = { if (backStack.size > 1) backStack.removeAt(backStack.lastIndex) }

    SharedTransitionLayout {
        CompositionLocalProvider(LocalSharedTransitionScope provides this) {
            NavDisplay(
                backStack = backStack,
                onBack = pop,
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
                    entry<HostsRoute> {
                        HostListScreen(
                            graph = graph,
                            onOpenSession = { backStack.add(TerminalRoute(it)) },
                            onOpenFiles = { backStack.add(FilesRoute(it)) },
                            onEdit = { backStack.add(EditHostRoute(it)) },
                            onOpenGroup = { backStack.add(GroupRoute(it)) },
                            onEditGroup = { backStack.add(EditGroupRoute(it)) },
                            onSettings = { backStack.add(SettingsRoute) },
                            onKeychain = { backStack.add(KeychainRoute) },
                            onSyncSettings = { backStack.add(SyncRoute) },
                            onForwarding = { backStack.add(ForwardingRoute) },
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
                        )
                    }
                    entry<SettingsRoute> {
                        SettingsScreen(
                            graph = graph,
                            onBack = pop,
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
    DeletionConfirmationDialog(graph)
}
