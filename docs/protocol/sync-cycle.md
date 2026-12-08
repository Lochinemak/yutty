# The sync round trip

This document describes how the desktop runs a convergent (schema-2) sync
cycle, phrased as the contract a foreign client must honour so that both sides
converge. It also lists the payload members that live outside the CRDT and
the lineage hazards that can make replicas permanently unmergeable.

Main source: `infrastructure/services/cloudSync/convergentSyncRuntimeMethods.ts`
(the v2 runtime). Supporting: `domain/convergentSync/migration.ts`,
`application/convergentSyncMigration.ts`, `domain/syncMerge.ts`,
`domain/pluginSyncSidecar.ts`.

## 1. Who writes what

| Writer | What it does with a provider file |
| --- | --- |
| Desktop with convergent sync initialized and enabled | v2 cycle (§2). Reads v1 and v2 files; always writes v2. |
| Desktop with convergent sync initialized but paused | Does not sync at all ("Convergent sync is paused on this device"). |
| Desktop on the legacy path (never migrated, or downgraded) | Downloads v2 files (decryption validates them; the legacy merge then works on the plain snapshot members — not studied in detail here), but **refuses to upload** over a remote that has `syncSchemaVersion` (`payload.ts:573-588`); the user must migrate first. |
| Pre-convergent Netcatty releases | Ignore `syncSchemaVersion`/`convergentSync` and write plain v1 files, i.e. a v2 file may be replaced by a v1 file at any time. (Inferred: those releases predate the fields and have no guard; older release code was not inspected. This is the scenario the desktop's `legacy:` baseline conversion exists for.) |
| Desktop performing an explicit downgrade | Uploads a v1 file (snapshot only, no schema field) to every provider and deletes its own replica and baselines (`convergentSyncRuntimeMethods.ts:1085-1318`). |
| Yutty | Must behave like the first row. |

Enabling convergent sync on the desktop is a one-time migration
(`migration.ts:198-481`): if any provider already holds v2 data it is
hydrated and joined; v1 data is folded in as snapshot diffs. A desktop whose
providers already hold a Yutty-created v2 file will join it through that path
(or block if its local legacy data differs without a trusted baseline).

## 2. The desktop's v2 cycle

Per cycle, under a cross-window exclusive lock (one cycle per device at a
time, `convergentSyncRuntimeMethods.ts:908-921`):

1. **Load the replica** (the canonical state persisted after the last cycle).
   Missing replica → the cycle fails ("Convergent sync is initialized but its
   local replica is missing").
2. **Local guard**: if the local vault shrank suspiciously relative to the
   replica's materialization, the cycle is blocked for user confirmation. This
   guard only looks at local edits; remote deletions (e.g. from Yutty) are not
   guarded on the desktop.
3. **Initial download** from every connected provider in parallel. Each file
   is decrypted and validated (envelope.md §6, validation.md). A v2 file yields
   its state. A v1 file is converted into a state by diffing it against the
   desktop's *provider baseline* for that provider under the synthetic device
   `legacy:<provider>:<meta.deviceId>` with `now = meta.updatedAt`
   (mutations.md §9.1); without a baseline that provider fails ("Legacy cloud
   data from … has no trusted convergent baseline"). No file → nothing.
4. **Local writes**: the desktop diffs its current vault snapshot against the
   materialization of the replica and applies the result under its own device
   ID (mutations.md §9). Strategy variants: `preferLocal` merges remotes first
   and then applies the local diff; `preferCloud` replaces the working state
   with the merge of remote states (local edits since the last cycle are
   dropped); `smartMergePreserve` additionally re-upserts entities that one
   side deleted but another still has (`convergentSyncRuntimeMethods.ts:182-196,
   350-392`). These are local policies; all of them emit ordinary valid writes.
5. **Persist before network.** The state containing the new local dots is
   written to durable storage before anything is uploaded
   (`convergentSyncRuntimeMethods.ts:488-492`). Remote-only dots are not
   committed until at least one provider verifies.
6. **Rounds** (at most 3, with full jitter `random(0..min(180, 30·2^round))`
   ms before rounds ≥ 1):
   1. Re-download every provider and merge every valid state into the working
      state `expected`.
   2. A provider whose file is v2 **and** whose vector dominates
      `expected.vector` **and** whose plugin sidecars and chats equal the
      values the desktop would upload is *verified without uploading*
      (`convergentSyncRuntimeMethods.ts:586-607`).
   3. Every other provider gets a new file: snapshot = materialization of
      `expected`, `syncedAt = now`, plus merged `aiSessions` and
      `pluginSidecars` (§4), plus the compacted envelope; `meta.version` =
      that provider's downloaded `version + 1`.
   4. Each uploaded provider is downloaded again; it is verified only if its
      state's vector dominates `expected.vector` and its chats equal what was
      sent ("Remote verification did not retain the expected convergent
      state", `:724-743`).
   5. Verified states are merged into the canonical state. The loop ends when
      every provider is verified and nothing new arrived
      (`expected.vector == canonical.vector`).
7. **Finish**: providers verified at the final canonical vector are
   successful; their baselines (decrypted snapshot without envelope, state,
   `meta.version/updatedAt/deviceId`) are saved; the merged snapshot is
   applied to the local vault and the canonical state persisted. If no
   provider succeeded, the pre-verification state (with the local dots) is
   persisted instead.

A merge or validation error in any step aborts the cycle; there is no
automatic repair.

## 3. Contract for a foreign client

A Yutty sync cycle MUST:

1. **Serialize cycles**: never run two cycles concurrently for one device ID
   (process, service and UI paths included).
2. **Start from its persisted replica.** If none exists (fresh install), start
   from the empty state with a **new** device ID (§7.1).
3. **Download and classify** every provider it syncs with:
   * no file → nothing to merge;
   * schema 2 → decrypt, hydrate, validate (validation.md); any failure →
     that provider fails this cycle, nothing is uploaded to it;
   * v1 (no schema) → see §7.3; never upload a v2 file over it blindly;
   * any other schema → stop for that provider.
4. **Author local changes** as writes under its own device ID (mutations.md
   §11), either before merging remotes (desktop default) or after; both are
   valid because writes use the register's own causal context.
5. **Persist** the replica containing every newly allocated dot durably
   **before** uploading anything.
6. **Merge** all valid remote states into `expected` (merge.md). On "Dot
   origin mismatch" / "conflicting candidate payloads": stop, do not upload,
   surface a lineage error (§7).
7. **Upload only where needed** (§5): build the payload (§4), validate it
   locally (the same checks the desktop will run), encrypt (envelope.md),
   upload.
8. **Verify** each upload by downloading again: hydrate and require
   `dominates(remote.vector, expected.vector)`. If not, a concurrent writer
   replaced the file: merge what is there and retry (bounded rounds with
   randomized backoff). Unverified providers keep Yutty's writes in Yutty's
   replica; they will be retried next cycle.
9. **Commit**: persist the final merged state; record per provider a baseline
   (snapshot without envelope, state, `meta.version`, `meta.updatedAt`,
   `meta.deviceId`) for §7.3; apply the materialized snapshot to the local
   database.

## 4. Payload members outside the CRDT

The fingerprint check (validation.md §D) covers only the 13 collections and
`settings`. The other top-level members:

| Member | Desktop writes it (v2 runtime) | Desktop reads it from a v2 file | Foreign client SHOULD |
| --- | --- | --- | --- |
| `convergentSync` | always | the CRDT state | write it |
| `syncedAt` | always, `now` in ms | not used for CRDT decisions | write a number (ms) |
| `aiSessions` | when chat sync is enabled or any input carried it: the three-way merge (by session ID, append-only messages) of local chats with each provider's chats against that provider's baseline (`convergentSyncRuntimeMethods.ts:159-180`, `domain/syncMerge.ts:344-428`) | merged as above; **absent means "unchanged since baseline"**, a present array missing a session that the baseline had means "deleted remotely" | **omit**, unless Yutty implements the same three-way merge |
| `pluginSidecars` | `{version: 1, entries: [...]}` when non-empty or locally present: per-provider three-way merge of plugin settings entries keyed `(pluginId, kind, key)` with `updatedAt` LWW (`domain/pluginSyncSidecar.ts:158-259`) | **absent → skipped**; present → three-way merged; a settings entry in the baseline but missing remotely is treated as a remote deletion | **omit**, unless Yutty implements the same merge |
| `syncMeta` | never in the v2 runtime (only the one-time migration payload may carry one) | its `deletions` list can mark AI sessions as deleted during chat merging | **omit** |
| `knownHosts` | never (not part of v2) | ignored | omit |
| any unknown member | dropped | ignored | do not rely on it surviving |

Why omission rather than pass-through: Yutty cannot upload atomically with
respect to the desktop. If Yutty copied the `aiSessions`/`pluginSidecars`
it downloaded and the desktop added a chat or plugin setting in between, the
desktop would see Yutty's (stale) copy *without* the new item while its
baseline *has* it, and would delete it. An absent member never deletes
anything. The cost of omission is that the next desktop cycle re-uploads (its
preflight sees chats/sidecars differ), which is harmless.

`syncedAt` and `meta.updatedAt` are not trusted for ordering CRDT data; only
HLCs and causal contexts are.

## 5. The no-upload rule

After merging, Yutty need not upload to a provider when:

* the provider's file is schema 2 (a v1 file must be replaced to re-establish
  the envelope), and
* `dominates(provider.vector, expected.vector)`, i.e. the provider already
  contains every dot Yutty knows.

Because valid states of one lineage are determined by their dots, equal or
dominating vectors imply the provider state already equals or subsumes
`expected`; merging it in is a no-op for the CRDT. The desktop additionally
uploads when sidecars or chats differ (§4); Yutty, omitting those, should not.

## 6. Verification

The desktop verifies by vector dominance after re-download, never by bytes
(every upload has a fresh salt and IV). Yutty MUST do the same and MUST treat
"download succeeded but vector does not dominate" as "overwritten by a
concurrent writer": merge and retry, do not report success. Providers have no
compare-and-swap in this protocol; convergence comes from the join plus
retries, and from Yutty keeping its dots in its persisted replica until some
cycle verifies them.

## 7. Lineage and rollback hazards

A *lineage* is the history of dots for each device ID. Two states of one
lineage always merge; states from diverging lineages fail with E1/E2
(validation.md §E) or, worse, merge silently into a mixture. On the desktop a
merge failure stops all syncing until the user intervenes. These are the
known ways a lineage forks:

### 7.1 Dot reuse after reinstall or restore

If a device ID's counter restarts or rolls back while dots it already issued
survive elsewhere, the next write reuses `(device, k)` for different content:

* reinstall that keeps (or regenerates the same) device ID but loses the
  replica;
* Android Auto Backup / device-to-device transfer restoring an older replica
  and the same device ID; cloned emulator images; two app profiles sharing
  storage;
* a crash between uploading new dots and persisting them (prevented by
  contract step 5);
* two concurrent cycles in one installation (prevented by step 1).

Mitigations Yutty MUST/SHOULD apply: generate a fresh random UUID device ID on
first start of every installation; exclude the replica and device ID from
OS backup, or rotate the device ID when a restore is detected (e.g. an
install-time marker that does not survive restore); never write before the
persisted counter is at least the highest counter of its own device seen in
any downloaded state (if a remote state shows `vector[yutty_id]` greater than
the local replica's, the replica was rolled back — rotate the device ID and
re-derive local edits as writes under the new ID).

The desktop protects itself from its own reinstall by requiring a replica
before the v2 runtime runs and by hydrating remote states before writing
during migration.

### 7.2 Desktop downgrade, then re-migration (counter restart)

A desktop downgrade uploads v1 files and deletes the desktop's replica. If the
user later re-enables convergent sync while **every** provider still holds a
v1 file, the migration builds a *fresh* state from the snapshot using the
desktop's **same device ID with counters restarting at 1**
(`migration.ts:258-334`). The new lineage's dots `(desktopId, 1…k)` collide
with the old lineage's dots that Yutty (or another desktop) still holds:

* typically the same dot now names another register or another payload →
  "Dot origin mismatch" / "conflicting candidate payloads" on the next merge,
  on whichever side merges;
* if the re-migration happens to allocate the same registers in the same
  order (same data), the old-lineage dots may even match by origin; the old
  side's later writes (which list those dots in their contexts) then silently
  suppress the re-migrated values.

If, instead, at least one provider still held a v2 file at re-migration time,
the desktop hydrates it, continues counting from its vector, and no fork
occurs.

Consequences for Yutty:

* A provider file that turns from schema 2 into v1 is a **lineage event**.
  Yutty MUST NOT keep uploading its old-lineage state as if nothing happened
  without handling §7.3, and MUST record that the event happened.
* When a later v2 file fails to merge with E1/E2 involving a desktop device
  ID, Yutty MUST NOT overwrite it with its own state (that would break every
  desktop of the new lineage). The safe recovery is: discard the local
  replica; adopt the remote v2 state as the new replica; rotate Yutty's device
  ID; re-apply Yutty's unsynced local edits as a snapshot diff against the
  adopted materialization (mutations.md §9) under the new ID. User
  confirmation is advisable because unsynced edits from the old lineage that
  only existed in other replicas are lost.

### 7.3 v1 files written over v2 (old clients, downgrade)

The desktop converts a v1 file only relative to a trusted provider baseline:
it diffs the v1 snapshot against the baseline's snapshot and applies the diff
to the baseline's state under `legacy:<provider>:<meta.deviceId>`, then
uploads a v2 file again. If Yutty also needs to handle v1 files it SHOULD:

* require its own baseline for that provider (the last v2 snapshot + state it
  verified there); without one, refuse and ask the user;
* diff the v1 snapshot against the baseline snapshot, honouring
  "omitted collection = unknown", and apply the writes to its replica under
  **its own device ID** (never a `legacy:` ID: the desktop's synthetic IDs
  produce colliding dots whenever two converters start from different
  baselines);
* then upload v2 as usual. The desktop's own conversion of the same v1 file
  will produce concurrent equal writes, which merge without conflict.

Because the downgrade case (§7.2) also produces v1 files, a v1 file whose
`meta.deviceId` is a known desktop and whose snapshot looks like a full
materialization may herald a re-migration; prefer asking the user over
silently re-upgrading.

### 7.3a Possible desktop-side counter rollback (from code reading, untested)

With the `preferCloud` strategy (or the "download remote" conflict action)
the desktop's working state is the merge of the *remote* states only; its own
replica is not joined in (`convergentSyncRuntimeMethods.ts:359-364`), and on
success that working state is persisted as the new replica. Desktop dots that
exist only in its previous replica are thereby dropped and its counter can
move back. If such a dot had already escaped (uploaded, read by Yutty, then
overwritten on the provider before the desktop's next cycle), the desktop may
later reissue it for different content and Yutty will see E1/E2 for the
desktop's device ID without any downgrade. Yutty cannot prevent this; it must
detect it like §7.2 and fail closed.

### 7.4 Stale or rolled-back provider files

A provider serving an older file (caches, eventual consistency, a restored
backup of the cloud folder) is harmless for the CRDT: the older state is
subsumed by the join, the no-upload rule fails, and the provider is rewritten.
Yutty MUST NOT interpret a lower remote vector as deletions.

## 8. Per-provider independence

* Each provider holds its own file with its own `meta.version` sequence,
  salt/IV, `aiSessions`/`pluginSidecars` contents, and the desktop keeps a
  separate baseline per provider.
* The CRDT state is global: the desktop merges all providers' states and
  uploads the same `expected` state to each provider that needs it. Providers
  therefore converge to the same state even though their files differ
  byte-wise.
* Yutty MAY sync with any subset of providers; a desktop syncing all of them
  propagates the joins. Yutty MUST NOT copy one provider's non-CRDT members
  (`aiSessions`, `pluginSidecars`) into another provider's file.
* A failing provider does not block the others on Yutty's side, but its
  failure should be surfaced; the desktop reports per-provider results and
  keeps unverified providers pending.

## 9. `meta` usage summary

| Field | How Yutty should write it | How Yutty should read it |
| --- | --- | --- |
| `version` | downloaded `version + 1` for that provider (1 if none) | informational; record in baseline |
| `updatedAt` | `now` in ms | informational; if Yutty converts a v1 file it may use it as the HLC `now`, though its own wall clock is equally valid |
| `deviceId` | Yutty's CRDT device ID | identifies the last writer; useful for lineage diagnostics (§7.3) |
| `deviceName` | user-visible device name | display |
| `appVersion` | Yutty's version string (free-form) | ignore |
| `syncSchemaVersion` | `2` | gate (envelope.md §5) |

## 10. Edge cases & test ideas

* Desktop and Yutty upload to the same provider within the same second:
  run both cycles against a shared fake provider with random interleavings;
  assert both eventually verify and the final states are identical.
* Yutty uploads; the desktop downloads, finds its vector dominated by
  Yutty's, and must not upload (verify on the oracle that the desktop's
  preflight path treats Yutty's file as verified when chats/sidecars are
  empty on both sides).
* Yutty uploads without `aiSessions` while the desktop has chat sync on:
  the desktop must keep its chats and re-upload them; no chat is deleted.
* Same with a stale `aiSessions` copy (anti-test): demonstrate the deletion,
  to justify the omission rule.
* Provider returns a file one version older right after Yutty's upload →
  verification fails, retry succeeds, no data lost.
* Crash injection between "persist replica" and "upload", and between
  "upload" and "persist final state": after restart no dot is reused.
* Restore Yutty's app data from an older backup and sync: Yutty must detect
  `remote.vector[yutty_id] > local` and rotate its device ID.
* Desktop downgrade → v1 files on all providers → desktop re-migration →
  Yutty with an old replica syncs: Yutty must stop with a lineage error and
  must not upload.
* A pre-v2 desktop overwrites the v2 file with v1: Yutty with a baseline
  converts it; without a baseline it refuses.
* Yutty syncing only provider A while a desktop syncs A and B: both
  providers converge after one desktop cycle.
* Remote deletions by Yutty of many entities: confirm the desktop applies
  them without its shrink guard (it only guards local edits), so Yutty needs
  its own confirmation UX for bulk deletes.
