package xyz.n631023.yutty.files

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Test
import xyz.n631023.yutty.session.RemotePath
import xyz.n631023.yutty.session.shellQuote
import xyz.n631023.yutty.ui.files.modeString

class RemotePathTest {
    private fun p(s: String) = RemotePath(s.toByteArray())

    @Test
    fun childrenAndParents() {
        assertEquals("/home/demo/logs", p("/home/demo").child("logs").display)
        assertEquals("/etc", p("/").child("etc").display)
        assertEquals("/home/demo", p("/home/demo/logs").parent()!!.display)
        assertEquals("/", p("/home").parent()!!.display)
        assertEquals("/home", p("/home/demo/").parent()!!.display)
        assertNull(p("/").parent())
        assertEquals(listOf("/", "home", "demo"), p("/home/demo").ancestors().map { it.name })
        assertEquals("中文.md", p("/srv/中文.md").name)
    }

    @Test
    fun namesThatAreNotUtf8SurviveTheRoundTrip() {
        val latin1 = byteArrayOf('c'.code.toByte(), 'a'.code.toByte(), 'f'.code.toByte(), 0xE9.toByte())
        val path = p("/srv").child(latin1)
        val expected = "/srv/".toByteArray() + latin1
        assertArrayEquals(expected, path.bytes)
        assertEquals(path, RemotePath(expected))
        // Two names that display the same (both lossy) stay distinct.
        val other = p("/srv").child(byteArrayOf('c'.code.toByte(), 'a'.code.toByte(), 'f'.code.toByte(), 0xFF.toByte()))
        assertEquals(path.display, other.display)
        assertNotEquals(path, other)
        assertNotEquals(path.key, other.key)
        assertArrayEquals("/srv".toByteArray(), path.parent()!!.bytes)
    }

    @Test
    fun bytesAreDefensivelyCopied() {
        val raw = "/a".toByteArray()
        val path = RemotePath(raw)
        raw[1] = 'b'.code.toByte()
        path.bytes[1] = 'c'.code.toByte()
        assertEquals("/a", path.display)
    }

    @Test
    fun modes() {
        assertEquals("rw-r--r--", modeString(0x81A4)) // 0100644
        assertEquals("rwxr-xr-x", modeString(0x41ED)) // 040755
        assertEquals("rwsr-xr-x", modeString(0x89ED)) // 04755
        assertEquals("rwxrwxrwt", modeString(0x43FF)) // 041777
        assertEquals("rw-r-S---", modeString(0x05A0)) // 02640
    }

    @Test
    fun shellQuotingHandlesSafeAndSpecialPaths() {
        assertEquals("''", shellQuote(""))
        assertEquals("/var/log/nginx/error.log", shellQuote("/var/log/nginx/error.log"))
        assertEquals("'/srv/my folder/a.txt'", shellQuote("/srv/my folder/a.txt"))
        assertEquals("'/srv/it'\\''s/file\$1'", shellQuote("/srv/it's/file\$1"))
        assertEquals("'/srv/中文/文档.md'", shellQuote("/srv/中文/文档.md"))
    }
}
