package xyz.n631023.yutty.ui.sync

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import xyz.n631023.yutty.AppGraph
import xyz.n631023.yutty.R
import xyz.n631023.yutty.core.DeletionRecord

/**
 * Shown over any screen when an upload would delete more than a few
 * entries for every device. The desktop applies remote deletions without
 * asking, so this is the only place a mistaken bulk delete can be caught.
 */
@Composable
fun DeletionConfirmationDialog(graph: AppGraph) {
    val state by graph.sync.state.collectAsStateWithLifecycle()
    val pending = state.confirmation ?: return
    AlertDialog(
        onDismissRequest = graph.sync::dismissConfirmation,
        title = { Text(stringResource(R.string.sync_confirm_title, pending.items.size)) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(stringResource(R.string.sync_confirm_text))
                LazyColumn(Modifier.heightIn(max = 240.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    items(pending.items, key = { it.collection + "\u0000" + it.id }) { Row(it) }
                }
            }
        },
        confirmButton = {
            TextButton(onClick = { graph.sync.confirmDeletions(pending.token) }) { Text(stringResource(R.string.sync_confirm_upload), color = MaterialTheme.colorScheme.error) }
        },
        dismissButton = {
            TextButton(onClick = graph.sync::dismissConfirmation) { Text(stringResource(R.string.sync_confirm_later)) }
        },
    )
}

@Composable
private fun Row(d: DeletionRecord) {
    val kind = when (d.collection) {
        "hosts" -> stringResource(R.string.sync_kind_hosts)
        "keys" -> stringResource(R.string.sync_kind_keys)
        "identities" -> stringResource(R.string.sync_kind_identities)
        else -> d.collection
    }
    Text("$kind · ${d.label ?: d.id}", style = MaterialTheme.typography.bodyMedium)
}
