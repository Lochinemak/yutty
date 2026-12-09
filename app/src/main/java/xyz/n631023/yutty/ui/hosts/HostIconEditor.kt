package xyz.n631023.yutty.ui.hosts

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.unit.dp
import xyz.n631023.yutty.R
import xyz.n631023.yutty.core.IconColorChoice
import xyz.n631023.yutty.core.IconSourceChoice
import xyz.n631023.yutty.core.hostIconOptions
import xyz.n631023.yutty.data.HostDraft

private val options by lazy { hostIconOptions() }

/**
 * Where the host's icon comes from (the detected OS, an OS picked by hand,
 * or a generic symbol) and its colour, with a preview.
 */
@Composable
fun HostIconEditor(d: HostDraft, edit: ((HostDraft) -> HostDraft) -> Unit) {
    val manual = d.iconSource !is IconSourceChoice.Auto
    Column(verticalArrangement = Arrangement.spacedBy(10.dp), modifier = Modifier.padding(top = 8.dp)) {
        Text(stringResource(R.string.edit_icon), style = MaterialTheme.typography.labelLarge)
        Row(verticalAlignment = Alignment.CenterVertically) {
            HostAvatar(HostIcons.look(d.iconSource, shownOs(d), d.iconColor), size = 52)
            Spacer(Modifier.width(14.dp))
            Text(
                HostIcons.osNames[d.detectedOs]?.let { stringResource(R.string.edit_icon_detected, it) }
                    ?: stringResource(R.string.edit_icon_not_detected),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }

        Segments(
            listOf(R.string.edit_icon_auto, R.string.edit_icon_manual),
            selected = if (manual) 1 else 0,
        ) { i ->
            edit { it.copy(iconSource = if (i == 0) IconSourceChoice.Auto else IconSourceChoice.Os(firstPick(it))) }
        }
        if (manual) {
            var symbols by remember { mutableStateOf(d.iconSource is IconSourceChoice.Glyph) }
            Segments(listOf(R.string.edit_icon_os, R.string.edit_icon_glyph), selected = if (symbols) 1 else 0) {
                symbols = it == 1
            }
            Tiles {
                if (symbols) {
                    for (id in options.glyphs) {
                        val name = HostIcons.glyphNames[id]?.let { stringResource(it) } ?: id
                        Tile(
                            look = HostIcons.look(IconSourceChoice.Glyph(id), "", d.iconColor),
                            name = name,
                            selected = (d.iconSource as? IconSourceChoice.Glyph)?.id == id,
                        ) { edit { it.copy(iconSource = IconSourceChoice.Glyph(id)) } }
                    }
                } else {
                    for (id in options.os) {
                        Tile(
                            look = HostIcons.look(IconSourceChoice.Os(id), id, d.iconColor),
                            name = HostIcons.osNames[id] ?: id,
                            selected = (d.iconSource as? IconSourceChoice.Os)?.id == id,
                        ) { edit { it.copy(iconSource = IconSourceChoice.Os(id)) } }
                    }
                }
            }
        }

        Text(stringResource(R.string.edit_icon_color), style = MaterialTheme.typography.labelLarge, modifier = Modifier.padding(top = 4.dp))
        val manualColor = d.iconColor !is IconColorChoice.Auto
        Segments(listOf(R.string.edit_icon_auto, R.string.edit_icon_manual), selected = if (manualColor) 1 else 0) { i ->
            edit { it.copy(iconColor = if (i == 0) IconColorChoice.Auto else IconColorChoice.Palette("blue")) }
        }
        if (manualColor) {
            Tiles {
                for (id in options.palette) {
                    val color = HostIcons.palette[id] ?: continue
                    Swatch(color, name = id, selected = (d.iconColor as? IconColorChoice.Palette)?.id == id) {
                        edit { it.copy(iconColor = IconColorChoice.Palette(id)) }
                    }
                }
            }
            HexField(d.iconColor) { hex -> edit { it.copy(iconColor = IconColorChoice.Custom(hex)) } }
        }
    }
}

/** The OS the preview shows. */
private fun shownOs(d: HostDraft): String = when (val s = d.iconSource) {
    is IconSourceChoice.Os -> s.id
    else -> d.detectedOs
}

/** The OS selected on switching to manual: the last pick, else what was detected. */
private fun firstPick(d: HostDraft): String =
    listOf(d.manualOs, d.detectedOs).firstOrNull { it in options.os } ?: "linux"

@Composable
private fun Segments(labels: List<Int>, selected: Int, onSelect: (Int) -> Unit) {
    SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
        labels.forEachIndexed { i, label ->
            SegmentedButton(
                selected = i == selected,
                onClick = { if (i != selected) onSelect(i) },
                shape = SegmentedButtonDefaults.itemShape(i, labels.size),
                icon = {},
            ) { Text(stringResource(label), maxLines = 1) }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun Tiles(content: @Composable () -> Unit) {
    FlowRow(
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
        modifier = Modifier.fillMaxWidth(),
    ) { content() }
}

@Composable
private fun Selectable(name: String, selected: Boolean, shape: Shape, onClick: () -> Unit, content: @Composable () -> Unit) {
    Box(
        contentAlignment = Alignment.Center,
        modifier = Modifier
            .size(48.dp)
            .clip(shape)
            .border(2.dp, if (selected) MaterialTheme.colorScheme.primary else Color.Transparent, shape)
            .selectable(selected = selected, role = Role.RadioButton, onClick = onClick)
            .semantics { contentDescription = name },
    ) { content() }
}

@Composable
private fun Tile(look: HostIcons.Look, name: String, selected: Boolean, onClick: () -> Unit) {
    Selectable(name, selected, RoundedCornerShape(14.dp), onClick) { HostAvatar(look, size = 38) }
}

@Composable
private fun Swatch(color: Color, name: String, selected: Boolean, onClick: () -> Unit) {
    Selectable(name, selected, CircleShape, onClick) {
        Box(Modifier.size(36.dp).clip(CircleShape).background(color), contentAlignment = Alignment.Center) {
            if (selected) Icon(Icons.Filled.Check, contentDescription = null, tint = Color.White, modifier = Modifier.size(18.dp))
        }
    }
}

/** A `#rrggbb` field; only complete colours reach the draft. */
@Composable
private fun HexField(color: IconColorChoice, onColor: (String) -> Unit) {
    val current = (color as? IconColorChoice.Custom)?.hex.orEmpty()
    var text by remember { mutableStateOf(current) }
    LaunchedEffect(current) { if (current.isNotEmpty()) text = current }
    val valid = HostIcons.parseHex(text) != null
    OutlinedTextField(
        value = text,
        onValueChange = { v ->
            val t = "#" + v.trimStart('#').filter { it.isLetterOrDigit() }.take(6)
            text = t
            if (HostIcons.parseHex(t) != null) onColor(t.lowercase())
        },
        label = { Text(stringResource(R.string.edit_icon_color_custom)) },
        placeholder = { Text(stringResource(R.string.edit_icon_color_custom_hint)) },
        leadingIcon = {
            Box(
                Modifier
                    .size(20.dp)
                    .clip(CircleShape)
                    .background(HostIcons.parseHex(text) ?: Color.Transparent)
                    .border(1.dp, MaterialTheme.colorScheme.outline, CircleShape),
            )
        },
        isError = text.length > 1 && !valid,
        singleLine = true,
        keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Characters, autoCorrectEnabled = false),
        modifier = Modifier.fillMaxWidth(),
    )
}
