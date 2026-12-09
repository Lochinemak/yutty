package xyz.n631023.yutty.ui.forwarding

import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import xyz.n631023.yutty.AppGraph
import xyz.n631023.yutty.R
import xyz.n631023.yutty.core.ForwardingProblem
import xyz.n631023.yutty.core.ForwardingType
import xyz.n631023.yutty.data.ForwardRule
import xyz.n631023.yutty.data.HostSummary
import xyz.n631023.yutty.session.ForwardSession
import xyz.n631023.yutty.session.ForwardState
import xyz.n631023.yutty.session.SessionState
import xyz.n631023.yutty.ui.common.endText
import xyz.n631023.yutty.ui.common.routeText
import xyz.n631023.yutty.ui.common.hopText
import xyz.n631023.yutty.ui.common.stageText
import xyz.n631023.yutty.ui.terminal.PromptDialog

/**
 * The desktop's port-forwarding rules, each with a switch to run it here.
 * Rules are edited on the desktop; the phone only starts and stops them.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ForwardingScreen(graph: AppGraph, onBack: () -> Unit) {
    val rules by graph.forwardingRules.collectAsStateWithLifecycle()
    val hosts by graph.hosts.hosts.collectAsStateWithLifecycle()
    val running by graph.sessions.forwards.collectAsStateWithLifecycle()

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(stringResource(R.string.forwarding_title)) },
                navigationIcon = {
                    IconButton(onClick = onBack) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = stringResource(R.string.back))
                    }
                },
            )
        },
    ) { padding ->
        if (rules.isEmpty()) {
            Box(Modifier.fillMaxSize().padding(padding).padding(32.dp), contentAlignment = Alignment.Center) {
                Text(
                    stringResource(R.string.forwarding_empty),
                    style = MaterialTheme.typography.bodyLarge,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            return@Scaffold
        }
        LazyColumn(contentPadding = PaddingValues(bottom = 24.dp), modifier = Modifier.fillMaxSize().padding(padding)) {
            item(contentType = "note") {
                Text(
                    stringResource(R.string.forwarding_read_only),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(horizontal = 20.dp, vertical = 8.dp),
                )
            }
            items(rules, key = { it.id }, contentType = { "rule" }) { rule ->
                val host = hosts.firstOrNull { it.id == rule.hostId }
                RuleRow(
                    rule = rule,
                    host = host,
                    session = running[rule.id],
                    onToggle = { on ->
                        if (on) graph.sessions.startForward(rule, host) else graph.sessions.stopForward(rule.id)
                    },
                    modifier = Modifier.animateItem(),
                )
            }
        }
    }
    // A forward that needs an answer (host key, password) asks here.
    for ((id, session) in running) {
        key(id) {
            val prompt by session.prompt.collectAsStateWithLifecycle()
            prompt?.let { PromptDialog(it) }
        }
    }
}

@Composable
private fun RuleRow(
    rule: ForwardRule,
    host: HostSummary?,
    session: ForwardSession?,
    onToggle: (Boolean) -> Unit,
    modifier: Modifier = Modifier,
) {
    val state = session?.state?.collectAsStateWithLifecycle()?.value
    val live = state?.live == true
    val startable = rule.problem == null && host?.supported == true
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = modifier
            .fillMaxWidth()
            .alpha(if (startable || live) 1f else 0.55f)
            .padding(start = 20.dp, end = 16.dp, top = 12.dp, bottom = 12.dp),
    ) {
        StatusDot(state)
        Spacer(Modifier.width(14.dp))
        Column(Modifier.weight(1f).animateContentSize(), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                TypeBadge(rule.type)
                Spacer(Modifier.width(8.dp))
                Text(rule.label, style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            Text(
                rule.summary,
                style = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Text(
                viaText(host),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            statusText(rule, host, state)?.let { (text, error) ->
                Text(
                    text,
                    style = MaterialTheme.typography.bodySmall,
                    color = if (error) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.primary,
                )
            }
        }
        Switch(checked = live, onCheckedChange = onToggle, enabled = startable || live)
    }
}

@Composable
private fun viaText(host: HostSummary?): String {
    host ?: return stringResource(R.string.forwarding_no_host)
    return listOfNotNull(host.title, routeText(host)).joinToString(" · ")
}

/** The status line under a rule, and whether it is an error. */
@Composable
private fun statusText(rule: ForwardRule, host: HostSummary?, state: ForwardState?): Pair<String, Boolean>? {
    rule.problem?.let { return stringResource(problemText(it)) to true }
    if (host != null && !host.supported) return stringResource(R.string.forwarding_host_unsupported, host.protocol) to true
    return when (state) {
        null -> null
        is ForwardState.Connecting -> {
            val hop = host?.let { hopText(state.hop, it) }
            listOfNotNull(hop, stageText(state.stage, opening = R.string.forwarding_starting)).joinToString(" · ") to false
        }
        is ForwardState.Active -> {
            val listening = stringResource(
                if (rule.type == ForwardingType.REMOTE) R.string.forwarding_listening_remote else R.string.forwarding_listening,
                state.port,
            )
            val conns = pluralStringResource(R.plurals.forwarding_connections, state.open, state.open)
            "$listening · $conns" to false
        }
        is ForwardState.Retrying -> stringResource(R.string.forwarding_retrying, state.attempt, state.of) to true
        is ForwardState.Stopped -> state.reason?.let { endText(SessionState.Ended(it, state.detail)) to true }
    }
}

private fun problemText(p: ForwardingProblem) = when (p) {
    ForwardingProblem.UNKNOWN_TYPE -> R.string.forwarding_problem_type
    ForwardingProblem.BAD_LOCAL_PORT -> R.string.forwarding_problem_local_port
    ForwardingProblem.MISSING_REMOTE_HOST -> R.string.forwarding_problem_remote_host
    ForwardingProblem.BAD_REMOTE_PORT -> R.string.forwarding_problem_remote_port
    ForwardingProblem.HOST_MISSING -> R.string.forwarding_problem_host
}

@Composable
private fun StatusDot(state: ForwardState?) {
    val color = when (state) {
        is ForwardState.Active -> Color(0xFF2EB67D)
        is ForwardState.Connecting, is ForwardState.Retrying -> Color(0xFFE0A100)
        is ForwardState.Stopped -> if (state.reason != null) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.outlineVariant
        null -> MaterialTheme.colorScheme.outlineVariant
    }
    Surface(shape = CircleShape, color = color, modifier = Modifier.size(10.dp)) {}
}

@Composable
private fun TypeBadge(type: ForwardingType?) {
    val text = when (type) {
        ForwardingType.LOCAL -> "L"
        ForwardingType.REMOTE -> "R"
        ForwardingType.DYNAMIC -> "D"
        null -> "?"
    }
    Surface(
        shape = MaterialTheme.shapes.extraSmall,
        color = MaterialTheme.colorScheme.secondaryContainer,
    ) {
        Text(
            text,
            style = MaterialTheme.typography.labelMedium,
            color = MaterialTheme.colorScheme.onSecondaryContainer,
            modifier = Modifier.padding(horizontal = 6.dp, vertical = 1.dp),
        )
    }
}
