package xyz.n631023.yutty.drive

import com.sun.net.httpserver.HttpExchange
import com.sun.net.httpserver.HttpServer
import java.net.InetSocketAddress
import java.net.URLDecoder
import org.junit.After
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Before
import org.junit.Test
import xyz.n631023.yutty.data.drive.DriveApi

/** [DriveApi] against a local stand-in for Drive v3, checking the requests it sends. */
class DriveApiTest {
    private lateinit var server: HttpServer
    private lateinit var api: DriveApi
    private val seen = mutableListOf<String>()

    /** What the next requests get, by method and path. */
    private var reply: (HttpExchange) -> Pair<Int, String> = { 500 to "" }
    private var lastBody = ByteArray(0)
    private var lastOverride: String? = null

    @Before
    fun start() {
        server = HttpServer.create(InetSocketAddress("127.0.0.1", 0), 0)
        server.createContext("/") { ex ->
            lastBody = ex.requestBody.readAllBytes()
            lastOverride = ex.requestHeaders.getFirst("X-HTTP-Method-Override")
            val q = ex.requestURI.rawQuery?.let { URLDecoder.decode(it, "UTF-8") }
            seen += "${ex.requestMethod} ${ex.requestURI.path}${q?.let { "?$it" } ?: ""} ${ex.requestHeaders.getFirst("Authorization")}"
            val (status, body) = reply(ex)
            val bytes = body.toByteArray()
            ex.sendResponseHeaders(status, if (bytes.isEmpty()) -1 else bytes.size.toLong())
            if (bytes.isNotEmpty()) ex.responseBody.use { it.write(bytes) }
            ex.close()
        }
        server.start()
        val base = "http://127.0.0.1:${server.address.port}"
        api = DriveApi(api = "$base/drive/v3", upload = "$base/upload/drive/v3")
    }

    @After
    fun stop() = server.stop(0)

    @Test
    fun findsTheFileTheDesktopWouldPick() {
        reply = { 200 to """{"files":[]}""" }
        assertNull(api.find("t1"))
        assertEquals(
            "GET /drive/v3/files?spaces=appDataFolder&q=name = 'netcatty-vault.json'&fields=nextPageToken,files(id,md5Checksum) Bearer t1",
            seen.last(),
        )

        reply = { 200 to """{"files":[{"id":"a","md5Checksum":"m1"}]}""" }
        assertEquals(DriveApi.Found("a", "m1", 0), api.find("t1"))
        // The first listed wins; the rest are counted, more pages count too.
        reply = { 200 to """{"files":[{"id":"b","md5Checksum":"m2"},{"id":"a"}],"nextPageToken":"x"}""" }
        assertEquals(DriveApi.Found("b", "m2", 2), api.find("t1"))
    }

    @Test
    fun downloadsAndReplacesContent() {
        reply = { 200 to "{\"v\":1}" }
        assertArrayEquals("{\"v\":1}".toByteArray(), api.download("t", "a/b"))
        assertEquals("GET /drive/v3/files/a/b?alt=media Bearer t", seen.last())
        reply = { 404 to "" }
        assertNull(api.download("t", "a"))

        reply = { 200 to "{}" }
        val (status, _) = api.update("t", "a", "new".toByteArray())
        assertEquals(200, status)
        assertEquals("POST /upload/drive/v3/files/a?uploadType=media Bearer t", seen.last())
        assertEquals("PATCH", lastOverride)
        assertArrayEquals("new".toByteArray(), lastBody)
        // Other statuses go to the vault to judge, except 401.
        reply = { 404 to """{"error":{"message":"File not found"}}""" }
        assertEquals(404, api.update("t", "a", "x".toByteArray()).first)
    }

    @Test
    fun errorsSayWhatToDo() {
        reply = { 401 to "" }
        assertThrows(DriveApi.Unauthorized::class.java) { api.find("old") }
        assertThrows(DriveApi.Unauthorized::class.java) { api.update("old", "a", ByteArray(0)) }
        reply = { 403 to """{"error":{"message":"Drive API has not been used"}}""" }
        val e = assertThrows(DriveApi.Refused::class.java) { api.download("t", "a") }
        assertEquals("Drive API has not been used", e.message)
        reply = { 503 to "" }
        assertThrows(java.io.IOException::class.java) { api.find("t") }

        reply = { 200 to """{"sub":"1","email":"me@example.com"}""" }
        assertEquals("me@example.com", api.email("t", "http://127.0.0.1:${server.address.port}/userinfo"))
    }
}
