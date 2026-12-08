# Materialization, compaction and hydration

Materialization turns a state into the plain "v1 snapshot" that sits next to
the envelope in every schema-2 payload (and that old Netcatty versions read).
The desktop rejects a file whose snapshot differs from the materialization of
its state (validation.md §D), so Yutty's materializer must agree with the
desktop's exactly, including array order.

Sources: `domain/convergentSync/state.ts:830-1135` (materialization),
`domain/convergentSync/payload.ts:204-254` (payload assembly),
`payload.ts:256-534` (compaction and hydration).

## 1. Entity collections

For each entity collection in the state, independently:

```
entities_out = []
for E in entity IDs of the collection:
    ent = entities[E]
    if not present(ent.presence): continue                 # deleted or never live
    obj = { "id": E }
    for f in field names of ent:
        w = winner(ent.fields[f])
        if w is a value candidate: obj[f] = w.value        # tombstone winner: member omitted
    p = winner(ent.position) if ent.position exists
    pos = (p is a value candidate and p.value is a string or number) ? p.value : NONE
    entities_out += (E, pos, obj)
sort entities_out by (pos, E) using compare_position then code-unit order of E
collection snapshot = [obj for each entry, in that order]
```

* **Presence** decides membership: an entity appears iff its presence winner
  is a value (`true`). With a presence conflict (delete vs. update) the value
  wins, so the entity appears.
* **Fields**: every field whose winner is a value appears with that value
  (deep copy, no transformation). A field whose winner is a tombstone is
  absent. There is no merging of nested objects: field values are atomic.
* **`id` member**: always set to the entity ID. Member order in the output
  object is irrelevant (the snapshot check sorts keys); the desktop's objects
  happen to start with `id` except that JavaScript lists integer-like member
  names first.
* **Ordering** (`state.ts:830-841, 1085-1087`):

  ```
  compare_position(a, b):          # a, b ∈ number | string | NONE
      both NONE            -> equal
      a NONE               -> a after b
      b NONE               -> a before b
      both numbers         -> numeric order (as doubles; 0 and -0 are equal)
      a number, b string   -> a before b      # all numbers precede all strings
      a string, b number   -> a after b
      both strings         -> UTF-16 code-unit order
  ties (equal positions, or both NONE) -> entity ID in UTF-16 code-unit order
  ```

  Example: positions `f:-0.5, c:2, e:2, a:10, b:"a", d:NONE` →
  `f, c, e, a, b, d`. Entity IDs are unique, so the order is total and
  stable-sort questions do not arise.
* A collection that exists in the state but has no present entity
  materializes as `[]`; a collection absent from the state also yields `[]`
  in the payload (§3).

## 2. String collections

Same as entities, with the entry string as both content and tie-breaker
(`state.ts:1097-1129`):

```
for s in entry keys: if present(entry.presence): items += (s, position_value_or_NONE)
sort by compare_position, then s in code-unit order
snapshot = [s, ...]
```

## 3. Payload assembly

`materializeSyncPayloadFromConvergentState` (`payload.ts:204-254`) builds the
decrypted payload's snapshot part:

| Member | Value |
| --- | --- |
| `hosts`, `keys`, `identities`, `proxyProfiles`, `monitorPanels`, `snippets`, `notes`, `portForwardingRules`, `browserBookmarks` | the materialized array, `[]` if the state has no such collection |
| `groupConfigs` | the materialized array with the **`id` member removed** from every object (the `path` member, a normal field, remains) |
| `customGroups`, `snippetPackages`, `noteGroups` | the materialized string array, `[]` if absent |
| `settings` | the assembled settings object (§4); the member is **omitted** when it would be `{}` |
| `syncedAt` | caller-supplied timestamp (ms) |
| `syncMeta`, `aiSessions`, `pluginSidecars` | only when supplied by the caller; not derived from the state (sync-cycle.md) |
| `convergentSync` | added afterwards by compaction (§5) |

All thirteen collection members are always emitted, even when empty. Before
assembling, the desktop refuses a state containing a collection name outside
the allowed ten/three ("Unsupported convergent entity collection" /
"Unsupported convergent string collection").

## 4. Settings assembly

`state.ts:905-1032`.

```
active = []
for k in sorted_code_units(keys of state.settings):
    w = winner(settings[k])
    if w is a value candidate: active += (k, decode(k), w)

# choose a prefix-free subset, most recent writes first
order = active sorted by: w descending under merge.md §4 compare
                          (i.e. HLC desc, then device ID desc, then counter desc),
                          ties by k ascending
selected = {}
for e in order:
    if some strict prefix of e.path is in selected: skip        # an ancestor already won
    if some selected path has e.path as a strict prefix: skip   # a descendant already won
    selected += e.path

# build the object
out = {}
for e in active (in k order) where e.path in selected:
    node = out
    for seg in e.path[..-1]:
        node[seg] = node[seg] if it exists (it is necessarily a plain object) else {}
        node = node[seg]
    node[last(e.path)] = deep_copy(e.w.value)
settings = out   # omitted from the payload if empty
```

* **Leaves**: every selected register is a leaf, whatever its value type —
  arrays, `{}`, `null`, and even non-empty objects are inserted atomically.
* **Prefix conflicts** (only possible through concurrency, since writes keep
  the live set prefix-free): the path whose winner is "newest" under the
  winner order wins; overlapping paths are hidden, non-overlapping siblings
  survive. E.g. concurrent `/terminal = "atomic"` (HLC `(100,0)`, device `a`)
  and `/terminal/fontSize = 14` (HLC `(100,0)`, device `z`),
  `/terminal/fontFamily = "Mono"` (HLC `(100,1)`, device `z`): the ranking is
  `fontFamily`, `fontSize` (device `z` > `a`), `/terminal`; both leaves are
  selected, and `/terminal` is skipped because it has a selected descendant →
  `{terminal: {fontFamily: "Mono", fontSize: 14}}`
  (`convergentSync.test.ts:859-920`). Each overlapping group is reported as a
  `setting-structure` conflict listing all paths in the group.
* Hidden registers keep their values in the state; they reappear if the
  winning overlapping path is later tombstoned.
* Insertion cannot hit a non-object intermediate because the selected set is
  prefix-free (the desktop has an error for it, "Setting path … overlaps an
  atomic parent value", which is unreachable for valid states).
* Integer-like setting keys (`"0"`, `"10"`) are ordinary object members; JSON
  member order is irrelevant.

## 5. Envelope compaction (`materialized: true`)

`createConvergentSyncEnvelope` (`payload.ts:313-398`). Input: a canonical
state `S` and the payload snapshot `P` built from it (§3). First it re-checks
`fingerprint(materialize(S)) == fingerprint(P)` (validation.md §D) and the
allowed collection names. Then every register is copied candidate by
candidate:

| Register kind | Candidate | Output |
| --- | --- | --- |
| any | tombstone | `{dot, context, hlc, "tombstone": true}` |
| presence, position | value | `{dot, context, hlc, "value": v}` — **never compacted** |
| entity field | value | `{dot, context, hlc, "materialized": true}` **iff** it is the register's winner **and** the snapshot entity of the same collection with the same identity exists **and** that object's member named like the field is a JSON value ≡ `v`; otherwise `{dot, context, hlc, "value": v}` |
| setting | value | same rule, with the snapshot value found by walking `P.settings` along the path through own members of plain objects |

Consequences:

* Fields of deleted entities are always inline (no snapshot element).
* Non-winning (concurrent) candidates are always inline, so alternative values
  of a conflict stay inside the ciphertext
  (`payloadMigration.test.ts:247-269`).
* A shadowed setting register (hidden by a prefix conflict) can still be
  compacted if the snapshot happens to contain an equal value at its path
  inside the winning ancestor's atomic object; hydration reproduces it
  exactly, so this is harmless.
* `vector`, `dotOrigins` and `hlc` are copied verbatim.

**Foreign writers** MAY skip compaction entirely and write every value inline;
the desktop accepts that (hydration B10 path). If Yutty compacts, it MUST
apply the rule above exactly — in particular it MUST NOT mark a non-winning
candidate (validation.md edge case: the desktop would silently replace its
value with the winner's and the file would poison later merges).

## 6. Hydration

`hydrateConvergentSyncEnvelope` (`payload.ts:455-534`); error cases in
validation.md §B. Given the envelope and the payload `P` it came with:

```
for each candidate of each register:
    if tombstone == true:  require no "value"/"materialized" member -> tombstone
    elif materialized == true:
        require no "value" member
        v = lookup:
            presence register  -> true
            position register  -> (none) -> error
            entity field       -> P[C] element whose identity == E, own member f
            setting            -> walk P.settings by path (own members, plain objects)
        require v is a JSON value -> candidate with value v (deep copy)
    else:
        require "value" member holding a JSON value -> candidate with that value
then: validate (validation.md §C), canonicalize, check the snapshot (§D)
```

Implementation notes for Yutty:

* Look up entity elements by identity, scanning the snapshot array; every
  element must have a valid identity (the desktop throws on the first element
  without one while scanning).
* Missing members must be distinguished from members whose value is `null`:
  `null` is a valid JSON value and reconstructs to `null`.
* The snapshot used for lookup is the one in the same payload. A compacted
  value is therefore only as trustworthy as the snapshot, which is why the
  final snapshot check exists.

## 7. Edge cases & test ideas

* Entity with positions of mixed types (`-0.5`, `2`, `2`, `10`, `"a"`, none):
  compare Yutty's order with the oracle (`f,c,e,a,b,d` in §1).
* Two entities with positions `0` and `-0` → ordered by ID.
* Positions that are numeric strings (`"10"` vs `"9"`): string order (`"10"`
  first) and both after every number.
* Entity IDs differing only by astral vs. BMP-private-use characters at equal
  positions → code-unit tie-break.
* Deleted entity whose fields remain → absent from snapshot; fields inline in
  the envelope; recreating it via a partial field set brings old fields back.
* Field winner is a tombstone while a concurrent value candidate exists?
  Impossible (values beat tombstones) — but a field whose *only* candidate is a
  tombstone must be omitted from the object, not emitted as `null`.
* `groupConfigs` entity `{path: "a/b", username: "u"}` → snapshot element has
  no `id`; a groupConfig that originally carried its own `id` member loses it.
* Settings: `{a: {}}` (leaf `{}`), `{a: []}`, `{a: null}`, `{d: {e: {}}}`;
  concurrent `/t = {}` (newer) vs `/t/x = 1` (older) → `{t: {}}`; reverse
  HLCs → `{t: {x: 1}}`; equal HLC → device ID decides.
* State with no settings registers or only tombstoned ones → `settings`
  member absent in the payload (and the desktop also accepts `{}`/`null`).
* A collection key present in the state with only deleted entities → `[]`.
* Compaction: winner equal to snapshot value but snapshot entity missing
  (deleted) → inline; field named `__proto__` / `constructor` with a live
  winner → compacted and hydrated correctly; setting path `["__proto__"]`.
* Hydrate a desktop file with Yutty, re-emit it fully inline, have the desktop
  validate it, and compare canonical serializations of both states.
