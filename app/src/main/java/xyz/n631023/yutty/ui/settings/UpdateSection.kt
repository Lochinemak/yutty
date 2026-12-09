package xyz.n631023.yutty.ui.settings

import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.provider.Settings
import android.text.format.DateUtils
import android.text.format.Formatter
import java.text.DateFormat
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.core.net.toUri
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import xyz.n631023.yutty.R
import xyz.n631023.yutty.update.Reason
import xyz.n631023.yutty.update.Releases
import xyz.n631023.yutty.update.Step
import xyz.n631023.yutty.update.UpdateManager
import xyz.n631023.yutty.update.UpdateState

/** Current version, update check, download and install. */
@Composable
fun UpdateSection(updates: UpdateManager) {
    val state by updates.state.collectAsStateWithLifecycle()
    val auto by updates.autoCheck.collectAsStateWithLifecycle()
    val context = LocalContext.current
    // Back from "install unknown apps": carry on with the install.
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) { updates.onResume() }

    Column(Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 12.dp)) {
        Text(stringResource(R.string.updates_title), style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.primary)
        Text(
            stringResource(R.string.settings_version, updates.currentVersion),
            style = MaterialTheme.typography.bodyMedium,
            modifier = Modifier.padding(top = 8.dp),
        )
        Spacer(Modifier.size(8.dp))

        when (val s = state) {
            UpdateState.Idle -> Actions { CheckButton(updates) }
            UpdateState.Checking -> Row(verticalAlignment = Alignment.CenterVertically) {
                CircularProgressIndicator(strokeWidth = 2.dp, modifier = Modifier.size(18.dp))
                Spacer(Modifier.width(12.dp))
                Muted(stringResource(R.string.updates_checking))
            }
            is UpdateState.UpToDate -> {
                Muted(
                    stringResource(
                        R.string.updates_up_to_date,
                        // The time today, the date on other days.
                        DateUtils.formatSameDayTime(s.checkedAt, System.currentTimeMillis(), DateFormat.SHORT, DateFormat.SHORT),
                    ),
                )
                Actions { CheckButton(updates) }
            }
            is UpdateState.Available -> {
                Text(stringResource(R.string.updates_available, s.release.version), style = MaterialTheme.typography.bodyLarge)
                Notes(s.release.notes)
                Actions {
                    Button(onClick = { updates.download(s.release) }) { Text(stringResource(R.string.updates_download)) }
                    PageButton(context, s.release.pageUrl)
                }
            }
            is UpdateState.Downloading -> {
                Muted(
                    stringResource(
                        R.string.updates_downloading,
                        s.release.version,
                        Formatter.formatShortFileSize(context, s.done),
                        Formatter.formatShortFileSize(context, s.total),
                    ),
                )
                LinearProgressIndicator(
                    progress = { if (s.total > 0) (s.done.toFloat() / s.total).coerceIn(0f, 1f) else 0f },
                    modifier = Modifier.fillMaxWidth().padding(vertical = 10.dp),
                )
                Actions { OutlinedButton(onClick = updates::cancel) { Text(stringResource(R.string.updates_cancel)) } }
            }
            is UpdateState.NeedsPermission -> {
                Muted(stringResource(R.string.updates_permission))
                Actions {
                    Button(onClick = {
                        open(context, Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, "package:${context.packageName}".toUri()))
                    }) { Text(stringResource(R.string.updates_permission_open)) }
                    PageButton(context, s.release.pageUrl)
                }
            }
            is UpdateState.Installing -> {
                Muted(stringResource(R.string.updates_installing, s.release.version))
                s.confirm?.let { confirm ->
                    Actions {
                        Button(onClick = { open(context, confirm) }) { Text(stringResource(R.string.updates_installing_continue)) }
                    }
                }
            }
            is UpdateState.Failed -> {
                Text(failure(s), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.error)
                Actions {
                    // Downloading it by hand from the release page always works.
                    Button(onClick = { open(context, Intent(Intent.ACTION_VIEW, (s.release?.pageUrl ?: Releases.PAGE).toUri())) }) {
                        Text(stringResource(R.string.updates_open_page))
                    }
                    OutlinedButton(onClick = {
                        if (s.release != null && s.step != Step.CHECK) updates.download(s.release) else updates.check()
                    }) { Text(stringResource(R.string.updates_retry)) }
                }
            }
        }

        Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.fillMaxWidth().padding(top = 8.dp)) {
            Column(Modifier.weight(1f)) {
                Text(stringResource(R.string.updates_auto), style = MaterialTheme.typography.bodyLarge)
                Muted(stringResource(R.string.updates_auto_hint))
            }
            Switch(checked = auto, onCheckedChange = updates::setAutoCheck)
        }
    }
}

@Composable
private fun failure(s: UpdateState.Failed): String {
    val detail = s.detail.ifBlank { "?" }
    return when (s.reason) {
        Reason.NO_APK -> stringResource(R.string.updates_no_apk)
        Reason.CORRUPT -> stringResource(R.string.updates_failed_corrupt)
        Reason.SIGNATURE -> stringResource(R.string.updates_failed_signature)
        Reason.INSTALLER -> stringResource(R.string.updates_failed_install, detail)
        Reason.NETWORK -> when (s.step) {
            Step.CHECK -> stringResource(R.string.updates_failed_check, detail)
            else -> stringResource(R.string.updates_failed_download, detail)
        }
    }
}

@Composable
private fun Actions(content: @Composable () -> Unit) {
    Row(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.padding(top = 8.dp)) { content() }
}

@Composable
private fun CheckButton(updates: UpdateManager) {
    OutlinedButton(onClick = { updates.check() }) { Text(stringResource(R.string.updates_check)) }
}

@Composable
private fun PageButton(context: Context, url: String) {
    TextButton(onClick = { open(context, Intent(Intent.ACTION_VIEW, url.toUri())) }) {
        Text(stringResource(R.string.updates_open_page))
    }
}

@Composable
private fun Muted(text: String) {
    Text(text, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

/** The release notes, cut short; the release page has the rest. */
@Composable
private fun Notes(notes: String) {
    if (notes.isBlank()) return
    Surface(
        shape = RoundedCornerShape(12.dp),
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        modifier = Modifier.fillMaxWidth().padding(top = 8.dp),
    ) {
        Text(
            notes,
            style = MaterialTheme.typography.bodySmall,
            maxLines = 10,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.padding(12.dp),
        )
    }
}

private fun open(context: Context, intent: Intent) {
    try {
        context.startActivity(intent)
    } catch (_: ActivityNotFoundException) {
        // No browser or settings screen to open; nothing more to do here.
    }
}
