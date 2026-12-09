package xyz.n631023.yutty.ui.hosts

import android.Manifest
import android.content.pm.PackageManager
import android.os.Build
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.material3.SnackbarHostState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Stable
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.core.content.ContextCompat
import kotlinx.coroutines.launch
import xyz.n631023.yutty.AppGraph
import xyz.n631023.yutty.R
import xyz.n631023.yutty.data.HostSummary
import xyz.n631023.yutty.data.LocalTerminal

/** Opening a host's terminal or files, shared by the host list and group pages. */
@Stable
class HostActions(val connect: (HostSummary) -> Unit, val openFiles: (HostSummary) -> Unit)

/**
 * Hosts Yutty cannot open say so in [snackbar]; the first session asks for
 * the notification permission its foreground service needs.
 */
@Composable
fun rememberHostActions(
    graph: AppGraph,
    snackbar: SnackbarHostState,
    onOpenSession: (String) -> Unit,
    onOpenFiles: (String) -> Unit,
): HostActions {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val notifications = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {}
    val unsupported = stringResource(R.string.hosts_unsupported)
    val openSession by rememberUpdatedState(onOpenSession)
    val openFiles by rememberUpdatedState(onOpenFiles)
    return remember(graph) {
        fun usable(host: HostSummary): Boolean {
            if (!host.supported && host.protocol != LocalTerminal.PROTOCOL) {
                scope.launch { snackbar.showSnackbar(unsupported.format(host.protocol)) }
                return false
            }
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
                ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) !=
                PackageManager.PERMISSION_GRANTED
            ) {
                notifications.launch(Manifest.permission.POST_NOTIFICATIONS)
            }
            return true
        }
        HostActions(
            connect = { if (usable(it)) openSession(graph.sessions.open(it).id) },
            openFiles = { if (usable(it)) openFiles(graph.sessions.openFiles(it).id) },
        )
    }
}
