// Differential tests for connection resolution (docs/protocol/resolve.md):
// random vaults go through the desktop's own load-time normalization,
// group folding, auth resolution and keepalive choice (the oracle) and
// through Yutty's `resolve`, and the connection each would open must agree.
// A second test saves random edits with Yutty's host editor first, so the
// host shapes Yutty writes are checked against the desktop's reading of them.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { join } from 'node:path';

import { NETCATTY_DIR, RUST_DIR, buildYutty } from './lib/oracle.ts';

buildYutty();
const CLI = join(RUST_DIR, 'target/debug/yutty-vault-cli');

const hostMod = await import(`${NETCATTY_DIR}/domain/host.ts`);
const groupMod = await import(`${NETCATTY_DIR}/domain/groupConfig.ts`);
const authMod = await import(`${NETCATTY_DIR}/domain/sshAuth.ts`);
const protoMod = await import(`${NETCATTY_DIR}/domain/terminalProtocol.ts`);
const credMod = await import(`${NETCATTY_DIR}/domain/credentials.ts`);

type Snap = Record<string, any>;

function yutty(reqs: object[]): any[] {
  const out = execFileSync(CLI, ['crdt'], { input: JSON.stringify(reqs), encoding: 'utf8', maxBuffer: 1 << 30 });
  return JSON.parse(out).map((a: any) => {
    if (a.error) throw new Error(`yutty: ${a.error}`);
    return a.ok;
  });
}

/** What the desktop would dial and authenticate with, in the CLI's shape. */
function desktop(snap: Snap, hostId: string): any {
  const raw = (snap.hosts ?? []).find((h: any) => h.id === hostId);
  if (!raw) return { refused: 'notFound' };
  const H = hostMod.sanitizeHost(raw);
  const GC = (snap.groupConfigs ?? []).map(groupMod.sanitizeGroupConfig);
  const opts = {
    validProxyProfileIds: new Set((snap.proxyProfiles ?? []).map((p: any) => p.id)),
    globalProxyProfileId: snap.settings?.defaultProxyProfileId ?? '',
  };
  const D = H.group ? groupMod.resolveGroupDefaults(H.group, GC, opts) : {};
  const E = groupMod.applyGroupDefaults(H, D, opts);
  // The launcher's dispatch (useTerminalEffects.ts): anything it has no
  // branch for, "" included, goes down the SSH path.
  const p = protoMod.resolveEffectiveTerminalProtocol(E);
  const t = p.startsWith('plugin:') || ['serial', 'local', 'telnet', 'mosh', 'et', 'vnc', 'rdp'].includes(p) ? p : 'ssh';
  if (t !== 'ssh') return { refused: t };
  if (E.proxyProfileId || E.proxyConfig) return { refused: 'proxy' };
  if (E.hostChain?.hostIds?.length) return { refused: 'jumpHosts' };
  const A = authMod.resolveHostAuth({ host: E, keys: snap.keys ?? [], identities: snap.identities ?? [] });
  const usable = (v: unknown) =>
    typeof v === 'string' && v !== '' && !credMod.isEncryptedCredentialPlaceholder(v) ? v : null;
  const needs = !A.password && !A.keyId && !A.username;
  const ka = hostMod.resolveHostKeepalive(E, { keepaliveInterval: 30, keepaliveCountMax: 10, ...snap.settings?.terminalSettings });
  return {
    hostname: E.hostname,
    port: E.port || 22,
    username: needs ? '' : A.username || 'root',
    method: A.authMethod,
    password: usable(A.password),
    privateKey: usable(A.key?.privateKey),
    passphrase: usable(A.passphrase),
    requiresMfa: E.requiresMfa === true,
    needsCredentials: needs,
    keepalive: [ka.interval, ka.countMax],
    // Not compared, used by the intent checks below.
    _identityId: A.identity?.id ?? null,
    _keyId: A.keyId ?? null,
  };
}

function strip(d: any) {
  const { _identityId, _keyId, ...rest } = d;
  return rest;
}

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
  return { next, pick, int: (n: number) => Math.floor(next() * n), chance: (p: number) => next() < p };
}
type R = ReturnType<typeof rng>;

// A device-bound value in the form the desktop recognizes (resolve.md §7).
// `enc:v2:` values are left out on purpose: the desktop does not treat them
// as placeholders and would send them as the secret; Yutty never does.
const PLACEHOLDER = 'enc:v1:' + Buffer.concat([Buffer.from('v10'), Buffer.alloc(28, 7)]).toString('base64');

const U = undefined;
/** Sets `k` on `o` to a random choice; `undefined` leaves it absent. */
function maybe(r: R, o: any, k: string, choices: readonly unknown[]) {
  const v = r.pick(choices);
  if (v !== undefined) o[k] = v;
}

const GROUPS = [U, '', 'A', 'A/B', 'A/B/C', '/A//B/', 'AB', 'Z'];
const CONFIG_PATHS = ['A', 'A/B', 'A/B/C', 'AB', '/A', 'A/'];

function randomCred(r: R, o: any, group: boolean) {
  maybe(r, o, 'username', [U, U, 'u1', '', '  ', 'root', null]);
  maybe(r, o, 'password', [U, U, 'pw', '', null, PLACEHOLDER]);
  maybe(r, o, 'savePassword', [U, U, U, false, true]);
  maybe(r, o, 'authMethod', [U, U, 'auto', 'password', 'key', 'certificate']);
  maybe(r, o, 'identityId', [U, U, U, 'i1', 'i2', '', 'missing']);
  maybe(r, o, 'identityFileId', [U, U, U, 'k1', 'k2', 'k3', '', 'missing']);
  maybe(r, o, 'identityFilePaths', [U, U, U, U, [], ['~/.ssh/id_ed25519']]);
  if (!group) {
    maybe(r, o, 'authPolicyVersion', [U, 1, 1]);
    maybe(r, o, 'useSshAgent', [U, U, U, true, false]);
  }
}

function randomSnapshot(r: R): Snap {
  const keys = [
    { id: 'k1', label: 'a', type: 'ED25519', privateKey: 'PEM-1' },
    { id: 'k2', label: 'b', type: 'RSA', privateKey: r.pick(['PEM-2', PLACEHOLDER, '']) },
    { id: 'k3', label: 'c', type: 'ECDSA', privateKey: 'PEM-3', certificate: r.pick([U, 'ssh-ed25519-cert-v01@openssh.com AAAA', '']) },
  ].map((k: any) => {
    maybe(r, k, 'passphrase', [U, U, 'pp', '', PLACEHOLDER]);
    return JSON.parse(JSON.stringify(k));
  });
  const identities = ['i1', 'i2'].map((id) => {
    const i: any = { id, label: id };
    maybe(r, i, 'username', ['ops', '', '  ', 'root', U]);
    maybe(r, i, 'authMethod', ['password', 'key', 'certificate', U]);
    maybe(r, i, 'password', [U, U, 'ipw', '', null, PLACEHOLDER]);
    maybe(r, i, 'keyId', [U, 'k1', 'k2', 'k3', 'missing', '']);
    return i;
  });
  const groupConfigs = CONFIG_PATHS.filter(() => r.chance(0.45)).map((path) => {
    const g: any = { path };
    randomCred(r, g, true);
    maybe(r, g, 'port', [U, U, 2200, 0]);
    maybe(r, g, 'protocol', [U, U, U, 'ssh', 'telnet']);
    maybe(r, g, 'moshEnabled', [U, U, U, U, true, false]);
    maybe(r, g, 'proxyProfileId', [U, U, U, U, U, 'px', 'gone']);
    maybe(r, g, 'keepaliveInterval', [U, U, U, 5]);
    return g;
  });
  const hosts = ['h1', 'h2'].map((id) => {
    const h: any = { id, label: id, hostname: r.pick(['10.0.0.1', ' 10.0.0.1 ', 'localhost', 'a b', 'example.com']) };
    maybe(r, h, 'group', GROUPS);
    randomCred(r, h, false);
    maybe(r, h, 'port', [U, U, 22, 2222, 0, null, '']);
    maybe(r, h, 'protocol', [U, U, U, 'ssh', '', 'telnet', 'rdp']);
    maybe(r, h, 'moshEnabled', [U, U, U, U, true, 1, 0]);
    maybe(r, h, 'etEnabled', [U, U, U, U, true]);
    maybe(r, h, 'requiresMfa', [U, U, true]);
    maybe(r, h, 'keepaliveOverride', [U, U, true, false]);
    maybe(r, h, 'keepaliveInterval', [U, 0, 15]);
    maybe(r, h, 'keepaliveCountMax', [U, 3]);
    maybe(r, h, 'directProxy', [U, U, U, U, true]);
    maybe(r, h, 'proxyProfileId', [U, U, U, U, U, U, 'px', '']);
    maybe(r, h, 'hostChain', [U, U, U, U, U, { hostIds: [] }, { hostIds: ['h2'] }]);
    return h;
  });
  const snap: Snap = { hosts, keys, identities, groupConfigs, proxyProfiles: [{ id: 'px', label: 'p', config: { type: 'socks5', host: 'p', port: 1080 } }] };
  const settings: any = {};
  if (r.chance(0.5)) {
    const ts: any = {};
    maybe(r, ts, 'keepaliveInterval', [U, 0, 60]);
    maybe(r, ts, 'keepaliveCountMax', [U, 5]);
    settings.terminalSettings = ts;
  }
  if (r.chance(0.1)) settings.defaultProxyProfileId = r.pick(['px', '', '  ']);
  if (Object.keys(settings).length) snap.settings = settings;
  return snap;
}

const CASES = Number(process.env.YUTTY_CONFORMANCE_CASES ?? 400);

/** Compares every host, and returns how often each kind of outcome came up. */
function compare(snaps: Snap[], label: string): Map<string, number> {
  const reqs = snaps.flatMap((s) => ['h1', 'h2'].map((hostId) => ({ op: 'resolve', snapshot: s, hostId })));
  const got = yutty(reqs);
  const seen = new Map<string, number>();
  const note = (k: string) => seen.set(k, (seen.get(k) ?? 0) + 1);
  let i = 0;
  for (const s of snaps) {
    for (const hostId of ['h1', 'h2']) {
      const d = desktop(s, hostId);
      assert.deepEqual(got[i++], strip(d), `${label}: ${hostId} in\n${JSON.stringify(s, null, 1)}`);
      if (d.refused) {
        note(`refused:${d.refused}`);
        continue;
      }
      note(`method:${d.method}`);
      if (d._identityId) note('identity');
      if (d.privateKey) note('privateKey');
      if (d._keyId && !d.privateKey) note('key without material');
      if (d.passphrase) note('passphrase');
      if (d.password) note('password');
      if (d.needsCredentials) note('needsCredentials');
      if (d.port !== 22) note('port');
      if (d.keepalive[0] !== 30) note('keepalive');
    }
  }
  return seen;
}

/** The random cases must reach every branch, or a pass means little. */
function assertCoverage(seen: Map<string, number>, kinds: string[]) {
  const missing = kinds.filter((k) => !seen.get(k));
  assert.deepEqual(missing, [], `never produced: ${missing.join(', ')} (seen ${JSON.stringify([...seen])})`);
}

test('Yutty resolves synced hosts exactly like the desktop', () => {
  const r = rng(0x5eed);
  const seen = compare(Array.from({ length: CASES }, () => randomSnapshot(r)), 'random vault');
  assertCoverage(seen, [
    'refused:local', 'refused:telnet', 'refused:rdp', 'refused:mosh', 'refused:et', 'refused:proxy', 'refused:jumpHosts',
    'method:auto', 'method:password', 'method:key', 'method:certificate',
    'identity', 'privateKey', 'key without material', 'passphrase', 'password', 'needsCredentials', 'port', 'keepalive',
  ]);
});

test('hosts saved by Yutty mean to the desktop what Yutty meant', () => {
  const r = rng(0xed17);
  const edits: { snap: Snap; input: any }[] = [];
  for (let n = 0; n < CASES; n++) {
    const snap = randomSnapshot(r);
    // Yutty edits only plain SSH hosts it shows as editable.
    const h = snap.hosts[0];
    delete h.protocol; delete h.moshEnabled; delete h.etEnabled; delete h.proxyProfileId; delete h.hostChain;
    h.hostname = '10.0.0.1';
    const credential = r.pick(['keep', 'manual', 'key', 'identity']);
    const input: any = {
      id: 'h1',
      label: 'edited',
      hostname: '10.0.0.1',
      port: r.pick([22, 2222]),
      username: r.pick(['me', '', 'root']),
      authMethod: r.pick(['auto', 'password', 'key']),
      password: r.pick([null, null, '', 'newpw']),
      credential,
      credentialId: credential === 'key' ? r.pick(['k1', 'k3']) : credential === 'identity' ? r.pick(['i1', 'i2']) : undefined,
    };
    if (h.group !== undefined) input.group = h.group;
    edits.push({ snap, input });
  }
  const after: Snap[] = yutty(edits.map(({ snap, input }) => ({ op: 'hostEdit', snapshot: snap, input, newId: 'h9', now: 10 })));
  const seen = compare(after, 'after Yutty edit');
  assertCoverage(seen, ['method:auto', 'method:password', 'method:key', 'identity', 'privateKey', 'password']);

  // And the desktop sees the choice the user made in Yutty.
  after.forEach((s, n) => {
    const { input } = edits[n];
    const d = desktop(s, 'h1');
    if (d.refused) return;
    const where = `${JSON.stringify(input)}\n${JSON.stringify(s.hosts[0])}`;
    if (input.credential === 'identity') {
      assert.equal(d._identityId, input.credentialId, where);
    }
    if (input.credential === 'key') {
      assert.equal(d._identityId, null, where);
      assert.equal(d._keyId, input.credentialId, where);
    }
    if (input.credential === 'manual') {
      // No identity of the host's own; a group identity may only come back
      // if the host never had one and typed nothing (desktop's own rule).
      assert.notEqual(d._identityId, s.hosts[0].identityId || '\0', where);
    }
  });
});
