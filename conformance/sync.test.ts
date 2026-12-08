// Read-only sync (docs/protocol/s3.md §4, sync-cycle.md §3): files the
// desktop encrypted are pulled by Yutty into replicas holding Yutty's own
// edits, and the result must be the desktop's own merge. Also checks Yutty's
// SigV4 signature against the AWS CLI's (botocore), an independent signer,
// when the `aws` command is installed.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync, spawn, spawnSync } from 'node:child_process';
import { createServer } from 'node:http';
import { join } from 'node:path';

import { cs, enc, RUST_DIR, buildYutty } from './lib/oracle.ts';

buildYutty();
const CLI = join(RUST_DIR, 'target/debug/yutty-vault-cli');

function yutty(reqs: object[]): any[] {
  return JSON.parse(execFileSync(CLI, ['crdt'], { input: JSON.stringify(reqs), encoding: 'utf8', maxBuffer: 1 << 30 }));
}

function canon(v: unknown): string {
  const sort = (x: any): any =>
    Array.isArray(x) ? x.map(sort)
      : x && typeof x === 'object' ? Object.fromEntries(Object.keys(x).sort().map((k) => [k, sort(x[k])])) : x;
  return JSON.stringify(sort(v));
}
const stateJson = (s: unknown) => JSON.parse(cs.serializeConvergentSyncState(s));

function rng(seed: number) {
  let a = seed >>> 0;
  const next = () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
  return { next, pick: <T,>(xs: readonly T[]) => xs[Math.floor(next() * xs.length)] };
}

const IDS = ['h1', 'h2', 'h3', '\u{1F600}'];
function mutations(r: ReturnType<typeof rng>, n: number): object[] {
  return Array.from({ length: n }, () => {
    const id = r.pick(IDS);
    return r.pick([
      { kind: 'entity-upsert', collection: 'hosts', entityId: id, value: { label: r.pick(['a', 'b', '宽']), hostname: 'x', port: r.pick([22, 2222]) }, position: r.pick([0, 1, 2]) },
      { kind: 'entity-field-set', collection: 'hosts', entityId: id, field: 'label', value: r.pick(['c', 'd']) },
      { kind: 'entity-delete', collection: 'hosts', entityId: id },
      { kind: 'entity-upsert', collection: 'keys', entityId: 'k' + id, value: { label: 'k', privateKey: 'PEM' } },
      { kind: 'setting-set', path: [r.pick(['theme', 'font'])], value: r.pick([1, 'x', { a: 1 }]) },
      { kind: 'string-entry-add', collection: 'customGroups', value: r.pick(['g1', 'g2/x']) },
    ]);
  });
}

/** Applies on the oracle, skipping batches the desktop refuses (Yutty refuses the same ones). */
function applyAll(state: any, device: string, batches: object[][], now: number) {
  for (const b of batches) {
    try {
      state = cs.applyConvergentMutations(state, device, b, now++);
    } catch {
      // Refused by both sides (crdt.test.ts proves that).
    }
  }
  return state;
}

const PW = 'master ✓ 密码';
// Each pull derives a 600 000-iteration key in a debug build: keep it small.
const CASES = Math.min(Number(process.env.YUTTY_CONFORMANCE_CASES ?? 12), 40);

test('pulling a desktop file equals the desktop merge', async () => {
  const reqs: object[] = [];
  const expected: string[] = [];
  for (let seed = 1; seed <= CASES; seed++) {
    const r = rng(seed);
    let desk = applyAll(cs.createConvergentSyncState(), 'desk', [mutations(r, 3)], 100);
    // Sometimes Yutty already pulled an older desktop version.
    let mine = r.next() < 0.5 ? cs.mergeConvergentSyncStates(cs.createConvergentSyncState(), desk) : cs.createConvergentSyncState();
    mine = applyAll(mine, 'yutty', [mutations(r, 2), mutations(r, 2)], 200);
    desk = applyAll(desk, 'desk', [mutations(r, 3)], 300);
    const file = await enc.encryptPayload(cs.withConvergentSyncEnvelope(desk, { syncedAt: 5 }), PW, 'desk', 'Desktop', '9.9.9');
    reqs.push({ op: 'pull', state: stateJson(mine), device: 'yutty', file: JSON.stringify(file), password: PW });
    expected.push(canon(stateJson(cs.mergeConvergentSyncStates(mine, desk))));
  }
  const got = yutty(reqs);
  got.forEach((a, i) => {
    assert.equal(a.error, undefined, `case ${i}: ${a.error}`);
    assert.equal(a.ok.outcome, 'merged');
    assert.equal(canon(a.ok.state), expected[i], `case ${i}: merged state differs from the desktop's merge`);
  });
});

test('old-format, missing and foreign-lineage files are not merged', async () => {
  const desk = applyAll(cs.createConvergentSyncState(), 'desk', [[{ kind: 'setting-set', path: ['a'], value: 1 }]], 1);
  const v1 = await enc.encryptPayload(cs.materializeSyncPayloadFromConvergentState(desk, { syncedAt: 1 }), PW, 'd', 'D', '1');
  // The same desktop device re-migrated: its first dot now names another write.
  const other = applyAll(cs.createConvergentSyncState(), 'desk', [[{ kind: 'setting-set', path: ['b'], value: 2 }]], 1);
  assert.throws(() => cs.mergeConvergentSyncStates(desk, other), 'the desktop refuses this merge too');
  const v2other = await enc.encryptPayload(cs.withConvergentSyncEnvelope(other, { syncedAt: 1 }), PW, 'd', 'D', '1');
  const [old, missing, lineage, wrong] = yutty([
    { op: 'pull', state: null, device: 'yutty', file: JSON.stringify(v1), password: PW },
    { op: 'pull', state: stateJson(desk), device: 'yutty', file: null, password: PW },
    { op: 'pull', state: stateJson(desk), device: 'yutty', file: JSON.stringify(v2other), password: PW },
    { op: 'pull', state: null, device: 'yutty', file: JSON.stringify(v2other), password: 'nope' },
  ]);
  assert.equal(old.ok.outcome, 'oldFormat');
  assert.equal(canon(old.ok.state), canon(stateJson(cs.createConvergentSyncState())));
  assert.equal(missing.ok.outcome, 'noFile');
  assert.equal(lineage.lineage, true, JSON.stringify(lineage));
  assert.ok(wrong.error, 'wrong password must fail');
});

const hasAws = spawnSync('aws', ['--version']).status === 0;

test('S3 signatures match the AWS CLI', { skip: !hasAws && 'aws CLI not installed' }, async () => {
  const seen: { path: string; headers: Record<string, string> }[] = [];
  const server = createServer((req, res) => {
    seen.push({ path: req.url ?? '', headers: req.headers as Record<string, string> });
    res.writeHead(404, { 'content-type': 'application/xml' });
    res.end('<Error><Code>NoSuchKey</Code></Error>');
  });
  await new Promise<void>((ok) => server.listen(0, '127.0.0.1', ok));
  const port = (server.address() as any).port;
  const cases = [
    { region: 'eu-west-3', bucket: 'my-bucket', key: 'pre fix/ü+=/netcatty-vault.json', token: '', base: '/base' },
    { region: 'us-east-1', bucket: 'b.with.dots', key: 'netcatty-vault.json', token: 'FQoGZXIvYXdzEXAMPLE//token=', base: '' },
    { region: 'auto', bucket: 'x', key: '~a/(b)*!\'/netcatty-vault.json', token: '', base: '/s3' },
  ];
  const secret = 'wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY';
  for (const c of cases) {
    await new Promise<void>((ok, fail) => {
      const p = spawn('aws', ['s3api', 'get-object', '--endpoint-url', `http://127.0.0.1:${port}${c.base}`, '--region', c.region,
        '--bucket', c.bucket, '--key', c.key, '/dev/null'], {
        env: { ...process.env, AWS_ACCESS_KEY_ID: 'AKIDEXAMPLE', AWS_SECRET_ACCESS_KEY: secret, AWS_SESSION_TOKEN: c.token,
          AWS_CONFIG_FILE: '/dev/null', AWS_SHARED_CREDENTIALS_FILE: '/dev/null', AWS_RETRY_MODE: 'standard', AWS_MAX_ATTEMPTS: '1' },
        stdio: 'ignore',
      });
      p.on('exit', () => ok());
      p.on('error', fail);
    });
  }
  server.close();
  assert.equal(seen.length, cases.length);
  const reqs = seen.map((s, i) => {
    const auth = s.headers.authorization;
    const signed = /SignedHeaders=([^,]+)/.exec(auth)![1].split(';');
    return {
      op: 's3Authorization', method: 'GET', uri: s.path,
      headers: signed.map((h) => [h, s.headers[h]]),
      payloadHash: s.headers['x-amz-content-sha256'], accessKeyId: 'AKIDEXAMPLE', secret,
      region: cases[i].region, amzDate: s.headers['x-amz-date'],
    };
  });
  yutty(reqs).forEach((a, i) => assert.equal(a.ok, seen[i].headers.authorization, `case ${i}: ${seen[i].path}`));
});
