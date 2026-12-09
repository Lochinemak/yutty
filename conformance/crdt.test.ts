// Differential tests: the same random mutation scenarios run through the
// desktop's convergent-sync domain (the oracle) and through Yutty's Rust
// implementation, step by step. Every state, merge, materialization, payload
// and diff must agree.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { join } from 'node:path';

import { writeFileSync, readFileSync } from 'node:fs';

import { cs, enc, RUST_DIR, buildYutty, yutty as yuttyCli, scratch } from './lib/oracle.ts';

buildYutty();
const CLI = join(RUST_DIR, 'target/debug/yutty-vault-cli');

type Json = null | boolean | number | string | Json[] | { [k: string]: Json };
type Answer = { ok?: Json; error?: string; lineage?: boolean };

function yutty(reqs: object[]): Answer[] {
  const out = execFileSync(CLI, ['crdt'], { input: JSON.stringify(reqs), encoding: 'utf8', maxBuffer: 1 << 30 });
  return JSON.parse(out);
}

/** Key-sorted JSON text: equality ignores member order, keeps array order. */
function canon(v: unknown): string {
  const sort = (x: any): any =>
    Array.isArray(x) ? x.map(sort)
      : x && typeof x === 'object'
        ? Object.fromEntries(Object.keys(x).sort().map((k) => [k, sort(x[k])]))
        : x;
  return JSON.stringify(sort(v));
}

const stateJson = (s: unknown): Json => JSON.parse(cs.serializeConvergentSyncState(s));

// Deterministic PRNG so failures reproduce.
function rng(seed: number) {
  let a = seed >>> 0;
  const next = () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
  const pick = <T,>(xs: readonly T[]): T => xs[Math.floor(next() * xs.length)];
  return { next, pick, int: (n: number) => Math.floor(next() * n) };
}

const DEVICES = ['dev-a', '\u{FF61}', '\u{1F600}'];
const IDS = ['h1', 'h2', '__proto__', '10', '0', 'a"b\\c', 'x/y~z', '\u{1F600}', '\u{FF61}', 'é', '\u0001'];
const FIELDS = ['label', 'port', 'z', '__proto__', '1', 'x/y', 'password'];
const VALUES: Json[] = [1, 'x', null, true, { b: 1, a: [1, 2] }, [3, {}], 1.5, '\u{1F600}', 0, {}, [{ apiKey: 'k' }]];
const POSITIONS: (Json | undefined)[] = [undefined, 0, 1, 2, -0.5, 'a', '10', '9'];
const PATHS = [['t'], ['t', 'size'], ['t', 'font'], ['u'], ['\u{1F600}', '~x/'], ['__proto__'], ['0']];
const GROUPS = ['g0', 'g1', '\u{1F600}', '__proto__'];

function randomMutation(r: ReturnType<typeof rng>): object {
  const c = r.pick(['hosts', 'hosts', 'keys', 'groupConfigs']);
  const id = r.pick(IDS);
  const pos = r.pick(POSITIONS);
  if (r.next() < 0.03) {
    // Inputs both sides must refuse, atomically for the whole batch.
    return r.pick([
      { kind: 'entity-upsert', collection: 'hosts', entityId: id, value: { id: 'someone-else' } },
      { kind: 'entity-field-set', collection: 'hosts', entityId: id, field: 'id', value: 1 },
      { kind: 'entity-field-set', collection: 'hosts', entityId: id, field: '', value: 1 },
      { kind: 'entity-upsert', collection: 'hosts', entityId: '', value: {} },
      { kind: 'setting-set', path: [], value: 1 },
      { kind: 'setting-set', path: ['a', ''], value: 1 },
      { kind: 'string-entry-add', collection: 'customGroups', value: '' },
      // Not here: an unknown collection name. The desktop's state validator
      // lets it through (only file hydration and materialization refuse it);
      // Yutty refuses it at every step, which is stricter and safe.
    ]);
  }
  switch (r.int(9)) {
    case 0:
    case 1: {
      const value: Record<string, Json> = {};
      for (const f of FIELDS) if (r.next() < 0.5) value[f] = r.pick(VALUES);
      if (c === 'groupConfigs') value.path = id;
      if (r.next() < 0.3) value.id = id;
      return { kind: 'entity-upsert', collection: c, entityId: id, value, ...(pos === undefined ? {} : { position: pos }) };
    }
    case 2:
      return { kind: 'entity-field-set', collection: c === 'groupConfigs' ? 'hosts' : c, entityId: id, field: r.pick(FIELDS), value: r.pick(VALUES) };
    case 3:
      return { kind: 'entity-field-delete', collection: c === 'groupConfigs' ? 'hosts' : c, entityId: id, field: r.pick(FIELDS) };
    case 4:
      return { kind: 'entity-delete', collection: c, entityId: id };
    case 5:
      return { kind: 'setting-set', path: r.pick(PATHS), value: r.pick(VALUES) };
    case 6:
      return { kind: 'setting-delete', path: r.pick(PATHS) };
    case 7:
      return { kind: 'string-entry-add', collection: 'customGroups', value: r.pick(GROUPS), ...(pos === undefined ? {} : { position: pos }) };
    default:
      return { kind: 'string-entry-delete', collection: 'customGroups', value: r.pick(GROUPS) };
  }
}

type Step = { who: number; now: number; mutations: object[]; mergeWith: number | null };

function scenario(seed: number): Step[] {
  const r = rng(seed);
  const steps: Step[] = [];
  const history: object[] = [];
  const n = 3 + r.int(10);
  for (let i = 0; i < n; i++) {
    // Re-issuing an earlier write exercises the no-op rules, which fresh
    // random values almost never reach.
    const mutations = Array.from({ length: r.int(5) }, () => {
      if (history.length > 0 && r.next() < 0.3) return r.pick(history);
      const m = randomMutation(r);
      history.push(m);
      return m;
    });
    steps.push({ who: r.int(3), now: 1000 + r.int(4), mutations, mergeWith: r.next() < 0.5 ? r.int(3) : null });
  }
  return steps;
}

/** Runs a scenario on the oracle; returns per-step requests and expected answers for Yutty. */
function runOracle(steps: Step[]) {
  const reps = [0, 1, 2].map(() => cs.createConvergentSyncState());
  const reqs: object[] = [];
  const expected: (Json | 'error')[] = [];
  for (const s of steps) {
    const before = stateJson(reps[s.who]);
    reqs.push({ op: 'apply', state: before, device: DEVICES[s.who], now: s.now, mutations: s.mutations });
    try {
      reps[s.who] = cs.applyConvergentMutations(reps[s.who], DEVICES[s.who], s.mutations, s.now);
      expected.push(stateJson(reps[s.who]));
    } catch {
      expected.push('error');
    }
    if (s.mergeWith !== null) {
      reqs.push({ op: 'merge', a: stateJson(reps[s.who]), b: stateJson(reps[s.mergeWith]) });
      reps[s.who] = cs.mergeConvergentSyncStates(reps[s.who], reps[s.mergeWith]);
      expected.push(stateJson(reps[s.who]));
    }
  }
  return { reps, reqs, expected };
}

const SEEDS = Array.from({ length: Number(process.env.YUTTY_CONFORMANCE_CASES ?? 300) }, (_, i) => i + 1);

test('apply and merge agree with the desktop step by step', () => {
  const reqs: object[] = [];
  const expected: (Json | 'error')[] = [];
  const where: string[] = [];
  for (const seed of SEEDS) {
    const o = runOracle(scenario(seed));
    o.reqs.forEach((q, i) => {
      reqs.push(q);
      expected.push(o.expected[i]);
      where.push(`seed ${seed} request ${i}`);
    });
  }
  const got = yutty(reqs);
  let errors = 0;
  got.forEach((a, i) => {
    if (expected[i] === 'error') {
      errors++;
      assert.ok(a.error, `${where[i]}: desktop refused, Yutty accepted`);
    } else {
      assert.equal(a.error, undefined, `${where[i]}: ${a.error}`);
      assert.equal(canon(a.ok), canon(expected[i]), `${where[i]}: states differ`);
    }
  });
  assert.ok(reqs.length > 1000, `only ${reqs.length} requests`);
  console.log(`  ${reqs.length} requests, ${errors} refused by both`);
});

test('materialization, payloads and envelopes agree both ways', () => {
  const states: Json[] = [];
  for (const seed of SEEDS) {
    const { reps } = runOracle(scenario(seed));
    const merged = cs.mergeConvergentSyncStates(cs.mergeConvergentSyncStates(reps[0], reps[1]), reps[2]);
    states.push(stateJson(merged));
  }
  const reqs = states.flatMap((s) => [
    { op: 'materialize', state: s, syncedAt: 42 },
    { op: 'payload', state: s, syncedAt: 42, compact: true },
    { op: 'payload', state: s, syncedAt: 42, compact: false },
    { op: 'readPayload', payload: cs.withConvergentSyncEnvelope(cs.hydrateConvergentSyncState(JSON.stringify(s)), { syncedAt: 42 }) },
  ]);
  const got = yutty(reqs);
  states.forEach((s, i) => {
    const state = cs.hydrateConvergentSyncState(JSON.stringify(s));
    const [mat, compact, inline, read] = got.slice(i * 4, i * 4 + 4);
    const expectedMat = cs.materializeSyncPayloadFromConvergentState(state, { syncedAt: 42 });
    assert.equal(canon(mat.ok), canon(expectedMat), `case ${i}: materialization differs`);
    for (const p of [compact, inline]) {
      assert.equal(p.error, undefined, p.error);
      const accepted = cs.validateConvergentSyncPayload({ syncSchemaVersion: 2 }, p.ok);
      assert.equal(canon(stateJson(accepted)), canon(s), `case ${i}: desktop hydrated a different state`);
    }
    // Yutty's compaction is exactly the desktop's.
    const desktopPayload = cs.withConvergentSyncEnvelope(state, { syncedAt: 42 });
    assert.equal(canon(compact.ok), canon(desktopPayload), `case ${i}: compacted payload differs`);
    assert.equal(read.error, undefined, read.error);
    assert.equal(canon(read.ok), canon(s), `case ${i}: Yutty hydrated a different state`);
  });
});

test('conflict lists and resolutions agree with the desktop', () => {
  const states: Json[] = [];
  for (const seed of SEEDS) {
    const { reps } = runOracle(scenario(seed));
    states.push(stateJson(cs.mergeConvergentSyncStates(cs.mergeConvergentSyncStates(reps[0], reps[1]), reps[2])));
  }
  const got = yutty(states.map((s) => ({ op: 'conflicts', state: s })));
  // Desktop list, in the CLI's shape.
  const expected = states.map((s) => cs.materializeConvergentSyncState(cs.hydrateConvergentSyncState(JSON.stringify(s))).conflicts);
  const shape = (c: any) => ({
    key: cs.convergentConflictAddressKey(c.address),
    address: c.address,
    secret: cs.isConvergentConflictSecret(c),
    candidates: c.candidates.map((k: any) => ({
      dot: cs.dotKey(k.dot),
      wallTime: k.hlc.wallTime,
      tombstone: k.tombstone,
      selected: k.selected,
      ...(k.value !== undefined ? { value: k.value } : {}),
      ...(k.settingPath ? { settingPath: k.settingPath } : {}),
    })),
  });
  let total = 0;
  let structure = 0;
  let secret = 0;
  const resolutions: object[] = [];
  const resolved: Json[] = [];
  states.forEach((s, i) => {
    assert.equal(got[i].error, undefined, got[i].error);
    const want = expected[i].map(shape);
    assert.equal(canon(got[i].ok), canon(want), `case ${i}: conflict lists differ`);
    total += want.length;
    structure += want.filter((c: any) => c.address.kind === 'setting-structure').length;
    secret += want.filter((c: any) => c.secret).length;
    // Keep every candidate of the first conflict, one at a time.
    const first = expected[i][0];
    if (!first) return;
    const state = cs.hydrateConvergentSyncState(JSON.stringify(s));
    for (const k of first.candidates) {
      const dot = cs.dotKey(k.dot);
      resolutions.push({ op: 'resolveConflict', state: s, device: 'dev-a', now: 5000, key: cs.convergentConflictAddressKey(first.address), dot });
      resolved.push(stateJson(cs.resolveConvergentFieldConflict(state, first, dot, 'dev-a', 5000)));
    }
  });
  const answers = yutty(resolutions);
  answers.forEach((a, i) => {
    assert.equal(a.error, undefined, a.error);
    assert.equal(canon(a.ok), canon(resolved[i]), `resolution ${i}: states differ`);
  });
  assert.ok(total > 50 && resolutions.length > 50, `only ${total} conflicts, ${resolutions.length} resolutions`);
  console.log(`  ${total} conflicts (${structure} setting-structure, ${secret} secret), ${resolutions.length} resolutions`);
});

test('snapshot diffs and whole-snapshot conversion agree', () => {
  const payloads: Json[] = [];
  for (const seed of SEEDS) {
    const { reps } = runOracle(scenario(seed));
    payloads.push(cs.materializeSyncPayloadFromConvergentState(reps[seed % 3], { syncedAt: 1 }));
  }
  const reqs: object[] = [];
  const expected: Json[] = [];
  payloads.forEach((p, i) => {
    const next = { ...(payloads[(i + 1) % payloads.length] as object) } as Record<string, Json>;
    // Omit a collection now and then: omitted means "unknown".
    if (i % 3 === 0) delete next.keys;
    if (i % 4 === 0) delete next.settings;
    if (i % 5 === 0) next.customGroups = ['g0', 7 as unknown as Json, 'g0'];
    reqs.push({ op: 'diff', baseline: p, next });
    expected.push(cs.diffLegacySyncPayload(p, next));
    reqs.push({ op: 'snapshotMutations', payload: p });
    expected.push(cs.syncPayloadToConvergentMutations(p));
  });
  const got = yutty(reqs);
  got.forEach((a, i) => {
    assert.equal(a.error, undefined, a.error);
    assert.equal(canon(a.ok), canon(expected[i]), `request ${i}: mutations differ`);
  });
});

test('lineage forks are refused by both sides', () => {
  const a = cs.applyConvergentMutations(cs.createConvergentSyncState(), 'd', [{ kind: 'setting-set', path: ['x'], value: 1 }], 1);
  const b = cs.applyConvergentMutations(cs.createConvergentSyncState(), 'd', [{ kind: 'setting-set', path: ['y'], value: 1 }], 1);
  const c = cs.applyConvergentMutations(cs.createConvergentSyncState(), 'd', [{ kind: 'setting-set', path: ['x'], value: 2 }], 1);
  assert.throws(() => cs.mergeConvergentSyncStates(a, b));
  assert.throws(() => cs.mergeConvergentSyncStates(a, c));
  const got = yutty([
    { op: 'merge', a: stateJson(a), b: stateJson(b) },
    { op: 'merge', a: stateJson(a), b: stateJson(c) },
  ]);
  for (const g of got) assert.equal(g.lineage, true, JSON.stringify(g));
});

test('a Yutty-built file decrypts and validates on the desktop', async () => {
  const { reps } = runOracle(scenario(7));
  const merged = stateJson(cs.mergeConvergentSyncStates(reps[0], reps[1]));
  const [payload] = yutty([{ op: 'payload', state: merged, syncedAt: 99, compact: true }]);
  const dir = scratch();
  writeFileSync(join(dir, 'plain.json'), JSON.stringify(payload.ok));
  const password = 'correct horse \u{1F40E} battery';
  yuttyCli(['encrypt', join(dir, 'plain.json'), join(dir, 'vault.json'), '--device-id', 'yutty-x', '--schema', '2'], password);
  const file = JSON.parse(readFileSync(join(dir, 'vault.json'), 'utf8'));
  assert.equal(file.meta.syncSchemaVersion, 2);
  const back = await enc.decryptPayload(file, password);
  const state = cs.validateConvergentSyncPayload(file.meta, back);
  assert.equal(canon(stateJson(state)), canon(merged));
});

test('group rename and move agree with the desktop', async () => {
  const gp = await import(`${process.env.NETCATTY_DIR}/domain/hostGroupPathMutations.ts`);
  const p0: any = {
    hosts: [
      { id: 'h1', label: 'web-a', hostname: 'a', group: 'prod/web' },
      { id: 'h2', label: 'api', hostname: 'b', group: 'prod' },
      { id: 'h3', label: 'deep', hostname: 'c', group: 'prod/web/a' },
      { id: 'h4', label: 'bench', hostname: 'd', group: 'lab' },
      { id: 'h5', label: 'imp', hostname: 'e', group: 'imported/x' },
      { id: 'h6', label: 'loose', hostname: 'f' },
      { id: 'h7', label: 'prodlike', hostname: 'g', group: 'production' },
    ],
    keys: [], identities: [], snippets: [
      { id: 's1', label: 's1', command: 'ls', targetGroups: ['prod/web', 'lab', ' prod / web '] },
      { id: 's2', label: 's2', command: 'w', targetGroups: ['production'] },
      { id: 's3', label: 's3', command: 'id' },
    ],
    customGroups: ['prod', 'prod/web', 'prod/web/a', 'lab', 'ops', 'production'],
    groupConfigs: [
      { path: 'prod', order: 1000, username: 'root' },
      { path: 'prod/web', order: 2000, port: 2222, notes: 'web tier' },
      { path: 'ops', order: 5000 },
    ],
  };
  const s0 = cs.applyLegacySyncPayload(cs.createConvergentSyncState(), {} as any, p0, 'desk', 1000);
  const s0Json = stateJson(s0);
  const mat = (s: any) => cs.materializeSyncPayloadFromConvergentState(s, { syncedAt: 1 });
  const base = mat(s0);

  // The desktop's commitGroupPathChange on a payload.
  const inSub = (p: string, root: string) => p === root || p.startsWith(`${root}/`);
  const ren = (p: string, from: string, to: string) => (inSub(p, from) ? to + p.slice(from.length) : p);
  const desktopRename = (p: any, from: string, to: string) => ({
    ...p,
    customGroups: [...new Set<string>(p.customGroups.map((g: string) => ren(g, from, to)))],
    groupConfigs: p.groupConfigs.map((c: any) => (inSub(c.path, from) ? { ...c, path: ren(c.path, from, to) } : c)),
    hosts: p.hosts.map((h: any) => (h.group && inSub(h.group, from) ? { ...h, group: ren(h.group, from, to) } : h)),
    snippets: gp.remapSnippetTargetGroupPaths(p.snippets, from, to),
  });

  const cases: [string, string, string | null, string][] = [
    ['prod', 'live', null, 'live'],
    ['prod/web', 'web', 'lab', 'lab/web'],
    ['prod/web', 'frontend', 'prod', 'prod/frontend'],
    ['prod/web/a', 'a', null, 'a'],
    ['lab', 'lab', 'ops', 'ops/lab'],
    ['ops', 'tools', 'prod/web', 'prod/web/tools'],
    ['imported', 'ssh', null, 'ssh'],
  ];
  const got = yutty(cases.map(([from, name, parent]) => ({ op: 'moveGroup', state: s0Json, device: 'yutty', now: 2000, from, name, parent })));
  const pick = (p: any) => ({ hosts: p.hosts, customGroups: p.customGroups, groupConfigs: p.groupConfigs, snippets: p.snippets });
  cases.forEach(([from, , , to], i) => {
    assert.equal(got[i].error, undefined, `${from} → ${to}: ${got[i].error}`);
    const y = cs.hydrateConvergentSyncState(JSON.stringify(got[i].ok));
    const d = cs.applyLegacySyncPayload(s0, base, desktopRename(base, from, to), 'desk2', 2000);
    assert.equal(canon(pick(mat(y))), canon(pick(mat(d))), `${from} → ${to}: result differs from the desktop's`);
    // The desktop accepts Yutty's state and merges it with its own edit.
    const merged = cs.mergeConvergentSyncStates(y, d);
    for (const st of [y, merged]) {
      cs.validateConvergentSyncPayload({ syncSchemaVersion: 2 }, cs.withConvergentSyncEnvelope(st, { syncedAt: 1 }));
    }
    assert.equal(canon(pick(mat(merged))), canon(pick(mat(d))), `${from} → ${to}: merge changed the result`);
  });

  // A desktop edit made at the same time survives the move: the new host
  // stays in the old path, as two desktops would leave it.
  const concurrent = cs.applyLegacySyncPayload(s0, base, { ...base, hosts: [...base.hosts, { id: 'h9', label: 'late', hostname: 'z', group: 'prod/web' }] }, 'desk3', 2500);
  const y0 = cs.hydrateConvergentSyncState(JSON.stringify(got[0].ok));
  const both = mat(cs.mergeConvergentSyncStates(y0, concurrent));
  assert.equal(both.hosts.find((h: any) => h.id === 'h9').group, 'prod/web');
  assert.equal(both.hosts.find((h: any) => h.id === 'h1').group, 'live/web');

  // Refusals: collisions (also with a path known only through hosts),
  // moves into the group itself, bad names.
  const refused = yutty([
    ['lab', 'prod', null], ['lab', 'production', null], ['prod', 'x', 'prod/web'], ['prod', 'a/b', null], ['prod', ' ', null], ['nope', 'x', null],
  ].map(([from, name, parent]) => ({ op: 'moveGroup', state: s0Json, device: 'yutty', now: 2000, from, name, parent })));
  refused.forEach((a, i) => assert.ok(a.error, `refusal ${i} was accepted`));
  console.log(`  ${cases.length} group moves match the desktop, ${refused.length} refused`);
});
