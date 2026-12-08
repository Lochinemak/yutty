# Authoring changes (mutations)

How a device turns a local edit into CRDT writes. Sources:
`domain/convergentSync/state.ts:52-721` (mutation semantics),
`domain/convergentSync/payload.ts:121-175` (whole-snapshot conversion),
`domain/convergentSync/legacy.ts` (snapshot diff). Tests:
`convergentSync.test.ts`, `payloadMigration.test.ts:322-507`.

Everything here must hold for Yutty's own writes; the desktop validates the
result of every batch and rejects states that break validation.md.

## 1. The write primitive

Every mutation is built from one primitive that replaces a register by a
single new candidate (`state.ts:70-102`):

```
write(state, device, now, address, value | TOMBSTONE):
    require device != ""
    old      = register at address (may be absent)
    ctx      = causal_context(old)                       # merge.md §1, sorted
    c        = (state.vector[device] or 0)
    require c < 2^53 - 1                                 # "Device counter exhausted for ‹device›"
    c        = c + 1
    state.vector[device]            = c
    state.dotOrigins[device][str(c)] = register_id(address)      # crdt-state.md §4
    state.hlc = tick(state.hlc, now)                     # crdt-state.md §7
    register at address := { candidates: [ { dot: (device, c), context: ctx,
                                             hlc: state.hlc, value | tombstone: true } ] }
```

Key consequences:

* The new register has **exactly one** candidate; all previous candidates —
  including concurrent ones — are superseded because they are in `ctx`.
* `ctx` is the causal context of the *whole register*, not just the winner.
* The counter is per device and shared by all register kinds: one batch that
  touches a field, a presence, a setting and a string entry allocates 1, 2, 3,
  4 (`convergentSync.test.ts:1168-1189`).
* One HLC tick per write. A batch uses a single `now`.

### 1.1 Batches

The desktop applies mutations in batches (`applyConvergentMutations`,
`state.ts:709-721`): validate the input state, copy it, apply each mutation in
order with the same `device` and `now`, validate the result, canonicalize. If
any mutation throws, the whole batch is discarded.

### 1.2 Predicates used below

* `winner(reg)`: merge.md §4; `none` for an absent register.
* `present(reg)`: `winner` exists and is not a tombstone.
* `equals(reg, v)`: `winner` exists, is not a tombstone, and its value ≡ `v`
  (JSON equality).
* `conflicted(reg)`: merge.md §5.

## 2. Entity upsert (full replacement)

`entity-upsert(collection, entityId, value: object, position?)`,
`state.ts:177-294`. Used for every whole-object write (import, migration,
snapshot diff, conflict acceptance).

```
upsert(C, E, value, position?):
    if value.id is present and value.id != E:  error "Entity value ID must match its structural ID"
    created  = entity E absent in C              # absent entity is created (empty fields)
    changed  = created or not present(presence) or conflicted(presence)
    incoming = value without its "id" member
    for f in sorted_code_units(existing field names ∪ incoming member names):
        require f != ""                          # "Entity field must not be empty"
        reg = fields[f]
        if f not in incoming:
            if present(reg):  write(field f, TOMBSTONE); changed = true    # removed field
        else if reg absent or conflicted(reg) or not equals(reg, incoming[f]):
            write(field f, incoming[f]); changed = true
    if position given and (position register absent or conflicted(position)
                           or not equals(position, position_value)):
        write(position, position_value); changed = true
    if changed:
        write(presence, true)                     # the presence "refresh"
```

Rules worth stressing:

* **Fields written**: exactly those whose value differs from the current
  winner, plus every conflicted field (even if the incoming value equals the
  winner — this is how accepting the displayed winner resolves a conflict,
  `convergentSync.test.ts:231-261`), plus new fields.
* **Removed fields are tombstoned**: any existing field that currently has a
  live winner and is missing from `value` gets a tombstone write. An upsert is
  therefore a *full replacement* of the entity's field set. A writer that does
  not know some of an entity's fields MUST include them unchanged, or use
  per-field mutations (§3), or it will delete them on every device.
* **Position**: written only when supplied and different (or conflicted). An
  upsert without a position leaves the position register untouched.
* **Write order** within one upsert: field writes in code-unit order of field
  name (tombstones and values interleaved by name), then position, then
  presence. Order only affects which counters go to which register; any order
  is valid, but matching it makes Yutty's output byte-comparable with the
  oracle.
* **Presence refresh — and why.** When anything about the entity changed, the
  presence register is rewritten with `true` (context = its full causal
  context). If another device concurrently deleted the entity, its tombstone
  and this new `true` are concurrent on the presence register; since values
  beat tombstones (merge.md §4), the entity stays visible with the edit and a
  presence conflict is reported instead of the delete silently swallowing the
  edit (`convergentSync.test.ts:99-123`). Conversely, if nothing changed, the
  presence is **not** rewritten, so a stale no-op cannot resurrect a
  concurrently deleted entity (`convergentSync.test.ts:294-336`).
* An upsert on a deleted entity (presence winner is a tombstone) always
  rewrites presence (`not present` ⇒ `changed`), i.e. recreates it; fields not
  in `value` that still hold old values are tombstoned at that moment.
* An unchanged upsert allocates no dot and does not tick the HLC.

## 3. Single-field mutations

`entity-field-set(C, E, f, v)` and `entity-field-delete(C, E, f)`,
`state.ts:296-384`. The desktop's own sync path never emits these (it diffs
whole snapshots); they are part of the model and are safe for a foreign writer
that edits one field at a time.

```
field_set(C, E, f, v):
    require f != "" and f != "id"   # "Entity IDs are structural and cannot be field registers"
    create entity E if absent
    reg = fields[f]
    if reg exists and not conflicted(reg) and equals(reg, v): return      # no-op
    write(field f, v)
    write(presence, true)                    # always, even if already present

field_delete(C, E, f):
    require f != "" and f != "id"
    if entity E absent: return               # does not create it
    if not present(fields[f]): return        # absent or already tombstoned: no-op
    write(field f, TOMBSTONE)
    if present(presence): write(presence, true)    # refresh only if the entity is live
```

Notes:

* `field_set` with a *different* value on a deleted entity **resurrects** it
  with all its retained old fields (deletes do not tombstone fields). With the
  *same* value as the stale field winner it is a no-op and the entity stays
  deleted.
* `field_delete` on a deleted entity tombstones the field without recreating
  the entity (`convergentSync.test.ts:353-378`).

## 4. Entity delete

`entity-delete(C, E)`, `state.ts:560-576`:

```
delete_entity(C, E):
    create entity E if absent
    write(presence, TOMBSTONE)
```

* **No no-op suppression**: deleting an already-deleted or never-existing
  entity still allocates a dot (and creates an entity holding only a presence
  tombstone). Callers should only delete entities that are currently present;
  the desktop's diff path only emits deletes for entities present in the
  baseline snapshot.
* Fields and position are left untouched (they stay in the state forever).
* The tombstone's context is the presence register's full causal context, so
  it supersedes every presence write it has seen and is concurrent with any
  it has not.

## 5. String-collection entries

`state.ts:596-664`.

```
add_entry(C, s, position?):
    require C != "" and s != ""
    created = entry absent (create it)
    changed = created or not present(presence) or conflicted(presence)
    if position given and (no position register or conflicted(position) or not equals(position, p)):
        write(entry position, p); changed = true
    if changed: write(entry presence, true)

delete_entry(C, s):
    require C != "" and s != ""
    if entry absent or not present(presence): return     # unobserved / repeated delete is a no-op
    write(entry presence, TOMBSTONE)
```

* Re-adding an existing, present, unconflicted entry at the same position is a
  no-op (`convergentSync.test.ts:569-587`).
* A delete of an entry this replica never saw is a no-op, so it cannot
  conflict with a concurrent add elsewhere (`convergentSync.test.ts:589-611`).
* A delete while the presence is conflicted (add vs. delete; the add is
  winning) writes a tombstone over both → deleted, conflict resolved
  (`convergentSync.test.ts:613-639`).
* Position is untouched by delete.

## 6. Settings

`state.ts:386-468, 577-595`.

```
set_setting(path, v):
    tombstone_related(path, include_ancestors = true)
    reg = settings[encode(path)]
    if reg exists and not conflicted(reg) and equals(reg, v): return
    write(setting path, v)

delete_setting(path):
    tombstone_related(path, include_ancestors = false)
    reg = settings[encode(path)]
    if reg exists and not conflicted(reg) and winner(reg) is a tombstone: return
    write(setting path, TOMBSTONE)          # also when reg was absent!

tombstone_related(path, include_ancestors):
    for k in sorted_code_units(keys of state.settings), k != encode(path):
        other = decode(k)
        related = include_ancestors ? (other is a prefix of path or path is a prefix of other)
                                    : (path is a prefix of other)
        if related and present(settings[k]):
            write(setting other, TOMBSTONE)
```

("prefix" here is over segment lists: `[a]` is a prefix of `[a, b]` and of
`[a]` itself.)

* **Setting a path** tombstones every *live* overlapping path — atomic
  ancestors (`/terminal` when setting `/terminal/fontSize`) and nested
  descendants (`/terminal/fontSize` when setting `/terminal`) — keeping the
  live leaf set prefix-free (`convergentSync.test.ts:773-794`).
* **Deleting a path** removes the whole subtree: the path itself and every
  live descendant. It does not touch ancestors (`convergentSync.test.ts:796-825`).
* The related-path tombstoning happens **before** the no-op check, so an
  unchanged set can still clean up an overlapping concurrent path
  (`convergentSync.test.ts:724-750`).
* A set whose value equals the winner of a *conflicted* register is still
  written (resolves the conflict, `convergentSync.test.ts:700-722`).
* `delete_setting` on a path that has no register **does** write a tombstone
  register (allocating a dot). Only a delete on an existing unconflicted
  register whose winner is already a tombstone is suppressed. Callers should
  delete only paths that exist.
* Values are atomic: setting `/z` to `{"b":2,"a":1}` stores one register whose
  value is that object (the desktop's own snapshot converters never produce a
  non-empty object value — they descend into it — but the model allows it).

## 7. Converting a whole snapshot into writes

Used by the desktop when it creates a state from scratch (migration from v1,
`payload.ts:140-175`; `migration.ts:318`). A foreign client bootstrapping a
vault with no remote file can do the same.

```
snapshot_to_mutations(P):
    P' = P with every host's lastConnectedAt removed       (domain/sync.ts:444-457)
    for C in [hosts, keys, identities, proxyProfiles, snippets, notes,
              portForwardingRules, browserBookmarks, groupConfigs, monitorPanels]:
        for (i, obj) in enumerate(P'[C] if array else []):
            E = obj.path if C == groupConfigs else obj.id
            require E is a non-empty string   # else error "‹C› contains an entity without a stable identifier"
            v = json_normalize(obj); require v is an object
            v.id = E                          # identity forced (groupConfigs: id := path)
            emit upsert(C, E, v, position = i)
    for C in [customGroups, snippetPackages, noteGroups]:
        S = [x in (P[C] if array else []) | x is a string]
        for (i, s) in enumerate(S): emit add_entry(C, s, position = i)
    flatten(P.settings) in sorted key order -> emit set_setting(path, leaf) for each leaf
```

* Positions are raw array indexes (after removing non-strings for string
  collections).
* Duplicated IDs are not rejected: the later element is upserted over the
  earlier one (its fields replace the earlier ones, absent ones are
  tombstoned) and its index becomes the position. Duplicated strings: the
  later index wins. E.g. `customGroups: ["a","b","a"]` materializes as
  `["b","a"]`.
* `json_normalize` = JSON round trip: members with undefined values vanish,
  non-finite numbers become `null` per `JSON.stringify` — irrelevant for data
  that came from JSON.
* Settings leaves follow crdt-state.md §5.2 (`{}` and arrays are leaves;
  non-empty objects are descended; `null` is a leaf).

## 8. Conflict resolution by writing

Any write to a register supersedes all its candidates (§1), so resolving a
conflict is just writing the chosen outcome (`conflicts.ts:40-57`,
`state.ts:665-701`):

* `resolve-register(address, value | tombstone)`: the register must exist
  ("Cannot resolve a register that does not exist"); exactly one of value /
  tombstone. For a setting address it behaves exactly like `set_setting` /
  `delete_setting` (including related-path tombstoning and no-op rules); for
  every other address it is an unconditional `write` at that address — **no
  presence refresh**.
* The desktop's UI resolves by re-writing the value (or tombstone) of the
  candidate the user picked. For a setting-structure conflict the chosen
  candidate's own setting path is written, which tombstones the overlapping
  paths.
* Re-upserting the currently materialized entity also resolves its field,
  position and presence conflicts (§2).
* After resolution a stale replica that still holds the conflicting
  candidates cannot reintroduce them (`convergentSync.test.ts:421-454`).

## 9. Snapshot-diff conversion ("legacy" path)

This is how the desktop turns *any* edit of its local vault into CRDT writes:
it does not track individual edits, it diffs the current local snapshot
against the materialization of its replica (`legacy.ts:146-233`; used in
`convergentSyncRuntimeMethods.ts:350-392` with the device's own ID, and for
v1 remote files with a synthetic ID). Yutty can use the same approach.

```
diff(baseline B, new N) -> mutations:
    B' = B, N' = N with hosts' lastConnectedAt removed
    for C in the ten entity collections (fixed order above):
        if N has no own member C, or N[C] is undefined: skip C      # "unknown", not "deleted"
        before = id_map(B'[C]);  after = id_map(N'[C])
        pos_b  = index of each id in before's insertion order
        pos_a  = same for after
        for E in sorted_code_units(keys(before) ∪ keys(after)):
            if E in before and E not in after: emit delete_entity(C, E)
            elif E in after and (E not in before
                                 or canon(before[E]) != canon(after[E])
                                 or pos_b[E] != pos_a[E]):
                emit upsert(C, E, json_normalize(after[E] with id := E), position = pos_a[E])
    for C in [customGroups, snippetPackages, noteGroups]:
        if N has no own defined member C: skip
        before = ordered set of strings in B[C];  after = same for N[C]   # non-strings dropped, first occurrence kept
        for s in sorted(before): if s not in after: emit delete_entry(C, s)
        for s in sorted(after):  if s not in before or index_b(s) != index_a(s):
                                     emit add_entry(C, s, position = index_a(s))
    if N has an own defined member "settings":
        lb = flatten(B.settings); la = flatten(N.settings)          # encoded path -> leaf
        for k in sorted(keys(lb) ∪ keys(la)):
            if k in lb and k not in la: emit delete_setting(decode(k))
            elif k in la and (k not in lb or canon(lb[k]) != canon(la[k])):
                emit set_setting(decode(k), la[k])

id_map(array):  # insertion-ordered map
    for x in array: if x is a plain object with a non-empty string identity:
        map[identity] = x          # a duplicate keeps its first position, takes the last value
```

Then all emitted mutations are applied as one batch with one device ID and one
`now` (`applyLegacySyncPayload`, `legacy.ts:220-233`).

Rules a foreign implementation must mirror (or deliberately improve on while
staying compatible):

* **Omitted top-level member ⇒ unknown, not deleted.** A collection (or
  `settings`) that is absent or `undefined` in the new snapshot is skipped
  entirely; an explicitly present empty array deletes everything in it
  (`payloadMigration.test.ts:414-464`). Note that `null` (or any non-array
  value) is "present and defined" and is read as an empty collection, i.e. it
  deletes everything too; likewise `settings: null` deletes every setting
  leaf. Yutty MUST omit collections it does not manage (e.g.
  `browserBookmarks`, `monitorPanels`, `notes` if unsupported) rather than send
  `[]` or `null`.
* **Settings are all-or-nothing at the top level.** If Yutty includes
  `settings`, every baseline leaf missing from it is deleted. Yutty MUST either
  omit `settings` or carry the complete baseline settings object with its
  edits applied.
* **Entity comparison** uses key-order-insensitive canonical JSON of the whole
  object (`canon` = recursively key-sorted `JSON.stringify`; members with
  `undefined` values are ignored; array order matters; numbers as doubles).
* **Positions are indexes in the de-duplicated, valid-entity order**, not the
  stored position values. An entity whose index did not change gets no
  position write even if its stored position differs from its index;
  deleting the first of N entities shifts every later index and therefore
  emits N−1 upserts that write positions (and refresh presence).
* Invalid elements (non-objects, missing/empty identity) are silently skipped
  in the diff (whereas §7's whole conversion rejects them).
* The upsert carries the *entire* new object, so §2's field-removal rule
  applies: fields missing from Yutty's copy of an entity are tombstoned. Yutty
  MUST round-trip every member of every entity it received, including members
  it does not understand.
* `lastConnectedAt` is stripped on both sides before comparison; a Yutty
  change only to that member produces no write
  (`payloadMigration.test.ts:322-352`).

### 9.1 Synthetic device IDs used by the desktop

| Situation | Device ID | `now` |
| --- | --- | --- |
| Local vault edits during a v2 sync cycle | the desktop's own device ID | `Date.now()` |
| A provider holds a v1 file and the desktop has a v2 baseline for that provider | `legacy:<provider>:<meta.deviceId of that file>` (`convergentSyncRuntimeMethods.ts:97-131`) | that file's `meta.updatedAt` |
| One-time migration, local legacy vault joined to existing v2 data | `legacy-local:<own deviceId>` (`migration.ts:381`) | migration time |
| One-time migration, a v1 provider joined to existing v2 data | `legacy-provider:<provider>:<meta.deviceId>` (`migration.ts:387`) | that file's `meta.updatedAt` |
| One-time migration from v1-only data (fresh state) | own device ID, counters starting at 1 (`migration.ts:318`) | migration time |

The `legacy:` conversions are deterministic only if every converting desktop
starts from the *same* baseline state; two desktops with different baselines
converting the same v1 file allocate the same dots to different registers and
can no longer merge. Yutty MUST NOT author under any of these synthetic IDs;
if it converts a v1 file it must use its own device ID (sync-cycle.md §7).

## 10. No-op suppression summary

| Mutation | Suppressed (no dot allocated) when |
| --- | --- |
| upsert | entity exists, presence present and unconflicted, and no field/position needs a write |
| field set | field register exists, unconflicted, winner ≡ value (presence state not considered) |
| field delete | entity absent, or field register absent / winner is a tombstone |
| entity delete | **never** |
| entry add | entry exists, present, unconflicted, and position absent or unchanged/unconflicted |
| entry delete | entry absent or not present |
| setting set | register exists, unconflicted, winner ≡ value — *after* related paths were tombstoned |
| setting delete | register exists, unconflicted, winner is a tombstone — *after* descendants were tombstoned |
| resolve (non-setting) | never |

Allocating dots for no-ops is not invalid, but it changes the vector, makes
other devices re-upload, and (for upserts/field sets) can resurrect deleted
entities. Yutty SHOULD match these rules.

## 11. Recommended authoring procedure for Yutty

1. Hold the canonical replica `S` (the last merged state) and its
   materialization `M = materialize(S)`.
2. Build Yutty's current snapshot `N` from its local database, containing only
   the collections Yutty manages (each complete, in Yutty's display order),
   every entity with all members it received (unknown members included), and
   either no `settings` or the full settings tree.
3. `S' = apply_batch(S, yutty_device_id, diff(M, N), now_ms())`.
4. Persist `S'` durably **before** any upload (sync-cycle.md).

Alternatively, record per-field edits and emit §3/§5/§6 mutations directly;
both produce valid states. Do not mix: a later whole-snapshot diff would treat
any field missing from Yutty's snapshot as a deletion.

## 12. Edge cases & test ideas

* Upsert with `value.id` ≠ entity ID → rejected; with `value.id` absent →
  accepted.
* Upsert dropping one unknown host field (e.g. a desktop-only `proxyConfig`)
  → tombstone write; verify on the oracle that the desktop loses that field.
  This must be a failing test for Yutty's sync layer.
* Upsert of an unchanged entity → no new dot (compare canonical
  serializations).
* Position-only change concurrent with a delete → entity resurrected with a
  presence conflict.
* Field set of the stale value on a deleted entity → no-op, stays deleted;
  of a new value → resurrected with old fields.
* Entity delete twice → two dots; on a never-seen ID → creates a tombstoned
  entity.
* Setting set `/terminal` = `["x"]` then `/terminal/fontSize` = 14 in one batch
  → `/terminal` tombstoned; materialization `{terminal:{fontSize:14}}`.
* Setting delete of a never-existing path → new tombstone register (one dot).
* Settings containing `{}`, `[]`, `null`, `{"a":{}}`, `{"a":{"b":{}}}`:
  flattened leaves `/a` = `{}` etc.; round-trip through materialization.
* `customGroups: ["a","b","a", 5]` via whole conversion (→ `["b","a"]`) vs. via
  diff from an empty baseline (→ `["a","b"]`).
* Hosts list with a `null` element and a duplicated ID: whole conversion
  throws; diff skips the `null` and takes the last duplicate's value with the
  first duplicate's index.
* Reorder-only edit of hosts and of customGroups → only position + presence
  writes (`payloadMigration.test.ts:478-507`).
* Clock tests: `now` behind the state wallTime (logical increments), `now`
  NaN / negative (treated as 0), `now` with a fractional part (floored).
* IDs and field names containing astral characters: verify the write order
  (sorted field names in code-unit order) matches the oracle's counter
  assignment.
