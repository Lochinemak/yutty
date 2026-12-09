package xyz.n631023.yutty.ui.terminal

import xyz.n631023.yutty.ui.theme.MonoFamily
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.rememberTextFieldState
import androidx.compose.material3.OutlinedSecureTextField
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import xyz.n631023.yutty.ui.common.hideSecretFromAccessibility
import xyz.n631023.yutty.R
import xyz.n631023.yutty.core.SecretKind
import xyz.n631023.yutty.session.PendingPrompt

/** Shows whatever the connection is waiting on, and completes it. */
@Composable
fun PromptDialog(prompt: PendingPrompt) {
    when (prompt) {
        is PendingPrompt.HostKey -> HostKeyDialog(prompt)
        is PendingPrompt.Secret -> SecretDialog(prompt)
        is PendingPrompt.Interactive -> InteractiveDialog(prompt)
    }
}

@Composable
private fun HostKeyDialog(p: PendingPrompt.HostKey) {
    val changed = p.prompt.previousFingerprint != null
    val where = if (p.prompt.port.toInt() == 22) p.prompt.host else "${p.prompt.host}:${p.prompt.port}"
    AlertDialog(
        onDismissRequest = { p.answer.complete(false) },
        title = { Text(stringResource(if (changed) R.string.hostkey_changed_title else R.string.hostkey_new_title)) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text(stringResource(if (changed) R.string.hostkey_changed_body else R.string.hostkey_new_body, where))
                Text(p.prompt.algorithm, style = MaterialTheme.typography.labelMedium)
                Text(p.prompt.fingerprint, fontFamily = MonoFamily, style = MaterialTheme.typography.bodySmall)
                p.prompt.previousFingerprint?.let {
                    Text(stringResource(R.string.hostkey_previous), style = MaterialTheme.typography.labelMedium)
                    Text(it, fontFamily = MonoFamily, style = MaterialTheme.typography.bodySmall)
                }
            }
        },
        confirmButton = {
            TextButton(onClick = { p.answer.complete(true) }) {
                Text(stringResource(if (changed) R.string.hostkey_trust_anyway else R.string.hostkey_trust))
            }
        },
        dismissButton = { TextButton(onClick = { p.answer.complete(false) }) { Text(stringResource(R.string.cancel)) } },
    )
}

@Composable
private fun SecretDialog(p: PendingPrompt.Secret) {
    val field = rememberTextFieldState()
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    val title = when (p.kind) {
        SecretKind.PASSWORD -> stringResource(R.string.secret_password, p.label)
        SecretKind.KEY_PASSPHRASE -> stringResource(R.string.secret_passphrase)
    }
    AlertDialog(
        onDismissRequest = { p.answer.complete(null) },
        title = { Text(title) },
        text = {
            OutlinedSecureTextField(
                state = field,
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, imeAction = ImeAction.Done),
                onKeyboardAction = { p.answer.complete(field.text.toString()) },
                modifier = Modifier.fillMaxWidth().focusRequester(focus).hideSecretFromAccessibility(field),
            )
        },
        confirmButton = {
            TextButton(onClick = { p.answer.complete(field.text.toString()) }) { Text(stringResource(R.string.ok)) }
        },
        dismissButton = { TextButton(onClick = { p.answer.complete(null) }) { Text(stringResource(R.string.cancel)) } },
    )
}

@Composable
private fun InteractiveDialog(p: PendingPrompt.Interactive) {
    val answers = remember { List(p.prompts.size) { TextFieldState() } }
    AlertDialog(
        onDismissRequest = { p.answer.complete(null) },
        title = { Text(p.name.ifBlank { stringResource(R.string.ki_title) }) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                if (p.instructions.isNotBlank()) Text(p.instructions)
                p.prompts.forEachIndexed { i, q ->
                    if (q.echo) {
                        OutlinedTextField(
                            state = answers[i],
                            label = { Text(q.text.trim()) },
                            lineLimits = TextFieldLineLimits.SingleLine,
                            modifier = Modifier.fillMaxWidth(),
                        )
                    } else {
                        OutlinedSecureTextField(
                            state = answers[i],
                            label = { Text(q.text.trim()) },
                            modifier = Modifier.fillMaxWidth().hideSecretFromAccessibility(answers[i]),
                        )
                    }
                }
            }
        },
        confirmButton = { TextButton(onClick = { p.answer.complete(answers.map { it.text.toString() }) }) { Text(stringResource(R.string.ok)) } },
        dismissButton = { TextButton(onClick = { p.answer.complete(null) }) { Text(stringResource(R.string.cancel)) } },
    )
}
