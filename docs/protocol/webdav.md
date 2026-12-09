# WebDAV transport

How the desktop keeps the sync file on a WebDAV server, and how Yutty reads
and writes it. The file itself (envelope, CRDT, cycle) is the same as on the
other stores: [envelope.md](envelope.md), [sync-cycle.md](sync-cycle.md).
As elsewhere, Netcatty is described from observed behaviour; `path:line`
references point into Netcatty at commit `b2658ab7e` (the Tauri backend
`rust/crates/netcatty-sync/src/webdav.rs` and the Electron reference
`electron/bridges/cloudSyncBridge.cjs:18-391`, which behave the same for
everything below). They are citations, not code to port.

## 1. Configuration

The desktop's `WebDAVConfig` (`domain/sync.ts:74-83`):

| field | meaning |
| --- | --- |
| `endpoint` | The folder URL. Trimmed; without `http://`/`https://` it gets `https://`. |
| `authType` | `basic` (also when absent), `digest` or `token`. |
| `username`, `password` | For Basic and Digest. |
| `token` | For `token`: sent as `Authorization: Bearer <token>`. |
| `allowInsecure` | Desktop-only: accept any TLS certificate. Yutty does not offer it. |

As for S3, the configuration is device-local and never part of the sync
payload. Yutty keeps its own copy in the sealed replica (`sync.webdav`),
outside the shared state; switching stores keeps it.

## 2. Where the file lives

```
url = endpoint (scheme added, trailing "/" removed) + "/netcatty-vault.json"
```

There is no prefix setting: the endpoint is the folder. The endpoint's path
is used as typed. Yutty additionally percent-encodes characters that cannot
appear in a URL as typed (spaces, non-ASCII), keeps existing `%XX` escapes,
and refuses an address with a query, a fragment or credentials in it (the
user name and password have their own fields).

## 3. Authentication

* **Basic**: `Authorization: Basic base64(username ":" password)`, the
  credentials encoded as **UTF-8** (RFC 7617). The desktop switched to
  UTF-8 after Latin-1 broke non-ASCII passwords; Yutty does the same.
* **Token**: `Authorization: Bearer <token>`.
* **Digest** (RFC 7616): the first request goes without credentials; the
  server's `401` carries `WWW-Authenticate: Digest realm=…, nonce=…, qop=…`.
  The request is sent again with the response computed for that challenge,
  and later requests reuse the nonce with an increasing `nc`. The desktop
  answers MD5 and MD5-sess with `qop=auth` (or the RFC 2069 form without
  `qop`). Yutty answers the same and also SHA-256 and SHA-256-sess, choosing
  the strongest challenge offered; it does not answer `auth-int`-only
  challenges, and it never persists a nonce. A second `401` is final.

## 4. What the desktop does

* **Download**: `PROPFIND Depth: 0` on the file; `404` means no file.
  Otherwise `GET`, decoded as text. Empty text means no file. The text is
  parsed **leniently**: the first complete JSON value is taken and anything
  after it is ignored, because some servers overwrite a file in place
  without truncating it, leaving the tail of an older, longer file after
  the JSON.
* **Upload**: compact JSON (`JSON.stringify(syncedFile)`),
  `Content-Type: application/octet-stream`, never conditional:
  1. `PUT` to `netcatty-vault.json.tmp` (padded with spaces to at least that
     temp file's current length), `MOVE` it onto the file with
     `Overwrite: T`, and read the file back. If it holds exactly the body
     followed only by whitespace, done.
  2. Otherwise (no `MOVE`, or the check failed): delete the temp file if
     there is one, then `PUT` the file in place padded with spaces to at
     least the current file's length, read it back and check as above; up to
     three attempts, growing the padding if a concurrent writer made the file
     longer.
* No `ETag`, `If-Match` or locking is ever used. The desktop does create the
  file when there is none.

So a file written by the desktop may end in spaces, and, from an older or
interrupted write, in arbitrary bytes after the JSON. Yutty's reader
(`envelope::parse_file`) takes the first JSON value and ignores the rest,
as the desktop does.

## 5. What Yutty does

Only `GET` and `PUT` are used (Android's HTTP stack has no `PROPFIND` or
`MOVE`). A cycle follows sync-cycle.md §3 and is the same engine as S3's
(s3.md §5), with these WebDAV specifics:

1. **Download**: `GET` the file, with `If-None-Match: <ETag>` when Yutty
   has the file cached and nothing to upload, to skip the key derivation.

   | status | meaning |
   | --- | --- |
   | `2xx`, non-blank body | the sync file |
   | `2xx` blank body, `404` | no file |
   | `304` | unchanged since the last read |
   | `401`, `403` | `credentials` |
   | `3xx` | error: the server redirects (Yutty does not follow) |
   | other | `network` |

2. **Merge** as with any store. No file, or a schema-1 file: nothing is
   written, ever. Yutty never creates `netcatty-vault.json`.
3. **Upload** only when the engine asks for one: a single in-place `PUT` of
   compact JSON, `Content-Type: application/octet-stream` as the desktop,
   **padded with spaces to the length of the file just read**, so a server
   that does not truncate cannot leave a tail. The file read just before is
   kept as a local backup first. The request carries a precondition:
   * `If-Match: <ETag>` when the file was read with a strong `ETag`;
   * `If-Match: *` otherwise (no `ETag`, or a weak `W/` one, which strong
     comparison would never match): replace only an existing file, so a
     file deleted meanwhile is not created again.

   | status | meaning | next |
   | --- | --- | --- |
   | `2xx` | stored | `GET` again (never conditional) and require dominance |
   | `412` | someone wrote first, or the file is gone | next round from step 1 |
   | `423` | locked by another client | next round from step 1 |
   | `404`, `409` | the file or its folder was deleted meanwhile | stop (`noFile`); never recreate it |
   | `401`, `403` | `credentials` | stop |
   | other | `network` | stop |

   A server that cannot evaluate `If-Match` either ignores it (the
   verification download then does the work, as with Drive) or refuses
   every conditional write. Yutty tells the second case from a real
   conflict: the same precondition refused twice in a row with the same
   `ETag` read in between means no one else wrote. It then stops sending
   `If-Match` to that server (until its settings change) and relies on the
   verification download.
4. **Verify**: every upload is followed by a full download; the engine
   requires the stored file to dominate what it uploaded, and otherwise
   merges what it finds and uploads again (at most three uploads per cycle,
   with the desktop's jitter).

The desktop's own writes are unconditional, so a desktop write that lands
between Yutty's `PUT` and its verification download replaces Yutty's file.
As with S3 and Drive, nothing is lost: Yutty's changes stay in its replica
and are written again by the next round or the next cycle, and the
desktop's next download merges them.

## 6. Edge cases & test ideas

* Endpoint without scheme, with trailing slashes, with spaces or non-ASCII
  in the path, with `user:pass@`, with a query.
* Basic with a non-ASCII password; token with surrounding spaces.
* Digest: MD5 and SHA-256 RFC 7616 vectors, the RFC 2617 vector, a header
  listing Basic and Digest, a challenge without `qop`, `auth-int` only,
  unknown algorithm, stale nonce (`401` again with a new nonce).
* A file padded with spaces or followed by garbage; a blank file.
* `412` once (another writer), `412` twice with the same `ETag` (no
  `If-Match` support), weak `ETag`, no `ETag` at all.
* `404`/`409` to the `PUT`: stop, nothing created.

Rust: `crates/yutty-vault/src/webdav.rs` and `crates/yutty-ffi/src/sync.rs`
tests.
