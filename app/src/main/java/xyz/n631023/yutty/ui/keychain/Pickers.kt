package xyz.n631023.yutty.ui.keychain

import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ExposedDropdownMenu
import androidx.compose.material3.ExposedDropdownMenuAnchorType
import androidx.compose.material3.ExposedDropdownMenuBox
import androidx.compose.material3.ExposedDropdownMenuDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import xyz.n631023.yutty.R
import xyz.n631023.yutty.data.IdentitySummary
import xyz.n631023.yutty.data.KeySummary

/** One choice in a picker: what to show, and a second line. */
private data class Choice(val id: String, val title: String, val detail: String, val enabled: Boolean = true)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun Picker(
    label: Int,
    placeholder: Int,
    choices: List<Choice>,
    selected: String?,
    onSelect: (String) -> Unit,
    createLabel: Int,
    onCreate: () -> Unit,
    isError: Boolean,
    supporting: String?,
) {
    var expanded by rememberSaveable { mutableStateOf(false) }
    val current = choices.firstOrNull { it.id == selected }
    ExposedDropdownMenuBox(expanded = expanded, onExpandedChange = { expanded = it }) {
        OutlinedTextField(
            value = current?.title.orEmpty(),
            onValueChange = {},
            readOnly = true,
            singleLine = true,
            label = { Text(stringResource(label)) },
            placeholder = { Text(stringResource(placeholder)) },
            trailingIcon = { ExposedDropdownMenuDefaults.TrailingIcon(expanded) },
            isError = isError,
            supportingText = (supporting ?: current?.detail)?.let { { Text(it) } },
            modifier = Modifier
                .menuAnchor(ExposedDropdownMenuAnchorType.PrimaryNotEditable)
                .fillMaxWidth(),
        )
        ExposedDropdownMenu(expanded = expanded, onDismissRequest = { expanded = false }) {
            choices.forEach { c ->
                DropdownMenuItem(
                    text = {
                        androidx.compose.foundation.layout.Column {
                            Text(c.title)
                            Text(c.detail, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                    },
                    enabled = c.enabled,
                    onClick = {
                        expanded = false
                        onSelect(c.id)
                    },
                    contentPadding = ExposedDropdownMenuDefaults.ItemContentPadding,
                )
            }
            if (choices.isNotEmpty()) HorizontalDivider()
            DropdownMenuItem(
                text = { Text(stringResource(createLabel)) },
                leadingIcon = { Icon(Icons.Filled.Add, contentDescription = null) },
                onClick = {
                    expanded = false
                    onCreate()
                },
                contentPadding = ExposedDropdownMenuDefaults.ItemContentPadding,
            )
        }
    }
}

/** Picks a saved key; keys bound to another device are shown but cannot be chosen. */
@Composable
fun KeyPicker(
    keys: List<KeySummary>,
    selected: String?,
    onSelect: (String) -> Unit,
    onImport: () -> Unit,
    isError: Boolean = false,
    supporting: String? = null,
) {
    val elsewhere = stringResource(R.string.keychain_elsewhere)
    Picker(
        label = R.string.edit_key,
        placeholder = R.string.edit_key_pick,
        choices = keys.map {
            Choice(
                id = it.id,
                title = it.title,
                detail = if (it.usable) listOfNotNull(it.typeText, it.fingerprint?.removePrefix("SHA256:")?.take(16)).joinToString(" · ") else elsewhere,
                enabled = it.usable || it.id == selected,
            )
        },
        selected = selected,
        onSelect = onSelect,
        createLabel = R.string.edit_key_import,
        onCreate = onImport,
        isError = isError,
        supporting = supporting,
    )
}

@Composable
fun IdentityPicker(
    identities: List<IdentitySummary>,
    selected: String?,
    onSelect: (String) -> Unit,
    onCreate: () -> Unit,
    isError: Boolean = false,
    supporting: String? = null,
) {
    val methods = mapOf(
        "password" to stringResource(R.string.keychain_method_password),
        "key" to stringResource(R.string.keychain_method_key),
        "certificate" to stringResource(R.string.keychain_method_certificate),
    )
    Picker(
        label = R.string.edit_identity,
        placeholder = R.string.edit_identity_pick,
        choices = identities.map {
            Choice(it.id, it.title, listOfNotNull(it.username.ifBlank { null }, methods[it.method]).joinToString(" · "))
        },
        selected = selected,
        onSelect = onSelect,
        createLabel = R.string.edit_identity_new,
        onCreate = onCreate,
        isError = isError,
        supporting = supporting,
    )
}
