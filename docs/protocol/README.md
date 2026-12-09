# Netcatty encrypted sync file — interoperability specification

This directory specifies, as observable behaviour, the encrypted cloud-sync
file that the desktop application **Netcatty** reads and writes, so that
**Yutty** (an independent Rust/Android implementation) can join the same vault
without being rejected by the desktop and without corrupting desktop data.

## Provenance and licensing

Netcatty is GPL-3.0. Yutty is not a derivative of it. These documents were
written by observing the desktop's behaviour (reading its source and running
its domain functions as a black-box oracle) and describing the data formats,
invariants and algorithms in original prose and pseudo-code. Nothing here is a
copy or line-by-line translation of Netcatty code or comments. Source
references of the form `path:line` point into the Netcatty repository at
commit `b2658ab7e` so a reviewer can check each claim; they are citations, not
content to be ported. Implement from this text, not from the cited code.

## Scope

In scope:

* The outer file (`SyncedFile`) and its plaintext metadata.
* Key derivation and AES-GCM encryption of the payload.
* The decrypted payload: the materialized "v1 snapshot" plus the encrypted
  convergent-sync envelope (`convergentSync`, schema v2).
* The CRDT state carried by the envelope: data model, register identities,
  validation, merge, winner selection, materialization, compaction/hydration.
* How a device authors changes (mutations), including the snapshot-diff path.
* The round-trip contract of a sync cycle, the top-level keys that live
  outside the CRDT, and the lineage hazards that make a replica unmergeable.

Out of scope: provider transports (GitHub Gist, Google Drive, OneDrive,
WebDAV, S3, SMB, plugin storage) beyond the file name and outer JSON framing;
OAuth; the desktop's local storage of its replica; plugin-sidecar and AI-chat
internal semantics (they are treated as opaque pass-through data); the
desktop's v1 "smart merge" for non-convergent devices.

## Documents

| File | Contents |
| --- | --- |
| [envelope.md](envelope.md) | Outer `SyncedFile` JSON, `meta` fields, KDF/AES-GCM, base64, plaintext encoding, schema-version gating, decrypt-time rejections. |
| [crdt-state.md](crdt-state.md) | JSON shape of `convergentSync` and every nested type; collection names and identity fields; register-ID strings (exact `JSON.stringify` form); setting-path encoding; HLC; `dotOrigins`. |
| [validation.md](validation.md) | Every invariant the desktop checks when it hydrates a state, with the error it raises, and the snapshot-equals-materialization fingerprint. |
| [merge.md](merge.md) | Register merge, state merge, same-dot equivalence, causal context, winner function, conflicts, algebraic properties. |
| [mutations.md](mutations.md) | How a device writes: counters, `dotOrigins`, HLC tick, contexts; upsert/delete/settings/string entries; no-op suppression; snapshot-diff ("legacy") conversion. |
| [materialize.md](materialize.md) | Deriving the plaintext snapshot from a state; ordering; settings assembly; envelope compaction (`materialized: true`) and hydration. |
| [sync-cycle.md](sync-cycle.md) | The desktop's round trip as a contract for a foreign client; keys outside the CRDT; no-upload rule; verification; lineage/rollback hazards; per-provider independence; `meta` usage. |
| [resolve.md](resolve.md) | From a saved host to the connection to open: group defaults, identities and keys, auth method, placeholders, keepalive, proxies and jump hosts. |
| [forwarding.md](forwarding.md) | Port-forwarding rules as saved, how Yutty dials proxies and chains jump hosts, and how it runs local, remote and dynamic forwards. |
| [drive.md](drive.md) | Where the desktop keeps the sync file in Google Drive (`appDataFolder`), and how Yutty authorizes, reads, writes and verifies it. |
| [webdav.md](webdav.md) | Where the desktop keeps the sync file on a WebDAV server, its Basic/Digest/token authentication and padded writes, and how Yutty reads, conditionally writes and verifies it. |
| [terminal.md](terminal.md) | Snippets (fields, the exact bytes a snippet is typed as) and terminal encodings (`charset` → UTF-8 or GB18030). |
| [conflicts.md](conflicts.md) | Which concurrent writes the desktop lists as conflicts, in what order, which are secret, and how picking one resolves it. |
| [groups.md](groups.md) | Host groups: the tree, and what renaming or moving a group writes |
| [host-icons.md](host-icons.md) | Host icons: the detected OS, a manual OS or symbol, the icon colour, and how detection runs after login |

Each document ends with an "Edge cases & test ideas" section listing inputs to
run against the desktop oracle.

## Conventions used in every document

* **MUST / MUST NOT / SHOULD / MAY** are used in the RFC 2119 sense, from the
  point of view of a *foreign writer* (Yutty) unless stated otherwise.
* **"The desktop"** means Netcatty's renderer code that runs identically under
  its Electron and Tauri backends. All sync crypto and CRDT logic lives in the
  TypeScript renderer; the Rust backend only moves the already-encrypted file
  bytes (`rust/crates/netcatty-sync/src/lib.rs:4`).
* **Code-unit order.** Wherever this specification says strings are "compared"
  or "sorted", it means lexicographic comparison of the strings' **UTF-16 code
  unit** sequences (a proper prefix sorts first). This is what JavaScript's
  `<` operator and the default `Array.prototype.sort()` do. It differs from
  Rust's `str` ordering (UTF-8 bytes = code-point order) whenever a string
  contains characters at or above U+10000 *and* characters in
  U+E000–U+FFFF: e.g. `"\u{1F600}"` (surrogates `D83D DE00`) sorts **before**
  `"\u{FF61}"` in code-unit order but after it in code-point order. A Rust
  implementation must compare `s.encode_utf16()` sequences.
* **JSON value.** `null`, booleans, strings, finite IEEE-754 doubles, arrays
  and objects of JSON values. The desktop parses all numbers as doubles; a
  foreign implementation SHOULD do the same (see envelope.md §"Numbers").
* **JSON equality** (written `≡`): two JSON values are equal when they have the
  same type and: numbers are equal as doubles (so `-0 ≡ 0`, `1.0 ≡ 1`,
  `1e2 ≡ 100`); strings have identical code-unit sequences; arrays have equal
  length and pairwise-equal elements *in order*; objects have the same set of
  keys and equal values per key, **key order ignored**. This is exactly the
  equality obtained by comparing key-sorted `JSON.stringify` output
  (`domain/convergentSync/json.ts:42-62`).
* **Own-key maps.** Every map in the format (vectors, collections, entities,
  fields, settings, entries, `dotOrigins`) is keyed by arbitrary non-empty
  strings. Keys such as `__proto__`, `constructor`, `toString`, `0`, `10` are
  ordinary keys; the desktop deliberately treats them as plain data
  (`domain/convergentSync/record.ts:5-25`,
  `convergentSync.test.ts:1229-1252`). A Rust implementation should simply
  use ordinary maps.

## Terminology

**Device / device ID.** A replica author. Identified by a non-empty string. The
desktop generates a random UUID (`crypto.randomUUID()`, lowercase hyphenated)
once per installation and stores it locally (`domain/sync.ts:872-874`). The
desktop also invents *synthetic* device IDs when it converts snapshot diffs:
`legacy:<provider>:<meta.deviceId>`, `legacy-local:<deviceId>`,
`legacy-provider:<provider>:<meta.deviceId>` (see mutations.md).

**Counter.** Per-device positive integer, incremented by exactly one for every
register write the device authors, across all register kinds.

**Dot.** The pair `(deviceId, counter)` that uniquely names one register write.
Its textual key is `deviceId + ":" + decimal(counter)`. Because the counter is
all digits, splitting at the last `:` is unambiguous, so the key is injective.

**Version vector (`vector`).** Map device ID → highest counter of that device
contained in the state. Every counter from 1 to that value must still be
*witnessed* by the state (validation.md).

**`dotOrigins`.** Map device ID → (map decimal counter → register ID). Records,
for every dot ever allocated, which register it was written to. Used to detect
dot reuse and register-identity mismatches.

**HLC (hybrid logical clock).** Pair `{wallTime, logical}` of non-negative
safe integers. `wallTime` is milliseconds since the Unix epoch. Compared
lexicographically. The state carries one HLC (the maximum ever issued or
merged); every candidate carries the HLC issued for it.

**Register (multi-value register, MV-register).** The unit of conflict. Holds a
non-empty list of *candidates* that are mutually concurrent (none has observed
another).

**Candidate.** One write retained in a register: its `dot`, its `context`, its
`hlc`, and either a `value` (value candidate) or `tombstone: true` (tombstone
candidate).

**Context.** The set of dots of the *same register* that the writer had
observed when it wrote the candidate. A candidate whose dot appears in another
retained or merged candidate's context is superseded.

**Winner.** The single candidate chosen for materialization by a total order
(any value beats any tombstone; then HLC; then device ID; then counter).

**Conflict.** A register with at least two candidates whose values are not all
JSON-equal (all tombstones count as one value).

**Register address / register ID.** The structural location of a register
(entity presence, entity position, entity field, setting, string-entry
presence, string-entry position) and its canonical string form, a
`JSON.stringify`-encoded array (crdt-state.md).

**Entity collection.** One of ten fixed collections of JSON objects (`hosts`,
`keys`, …). An **entity** is identified by its entity ID (`id`, or `path` for
`groupConfigs`) and is represented by a **presence** register (value `true` or
tombstone), an optional **position** register (string or number, used only for
ordering) and one register per **field** (top-level property other than the
identity).

**String collection.** One of three fixed collections of strings
(`customGroups`, `snippetPackages`, `noteGroups`). Each **entry** is keyed by
the string itself and has a presence register and an optional position
register.

**Setting path.** A non-empty list of non-empty strings naming a leaf of the
nested `settings` object. Stored under its **encoded setting path** (RFC
6901-style pointer, e.g. `/terminal/fontSize`). Each path is one register;
the set of live paths is kept prefix-free.

**State.** The full CRDT replica (`ConvergentSyncStateV2`): `vector`,
`dotOrigins`, `hlc`, `collections`, `settings`, `stringCollections`, every
candidate carrying an inline value.

**Envelope.** The encrypted-payload representation of a state
(`convergentSync`): the same structure, except winning field/setting values
that are already present in the snapshot may be replaced by
`"materialized": true` (compaction).

**Snapshot (materialized v1 snapshot).** The plain arrays/objects next to the
envelope in the payload (`hosts`, `keys`, …, `settings`) as an old (v1)
Netcatty would read them. It MUST equal the materialization of the envelope's
state; the desktop rejects the file otherwise.

**Materialization.** The deterministic function state → snapshot.

**Hydration.** Envelope + snapshot → state (reinserting compacted values),
followed by full validation and the snapshot-equality check.

**Payload.** The decrypted JSON object: snapshot + `syncedAt` + optional
non-CRDT keys + `convergentSync`.

**v1 / legacy file.** A file without `meta.syncSchemaVersion` and without
`convergentSync`; written by old Netcatty versions, by desktops that have not
migrated, and by a desktop that *downgraded* from convergent sync.

**Provider.** One cloud backend holding one file. Each provider's file is an
independent copy; the desktop syncs all connected providers in one cycle.

**Baseline (provider baseline).** The last snapshot + state a device verified
on a given provider. Needed to turn a later v1 file from that provider into
causal writes.

## MUST / MUST NOT checklist for a foreign writer

Envelope and crypto (envelope.md)

1. MUST write `meta` with `version` (number), `updatedAt` (ms, number),
   `deviceId`, `appVersion`, `iv`, `salt`, `algorithm: "AES-256-GCM"`,
   `kdf: "PBKDF2"`, `kdfIterations: 600000`, and `syncSchemaVersion: 2`
   (the number, not a string) whenever the payload carries `convergentSync`.
2. MUST derive the key with PBKDF2-HMAC-SHA-256 over the UTF-8 password, a
   fresh 32-byte random salt, 600000 iterations, 32-byte output; MUST use a
   fresh 12-byte random IV; MUST store `ciphertext ‖ 16-byte tag` as standard
   padded base64 in `payload`; MUST NOT use AAD.
3. MUST encrypt the UTF-8 (no BOM) JSON text of the payload.
4. MUST NOT write `kdf: "Argon2id"` or any KDF other than PBKDF2: the desktop
   ignores `kdf` and will simply fail to decrypt.
5. MUST NOT write a file whose `convergentSync` is present while
   `syncSchemaVersion` is absent, or vice versa.

CRDT state (crdt-state.md, validation.md)

6. MUST use only the ten entity collections and three string collections
   listed in crdt-state.md; MUST NOT store an `id` field register; MUST NOT
   use empty strings as any key, device ID or setting-path segment.
7. MUST produce register-ID strings in `dotOrigins` byte-for-byte identical to
   JavaScript `JSON.stringify([...])` of the register address (crdt-state.md).
8. MUST keep `vector`, `dotOrigins` and the retained candidates/contexts
   exactly consistent: every counter `1..vector[d]` of every device is
   allocated in `dotOrigins` to exactly one register and is witnessed by a
   candidate dot or a context dot *of that register* (the exact-witness rule).
9. MUST NOT garbage-collect: never drop a register, a tombstone, an entity or a
   context entry. State only grows.
10. MUST NOT reuse a dot. Persist the replica (with newly allocated counters)
    durably **before** uploading anything that contains them, and run at most
    one sync cycle at a time per device ID.
11. MUST NOT write under a desktop's device ID or under any `legacy:`,
    `legacy-local:` or `legacy-provider:` synthetic ID. SHOULD use a fresh
    random UUID per installation and SHOULD exclude the replica and device ID
    from OS backup/restore (Android Auto Backup), or rotate the device ID
    whenever a restore is detected.
12. MUST keep candidate HLCs ≤ state HLC, counters/wallTime/logical within
    `0..2^53-1`, presence values exactly `true`, position values strings or
    finite numbers.

Snapshot (materialize.md)

13. MUST write a snapshot that is exactly the materialization of the state:
    same present entities, same field sets and values, same **array order**,
    `groupConfigs` without `id`, no `lastConnectedAt` (unless the state
    actually has such a field register — it never should), string collections
    in materialized order, settings assembled with the prefix rules.
14. SHOULD always emit all thirteen collection arrays (empty when empty) and
    `syncedAt`, because old v1 clients expect them.
15. MAY compact winning field/setting values with `"materialized": true`; if it
    does, MUST mark only the register's winner and only when the snapshot
    holds a JSON-equal value at that location. MUST NOT mark presence or
    position candidates. Writing every value inline is always accepted.

Authoring (mutations.md)

16. MUST give every new candidate the full causal context of the register it
    replaces and MUST replace the register's candidate list with the single
    new candidate.
17. MUST tick the state HLC once per register write from a millisecond
    wall clock, never decreasing it.
18. MUST refresh the entity/entry presence register whenever it changes any
    field or position of an entity/entry (add-wins semantics), and MUST NOT
    refresh it for no-op writes.
19. MUST tombstone every overlapping live setting path when setting a path,
    and every live descendant when deleting one.
20. MUST NOT write a `lastConnectedAt` host field (desktop strips it before
    conversion).
20a. MUST round-trip every member of every entity it received, including
    members it does not understand: an entity upsert is a full replacement and
    tombstones every field it omits.
20b. When authoring by snapshot diff, MUST omit (not empty, not `null`) every
    collection it does not manage, and MUST either omit `settings` or supply
    the complete settings tree: an omitted member means "unknown", a present
    one is authoritative and deletes whatever it lacks.
20c. SHOULD suppress no-op writes exactly as the desktop does (mutations.md
    §10); in particular MUST NOT emit entity deletes for entities that are not
    currently present.

Sync cycle (sync-cycle.md)

21. MUST merge the latest remote state of a provider before uploading to it,
    and MUST verify by re-downloading that the provider's vector dominates
    what was uploaded; on failure merge and retry.
22. MUST fail closed on any validation or merge error: do not upload, do not
    "repair" by overwriting the remote with a local-only state.
23. MUST NOT upload a state of an older lineage over a remote that was
    re-migrated (counter restart); MUST treat a v2→v1 transition of a provider
    file as a lineage event requiring explicit handling.
24. SHOULD omit `aiSessions`, `pluginSidecars` and `syncMeta` from its uploads
    unless it implements the desktop's three-way merges for them (omission is
    treated by the desktop as "unchanged"; a stale copy is treated as a
    deletion).
25. MUST NOT upload a v1 (envelope-less) file to a provider that holds a v2
    file.

## Using the desktop as an oracle

Every behaviour in these documents can be checked by running the desktop's
pure domain functions under Node with `tsx` from a Netcatty checkout
(e.g. `node --import tsx script.ts` importing
`domain/convergentSync/index.ts`): `validateConvergentSyncPayload`,
`hydrateConvergentSyncEnvelope`, `mergeConvergentSyncStates`,
`applyConvergentMutations`, `materializeConvergentSyncState`,
`materializeSyncPayloadFromConvergentState`, `withConvergentSyncEnvelope`,
`diffLegacySyncPayload`, and `EncryptionService.encryptPayload` /
`decryptPayload`. A conformance suite should feed Yutty-produced files to
`decryptPayload` (which also validates) and compare Yutty's merge and
materialization outputs with the oracle's canonical serialization
(`serializeConvergentSyncState`).
