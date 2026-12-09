package xyz.n631023.yutty.ui.files

/** The permission bits as `ls -l` shows them, without the type letter. */
internal fun modeString(mode: Int): String {
    val chars = CharArray(9)
    val letters = "rwxrwxrwx"
    for (i in 0 until 9) chars[i] = if (mode and (1 shl (8 - i)) != 0) letters[i] else '-'
    if (mode and 0x800 != 0) chars[2] = if (chars[2] == 'x') 's' else 'S'
    if (mode and 0x400 != 0) chars[5] = if (chars[5] == 'x') 's' else 'S'
    if (mode and 0x200 != 0) chars[8] = if (chars[8] == 'x') 't' else 'T'
    return String(chars)
}
