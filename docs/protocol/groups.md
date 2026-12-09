# Host groups: the tree, renaming and moving

How the desktop represents host groups, and what a rename or move writes, so
that Yutty's edits are the ones the desktop would make itself. Citations point
into Netcatty at commit `b2658ab7e`.

## Where a group lives

A group is a path of segments joined by `/` (`prod`, `prod/web`), compared
exactly and case-sensitively. A path is *in the subtree* of `R` when it equals
`R` or starts with `R/`. Three parts of the payload name groups:

| Where | What | CRDT shape |
| --- | --- | --- |
| `hosts[].group` | the host's full group path; empty or absent means ungrouped | field register `hosts/<id>/group` |
| `customGroups` | explicit group paths, which lets a group exist with no hosts | string collection, keyed by the path |
| `groupConfigs` | per-group settings, keyed by `path` | entity collection whose entity ID **is the path** |

(`domain/models/connection.ts:182`, `domain/sync.ts:280-288`,
`domain/convergentSync/payload.ts:45-62, 82-89`.)

The tree is every named path plus all its ancestors: a host in `a/b/c` makes
`a`, `a/b` and `a/b/c` exist even if no list names them
(`domain/hostGroupTree.ts:13-80`). Snippets point at groups through
`targetGroups`, a list of paths (`connection.ts:394`). Nothing else synced
refers to a group path.

## Renaming or moving a group

Both are one operation: group `F` gets the new path `T` (= `name` or
`parent/name`). Every path `p` in the subtree of `F` becomes `T` + the rest
of `p` after `F` (`components/VaultView.tsx:1098-1156`).

Refused (nothing is written):

* the name is empty after trimming, or contains `/` or `\`;
* the parent is `F` or in its subtree;
* `F` does not exist;
* some renamed path already exists outside the subtree — groups are never
  merged (`VaultView.tsx:1117-1124`). Yutty also counts paths that exist only
  through hosts here, where the desktop checks only `customGroups` and
  `groupConfigs` and would silently merge.

An unchanged path writes nothing.

The writes, which are what the desktop's whole-snapshot diff of its own
rename produces (`domain/convergentSync/legacy.ts:146-218`):

1. **customGroups** — for each entry in the subtree: delete the old string,
   add the new one at the old entry's position, so the list keeps its order.
2. **groupConfigs** — for each entity in the subtree: delete the old entity
   and create one under the new path with every field copied, `path` set to
   the new path, at the old position. (The entity ID is the path, so a rename
   cannot be a field write.)
3. **hosts** — for each host whose `group` is in the subtree: write `group`.
   A field write also refreshes the entity's presence, as the desktop's
   upsert does, so a concurrent delete surfaces as a conflict.
4. **snippets** — for each snippet with `targetGroups`: normalize each entry
   (`\` → `/`, trim segments, drop empty ones), rename those in the subtree,
   drop duplicates keeping the first; write the list only if it changed
   (`domain/hostGroupPathMutations.ts:24-49`).

The desktop also recomputes every config's `order` from the `customGroups`
index on each of its own commits; Yutty keeps the copied `order`, which the
desktop rewrites the next time it edits groups.

## Concurrency

A rename is not atomic across devices. A host added to the old path on another
device at the same time keeps the old path after merging, which brings the old
group back — the same outcome two desktops would reach.

## Verification

`conformance/crdt.test.ts` ("group rename and move agree with the desktop")
runs seven renames and moves through Yutty and through the desktop's own
transformation plus its snapshot diff, compares the results, has the desktop
validate and merge Yutty's state, checks a concurrent desktop edit, and
checks six refusals.
