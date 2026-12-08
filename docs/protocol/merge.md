# Merge, winners and conflicts

Sources: `domain/convergentSync/register.ts` (register merge, winner,
conflict), `domain/convergentSync/state.ts:723-828` (state merge),
`domain/convergentSync/clock.ts` (vectors, HLC, string order). Behavioural
evidence: `convergentSync.test.ts`, `convergentSync.property.test.ts`.

Both inputs of every merge must be valid states (validation.md §C); the
desktop validates both inputs and the result, then canonicalizes the result.

## 1. Causal context of a register

```
causal_context(reg) =
    the set of every candidate's dot  ∪  every dot in every candidate's context
    (deduplicated; an absent register has the empty set)
```

The desktop returns it sorted by dot (device ID in code-unit order, then
counter). It is used both when merging and as the `context` of a new write
(mutations.md). Because each write's context already contains the full causal
context of the register it replaced, the context of the newest candidate of a
register lists every dot that register has ever had, except the concurrent
siblings.

## 2. Register merge

Inputs `L`, `R`: registers of the *same* address, either possibly absent.

```
merge_register(L, R):
    cL = causal_context(L);  cR = causal_context(R)
    out = []
    for each dot d occurring as a candidate dot in L or R:
        a = L's candidate with dot d (if any); b = R's candidate with dot d (if any)
        if a and b:            require equivalent(a, b)  else error E2
                               out += a                    # identical after canonicalization
        else if a:             if d ∉ cR: out += a         # R has not seen it -> keep
        else (only b):         if d ∉ cL: out += b
    # defensive: drop any candidate whose dot is in another kept candidate's context
    out = [x in out | no y in out, y != x, with x.dot ∈ y.context]
    if out is empty: return ABSENT
    return Register(candidates = sort_by_dot(out))
```

Meaning: a candidate survives unless the other side has *observed* it (it is
in the other side's causal context) without keeping it — i.e. the other side
has superseded it. For valid inputs the final "defensive" filter never removes
anything (validation rule C11 already forbids a retained candidate from being
in a retained sibling's context).

Examples (`convergentSync.test.ts:380-454`):

* Stale replica vs. causal delete: base has value `v@d1`; the deleting replica
  has tombstone `t@d2` with context `{d1}`. Merge → `{t@d2}`: the stale copy
  of `d1` is in the tombstone's context, so it cannot resurrect.
* Explicit recreation after a delete: an upsert written *after observing* the
  tombstone has the tombstone in its context and dominates it.
* Concurrent writes `x@a1` and `y@b1` with the same context → both kept; the
  register is in conflict until someone writes over both.

### 2.1 Same-dot equivalence

If both sides retain a candidate with the same dot they must be the same
write. `equivalent(a, b)` holds iff all of the following are equal
(`register.ts:79-114`):

* `dot.deviceId` (exact code units) and `dot.counter` (as numbers);
* the **set** of context dots (order irrelevant; duplicates are invalid
  anyway);
* `hlc.wallTime` and `hlc.logical` (as numbers);
* the tombstone flag;
* for value candidates, the values under JSON equality: key order ignored,
  array order significant, numbers as doubles (`-0 ≡ 0`, `1.0 ≡ 1`), strings
  as exact code-unit sequences.

Any difference → error "Dot ‹d:c› has conflicting candidate payloads". This
detects dot reuse (two different writes that claim the same identity).

## 3. State merge

```
merge_state(A, B):
    validate(A); validate(B)
    vector    = pointwise max over the union of devices;
                devices whose max is 0 are omitted (cannot occur for valid input)
    dotOrigins= per device, per counter: union;
                if both define the same (device, counter) with different register IDs:
                    error "Dot origin mismatch: R1 !== R2"            (E1)
    hlc       = the larger of A.hlc and B.hlc (wallTime, then logical)
    collections:
        for each collection name in A ∪ B (sorted):
            for each entity ID in A ∪ B (sorted):
                presence = merge_register(A.presence, B.presence)
                if presence is ABSENT: drop the entity            # only if absent on both sides
                position = merge_register(A.position, B.position) # omitted if ABSENT
                fields   = for each field name in A ∪ B: merge_register(...), omit ABSENT
            drop the collection if it ends up with no entities
    settings  = for each encoded path in A ∪ B: merge_register(...), omit ABSENT
    stringCollections: like collections, entries have presence + optional position;
                       entries with ABSENT presence dropped; empty collections dropped
    result = canonicalize(validate({vector, dotOrigins, hlc, collections, settings, stringCollections}))
```

Notes:

* Missing maps on one side are treated as empty.
* Because of the exact-witness rule, if `B.vector` covers a dot of register X
  then B necessarily contains register X; so "B does not have this register"
  always means "B has never heard of any of its dots", and the register is
  taken from A unchanged.
* The merged `dotOrigins[d]` has keys `1 … max(A.vector[d], B.vector[d])`,
  matching the merged vector.
* Merge never creates new dots, never ticks the HLC and needs no device ID.

## 4. Winner selection

The winner of a register is the maximum candidate under this total order
(`register.ts:140-170`):

```
compare(a, b):
    1. a value candidate is greater than any tombstone candidate   # regardless of HLC
    2. greater hlc (wallTime, then logical) is greater
    3. greater dot.deviceId in UTF-16 code-unit order is greater
    4. greater dot.counter is greater
```

* Rule 1 makes the model **add-wins / update-wins**: a concurrent tombstone
  never beats a concurrent value, even if the tombstone's HLC is far newer.
  A causally later tombstone still wins because it has *replaced* the value
  (the value is no longer a candidate), not because of this order.
* Ties after rule 2 are decided by device ID. Example: at equal HLC, device
  `"a"` (0x61) beats `"B"` (0x42); device `"device-ä"` (U+00E4) beats
  `"device-z"` (`convergentSync.test.ts:1106-1124`). JavaScript compares
  UTF-16 code units, so a device ID containing an astral character compares
  by its surrogate pair (0xD800–0xDBFF), i.e. lower than any character in
  U+E000–U+FFFF. Rust must compare `encode_utf16()` sequences.
* Rule 4 is only reachable for two candidates of the same device in the same
  register with equal HLC — impossible for valid states (a device's later
  write always supersedes its earlier one). Dots are unique, so the order is
  total and the winner is independent of candidate order.
* The winner is used for materialization, for no-op detection when authoring,
  and as the `selected` candidate in conflict reports.

## 5. Conflicts

A register **has a conflict** iff it has at least two candidates and the
candidates' values are not all JSON-equal, where every tombstone counts as the
same value (`register.ts:215-225`). Hence:

* two concurrent tombstones → no conflict;
* two concurrent candidates with JSON-equal values → no conflict (both are
  still retained);
* value vs. tombstone → conflict (the value wins);
* `{"a":1,"b":2}` vs `{"b":2,"a":1}` → no conflict; `[1,2]` vs `[2,1]` →
  conflict; `0` vs `-0` → no conflict.

Conflicts never make a state invalid and never block merging or uploading in
the sync runtime; they are surfaced to the user. (The one-time migration
refuses to *initialize* convergent sync while conflicts exist,
`migration.ts:445-448`.) The desktop reports, in materialization
(`state.ts:1034-1135`):

* entity presence conflicts for every entity, including deleted ones;
* position and field conflicts **only for entities that are present**
  (a deleted entity hides stale field/position conflicts —
  `convergentSync.test.ts:125-164`);
* setting conflicts for every setting register;
* string-entry presence conflicts for every entry; position conflicts only for
  present entries;
* **setting-structure** conflicts: whenever two or more live setting paths
  overlap by prefix (see materialize.md §4).

A conflict is resolved by any write to the register, because a new write's
context is the full causal context and therefore supersedes every candidate
(mutations.md §8).

## 6. Vector helpers used by the sync cycle

* `dominates(X, Y)`: for every device `d` in `Y`, `X[d] (or 0) ≥ Y[d]`.
  Extra devices in `X` are allowed.
* `equal(X, Y)`: `dominates(X, Y) and dominates(Y, X)`.

Because of the exact-witness and origin rules, for two valid states of one
lineage, `dominates(A.vector, B.vector)` implies `merge(A, B) == A`. The sync
cycle relies on this to skip uploads (sync-cycle.md).

## 7. Algebraic properties

For valid states of one lineage, compared by canonical serialization
(`convergentSync.property.test.ts`):

* commutative: `merge(a, b) == merge(b, a)` (lines 81-100), and their
  materializations are deep-equal including conflicts;
* associative: `merge(merge(a, b), c) == merge(a, merge(b, c))` (102-125);
* idempotent: `merge(a, a) == a` (127-135);
* convergent: 2–20 replicas merged in any order, with partitions and
  duplicated merges, yield the same state (179-211);
* a causal subtree delete removes every descendant that existed when it was
  issued, also after merging with the pre-delete replica (137-177).

A Yutty implementation should carry the same property tests and additionally
cross-check against the desktop oracle on randomly generated mutation
sequences (see "Using the desktop as an oracle" in README.md).

## 8. Edge cases & test ideas

* Equal HLCs from two devices on the same register: device ID tie-break with
  IDs `"a"`/`"B"`, `"device-z"`/`"device-ä"`, `"\u{1F600}"`/`"\u{FF61}"`,
  `"x"`/`"x\u0000"`.
* Concurrent delete (newer HLC) vs. field update (older HLC) on an entity →
  entity visible with the update, presence conflict reported.
* Concurrent delete vs. a *no-op* upsert (same value) → delete wins (no
  presence refresh, `convergentSync.test.ts:311-336`).
* Concurrent equal values (`{"a":1,"b":2}` vs. `{"b":2,"a":1}`) → two
  candidates, no conflict; then a third device writes a different value having
  seen only one of them → conflict between it and the unseen one.
* Same dot on both sides with contexts in different orders → equivalent;
  with `wallTime` differing by one → E2; with value `1` vs `1.0` →
  equivalent; `0` vs `-0` → equivalent; `"é"` precomposed vs decomposed →
  E2 (no Unicode normalization anywhere).
* Same dot assigned to two different settings in the two `dotOrigins` → E1.
* Merge of a state with a register that the other side lacks entirely but
  whose dots the other side's vector covers — construct it by deleting the
  register from a valid state: must be rejected by validation before merge.
* Three replicas with pairwise concurrent writes to one field; merge in all
  six orders; compare canonical serializations.
* A deleted entity whose fields keep old candidates, merged with a replica
  that concurrently updated a field → entity reappears with all surviving
  field values (old fields included).
* Vectors: `dominates({a:2,b:1},{a:2})` true; `dominates({a:2},{a:2,b:1})`
  false; a provider state with extra unknown devices still dominates.
