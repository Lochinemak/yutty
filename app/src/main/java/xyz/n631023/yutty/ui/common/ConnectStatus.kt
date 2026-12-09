package xyz.n631023.yutty.ui.common

import androidx.annotation.StringRes
import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource
import xyz.n631023.yutty.R
import xyz.n631023.yutty.core.ConnectStage
import xyz.n631023.yutty.data.HostSummary
import xyz.n631023.yutty.session.EndReason
import xyz.n631023.yutty.session.Hop
import xyz.n631023.yutty.session.SessionState

/** What a connection attempt is doing, e.g. "Authenticating…". */
@Composable
fun stageText(stage: ConnectStage, @StringRes opening: Int = R.string.stage_opening): String = stringResource(
    when (stage) {
        ConnectStage.CONNECTING -> R.string.stage_connecting
        ConnectStage.HANDSHAKE -> R.string.stage_handshake
        ConnectStage.AUTHENTICATING -> R.string.stage_authenticating
        ConnectStage.OPENING_SHELL, ConnectStage.READY -> opening
    },
)

/**
 * Which host of a route is being dialed, e.g. "Jump host 1 of 2: bastion".
 * `null` for a direct connection.
 */
@Composable
fun hopText(hop: Hop?, host: HostSummary): String? {
    hop ?: return null
    val jumps = hop.total - 1
    return if (hop.isJump) {
        val name = host.jumpHosts.getOrNull(hop.index) ?: hop.hostname
        stringResource(R.string.stage_jump_host, hop.index + 1, jumps, name)
    } else {
        stringResource(R.string.stage_target, host.title)
    }
}

/** Why a session or connection attempt ended. */
@Composable
fun endText(s: SessionState.Ended, exitCode: Boolean = true): String {
    val detail = s.detail.orEmpty()
    return when (s.reason) {
        EndReason.Exited ->
            if (exitCode) stringResource(R.string.ended_exited, s.detail ?: "?") else stringResource(R.string.ended_disconnected)
        EndReason.Disconnected -> stringResource(R.string.ended_disconnected)
        EndReason.Cancelled -> stringResource(R.string.ended_cancelled)
        EndReason.HostKeyRejected -> stringResource(R.string.ended_host_key)
        EndReason.AuthFailed -> stringResource(R.string.ended_auth)
        EndReason.Timeout -> stringResource(R.string.ended_timeout)
        EndReason.Network -> stringResource(R.string.ended_network, detail)
        EndReason.Proxy -> stringResource(R.string.ended_proxy, detail)
        EndReason.JumpHost -> stringResource(R.string.ended_jump_host, detail)
        EndReason.Error -> stringResource(R.string.ended_error, detail)
    }
}

/** "via bastion → inner · proxy SOCKS5 p:1080", or `null` for a direct host. */
@Composable
fun routeText(host: HostSummary): String? {
    val parts = buildList {
        if (host.jumpHosts.isNotEmpty()) add(stringResource(R.string.route_via, host.jumpHosts.joinToString(" → ")))
        host.proxy?.let { add(stringResource(R.string.route_proxy, proxyText(it))) }
    }
    return parts.takeIf { it.isNotEmpty() }?.joinToString(" · ")
}

@Composable
fun proxyText(proxy: String): String = when (proxy) {
    "missing" -> stringResource(R.string.route_proxy_missing)
    "command" -> stringResource(R.string.route_proxy_command)
    else -> proxy
}
