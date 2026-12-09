package xyz.n631023.yutty.data

import android.content.Context
import android.content.SharedPreferences
import android.os.SystemClock
import androidx.compose.runtime.Immutable
import androidx.core.content.edit
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

@Immutable
data class LockState(
    /** `false` until the setting is read: show nothing yet. */
    val known: Boolean = false,
    val enabled: Boolean = false,
    /** How long the app may stay in the background before it locks. */
    val timeoutMs: Long = 0,
    val locked: Boolean = false,
    /** Bumps each time the app comes back locked: the prompt is shown again. */
    val attempt: Int = 0,
)

/**
 * Asks for the device's biometrics or screen lock before showing the app.
 * A gate on the UI only: background sync, terminals and forwards keep
 * running while locked, and the vault key stays usable without the user
 * (it is wrapped by the Keystore, as before).
 */
class AppLock(context: Context, scope: CoroutineScope) {
    private val app = context.applicationContext
    private lateinit var prefs: SharedPreferences
    private val _state = MutableStateFlow(LockState())
    val state: StateFlow<LockState> = _state.asStateFlow()

    /** When the app went to the background; `null` while in front. */
    private var leftAt: Long? = null

    init {
        scope.launch(Dispatchers.IO) {
            prefs = app.getSharedPreferences("settings", Context.MODE_PRIVATE)
            val enabled = prefs.getBoolean("appLock", false)
            // A fresh process always starts locked.
            _state.value = LockState(known = true, enabled = enabled, timeoutMs = prefs.getLong("appLockTimeout", 0), locked = enabled)
        }
    }

    /**
     * Our own unlock prompt is up. On older Android the screen-lock entry is
     * a separate activity: leaving for it is not leaving the app, or every
     * unlock would lock again.
     */
    @Volatile var prompting = false

    fun onBackground() {
        if (prompting) return
        leftAt = SystemClock.elapsedRealtime()
    }

    fun onForeground() {
        val left = leftAt ?: return
        leftAt = null
        _state.update { s ->
            if (s.enabled && (s.locked || SystemClock.elapsedRealtime() - left >= s.timeoutMs)) {
                s.copy(locked = true, attempt = s.attempt + 1)
            } else {
                s
            }
        }
    }

    fun unlocked() = _state.update { it.copy(locked = false) }

    fun setEnabled(enabled: Boolean) {
        _state.update { it.copy(enabled = enabled, locked = false) }
        if (::prefs.isInitialized) prefs.edit { putBoolean("appLock", enabled) }
    }

    fun setTimeout(ms: Long) {
        _state.update { it.copy(timeoutMs = ms) }
        if (::prefs.isInitialized) prefs.edit { putLong("appLockTimeout", ms) }
    }
}
