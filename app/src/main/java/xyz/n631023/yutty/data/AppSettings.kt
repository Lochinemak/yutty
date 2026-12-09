package xyz.n631023.yutty.data

import android.content.Context
import android.content.SharedPreferences
import androidx.compose.runtime.Immutable
import androidx.core.content.edit
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch

@Immutable
data class TerminalPrefs(
    val fontSizeSp: Float = 12f,
    val keepaliveSecs: Int = 30,
    val keepaliveMax: Int = 10,
    val term: String = "xterm-256color",
)

/** Device-local preferences; loaded off the main thread. */
class AppSettings(context: Context, scope: CoroutineScope) {
    private val app = context.applicationContext
    private lateinit var prefs: SharedPreferences
    private val _terminal = MutableStateFlow(TerminalPrefs())
    val terminal: StateFlow<TerminalPrefs> = _terminal.asStateFlow()

    init {
        scope.launch(Dispatchers.IO) {
            prefs = app.getSharedPreferences("settings", Context.MODE_PRIVATE)
            _terminal.value = TerminalPrefs(
                fontSizeSp = prefs.getFloat("fontSize", 12f),
                keepaliveSecs = prefs.getInt("keepaliveSecs", 30),
                keepaliveMax = prefs.getInt("keepaliveMax", 10),
            )
        }
    }

    /** The terminal encoding the user picked for a host on this device. */
    fun encodingFor(hostId: String): String? =
        if (::prefs.isInitialized) prefs.getString("encoding.$hostId", null) else null

    fun rememberEncoding(hostId: String, encoding: String) {
        if (::prefs.isInitialized) prefs.edit { putString("encoding.$hostId", encoding) }
    }

    fun update(transform: (TerminalPrefs) -> TerminalPrefs) {
        val next = transform(_terminal.value)
        _terminal.value = next
        if (::prefs.isInitialized) {
            prefs.edit {
                putFloat("fontSize", next.fontSizeSp)
                putInt("keepaliveSecs", next.keepaliveSecs)
                putInt("keepaliveMax", next.keepaliveMax)
            }
        }
    }
}
