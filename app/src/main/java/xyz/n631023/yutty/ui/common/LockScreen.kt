package xyz.n631023.yutty.ui.common

import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalActivity
import androidx.biometric.BiometricManager
import androidx.biometric.BiometricManager.Authenticators.BIOMETRIC_WEAK
import androidx.biometric.BiometricManager.Authenticators.DEVICE_CREDENTIAL
import androidx.biometric.BiometricPrompt
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material3.Button
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import androidx.fragment.app.FragmentActivity
import xyz.n631023.yutty.R
import xyz.n631023.yutty.data.AppLock

/** Biometrics or the screen lock: a pairing every Android version supports. */
const val UNLOCK_AUTHENTICATORS = BIOMETRIC_WEAK or DEVICE_CREDENTIAL

/** Whether the device has a screen lock or biometrics to ask for. */
fun canLock(activity: FragmentActivity): Boolean =
    BiometricManager.from(activity).canAuthenticate(UNLOCK_AUTHENTICATORS) == BiometricManager.BIOMETRIC_SUCCESS

/**
 * Shows the system prompt; [onResult] is `true` once the user is verified.
 * [lock] is told while it is up, so going to the prompt is not leaving.
 */
fun authenticate(activity: FragmentActivity, title: String, lock: AppLock, onResult: (Boolean) -> Unit) {
    lock.prompting = true
    val done = { ok: Boolean ->
        lock.prompting = false
        onResult(ok)
    }
    val prompt = BiometricPrompt(
        activity,
        ContextCompat.getMainExecutor(activity),
        object : BiometricPrompt.AuthenticationCallback() {
            override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) = done(true)
            override fun onAuthenticationError(errorCode: Int, errString: CharSequence) = done(false)
        },
    )
    prompt.authenticate(
        BiometricPrompt.PromptInfo.Builder()
            .setTitle(title)
            .setAllowedAuthenticators(UNLOCK_AUTHENTICATORS)
            .build(),
    )
}

/** Covers the app until the user unlocks it; asks as soon as it appears. */
@Composable
fun LockScreen(lock: AppLock, attempt: Int) {
    val activity = LocalActivity.current as FragmentActivity
    val title = stringResource(R.string.lock_prompt)
    val ask = {
        if (canLock(activity)) {
            authenticate(activity, title, lock) { ok -> if (ok) lock.unlocked() }
        } else {
            // The device's screen lock was removed: there is nothing left to
            // ask for, and whoever removed it knew it. Without this the app
            // could never be opened again.
            lock.setEnabled(false)
        }
    }
    LaunchedEffect(attempt) { ask() }
    // Back must not reach the app's screens underneath: leave the app instead.
    BackHandler { activity.moveTaskToBack(true) }
    Column(
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(16.dp, Alignment.CenterVertically),
        modifier = Modifier
            .fillMaxSize()
            .background(MaterialTheme.colorScheme.surface)
            // Touches stop here, never reaching the app underneath.
            .clickable(remember { MutableInteractionSource() }, indication = null) {},
    ) {
        Icon(Icons.Filled.Lock, contentDescription = null, tint = MaterialTheme.colorScheme.primary, modifier = Modifier.size(48.dp))
        Text(stringResource(R.string.lock_title), style = MaterialTheme.typography.titleLarge)
        Button(onClick = ask) { Text(stringResource(R.string.lock_unlock)) }
    }
}
