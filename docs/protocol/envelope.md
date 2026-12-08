# The encrypted file (`SyncedFile`)

This document covers everything outside the decrypted payload's CRDT data: the
outer JSON object, its plaintext metadata, the cryptography, and the checks
performed when a file is decrypted. The payload's internal structure is in
crdt-state.md and materialize.md.

## 1. Outer framing

Each provider stores exactly one object, named `netcatty-vault.json`
(`domain/sync.ts:837`), whose content is a JSON object with two members:

```json
{
  "meta":    { ...plaintext metadata, see §2... },
  "payload": "<standard base64 of ciphertext‖tag>"
}
```

* Whitespace is not significant. Depending on the provider the desktop writes
  it pretty-printed with two-space indentation (Gist, Google Drive, OneDrive:
  `infrastructure/services/adapters/GitHubAdapter.ts:375`,
  `GoogleDriveAdapter.ts:314`, `OneDriveAdapter.ts:427`) or compact (WebDAV,
  S3, plugin object storage: `WebDAVAdapter.ts:218`, `S3Adapter.ts:120`,
  `encryptedObjectStorageBridge.ts:30`). Readers MUST accept both.
* The WebDAV reader tolerates trailing garbage after the closing brace (left
  by non-truncating overwrites) by re-parsing the prefix up to the position
  the JSON parser complains about (`WebDAVAdapter.ts:32-49`). A foreign reader
  SHOULD tolerate trailing bytes after a complete top-level object on WebDAV;
  a foreign writer MUST NOT rely on that tolerance.
* No structural validation of `meta` happens at download time. Fields are read
  by property access where needed; unknown members are ignored and are not
  preserved by the desktop when it rewrites the file.

## 2. `meta` fields

Defined at `domain/sync.ts:246-259`; written at
`infrastructure/services/EncryptionService.ts:279-291`.

| Field | JSON type | Written by desktop as | Read semantics |
| --- | --- | --- | --- |
| `version` | number | `(previousVersion or 0) + 1`, where `previousVersion` is the `meta.version` of the file most recently downloaded from *that provider* in this cycle, or the device's local version counter if there was none (`convergentSyncRuntimeMethods.ts:698-706`). | Informational sequence number. Not used for optimistic concurrency by the built-in providers. Recorded as the provider's `lastSyncVersion` and in baselines (`convergentSyncRuntimeMethods.ts:259-296`). Plugin storage exposes it as the object "revision" string (`encryptedObjectStorageBridge.ts:115`). |
| `updatedAt` | number | `Date.now()` at encryption, ms since epoch. | Display; stored in baselines; **used as the HLC wall-clock input when the desktop converts a v1 file from this provider into CRDT writes** (`convergentSyncRuntimeMethods.ts:124-131`). |
| `deviceId` | string | The writer's device ID (the same ID it uses for CRDT dots). | Display/baselines; **embedded in the synthetic device ID `legacy:<provider>:<meta.deviceId>`** when a v1 file is converted (`convergentSyncRuntimeMethods.ts:97-99`). For v2 files it is informational only; it is not cross-checked against CRDT dots. |
| `deviceName` | string, optional | User-editable name, default `Netcatty (<platform>)`. | Display only. |
| `appVersion` | string | Netcatty's package version. | Not interpreted by readers. |
| `iv` | string | Standard base64 of the 12-byte GCM IV. | Decoded and used as the GCM nonce. |
| `salt` | string | Standard base64 of the 32-byte PBKDF2 salt. | Decoded and used as the PBKDF2 salt. |
| `algorithm` | string | `"AES-256-GCM"` | **Not checked** on read. |
| `kdf` | string | `"PBKDF2"` | **Not checked** on read (see §4). The type also allows `"Argon2id"`, which is not implemented anywhere. |
| `kdfIterations` | number, optional | `600000` | Used on read; if absent or falsy (`0`, `null`) the reader uses 600000 (`EncryptionService.ts:318-322`). |
| `syncSchemaVersion` | number, optional | `2`, present **iff** the payload contains `convergentSync` (`EncryptionService.ts:261-267, 290`). | Gates schema handling (§6). |

Foreign-writer requirements:

* `version` and `updatedAt` MUST be JSON numbers. (A string `version` would be
  string-concatenated by the desktop's `+ 1` on its next write.) A foreign
  writer SHOULD set `version` to the downloaded file's `version + 1`, or `1`
  if the provider had no file.
* `deviceId` SHOULD equal the foreign writer's CRDT device ID.
* `syncSchemaVersion` MUST be the JSON number `2` (not `"2"`, not `2.5`) and
  MUST be present exactly when `convergentSync` is.
* `kdfIterations` SHOULD be `600000`. The desktop honours any other positive
  integer on read, but a different value is untested and makes every decrypt
  slower or weaker.

## 3. Payload encryption

### 3.1 Key derivation

`EncryptionService.ts:102-134`, constants at `domain/sync.ts:825-834`.

```
password_bytes = UTF-8 encoding of the master password string
key = PBKDF2(PRF = HMAC-SHA-256,
             password = password_bytes,
             salt = base64decode(meta.salt),
             iterations = meta.kdfIterations or 600000,
             dkLen = 32 bytes)
```

* The password is the user's sync master password, identical on every device.
  There is no key wrapping, no per-file key, and no pepper.
* A **new random 32-byte salt is generated for every upload**
  (`EncryptionService.ts:268-272`), so every file — even two uploads of the
  same payload to two providers — has a different key. Readers derive the key
  per file (600000 iterations per decrypt).
* JavaScript strings may contain unpaired surrogates; the UTF-8 encoder
  replaces each with U+FFFD before hashing. A Rust implementation receives the
  password as valid Unicode and cannot reproduce that case; it only matters if
  a desktop user's password itself contained an unpaired surrogate.
* The local "master key config" (verification hash = base64 SHA-256 of the
  raw derived key, `EncryptionService.ts:148-152`) is device-local and never
  part of the sync file.

### 3.2 AES-256-GCM

`EncryptionService.ts:187-238`.

* Nonce: 12 random bytes, fresh per upload, stored in `meta.iv`.
* Tag length: 128 bits.
* AAD: **none**. Consequently `meta` is not authenticated: tampering with
  `meta` (for example removing `syncSchemaVersion`) is not detected by the
  cipher and is only caught by the consistency checks in §6.
* Output layout: `ciphertext ‖ tag` (the 16-byte tag appended, as WebCrypto
  produces it). The whole byte string is base64-encoded into `payload`.
  A reader splits the last 16 decoded bytes off as the tag.

### 3.3 Plaintext

* The plaintext is the UTF-8 encoding of `JSON.stringify(payload)`: compact
  JSON, no whitespace, no BOM (`EncryptionService.ts:275-276`).
* JSON string escaping on the desktop side: `"` and `\` escaped; U+0008,
  U+0009, U+000A, U+000C, U+000D as `\b \t \n \f \r`; other code units below
  U+0020 as `\u00xx` (lowercase hex); unpaired surrogates as `\udxxx`
  (lowercase hex); everything else, including `/`, U+007F, U+2028/U+2029,
  non-ASCII and astral characters, emitted literally as UTF-8.
* On read the desktop decodes UTF-8 **non-fatally**: a leading UTF-8 BOM is
  stripped and invalid byte sequences become U+FFFD (`EncryptionService.ts:86-88`).
  It then runs `JSON.parse`, under which duplicate object keys resolve to the
  last occurrence.
* A foreign writer MUST emit valid UTF-8 JSON without BOM. Key order and
  whitespace are free.

### 3.4 Base64

* Writer (desktop): standard alphabet (`A–Z a–z 0–9 + /`), `=` padding, no
  line breaks (`btoa`, `EncryptionService.ts:40-47`).
* Reader (desktop): WHATWG "forgiving base64" (`atob`,
  `EncryptionService.ts:52-59`): ASCII whitespace is removed; padding is
  optional; a length ≡ 1 (mod 4) after stripping, or any character outside the
  standard alphabet (including URL-safe `-` `_`), is an error.
* A foreign writer MUST emit standard padded base64. A foreign reader SHOULD be
  as lenient as the desktop.

### 3.5 Numbers

The desktop parses every JSON number as an IEEE-754 double. Consequences a
foreign implementation must mirror:

* Integers above 2^53 are rounded on read; `1.0`, `1e0` and `1` are the same
  number; `-0` serializes back as `0`.
* Counters, `wallTime` and `logical` are accepted when their *double value* is
  a safe integer, so `2.0` is a valid counter on read. A foreign writer MUST
  emit plain integer literals.
* A number literal that overflows a double (e.g. `1e400`) parses as Infinity,
  which is not a JSON value; inside a register this fails validation.
* Recommendation: represent JSON numbers as `f64` in Yutty's data model and
  compare them as doubles; do not use arbitrary-precision or `u64/i64`
  storage for user values, or Yutty's view will diverge from the desktop's.

## 4. KDF and algorithm identifiers

`decryptPayload` (`EncryptionService.ts:306-333`) never inspects `meta.kdf` or
`meta.algorithm`. It always runs PBKDF2-HMAC-SHA-256 and AES-256-GCM. A file
labelled `kdf: "Argon2id"` (or anything else) is therefore decrypted with a
PBKDF2 key, the GCM tag check fails, and the desktop reports a decryption
error ("master password may differ between devices",
`providerSyncMethods.ts:152`). There is no Argon2id code path in Netcatty at
this revision.

`kdfIterations` *is* honoured. Values the desktop's WebCrypto rejects (negative,
non-integer beyond WebIDL truncation, > 2^32−1) fail with a crypto error. The
exact WebIDL coercion of non-integer or string values is browser-defined and
was not tested; treat any value other than `600000` as unsupported.

## 5. `syncSchemaVersion` and the payload schema

* **Absent**: a v1 file. The payload is a plain snapshot. It MUST NOT contain a
  `convergentSync` member.
* **`2`**: a convergent file. The payload MUST contain `convergentSync`
  (crdt-state.md), and the rest of the payload MUST be its materialized
  snapshot.
* **Any other value** (including `null`, `"2"`, `3`): rejected by every
  desktop reader ("Unsupported sync schema version"). The migration planner
  additionally classifies an integer > 2 as "future" and anything else as
  "invalid" and blocks (`domain/convergentSync/migration.ts:156-162`).
* Writers on the desktop's legacy (v1) path refuse to overwrite a remote whose
  `syncSchemaVersion` is present: `2` requires the outgoing payload to carry an
  envelope ("Cloud data uses convergent sync v2. Enable or migrate convergent
  sync before uploading."), anything else is refused outright
  (`payload.ts:573-588`). Note this guard only protects remotes from *current*
  desktops; pre-v2 Netcatty releases ignore both fields and will overwrite a v2
  file with a v1 file (see sync-cycle.md).

## 6. What decryption validates, and every rejection

`decryptPayload` performs, in order (`EncryptionService.ts:306-333`):

1. base64-decode `meta.salt`, `meta.iv`, `payload` — error on invalid base64.
2. Derive the key (§3.1) — error if iterations are unusable.
3. AES-GCM decrypt — error on tag mismatch (wrong password, corrupted or
   truncated ciphertext, ciphertext shorter than the tag, wrong KDF label
   irrelevant as described in §4).
4. UTF-8 decode (non-fatal) and `JSON.parse` — error on invalid JSON.
5. `validateConvergentSyncPayload(meta, payload)` (`payload.ts:552-570`):
   * `syncSchemaVersion` absent and `payload.convergentSync` present (any
     value, including `null`) → **"Convergent sync envelope is present without
     schema metadata"**.
   * `syncSchemaVersion` absent and no envelope → accepted as v1; no further
     checks of the payload's shape.
   * `syncSchemaVersion` present and not the number 2 → **"Unsupported sync
     schema version: …"**.
   * `syncSchemaVersion === 2` and `convergentSync` falsy → **"Sync schema v2
     payload is missing its convergent envelope"**.
   * Otherwise the envelope is hydrated and fully validated against the
     snapshot; every error listed in validation.md can surface here.

The same validation runs **before encryption** on the desktop's own uploads
(`EncryptionService.ts:261-267`), so the desktop never emits a file it would
itself reject. A foreign writer SHOULD run its own validator on every outgoing
payload for the same reason.

A file that decrypts and validates can still be unusable for a particular
replica: merging it may raise "Dot origin mismatch" or "conflicting candidate
payloads" (merge.md). Those are not decrypt errors; they abort the desktop's
whole sync cycle.

## 7. Encryption pseudo-code (foreign writer)

```
fn seal(payload_json_utf8: bytes, password: str, prev_version: Option<f64>,
        device_id, device_name, app_version, has_envelope: bool) -> SyncedFile:
    salt = random(32); iv = random(12)
    key  = pbkdf2_hmac_sha256(utf8(password), salt, 600000, 32)
    ct_and_tag = aes256gcm_encrypt(key, iv, payload_json_utf8, aad = empty)  # tag appended
    meta = {
      version: prev_version.unwrap_or(0) + 1,
      updatedAt: now_ms(),
      deviceId: device_id, deviceName: device_name, appVersion: app_version,
      iv: b64std(iv), salt: b64std(salt),
      algorithm: "AES-256-GCM", kdf: "PBKDF2", kdfIterations: 600000,
    }
    if has_envelope: meta.syncSchemaVersion = 2
    return { meta, payload: b64std(ct_and_tag) }
```

## 8. Edge cases & test ideas

* Decrypt a desktop file; re-encrypt the identical plaintext with Yutty; have
  the desktop `decryptPayload` it. Repeat with a password containing astral
  characters, combining marks (no Unicode normalization is applied — NFC and
  NFD spellings are different passwords), and an empty password (whether the
  desktop's WebCrypto engine and UI accept an empty PBKDF2 password was not
  checked).
* `meta` with `kdfIterations` omitted, `0`, `null` → reader must use 600000.
* `meta.kdf = "Argon2id"` with a PBKDF2-encrypted payload → desktop still
  decrypts it (label ignored). Yutty should decide whether to match that
  leniency; it MUST NOT write such a label.
* `payload` base64 with embedded newlines, with padding removed, with URL-safe
  alphabet → desktop accepts the first two, rejects the third.
* Plaintext starting with a UTF-8 BOM → desktop strips it and parses;
  plaintext with an invalid UTF-8 byte inside a string → desktop parses with
  U+FFFD, which can then fail the snapshot check if the byte was in CRDT data.
* Plaintext JSON with a duplicated key (e.g. two `"hosts"`) → desktop keeps
  the last one. Check that Yutty's parser does the same or rejects.
* `syncSchemaVersion: 2` with `convergentSync: null`; schema absent with
  `convergentSync: {}`; `syncSchemaVersion: "2"`; `syncSchemaVersion: 3`.
* `meta.version` as a string, as `1.5`, absent → observe what the desktop
  writes next (`version` of its next upload).
* Two uploads of the same payload produce different `salt`, `iv` and
  `payload`; the desktop's verification compares decrypted state, not bytes.
* Truncated `payload` (drop the last base64 quantum) → GCM failure.
* Numbers: a field value `9007199254740993` written by Yutty is read by the
  desktop as `9007199254740992`; the snapshot check still passes only if
  Yutty wrote the same literal in the snapshot and the envelope. Test that
  Yutty's own re-read produces the same double.
* A lone surrogate inside a desktop-written string (e.g. a host label typed
  with a broken IME): the desktop emits `\udxxx`; many Rust JSON parsers
  reject it. Decide and test Yutty's fail-closed behaviour.
