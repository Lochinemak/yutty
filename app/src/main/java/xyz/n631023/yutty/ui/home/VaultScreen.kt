package xyz.n631023.yutty.ui.home

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CenterAlignedTopAppBar
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import xyz.n631023.yutty.AppGraph
import xyz.n631023.yutty.R
import xyz.n631023.yutty.ui.files.FileIcons
import xyz.n631023.yutty.ui.hosts.HostIcons

/** Where things are kept: one row per kind, with how many there are. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun VaultScreen(
    graph: AppGraph,
    onHosts: () -> Unit,
    onKeychain: () -> Unit,
    onForwarding: () -> Unit,
    onSnippets: () -> Unit,
    onKnownHosts: () -> Unit,
) {
    val hosts by graph.hosts.hosts.collectAsStateWithLifecycle()
    val keys by graph.keychain.keys.collectAsStateWithLifecycle()
    val identities by graph.keychain.identities.collectAsStateWithLifecycle()
    val rules by graph.forwardingRules.collectAsStateWithLifecycle()
    val snippets by graph.snippets.collectAsStateWithLifecycle()
    val known by graph.knownHosts.items.collectAsStateWithLifecycle()
    // A connection may have trusted a new server since last time.
    LaunchedEffect(Unit) { graph.knownHosts.reload() }

    Scaffold(
        topBar = {
            CenterAlignedTopAppBar(
                title = {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Icon(HostIcons.ui("vault"), contentDescription = null, modifier = Modifier.size(24.dp))
                        Spacer(Modifier.width(10.dp))
                        Text(stringResource(R.string.tab_vault), fontWeight = FontWeight.SemiBold)
                    }
                },
            )
        },
    ) { padding ->
        Column(
            verticalArrangement = Arrangement.spacedBy(6.dp),
            modifier = Modifier
                .fillMaxSize()
                .padding(padding)
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp, vertical = 8.dp),
        ) {
            VaultRow(HostIcons.ui("server"), stringResource(R.string.hosts_title), hosts.size, onHosts)
            VaultRow(HostIcons.ui("key-round"), stringResource(R.string.keychain_title), keys.size + identities.size, onKeychain)
            VaultRow(FileIcons.Forwarding, stringResource(R.string.forwarding_title), rules.size, onForwarding)
            VaultRow(HostIcons.ui("braces"), stringResource(R.string.snippets_title), snippets.size, onSnippets)
            VaultRow(HostIcons.ui("fingerprint-pattern"), stringResource(R.string.settings_known_hosts), known?.size, onKnownHosts)
        }
    }
}

@Composable
private fun VaultRow(icon: ImageVector, title: String, count: Int?, onClick: () -> Unit) {
    Surface(
        onClick = onClick,
        shape = RoundedCornerShape(16.dp),
        color = MaterialTheme.colorScheme.surfaceContainerLow,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            modifier = Modifier.padding(horizontal = 20.dp, vertical = 20.dp),
        ) {
            Icon(icon, contentDescription = null, modifier = Modifier.size(24.dp))
            Spacer(Modifier.width(18.dp))
            Text(title, style = MaterialTheme.typography.titleMedium, modifier = Modifier.weight(1f))
            if (count != null) {
                Text(
                    count.toString(),
                    style = MaterialTheme.typography.bodyLarge,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            Spacer(Modifier.width(8.dp))
            Icon(
                HostIcons.ui("chevron-right"),
                contentDescription = null,
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.size(20.dp),
            )
        }
    }
}
