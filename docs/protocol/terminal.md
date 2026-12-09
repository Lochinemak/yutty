# Terminal: snippets and encodings

What the desktop's terminal does with two things a vault carries for it:
snippets and a host's `charset`. As elsewhere, Netcatty is described from
observed behaviour; `path:line` references are citations into the Netcatty
repository, not code to port.

## 1. Snippets

Collection `snippets` (`domain/models/connection.ts:386-408`). The fields
that matter for typing one into a terminal:

| Field | Meaning |
| --- | --- |
| `label`, `command` | Name and text. `command` may hold several lines. |
| `package` | A path the desktop groups snippets under. Shown, searched. |
| `noAutoRun` | `true`: paste without pressing Enter. |
| `multiLineRunMode` | `lineDelay`: type several lines one by one. Anything else, or absent, means paste. |
| `kind` | `script`: source for the desktop's automation engine, not text. |
| `targets`, `targetGroups`, `targetsAllHosts`, `shortkey`, `trigger`, … | Desktop features (broadcast, shortcuts, triggers). Yutty ignores them. |

The terminal's picker lists every snippet, matches the query against
label, command and package (case-insensitive) and sorts by label
(`components/terminal/composeBarHelpers.ts:10-20`).

### 1.1 The bytes a snippet becomes

From the terminal's snippet path (`components/Terminal.tsx` around
`shouldDelayAutoRunSnippetInput`, `components/terminal/terminalHelpers.ts:531-539`,
and the backend's `split_line_writes`):

1. Line endings are normalized: CRLF and lone CR become LF.
2. **Paced**: when Enter will be pressed (`!noAutoRun`), the mode is
   `lineDelay`, and the text without one trailing LF still contains an LF,
   append CR, then split. Every CR, LF or CRLF ends one write, which ends
   in CR; a trailing partial line is its own write. The writes go out
   **250 ms** apart.
3. **Pasted** otherwise: when the text contains an LF and the host has
   turned on bracketed paste (`CSI ? 2004 h`), wrap it in `ESC [200~` …
   `ESC [201~`. Then, unless `noAutoRun`, append CR *outside* the markers,
   so the shell takes it as Enter. One write.

Yutty follows this exactly, with these choices of its own:

* It learns the bracketed-paste mode by watching the output for
  `CSI ? … 2004 … h/l` (a full reset `ESC c` turns it off), since the
  emulator does not expose it.
* A `script` snippet is listed but cannot be run.
* Snippets queue: a second one waits until the first is fully typed.
* Snippets are read-only on the phone.

## 2. Encodings

A host's `charset` (inheritable from its group, resolve.md §3) chooses how
terminal bytes are read. The desktop knows exactly two encodings
(`domain/terminalEncodingPreference.ts`):

* Lower-case, trim. If the value looks like a locale, also take its codeset:
  the text after the first `.` that is followed by at least one character
  before any `@` (`zh_CN.GBK@euro` → `gbk`).
* Drop everything but `a-z0-9` from each candidate. `gb18030`, `gbk`,
  `gb2312`, `cp936`, `ms936` → **GB18030**. `utf8`, `utf` → **UTF-8**.
  Anything else, or nothing → UTF-8.
* The user can switch a terminal between the two. The choice is remembered
  per host, on that device only.

Yutty:

* Decodes host output as GB18030 and hands the emulator UTF-8. Keys, IME
  text and snippets are encoded back to GB18030. Both directions stream: a
  character split across reads is decoded when its last byte arrives.
* Undecodable bytes become U+FFFD and decoding goes on.
* Sends `LANG=en_US.UTF-8` only to UTF-8 hosts, so a GB18030 host's own
  locale decides what programs print.
* Lets the user's remembered choice win even when the charset is not one
  the desktop recognizes. The desktop would ignore the choice in that one
  case. It is a device-local preference either way.
* Does not use the encoding for SFTP file names yet.

## 3. Edge cases & test ideas

* A snippet of one line ending in CRLF, with `lineDelay`: not paced; with
  bracketed paste on it is pasted bracketed (it contains an LF).
* `noAutoRun` with `lineDelay`: pasted, never paced.
* `\n\n` paced: two writes of a lone CR.
* GB18030 output cut at every byte position; four-byte sequences; a lead
  byte followed by `ESC`.
* `CSI ? 1049 ; 2004 h` turns bracketed paste on; `CSI ? 1049 l` leaves it.

Rust: `crates/yutty-vault/src/snippets.rs` and `hosts.rs` tests. Kotlin:
`app/src/test/.../session/TerminalCodecTest.kt`. Emulator: the dev server's
`gbk` and `bracket on|off` commands; it logs every line it receives.
