package xyz.n631023.yutty.data.drive

import java.io.ByteArrayOutputStream
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import java.net.URLEncoder
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive

/**
 * The few Drive v3 calls sync needs, on the sync file in `appDataFolder`
 * (docs/protocol/drive.md). Blocking: call from an IO thread. Plain JVM so
 * the unit tests can run it against a local server.
 */
class DriveApi(
    private val api: String = "https://www.googleapis.com/drive/v3",
    private val upload: String = "https://www.googleapis.com/upload/drive/v3",
) {
    /** The token is no longer valid: get a fresh one and try once more. */
    class Unauthorized : IOException("Google token expired")

    /** Drive refused for a reason a new token will not fix (API off, scope missing). */
    class Refused(val status: Int, message: String) : IOException(message)

    /**
     * The sync file the desktop would pick (the first one listed: the
     * desktop asks the same question and takes `files[0]`), and how many
     * more share its name.
     */
    data class Found(val id: String, val md5: String?, val others: Int)

    fun find(token: String): Found? {
        val q = enc("name = '$FILE_NAME'")
        val url = "$api/files?spaces=appDataFolder&q=$q&fields=${enc("nextPageToken,files(id,md5Checksum)")}"
        val (status, body) = send("GET", url, token)
        check(status, body)
        val o = Json.parseToJsonElement(body.decodeToString()).jsonObject
        val files = o["files"]?.jsonArray.orEmpty().map { it.jsonObject }
        val first = files.firstOrNull() ?: return null
        val id = first.text("id") ?: throw IOException("Drive listed a file without an id")
        // More pages mean at least one more file of that name.
        val more = if (o.text("nextPageToken") != null) 1 else 0
        return Found(id, first.text("md5Checksum"), files.size - 1 + more)
    }

    /** The file's content; `null` when it went away since [find]. */
    fun download(token: String, id: String): ByteArray? {
        val (status, body) = send("GET", "$api/files/${enc(id)}?alt=media", token)
        if (status == 404) return null
        check(status, body)
        return body
    }

    /**
     * Replaces the file's content. Unconditional: Drive v3 has no
     * preconditions, so the caller reads the file back to verify. Returns
     * the raw response for the vault to judge; throws [Unauthorized] on 401.
     */
    fun update(token: String, id: String, content: ByteArray): Pair<Int, ByteArray> {
        val r = send("PATCH", "$upload/files/${enc(id)}?uploadType=media", token, content)
        if (r.first == 401) throw Unauthorized()
        return r
    }

    /** The account's email, for showing which Drive is in use. */
    fun email(token: String, userinfo: String = USERINFO): String? {
        val (status, body) = send("GET", userinfo, token)
        check(status, body)
        return Json.parseToJsonElement(body.decodeToString()).jsonObject.text("email")
    }

    private fun check(status: Int, body: ByteArray) {
        when {
            status in 200..299 -> {}
            status == 401 -> throw Unauthorized()
            status == 403 -> throw Refused(status, message(body) ?: "HTTP 403")
            else -> throw IOException("Google Drive: ${message(body) ?: "HTTP $status"}")
        }
    }

    private fun message(body: ByteArray): String? = runCatching {
        Json.parseToJsonElement(body.decodeToString()).jsonObject["error"]?.jsonObject?.text("message")
    }.getOrNull()

    private fun send(method: String, url: String, token: String, content: ByteArray? = null): Pair<Int, ByteArray> {
        val c = URL(url).openConnection() as HttpURLConnection
        try {
            // HttpURLConnection has no PATCH; Google's APIs accept the override.
            if (method == "PATCH") {
                c.requestMethod = "POST"
                c.setRequestProperty("X-HTTP-Method-Override", "PATCH")
            } else {
                c.requestMethod = method
            }
            c.connectTimeout = 20_000
            c.readTimeout = 60_000
            c.instanceFollowRedirects = true
            c.useCaches = false
            c.setRequestProperty("Authorization", "Bearer $token")
            if (content != null) {
                c.setRequestProperty("Content-Type", "application/json")
                c.doOutput = true
                c.setFixedLengthStreamingMode(content.size)
                c.outputStream.use { it.write(content) }
            }
            val status = c.responseCode
            val stream = if (status >= 400) c.errorStream else c.inputStream
            val body = stream?.use { input ->
                val out = ByteArrayOutputStream()
                val buf = ByteArray(64 * 1024)
                while (true) {
                    val n = input.read(buf)
                    if (n < 0) break
                    out.write(buf, 0, n)
                    if (out.size() > MAX_BODY) throw IOException("sync file is larger than ${MAX_BODY / (1 shl 20)} MiB")
                }
                out.toByteArray()
            } ?: ByteArray(0)
            return status to body
        } finally {
            c.disconnect()
        }
    }

    private fun JsonObject.text(k: String) = this[k]?.jsonPrimitive?.contentOrNull

    companion object {
        const val FILE_NAME = "netcatty-vault.json"
        const val USERINFO = "https://www.googleapis.com/oauth2/v3/userinfo"
        private const val MAX_BODY = 128 shl 20

        private fun enc(s: String) = URLEncoder.encode(s, "UTF-8").replace("+", "%20")
    }
}
