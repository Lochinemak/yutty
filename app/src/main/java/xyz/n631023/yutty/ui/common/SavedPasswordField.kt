package xyz.n631023.yutty.ui.common

import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.input.clearText
import androidx.compose.foundation.text.input.rememberTextFieldState
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.OutlinedSecureTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.KeyboardType
import kotlinx.coroutines.flow.drop
import xyz.n631023.yutty.R

/**
 * A saved password. Never shows the stored value: empty means "keep",
 * typing replaces it, and forgetting is an explicit action.
 *
 * [newPassword] is `null` to keep, `""` to forget, otherwise the new value;
 * [update] maps the current value to the next.
 */
@Composable
fun SavedPasswordField(
    newPassword: String?,
    hasStored: Boolean,
    update: ((String?) -> String?) -> Unit,
    label: Int = R.string.edit_password,
    savedHint: Int = R.string.edit_password_saved,
    forgetLabel: Int = R.string.edit_password_forget,
    forgottenHint: Int = R.string.edit_password_forgotten,
) {
    val forgetting = newPassword == ""
    val field = rememberTextFieldState(newPassword.orEmpty())
    LaunchedEffect(field) {
        snapshotFlow { field.text.toString() }.drop(1).collect { v ->
            // Empty means "keep", unless the user chose to forget it.
            update { cur -> if (v.isEmpty() && cur == "") "" else v.ifEmpty { null } }
        }
    }
    OutlinedSecureTextField(
        state = field,
        label = { Text(stringResource(label)) },
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, autoCorrectEnabled = false),
        supportingText = when {
            forgetting -> ({ Text(stringResource(forgottenHint)) })
            hasStored && newPassword == null -> ({ Text(stringResource(savedHint)) })
            else -> null
        },
        modifier = Modifier.fillMaxWidth().hideSecretFromAccessibility(field),
    )
    if (hasStored && !forgetting) {
        TextButton(onClick = {
            field.clearText()
            update { "" }
        }) {
            Text(stringResource(forgetLabel))
        }
    }
}
