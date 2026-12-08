# CRDT state and the `convergentSync` envelope

The decrypted payload of a schema-2 file contains a member `convergentSync`
holding the convergent (CRDT) state. This document fixes its JSON shape, the
names that may appear in it, and the exact string forms that the desktop
compares byte-for-byte.

Types: `domain/convergentSync/types.ts`. Register IDs:
`domain/convergentSync/registerId.ts`. Setting paths and canonical form:
`domain/convergentSync/serialization.ts`. Clock: `domain/convergentSync/clock.ts`.

## 1. Two forms of the same state

* **State form** (`ConvergentSyncStateV2`, `types.ts:78-87`): what a replica
  works on. Every value candidate carries its `value`. The desktop persists its
  local replica in this form with an extra `"schemaVersion": 2` member.
* **Envelope form** (`ConvergentSyncEnvelopeV2`, `types.ts:95-142`): what is
  inside the payload. Identical structure, but a winning field/setting value may
  be replaced by `"materialized": true` and is then taken from the adjacent
  snapshot during hydration (materialize.md §5–6). The envelope's `state`
  object has **no** `schemaVersion` member; the desktop supplies it internally.

Only the envelope form crosses the wire. A foreign implementation may keep any
internal representation, but its merge/materialize results must equal the
desktop's for the same input.

## 2. Envelope object

```text
convergentSync: {
  "schemaVersion": 2,                          // number, must be exactly 2
  "encoding": "materialized-winner-v1",        // string, must be exactly this
  "state": EnvelopeState
}
```

Unknown members of `convergentSync` are ignored and not preserved.

### 2.1 `EnvelopeState`

| Member | JSON type | Meaning |
| --- | --- | --- |
| `vector` | object: device ID → integer ≥ 1 | Version vector. |
| `dotOrigins` | object: device ID → object: decimal counter → register-ID string | Register identity of every allocated dot (§6). |
| `hlc` | `HLC` | State clock: ≥ every candidate HLC. |
| `collections` | object: collection name → `{ "entities": object: entity ID → Entity }` | Entity collections (§3). Missing member is read as `{}`. |
| `settings` | object: encoded setting path → `Register` | Settings leaves (§5). Missing member is read as `{}`. |
| `stringCollections` | object: collection name → `{ "entries": object: string → Entry }` | String collections (§3). Missing member is read as `{}`. |

`vector`, `dotOrigins` and `hlc` are mandatory. Unknown members are ignored.

### 2.2 Nested types

```text
Dot      = { "deviceId": string (non-empty), "counter": integer (1 .. 2^53-1) }
HLC      = { "wallTime": integer (0 .. 2^53-1), "logical": integer (0 .. 2^53-1) }

Register = { "candidates": [ Candidate, ... ] }          // at least one

Candidate (value, inline)        = { "dot": Dot, "context": [Dot...], "hlc": HLC, "value": JSON }
Candidate (value, compacted)     = { "dot": Dot, "context": [Dot...], "hlc": HLC, "materialized": true }
Candidate (tombstone)            = { "dot": Dot, "context": [Dot...], "hlc": HLC, "tombstone": true }

Entity = {
  "presence": Register,          // values must be exactly true
  "position": Register,          // optional; values string or finite number
  "fields":   { field name → Register }   // may be {}
}

Entry = {                        // string-collection entry
  "presence": Register,
  "position": Register           // optional
}
```

Candidate member rules (details and error messages in validation.md):

* `tombstone` may be absent, `false` or `true`. Absent and `false` both mean
  "value candidate". The desktop writes value candidates **without** a
  `tombstone` member and tombstones with `"tombstone": true`.
* A tombstone MUST NOT have a `value` member or a `materialized` member.
* A value candidate has exactly one of `value` (any JSON value, including
  `null`) or `"materialized": true`. `materialized` with any other value
  (including `false`) is rejected.
* `context` is an array (possibly empty) of dots; order is irrelevant on read.
* Unknown members of candidates, registers, entities and entries are ignored
  on read and dropped on rewrite.
* A falsy `position` member (`null`, `false`, `0`) is read as "no position
  register" (`payload.ts:488-490`), which then normally fails the witness rule;
  writers MUST omit the member rather than write `null`.

## 3. Collections

### 3.1 Entity collections

Exactly these ten names may appear under `collections`
(`payload.ts:45-56`); any other name is rejected on hydration and on
materialization:

| Collection | Entity identity (entity ID) taken from |
| --- | --- |
| `hosts` | `id` |
| `keys` | `id` |
| `identities` | `id` |
| `proxyProfiles` | `id` |
| `snippets` | `id` |
| `notes` | `id` |
| `portForwardingRules` | `id` |
| `browserBookmarks` | `id` |
| `groupConfigs` | **`path`** |
| `monitorPanels` | `id` |

The listed order is also the order in which the desktop converts collections
into writes (mutations.md).

Representation of one snapshot object `obj` with entity ID `E`:

* `E` must be a non-empty string; it is the key under `entities`.
* Every top-level member of `obj` except the identity member `id` becomes one
  field register, keyed by the member name, whose value is the member's JSON
  value (objects and arrays are atomic: a nested change rewrites the whole
  field). A field register named `id` is forbidden.
* For `groupConfigs`, `path` is the identity **and also an ordinary field**
  (`path` field register = `E`). Any `id` member a groupConfig object might
  carry is discarded: the converter overwrites `id` with the path and
  materialization strips `id` again (`payload.ts:90-101, 217-220`). A foreign
  writer MUST keep the `path` field equal to the entity ID.
* For `hosts`, the desktop removes `lastConnectedAt` before conversion
  (`domain/sync.ts:444-457`); it is device-local telemetry and never becomes a
  field register.
* Fields whose value is `undefined` in the desktop's in-memory model are
  dropped by JSON normalization; they never become registers.

### 3.2 String collections

Exactly these three names may appear under `stringCollections`
(`payload.ts:58-62`):

| Collection | Content |
| --- | --- |
| `customGroups` | host-group path strings |
| `snippetPackages` | snippet package names |
| `noteGroups` | note group names |

Each distinct non-empty string is one entry key. Non-string array elements in
a snapshot are ignored by every converter.

### 3.3 Which keys exist where

A collection or entity key may be present with only tombstoned registers; a
deleted entity keeps its presence tombstone **and all its field registers**
(they are not tombstoned by a delete). A collection object whose `entities`
map is empty (or a string collection with empty `entries`) is valid on read;
the desktop never produces one (its merge drops empty collections and its
mutations only create a collection together with an entity/entry).

## 4. Register addresses and register IDs

Every register has an address. Its **register ID** is the JavaScript
`JSON.stringify` of a string array built from the address
(`registerId.ts:4-24`):

| Register | Array (then JSON-stringified) |
| --- | --- |
| entity presence | `["entity-presence", collection, entityId]` |
| entity position | `["entity-position", collection, entityId]` |
| entity field | `["entity-field", collection, entityId, field]` |
| setting | `["setting", seg1, seg2, …, segN]` (decoded path segments, *not* the encoded path) |
| string-entry presence | `["string-entry-presence", collection, value]` |
| string-entry position | `["string-entry-position", collection, value]` |

The desktop recomputes this string from a register's structural location and
compares it with `===` against `dotOrigins` (validation.md), so a foreign
writer MUST reproduce it exactly:

* `[` then the elements separated by `,` then `]`. **No spaces** anywhere.
* Each element is a JSON string literal: `"` + escaped content + `"`.
* Escaping, applied per UTF-16 code unit:
  * `"` → `\"`; `\` → `\\`;
  * U+0008 → `\b`, U+0009 → `\t`, U+000A → `\n`, U+000C → `\f`, U+000D → `\r`;
  * any other code unit U+0000–U+001F → `\u` + 4 **lowercase** hex digits
    (e.g. U+0001 → `\u0001`, U+001B → `\u001b`);
  * an **unpaired** surrogate code unit → `\u` + 4 lowercase hex digits
    (e.g. `\ud800`) — not representable in a Rust `String`; see below;
  * everything else is emitted literally: `/` is **not** escaped, U+007F is
    not escaped, U+2028/U+2029 are not escaped, non-ASCII and astral
    characters are not escaped (they appear as themselves, i.e. as UTF-8 in
    the file).

Examples (left: address; right: the register ID string *value*):

```text
setting ["theme"]                                 ["setting","theme"]
setting ["terminal","fontSize"]                   ["setting","terminal","fontSize"]
setting ["a","b~c/d"]                             ["setting","a","b~c/d"]
entity-field hosts / h1 / label                   ["entity-field","hosts","h1","label"]
string-entry-presence customGroups / é            ["string-entry-presence","customGroups","é"]
entity-field hosts / a"b\c<U+0001>😀 / x/y         ["entity-field","hosts","a\"b\\c\u0001😀","x/y"]
```

Inside the file the register ID is itself a JSON string value, so it appears
escaped a second time on the wire, e.g. `"1": "[\"setting\",\"theme\"]"`.
Comparison is on the decoded string value, not on the wire bytes.

Remarks:

* Because elements are JSON-quoted, register IDs are collision-free even when
  names contain `,`, `"`, `]` or `/`.
* The kind strings are lowercase with hyphens exactly as shown.
* Unpaired surrogates: JavaScript allows them in IDs and values; Rust `String`
  does not. If a desktop file contains one, a Rust reader will typically fail
  to parse the file (fail closed). Yutty never produces them.
* serde_json's string escaper happens to match these rules for valid Unicode
  (lowercase `\u00xx`, `/` and U+2028 unescaped), but this should be pinned by
  tests rather than assumed.

## 5. Settings paths

The nested `settings` object of the snapshot is flattened into leaf
registers. A **setting path** is a non-empty array of non-empty strings.

### 5.1 Encoding (`serialization.ts:287-305`)

```
encode(path):
    require path non-empty and every segment non-empty
    for each segment: replace every "~" with "~0", then every "/" with "~1"
    return "/" + join(segments, "/")

decode(s):
    require s starts with "/" and s != "/"
    segments = split(s[1..], "/")
    for each segment: replace every "~1" with "/", then every "~0" with "~"
    path = segments
    require encode(path) == s        // canonical-form rule
    return path
```

* The encoded path is the key under `state.settings`.
* **Canonical-form rule**: a key is accepted only if re-encoding its decoded
  segments reproduces it exactly. Thus `~` must be followed by `0` or `1`
  (`"/a~2"` and `"/a~"` are rejected as non-canonical), and empty segments
  (`"/a//b"`, `"/a/"`, `"//"`) are rejected because `encode` refuses empty
  segments. `"/"` alone is rejected.
* Examples: `["key/with~escapes"]` ↔ `/key~1with~0escapes`;
  `["terminal","fontSize"]` ↔ `/terminal/fontSize`; `["~1"]` ↔ `/~01`.
* Segments are arbitrary strings otherwise (`__proto__`, `0`, spaces, astral
  characters are all fine).

### 5.2 Leaf rule

When a snapshot's `settings` object is flattened (mutations.md §7):

* a member whose value is a **non-empty plain object** is descended into;
* every other value — string, number, boolean, `null`, **any array**, **an
  empty object `{}`** — is a leaf whose whole value is one register;
* the root itself contributes nothing unless it is a non-empty object.

The set of live (non-tombstone-winning) setting paths is kept prefix-free by
the mutation rules; when concurrency violates that, materialization picks a
prefix-free subset (materialize.md §4).

## 6. `dotOrigins`

```text
dotOrigins = {
  "<deviceId>": { "1": "<register ID>", "2": "<register ID>", ..., "<N>": "<register ID>" },
  ...
}
```

* For every device in `vector` with counter `N`, `dotOrigins[device]` has
  **exactly** `N` members, keyed `"1"` … `"N"` (plain decimal, no leading
  zeros, no sign, no other keys), each a non-empty register-ID string.
* No device may appear in `dotOrigins` that is absent from `vector`.
* Meaning: dot `(device, k)` was allocated to the register whose ID is
  `dotOrigins[device]["k"]`. A candidate's own dot and every dot in its
  context must point to the candidate's own register.
* `dotOrigins` is never pruned; it grows by one entry per write.
* Two replicas that disagree on the register of the same dot cannot be merged
  ("Dot origin mismatch"); see merge.md and sync-cycle.md (lineage hazards).

## 7. Hybrid logical clock

* Format: `{"wallTime": W, "logical": L}`, both non-negative safe integers;
  `W` is milliseconds since the Unix epoch.
* Order: compare `wallTime`, then `logical` (numerically).
* State HLC: the maximum of every HLC ever issued by or merged into the state.
  Every candidate HLC must be ≤ the state HLC.
* **Tick rule** (`clock.ts:83-98`), applied once per register write with the
  device's current wall-clock time `now`:

  ```
  tick(current, now):
      n = (now is finite) ? floor(max(0, now)) : 0
      if n > 2^53 - 1: error "Hybrid logical clock wall time is out of range"
      if n > current.wallTime: return { wallTime: n, logical: 0 }
      if current.logical >= 2^53 - 1: error "Hybrid logical clock counter exhausted"
      return { wallTime: current.wallTime, logical: current.logical + 1 }
  ```

  The new value becomes both the state HLC and the written candidate's HLC.
  A batch of writes at the same `now` therefore gets `(now,0), (now,1), …`
  when `now` is ahead of the state clock, or `(W, L+1), (W, L+2), …` when it is
  not. Wall time never moves the clock backwards
  (`convergentSync.test.ts:1254-1262`).
* Merge: the merged state HLC is the larger of the two (merge.md).
* The desktop's `now` is `Date.now()` for its own writes and `meta.updatedAt`
  of the remote file when it converts a v1 file.

## 8. Canonical serialization (desktop output order)

Order is irrelevant for acceptance (validation.md §6), but reproducing the
desktop's canonical order makes byte-level oracle comparison possible
(`serialization.ts:446-542`):

* Map keys (vector, collections, entities, fields, settings, string
  collections, entries) sorted in code-unit order; `dotOrigins` devices in
  code-unit order and counters in numeric order.
* Candidates in each register sorted by dot: device ID (code units), then
  counter.
* Each candidate's `context` sorted the same way.
* Value objects recursively key-sorted (code units); arrays keep their order.
* Member order inside a candidate: `dot`, `context`, `hlc`, then
  `tombstone`/`value`/`materialized`; inside a dot: `deviceId`, `counter`;
  inside an HLC: `wallTime`, `logical`; inside an entity: `presence`,
  `position`, `fields`.
* Caveat: in JavaScript, object members whose names are canonical array
  indices (`"0"`, `"7"`, `"10"`, …) are always serialized first in ascending
  numeric order, regardless of sorting. Desktop output therefore lists such
  keys (e.g. a device ID `"42"`, the counter keys in `dotOrigins`, a field
  named `"1"`) before all other keys. A byte-comparison harness must either
  reproduce this or compare parsed JSON.

## 9. Example

A single device `dev-a` at wall time 1700000000000 creates host `h1`
(`label: "A"`, `port: 22`, position 0), group `prod` (position 0) and setting
`terminal.fontSize = 14`. Counters are allocated fields-in-name-order, then
position, then presence (mutations.md). Decrypted payload (compacted form; the
desktop's output, re-indented):

```json
{
  "hosts": [{ "id": "h1", "label": "A", "port": 22 }],
  "keys": [], "identities": [], "proxyProfiles": [], "monitorPanels": [],
  "snippets": [], "customGroups": ["prod"], "snippetPackages": [],
  "notes": [], "noteGroups": [], "portForwardingRules": [],
  "browserBookmarks": [], "groupConfigs": [],
  "settings": { "terminal": { "fontSize": 14 } },
  "syncedAt": 1700000000000,
  "convergentSync": {
    "schemaVersion": 2,
    "encoding": "materialized-winner-v1",
    "state": {
      "vector": { "dev-a": 7 },
      "dotOrigins": { "dev-a": {
        "1": "[\"entity-field\",\"hosts\",\"h1\",\"label\"]",
        "2": "[\"entity-field\",\"hosts\",\"h1\",\"port\"]",
        "3": "[\"entity-position\",\"hosts\",\"h1\"]",
        "4": "[\"entity-presence\",\"hosts\",\"h1\"]",
        "5": "[\"string-entry-position\",\"customGroups\",\"prod\"]",
        "6": "[\"string-entry-presence\",\"customGroups\",\"prod\"]",
        "7": "[\"setting\",\"terminal\",\"fontSize\"]"
      } },
      "hlc": { "wallTime": 1700000000000, "logical": 6 },
      "collections": { "hosts": { "entities": { "h1": {
        "presence": { "candidates": [ { "dot": { "deviceId": "dev-a", "counter": 4 }, "context": [],
                       "hlc": { "wallTime": 1700000000000, "logical": 3 }, "value": true } ] },
        "position": { "candidates": [ { "dot": { "deviceId": "dev-a", "counter": 3 }, "context": [],
                       "hlc": { "wallTime": 1700000000000, "logical": 2 }, "value": 0 } ] },
        "fields": {
          "label": { "candidates": [ { "dot": { "deviceId": "dev-a", "counter": 1 }, "context": [],
                      "hlc": { "wallTime": 1700000000000, "logical": 0 }, "materialized": true } ] },
          "port":  { "candidates": [ { "dot": { "deviceId": "dev-a", "counter": 2 }, "context": [],
                      "hlc": { "wallTime": 1700000000000, "logical": 1 }, "materialized": true } ] }
        } } } } },
      "settings": { "/terminal/fontSize": { "candidates": [ { "dot": { "deviceId": "dev-a", "counter": 7 },
                     "context": [], "hlc": { "wallTime": 1700000000000, "logical": 6 }, "materialized": true } ] } },
      "stringCollections": { "customGroups": { "entries": { "prod": {
        "presence": { "candidates": [ { "dot": { "deviceId": "dev-a", "counter": 6 }, "context": [],
                       "hlc": { "wallTime": 1700000000000, "logical": 5 }, "value": true } ] },
        "position": { "candidates": [ { "dot": { "deviceId": "dev-a", "counter": 5 }, "context": [],
                       "hlc": { "wallTime": 1700000000000, "logical": 4 }, "value": 0 } ] } } } } }
    }
  }
}
```

Replacing each `"materialized": true` with the corresponding inline `"value"`
(`"A"`, `22`, `14`) yields an equally valid file.

## 10. Edge cases & test ideas

* Register IDs for names containing `"`, `\`, U+0000, U+001F, U+007F, U+2028,
  `/`, `,`, `]`, astral characters (`😀`, `𝔘`), combining sequences, and
  very long strings: build a state in Yutty, have the desktop validate it.
* Entity IDs, field names, setting segments and string entries equal to
  `__proto__`, `constructor`, `toString`, `hasOwnProperty`, `0`, `00`, `10`,
  `-1`, `1.5`, `NaN` (as strings).
* Device IDs that are integer-like (`"42"`), contain `:` (`"a:1"`), or are
  astral-only; confirm dot keys stay unique and canonical ordering matches.
* Setting keys `"/a~2"`, `"/a~"`, `"/a//b"`, `"/"`, `""`, `"a"` (no leading
  slash), `"/~01"`, `"/~10"` → which are rejected.
* `groupConfigs` entity whose `path` field differs from the entity ID, or is
  tombstoned → desktop hydration cannot find the snapshot entity (see
  materialize.md); must never be produced.
* A `hosts` entity with a `lastConnectedAt` field register written by a
  foreign writer: the desktop accepts it if the snapshot matches, but will
  never update or delete it — must never be produced.
* An entity collection present with `"entities": {}`; a string collection
  present with `"entries": {}`; both absent.
* `position` member set to `null` / `0` / `{}`; `presence` missing.
* Candidate with `"tombstone": false` and a `value`; with `"tombstone": true`
  and `"value": null`; with `"materialized": false`.
* HLC with `wallTime` 0, with `logical` at 2^53−1 (next local tick must fail
  unless the wall clock is ahead), with `wallTime` 2^53 (rejected).
* Example in §9 with Yutty producing byte-identical canonical JSON (after
  accounting for §8's integer-key caveat).
