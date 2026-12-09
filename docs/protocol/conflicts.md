# Conflicts: listing and resolving

A register keeps every concurrent write (merge.md §5). The snapshot shows
one winner, but the desktop also lists the registers with more than one
distinct value. The user can pick one, and that choice spreads like any
edit. As elsewhere, Netcatty is described from observed behaviour; the
references are citations into the Netcatty repository, not code to port.

## 1. The list

The desktop builds it while it materializes a state
(`domain/convergentSync/state.ts`, `maybeRecordConflict` and callers):

* A register is listed when it is **conflicted**: its candidates do not all
  carry the same value, with all tombstones counting as one value.
* **Entities**, by collection, then by entity ID. List the presence
  register. When the entity is present, also list its position register,
  then each field register in field order.
* **Settings**, each leaf register in encoded-path order. Then come
  **setting-structure** conflicts.
  * Take the live leaves: those whose winner is a value.
  * Group each leaf under its shortest live ancestor path, or under itself
    when it has none.
  * Every group with two or more leaves is one conflict.
  * Its candidates are every candidate of every leaf in the group, each
    tagged with its leaf's path. A candidate is `selected` only when its
    leaf is shown in the snapshot (materialize.md settings rule) and it is
    that leaf's winner.
* **String collections** (groups and other name lists), by collection, then
  by value. List the presence register. When the entry is present, also
  list its position register.
* Within a register, candidates are ordered by dot. `selected` marks the
  winner.
* The finished list is sorted by a key, compared as UTF-16 code units:
  * `0:c:e:0` for an entity's presence, `0:c:e:1` for its position,
    `0:c:e:2:field` for a field;
  * `1:0:path` for a setting, `1:1:path|path…` for a structure conflict;
  * `2:c:value:0` and `2:c:value:1` for a string entry's presence and
    position.
* A conflict's key, which is what a resolution names, is
  `JSON.stringify([kind, …address])`. That is the register ID for a
  register. A structure conflict uses `["setting-structure", path, …]`.
* **Secret**: some conflicts may hold secrets, and their values are never
  shown or logged. That covers:
  * a field whose name contains, case-insensitively, any of `password`,
    `passphrase`, `privatekey`, `secret`, `token`, `apikey` / `api_key` /
    `api-key`, or `accesskey` / `access_key` / `access-key`;
  * a setting whose path has a segment containing one of those;
  * a conflict where any candidate's value contains an object key matching
    them, at any depth.

## 2. Resolving

Picking candidate `d` of conflict `k` is one `resolve-register` mutation
(mutations.md):

* It goes to the conflict's register. For a structure conflict it goes to
  the setting at the candidate's own path.
* It writes the candidate's value, or a tombstone when the candidate is
  deleted.
* Its context is every candidate, so it supersedes them all and the
  conflict disappears everywhere once the write has spread.
* If the conflict or the candidate is gone, for example because a sync came
  in meanwhile, the resolution is refused. The user looks again.

Yutty also shows which candidate came from this device, its write time
(HLC wall clock) and the entity's label.

## 3. Edge cases & test ideas

* Equal concurrent values: not a conflict.
* A presence conflict where the entity is deleted: positions and fields are
  not listed.
* Structure groups such as `a` + `a.b` + `a.c`, and a tombstoned ancestor,
  which is not live and so does not group.
* A secret only inside a value (`[{ "apiKey": … }]`).
* Resolving each candidate, tombstones included.

Conformance: `conformance/crdt.test.ts`, "conflict lists and resolutions
agree with the desktop". It checks lists, keys, secrecy and every
candidate's resolution against the desktop on random merged states.
