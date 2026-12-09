package xyz.n631023.yutty.data

import android.content.Context
import android.content.SharedPreferences
import androidx.core.content.edit
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject

/**
 * Terminals opened on this device, newest first: saved hosts by ID, typed-in
 * servers by address. Kept on the phone only; never synced, never secrets.
 */
class RecentConnections(context: Context, private val scope: CoroutineScope) {
    private val app = context.applicationContext
    private lateinit var prefs: SharedPreferences
    private val state = MutableStateFlow<List<String>>(emptyList())

    /** Host IDs, or [QuickTarget.id]s, newest first. */
    val ids: StateFlow<List<String>> = state.asStateFlow()

    init {
        scope.launch(Dispatchers.IO) {
            prefs = app.getSharedPreferences("recents", Context.MODE_PRIVATE)
            // Anything recorded while this loaded goes first.
            state.update { (it + read(prefs.getString(KEY, null))).distinct().take(MAX) }
        }
    }

    fun record(host: HostSummary) {
        if (host.id == LocalTerminal.ID) return
        state.update { (listOf(host.id) + it.filterNot { id -> id == host.id }).take(MAX) }
        save()
    }

    fun forget(id: String) {
        state.update { it.filterNot { x -> x == id } }
        save()
    }

    fun clear() {
        state.value = emptyList()
        save()
    }

    private fun save() {
        val json = JSONArray().apply { state.value.forEach { put(JSONObject().put("id", it)) } }.toString()
        scope.launch(Dispatchers.IO) { if (::prefs.isInitialized) prefs.edit { putString(KEY, json) } }
    }

    private fun read(json: String?): List<String> = runCatching {
        val a = JSONArray(json ?: return emptyList())
        (0 until a.length()).mapNotNull { a.optJSONObject(it)?.optString("id")?.takeIf(String::isNotEmpty) }
    }.getOrDefault(emptyList())

    private companion object {
        const val KEY = "connections"
        const val MAX = 10
    }
}
