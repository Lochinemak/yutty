package xyz.n631023.yutty.session

import java.nio.ByteBuffer
import java.nio.CharBuffer
import java.nio.charset.Charset
import java.nio.charset.CharsetDecoder
import java.nio.charset.CodingErrorAction

/**
 * Converts between the host's encoding and the UTF-8 the emulator speaks.
 * The desktop knows two terminal encodings, `utf-8` and `gb18030`; for
 * UTF-8 bytes pass through untouched. Streaming: a character split across
 * two reads is decoded when its last byte arrives. Not thread-safe per
 * direction: one reader decodes output, input comes from one thread.
 */
class TerminalCodec(val encoding: String) {
    private val remote: Charset? = if (encoding == GB18030) Charset.forName("GB18030") else null

    private val output = remote?.let { Stream(it) }
    private val input = remote?.let { Stream(Charsets.UTF_8) }

    /** Host bytes → UTF-8 for the emulator. */
    fun decodeOutput(bytes: ByteArray): ByteArray =
        output?.decode(bytes)?.toString()?.toByteArray(Charsets.UTF_8) ?: bytes

    /** UTF-8 from the emulator (keys, IME text) → host bytes. */
    fun encodeInput(bytes: ByteArray): ByteArray {
        val r = remote ?: return bytes
        return encode(input!!.decode(bytes), r)
    }

    /** Text typed for the user (snippets) → host bytes. */
    fun encodeText(text: String): ByteArray = remote?.let { encode(CharBuffer.wrap(text), it) } ?: text.toByteArray(Charsets.UTF_8)

    private fun encode(chars: CharSequence, cs: Charset): ByteArray {
        val e = cs.newEncoder()
            .onMalformedInput(CodingErrorAction.REPLACE)
            .onUnmappableCharacter(CodingErrorAction.REPLACE)
        val out = e.encode(CharBuffer.wrap(chars))
        return ByteArray(out.remaining()).also { out.get(it) }
    }

    /** A decoder that keeps an incomplete trailing sequence for the next call. */
    private class Stream(cs: Charset) {
        private val decoder: CharsetDecoder = cs.newDecoder()
            .onMalformedInput(CodingErrorAction.REPLACE)
            .onUnmappableCharacter(CodingErrorAction.REPLACE)
        private var pending = ByteArray(0)

        fun decode(bytes: ByteArray): CharBuffer {
            val all = if (pending.isEmpty()) bytes else pending + bytes
            val src = ByteBuffer.wrap(all)
            val out = CharBuffer.allocate((all.size * decoder.maxCharsPerByte()).toInt() + 2)
            decoder.decode(src, out, false)
            pending = if (src.hasRemaining()) ByteArray(src.remaining()).also { src.get(it) } else ByteArray(0)
            // A sequence can never be longer than four bytes: anything
            // longer left over is garbage, not a split character.
            if (pending.size > 4) {
                decoder.reset()
                val flush = CharBuffer.allocate(pending.size * 2)
                decoder.decode(ByteBuffer.wrap(pending), flush, true)
                pending = ByteArray(0)
                flush.flip()
                out.put(flush)
            }
            out.flip()
            return out
        }
    }

    companion object {
        const val UTF8 = "utf-8"
        const val GB18030 = "gb18030"
    }
}

/**
 * Follows the host's bracketed-paste mode (`CSI ? 2004 h` / `l`) in the
 * output stream, across reads. A full reset (`ESC c`) turns it off.
 */
class BracketedPasteTracker {
    @Volatile var on = false
        private set

    private var state = 0
    private val params = StringBuilder()

    fun feed(bytes: ByteArray) {
        for (b in bytes) {
            val c = b.toInt() and 0xFF
            state = when (state) {
                0 -> if (c == 0x1B) 1 else 0
                1 -> when (c) {
                    '['.code -> 2
                    'c'.code -> { on = false; 0 }
                    0x1B -> 1
                    else -> 0
                }
                2 -> if (c == '?'.code) { params.setLength(0); 3 } else if (c == 0x1B) 1 else 0
                3 -> when {
                    c in '0'.code..'9'.code || c == ';'.code -> {
                        if (params.length < 64) params.append(c.toChar())
                        3
                    }
                    c == 'h'.code || c == 'l'.code -> {
                        if (params.split(';').contains("2004")) on = c == 'h'.code
                        0
                    }
                    c == 0x1B -> 1
                    else -> 0
                }
                else -> 0
            }
        }
    }
}
