# Validation: everything the desktop checks

When the desktop decrypts a schema-2 file it hydrates the envelope into a
state, validates the state exhaustively, canonicalizes it, and checks that the
adjacent snapshot equals the state's materialization. Any failure rejects the
whole file for that provider (the provider's sync fails; nothing is merged
from it). The same validator runs on every state the desktop merges, mutates,
persists or encrypts, so a state Yutty produces must pass all of these rules.

Sources: `domain/convergentSync/payload.ts:400-570` (envelope hydration and
schema gating), `domain/convergentSync/serialization.ts:24-444` (state
validator), `domain/convergentSync/payload.ts:275-311` (snapshot check).

Error texts below are the desktop's messages (useful when reading desktop
logs or matching oracle output); `‹…›` marks interpolated labels. Yutty need
not reproduce the texts, only the accept/reject decisions.

## A. File-level gating

Covered in envelope.md §6. In short: schema absent + envelope present →
reject; schema present and not the number 2 → reject; schema 2 + envelope
falsy → reject.

## B. Envelope hydration (`payload.ts:400-534`)

Performed before the state validator; walks the envelope and rebuilds full
candidates.

B1. `convergentSync` falsy, `schemaVersion !== 2`, or
    `encoding !== "materialized-winner-v1"` → "Unsupported convergent sync
    envelope".

B2. `state` not a non-null, non-array object → "Convergent sync envelope state
    is invalid".

B3. A key of `state.collections` not among the ten entity collections, or its
    `entities` member not a plain object → "Unsupported or invalid convergent
    collection: ‹name›".

B4. An entity that is not a plain object or whose `fields` is not a plain
    object → "Invalid convergent entity: ‹collection›/‹id›".

B5. A required register (presence, every field, every setting) that is
    missing, not an object, has a non-array `candidates`, or has an empty
    `candidates` array → "‹label› has no candidates". `position` is treated as
    absent when the member is missing **or falsy**.

B6. `tombstone` present with a value other than `true`/`false` → "… has an
    invalid tombstone marker".

B7. `materialized` present with a value other than `true` → "… has an invalid
    materialized marker".

B8. `tombstone: true` together with a `materialized` or `value` member (even
    `"value": null`) → "… tombstone contains a value marker".

B9. `materialized: true` together with a `value` member, or the snapshot holds
    no JSON value at the register's location → "… cannot reconstruct its
    materialized value". Location lookup:
    * entity field: the snapshot element of the same collection whose identity
      (`id`, or `path` for `groupConfigs`) equals the entity ID, then its own
      member named like the field;
    * setting: walk the snapshot's `settings` by path segments through own
      members of plain objects only;
    * presence: always reconstructs to `true` (accepted, though never written
      by the desktop);
    * position: never reconstructable → always this error.

B10. A value candidate with neither `value` nor `materialized: true`, or with
     a `value` that is not a JSON value → "… is missing a JSON value".

B11. A `settings` key that does not decode canonically → "Invalid encoded
     setting path: ‹key›", "Non-canonical setting path: ‹key›" or "Setting
     paths require non-empty segments" (crdt-state.md §5.1).

B12. A key of `state.stringCollections` not among the three string
     collections, or `entries` not a plain object → "Unsupported or invalid
     convergent string collection: ‹name›".

B13. A string entry that is not a plain object → "Invalid convergent string
     entry: ‹collection›/‹value›".

B14. While looking up snapshot entities (B9), every snapshot element scanned
     before the match must have a valid identity; an element without a
     non-empty string `id`/`path` → "‹collection› contains an entity without a
     stable identifier".

B15. A candidate whose `context` is not an array causes a generic runtime
     error during hydration (not a dedicated message). A non-object `dot` or
     `hlc` is caught by C-rules below.

Unknown members anywhere in the envelope are ignored.

## C. State invariants (`assertValidConvergentSyncState`)

C1. Root: object with `schemaVersion === 2` (supplied by the hydrator) →
    "Expected convergent sync schema version 2".

C2. `vector` is a plain object → "vector must be an object". For every
    member: key non-empty ("vector device ID must not be empty"); value a
    **positive safe integer** (1 … 2^53−1) → "vector.‹d› must be a positive
    integer". A zero entry is invalid (the desktop never writes one).

C3. `dotOrigins` is a plain object → "dotOrigins must be an object". For
    every member `d`:
    * `d` non-empty → "dotOrigins device ID must not be empty";
    * value is a plain object → "dotOrigins.‹d› must be an object";
    * `vector[d]` exists, and the object has **exactly** `vector[d]` members →
      otherwise "dotOrigins.‹d› must cover every counter in the state vector";
    * for each k in 1 … `vector[d]`, member `"k"` (decimal) is a non-empty
      string → "dotOrigins.‹d›.‹k› must contain a register identity".

    And every device of `vector` has a `dotOrigins` member → same "must cover
    every counter" error. (Consequence: extra keys such as `"01"` or `"0"`
    make the member count wrong and are rejected.)

C4. `hlc` is an object whose `wallTime` and `logical` are non-negative safe
    integers → "hlc must be an object" / "hlc.wallTime must be a non-negative
    integer" / "hlc.logical must be a non-negative integer".

C5. `collections`, `settings`, `stringCollections` are plain objects →
    "Collections, settings, and stringCollections must be objects".

C6. Entity collections. For every collection: name non-empty ("Collection
    name must not be empty"); value an object with an object `entities`
    ("Collection ‹c› must contain entities"). For every entity: ID non-empty
    ("Entity ID in ‹c› must not be empty"); entity an object with an object
    `fields` ("Entity ‹c›/‹id› is invalid"); `presence` is a valid register
    (C8) whose value candidates are exactly the boolean `true` ("… presence
    values must be true"); `position`, if not undefined, is a valid register
    whose value candidates are a string or a number ("… position must be a
    string or number"); every field: name non-empty ("… field must not be
    empty"), name ≠ `id` ("… must not store structural ID as a field"),
    register valid with any JSON values.

    (The *names* of collections are restricted to the ten/three allowed ones
    by hydration B3/B12 and again by materialization D1, not by C6.)

C7. Settings. Every key decodes canonically (B11 messages); its register is
    validated against the register ID built from the decoded segments.

C8. String collections. Name non-empty ("String collection name must not be
    empty"); object with object `entries` ("String collection ‹c› must
    contain entries"); each entry key non-empty ("Entry value in ‹c› must not
    be empty"); entry an object ("String entry ‹c›/‹v› is invalid"); presence
    and optional position as in C6.

C9. Registers. Object with a non-empty `candidates` array → "‹label› must
    contain at least one candidate".

C10. Candidates. For each candidate of a register with register ID `R`:
     * it is an object → "… must contain a dot";
     * **dot**: object ("… .dot must be a dot"); `deviceId` non-empty string
       ("… .dot.deviceId must not be empty"); `counter` positive safe integer
       ("… .dot.counter must be a positive integer"); `vector[deviceId] ≥
       counter` ("… .dot is not covered by the state vector");
     * **origin**: `dotOrigins[deviceId][counter] === R` → "… .dot is
       assigned to a different register origin";
     * **context**: an array ("… .context must be an array of dots"); every
       element passes the same dot, coverage and **same-register origin**
       checks as the candidate's dot (labels `… .context[i]`); no dot occurs
       twice ("… .context contains duplicate dot ‹d:c›"); the candidate's own
       dot is not in it ("… .context must not contain its own dot"); a context
       dot from the candidate's own device has a strictly smaller counter
       ("… .context[i] must precede its own device dot");
     * **hlc**: valid as in C4 and ≤ the state `hlc` (wallTime, then logical)
       → "… .hlc exceeds the state clock";
     * **tombstone**: absent, `true` or `false` → "… .tombstone must be a
       boolean";
     * value candidates: `value` is a JSON value (finite numbers only; absent
       counts as invalid) → "… .value must be valid JSON";
     * tombstones: no own `value` member → "… tombstones must not contain a
       value";
     * **dot uniqueness**: no two candidates anywhere in the state (any
       register, any collection, settings included) share a dot → "Dot ‹d:c›
       is reused by ‹label1› and ‹label2›".

C11. **Context dots are never retained candidates.** After all registers are
     walked, any context dot equal to some retained candidate's dot (in the
     same register or any other) → "‹label› references candidate dot ‹d:c›
     retained in the same register" / "… in another register". This forbids
     keeping a superseded candidate next to its successor and forbids causal
     cycles between candidates (`convergentSync.test.ts:1080-1104`).

C12. **Exact witness.** Let W(d) be the set of distinct counters of device `d`
     that occur as a candidate dot or as a context dot anywhere in the state.
     For every device `d` in `vector`: `|W(d)| == vector[d]` and
     `vector[d] ∈ W(d)` → otherwise "vector.‹d› is not witnessed by retained
     candidate dots and contexts". Since C10 bounds every witnessed counter by
     `vector[d]`, this means **every counter 1 … `vector[d]` is witnessed**.
     Together with C10's origin check, every allocated dot must still be
     visible in the register it was written to. Consequences:
     * a register, entity or setting can never be removed from a state;
     * a vector cannot be "inflated" past what the state actually contains;
     * a context cannot be borrowed from another register to witness a dot
       (`convergentSync.test.ts:936-1060`).

Order of checks: the desktop iterates objects in JavaScript enumeration order,
so which message appears first for a multiply-broken state is not part of the
contract.

### Numeric safety summary

| Number | Constraint |
| --- | --- |
| vector counters, dot counters | integer, 1 … 2^53−1 |
| `wallTime`, `logical` (state and candidates) | integer, 0 … 2^53−1 |
| position values | any finite double (string positions also allowed) |
| field/setting values | any JSON; numbers finite doubles |
| `dotOrigins` keys | decimal strings `"1"`…`"N"` exactly |

"Integer" is judged on the parsed double, so `3.0` passes and `3.5` fails.

## D. Snapshot equals materialization (`payload.ts:285-311`)

After validation the desktop canonicalizes the state and checks it against the
snapshot that surrounds the envelope.

D1. Every collection name in the state must be one of the ten/three allowed
    names → "Unsupported convergent entity collection: ‹c›" / "Unsupported
    convergent string collection: ‹c›".

D2. Compute the expected snapshot by materializing the state (materialize.md),
    then compare fingerprints. A mismatch → "Convergent envelope does not match
    its materialized v1 snapshot".

**Fingerprint.** For a payload `P`, build this object and serialize it with
all object keys sorted recursively (code-unit order) and arrays left in
order:

```
fingerprint(P) = canonical_json({
  for each c in [hosts, keys, identities, proxyProfiles, snippets, notes,
                 portForwardingRules, browserBookmarks, groupConfigs, monitorPanels]:
      c: P[c] if P[c] is an array else []          // elements taken verbatim
  for each c in [customGroups, snippetPackages, noteGroups]:
      c: (P[c] if array else []) with non-string elements removed
  settings: P.settings if it is neither absent nor null else {}
})
```

The snapshot is accepted iff `fingerprint(snapshot) == fingerprint(expected)`.
Equivalently, in JSON-equality terms (README conventions):

* Only these 13 collections and `settings` are compared. `syncedAt`,
  `aiSessions`, `pluginSidecars`, `syncMeta`, `knownHosts` and any unknown
  top-level member are **not** checked.
* **Absent ≡ `null` ≡ non-array ≡ `[]`** for each collection (a non-array
  value such as an object or string is treated as `[]`).
* **Absent ≡ `null` ≡ `{}`** for `settings`. A non-object `settings` value
  (array, string) is compared as itself and will not match.
* Array **order matters** (entity order, string order, arrays inside values).
* Object key order never matters.
* Numbers compare as doubles (`-0 ≡ 0`, `1.0 ≡ 1`).
* Every element of an entity collection is compared verbatim: extra members
  (e.g. `lastConnectedAt`, an `id` on a `groupConfigs` element), missing
  members, `null` elements, or duplicated entities all cause a mismatch.
* String collections: non-string elements are filtered from **both** sides
  before comparison, so `["prod", 5]` matches `["prod"]`. Duplicated strings
  are not filtered and cause a mismatch.

The desktop applies the same check when it builds an envelope
(`createConvergentSyncEnvelope`, `payload.ts:341-347`), so it never uploads a
mismatching pair.

## E. Merge-time rejections

Two individually valid states can still fail to merge (merge.md):

E1. The same dot allocated to different registers in the two `dotOrigins` →
    "Dot origin mismatch: ‹R1› !== ‹R2›".

E2. The same dot retained as a candidate on both sides with different payloads
    (context set, HLC, tombstone flag or value differ) → "Dot ‹d:c› has
    conflicting candidate payloads".

E3. The merged state fails C-rules (should be impossible for valid inputs of
    one lineage; it catches corrupted inputs).

On the desktop a merge failure aborts the whole sync cycle for all providers;
it is not recoverable without user intervention.

## F. Canonical ordering on input

Input order is **tolerated everywhere**: candidates, contexts, map members and
value-object keys may appear in any order; the desktop canonicalizes after
validation. Only these orders are semantically significant: array elements
inside JSON values, and the element order of snapshot arrays (checked by D2).
Duplicates are not tolerated where uniqueness is required (context dots, dots
across candidates).

## G. Pseudo-code of the full read path

```
read_v2(meta, payload):
    gate on meta.syncSchemaVersion            (envelope.md §6)
    env = payload.convergentSync
    require env.schemaVersion == 2 and env.encoding == "materialized-winner-v1"
    st  = hydrate(env.state, snapshot = payload)        # B-rules
    validate(st)                                        # C-rules
    st  = canonicalize(st)
    require collection names allowed                    # D1
    require fingerprint(materialize(st)) == fingerprint(payload)   # D2
    return st
```

## Edge cases & test ideas

Each item: construct the file in Yutty (or mutate a desktop file after
decryption), re-encrypt, feed to the desktop `decryptPayload`, record accept /
reject.

* Vector with a device mapped to `0`; with a device missing from
  `dotOrigins`; `dotOrigins` with an extra device; `dotOrigins` with key
  `"01"` in place of `"1"`; with a register ID that has a space after a comma.
* A candidate whose dot counter exceeds `vector` by one; whose context
  contains a dot from a different register; whose context contains its own
  dot; whose context contains an *older* dot of its own device (valid) vs a
  newer one (invalid); duplicate context dot.
* Two registers sharing one dot (copy a candidate into a second setting).
* Two concurrent candidates where one lists the other in its context
  (superseded candidate retained) → C11.
* Delete one setting register from a valid state → C12 failure.
* Increase `vector[d]` by one and add a matching `dotOrigins` entry without a
  witnessing candidate → C12.
* State HLC lowered below the newest candidate HLC → C10 hlc rule.
* Presence candidate with value `false`, `1`, `"true"` → rejected; position
  with `null`, `{}`, `true` → rejected; position `-0.5`, `"m"` → accepted.
* Field named `id`; empty field name; empty entity ID; empty string-entry
  value; setting key `"/a//b"`.
* Counter literal `1.0`, `1e0`, `9007199254740992` (2^53, rejected),
  `9007199254740991` (accepted).
* `materialized: true` on: the winner (accepted), a non-winning candidate
  (accepted, but the desktop reconstructs it with the *winner's* value — the
  snapshot check does **not** catch this, the conflict silently disappears,
  and that dot now has a different payload than on every other replica, so a
  later merge with any of them fails with "conflicting candidate payloads"),
  a deleted entity's field (rejected), a position (rejected), a presence
  (accepted).
* Snapshot variations: `settings` absent vs `{}` vs `null` vs `[]`; a
  collection absent vs `null` vs `[]` vs `{}`; host with `lastConnectedAt`;
  groupConfig with `id`; customGroups with a number appended; entities in a
  different order; one entity with members reordered (accepted).
* Unknown members: in `convergentSync`, in `state`, in an entity, in a
  candidate, at payload top level (all accepted).
* Lone surrogate in an entity ID (desktop-only construct) — confirm Yutty
  rejects the file cleanly rather than panicking.
