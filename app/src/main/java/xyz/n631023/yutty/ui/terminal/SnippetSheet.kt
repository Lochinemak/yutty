package xyz.n631023.yutty.ui.terminal

import xyz.n631023.yutty.ui.theme.MonoFamily
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Search
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import java.text.Collator
import xyz.n631023.yutty.R
import xyz.n631023.yutty.core.SnippetRecord

/** The picker's list: label, command or package matches, sorted by label. */
fun filterSnippets(all: List<SnippetRecord>, query: String): List<SnippetRecord> {
    val q = query.trim().lowercase()
    val hits = if (q.isEmpty()) {
        all
    } else {
        all.filter { s ->
            s.label.lowercase().contains(q) || s.command.lowercase().contains(q) || s.`package`?.lowercase()?.contains(q) == true
        }
    }
    val collator = Collator.getInstance()
    return hits.sortedWith { a, b -> collator.compare(a.label, b.label) }
}

/** Picks a snippet to type into the terminal. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SnippetSheet(snippets: List<SnippetRecord>, onRun: (SnippetRecord) -> Unit, onDismiss: () -> Unit) {
    val sheet = rememberModalBottomSheetState(skipPartiallyExpanded = false)
    var query by rememberSaveable { mutableStateOf("") }
    val shown = remember(snippets, query) { filterSnippets(snippets, query) }
    ModalBottomSheet(onDismissRequest = onDismiss, sheetState = sheet) {
        Column(Modifier.padding(horizontal = 16.dp)) {
            Text(stringResource(R.string.snippets_title), style = MaterialTheme.typography.titleMedium)
            if (snippets.size > 6) {
                OutlinedTextField(
                    value = query,
                    onValueChange = { query = it },
                    leadingIcon = { Icon(Icons.Filled.Search, contentDescription = null) },
                    placeholder = { Text(stringResource(R.string.snippets_search)) },
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search, autoCorrectEnabled = false),
                    modifier = Modifier.fillMaxWidth().padding(top = 8.dp),
                )
            }
        }
        if (shown.isEmpty()) {
            Text(
                stringResource(if (snippets.isEmpty()) R.string.snippets_empty else R.string.snippets_no_match),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(16.dp),
            )
        }
        LazyColumn(Modifier.fillMaxWidth().heightIn(max = 520.dp)) {
            items(shown, key = { it.id }) { s ->
                SnippetRow(s, Modifier.animateItem()) { onRun(s) }
            }
        }
    }
}

@Composable
internal fun SnippetRow(s: SnippetRecord, modifier: Modifier, onClick: () -> Unit) {
    val enabled = !s.script
    Column(
        verticalArrangement = Arrangement.spacedBy(2.dp),
        modifier = modifier
            .fillMaxWidth()
            .clickable(enabled = enabled, onClick = onClick)
            .padding(horizontal = 16.dp, vertical = 10.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(
                s.label.ifBlank { s.command.lineSequence().firstOrNull().orEmpty() },
                style = MaterialTheme.typography.bodyLarge,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                color = if (enabled) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.weight(1f),
            )
            s.`package`?.let {
                Text(it, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.primary, maxLines = 1)
            }
        }
        Text(
            if (s.script) stringResource(R.string.snippets_script) else s.command.trim(),
            style = MaterialTheme.typography.bodySmall.copy(fontFamily = if (s.script) FontFamily.Default else MonoFamily),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
        )
        if (s.noAutoRun && enabled) {
            Text(stringResource(R.string.snippets_no_auto_run), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.tertiary)
        }
    }
}
