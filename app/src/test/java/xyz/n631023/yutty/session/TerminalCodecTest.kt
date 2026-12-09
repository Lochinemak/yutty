package xyz.n631023.yutty.session

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

class TerminalCodecTest {
    private val gb = charset("GB18030")

    @Test
    fun utf8PassesThrough() {
        val c = TerminalCodec(TerminalCodec.UTF8)
        val b = "日志\u001b[0m".toByteArray()
        assertSame(b, c.decodeOutput(b))
        assertSame(b, c.encodeInput(b))
        assertArrayEquals("ls".toByteArray(), c.encodeText("ls"))
    }

    @Test
    fun gb18030OutputSurvivesSplitReads() {
        val c = TerminalCodec(TerminalCodec.GB18030)
        // Two-byte and four-byte characters, cut at every position.
        val text = "\u001b[1m中文𠀀日志\u001b[0m ok\r\n"
        val bytes = text.toByteArray(gb)
        for (cut in 0..bytes.size) {
            val c2 = TerminalCodec(TerminalCodec.GB18030)
            val out = c2.decodeOutput(bytes.copyOfRange(0, cut)) + c2.decodeOutput(bytes.copyOfRange(cut, bytes.size))
            assertEquals("cut $cut", text, out.decodeToString())
        }
        // One byte at a time.
        val out = bytes.fold(ByteArray(0)) { acc, b -> acc + c.decodeOutput(byteArrayOf(b)) }
        assertEquals(text, out.decodeToString())
    }

    @Test
    fun gb18030InputAndSnippets() {
        val c = TerminalCodec(TerminalCodec.GB18030)
        assertArrayEquals("中文".toByteArray(gb), c.encodeInput("中文".toByteArray()))
        // An IME commit split mid-character.
        val u = "日".toByteArray()
        assertArrayEquals(ByteArray(0), c.encodeInput(u.copyOfRange(0, 2)))
        assertArrayEquals("日".toByteArray(gb), c.encodeInput(u.copyOfRange(2, 3)))
        assertArrayEquals("echo 你好\r".toByteArray(gb), c.encodeText("echo 你好\r"))
        // Control keys are ASCII either way.
        assertArrayEquals(byteArrayOf(0x1b, '['.code.toByte(), 'A'.code.toByte()), c.encodeInput("\u001b[A".toByteArray()))
    }

    @Test
    fun brokenOutputDoesNotStall() {
        val c = TerminalCodec(TerminalCodec.GB18030)
        // A lead byte followed by an escape: replaced, the escape kept.
        val out = c.decodeOutput(byteArrayOf(0x81.toByte(), 0x1b, '['.code.toByte(), 'm'.code.toByte()))
        assertTrue(out.decodeToString().endsWith("\u001b[m"))
    }

    @Test
    fun bracketedPasteFollowsTheHost() {
        val t = BracketedPasteTracker()
        t.feed("prompt\u001b[?2004h$ ".toByteArray())
        assertTrue(t.on)
        t.feed("\u001b[?20".toByteArray())
        t.feed("04l".toByteArray())
        assertFalse(t.on)
        t.feed("\u001b[?1049;2004h".toByteArray())
        assertTrue(t.on)
        t.feed("\u001b[?1049l".toByteArray())
        assertTrue(t.on)
        t.feed("\u001bc".toByteArray())
        assertFalse(t.on)
    }
}
