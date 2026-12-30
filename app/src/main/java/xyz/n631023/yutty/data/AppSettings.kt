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

const val DEFAULT_FONT_SP = 13f

@Immutable
data class TerminalPrefs(
    val fontSizeSp: Float = DEFAULT_FONT_SP,
    /** A [xyz.n631023.yutty.ui.theme.TerminalThemes] id. */
    val themeId: String = "yutty-night",
    val keepaliveSecs: Int = 30,
    val keepaliveMax: Int = 10,
    /** Seconds to wait before auto-reconnecting a dropped SSH terminal; 0 disables. */
    val reconnectSecs: Int = 0,
    /** Optional command sent automatically when opening the local terminal. */
    val localStartupCommand: String = "",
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
                fontSizeSp = prefs.getFloat("fontSize", DEFAULT_FONT_SP),
                themeId = prefs.getString("terminalTheme", null) ?: "yutty-night",
                keepaliveSecs = prefs.getInt("keepaliveSecs", 30),
                keepaliveMax = prefs.getInt("keepaliveMax", 10),
                reconnectSecs = prefs.getInt("reconnectSecs", 0),
                localStartupCommand = prefs.getString("localStartupCommand", null).orEmpty(),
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
                putString("terminalTheme", next.themeId)
                putInt("keepaliveSecs", next.keepaliveSecs)
                putInt("keepaliveMax", next.keepaliveMax)
                putInt("reconnectSecs", next.reconnectSecs)
                putString("localStartupCommand", next.localStartupCommand)
            }
        }
    }
}
