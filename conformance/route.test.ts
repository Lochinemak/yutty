// Differential tests for proxies and jump hosts (docs/protocol/resolve.md §3.6
// and §9): random vaults go through the desktop's own effective-host,
// chain-host and proxy functions, in the order its terminal launcher checks
// them (the oracle), and through Yutty's `route`. The refusal, every hop's
// credentials and the proxy the first hop dials through must agree.
//
// Deliberate differences, normalized below:
// * A proxy command cannot run on Android: Yutty refuses with
//   `proxyCommand` where the desktop would spawn it.
// * A chosen proxy that is incomplete or of an unknown type: the desktop
//   hands it to its dialer, which fails; Yutty refuses up front.
// * The proxy host is trimmed (the desktop's dialer would fail on spaces).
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
const proxyMod = await import(`${NETCATTY_DIR}/domain/proxyProfiles.ts`);
const resMod = await import(`${NETCATTY_DIR}/domain/terminalHostResolution.ts`);
const globalProxy = await import(`${NETCATTY_DIR}/domain/globalDefaultProxy.ts`);

type Snap = Record<string, any>;

function yutty(reqs: object[]): any[] {
  const out = execFileSync(CLI, ['crdt'], { input: JSON.stringify(reqs), encoding: 'utf8', maxBuffer: 1 << 30 });
  return JSON.parse(out).map((a: any) => {
    if (a.error) throw new Error(`yutty: ${a.error}`);
    return a.ok;
  });
}

const usable = (v: unknown) =>
  typeof v === 'string' && v !== '' && !credMod.isEncryptedCredentialPlaceholder(v) ? v : null;

/** One hop's login, in the CLI's shape (as in resolve.test.ts). */
function hopAuth(snap: Snap, E: any): any {
  const A = authMod.resolveHostAuth({ host: E, keys: snap.keys ?? [], identities: snap.identities ?? [] });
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
    hostId: E.id,
  };
}

/** What the desktop's terminal launcher would dial, or why it refuses. */
function desktop(snap: Snap, hostId: string): any {
  const raw = (snap.hosts ?? []).find((h: any) => h.id === hostId);
  if (!raw) return { refused: 'notFound' };
  // The app publishes the saved default; chain hops read it from here.
  globalProxy.publishActiveGlobalDefaultProxyProfileId(snap.settings?.defaultProxyProfileId);
  const hosts = (snap.hosts ?? []).map(hostMod.sanitizeHost);
  const GC = (snap.groupConfigs ?? []).map(groupMod.sanitizeGroupConfig);
  const profiles = snap.proxyProfiles ?? [];
  const identities = snap.identities ?? [];
  const E = resMod.resolveEffectiveTerminalHost({ host: hostMod.sanitizeHost(raw), groupConfigs: GC, proxyProfiles: profiles });
  const p = protoMod.resolveEffectiveTerminalProtocol(E);
  const t = p.startsWith('plugin:') || ['serial', 'local', 'telnet', 'mosh', 'et', 'vnc', 'rdp'].includes(p) ? p : 'ssh';
  if (t !== 'ssh') return { refused: t };

  const chain = resMod.resolveTerminalChainHosts({ host: E, hosts, groupConfigs: GC, proxyProfiles: profiles });
  if (chain.length !== (E.hostChain?.hostIds?.length ?? 0)) return { refused: 'jumpHost' };

  // Target, then every hop, check by check (createTerminalSessionStarters).
  if (E.proxyProfileId && !E.proxyConfig) return { refused: 'proxyMissing' };
  if (proxyMod.findMissingProxyIdentityId(E.proxyConfig, identities)) return { refused: 'proxyIdentityMissing' };
  if (proxyMod.findIncompleteProxyIdentityId(E.proxyConfig, identities)) return { refused: 'proxyIdentityIncomplete' };
  if (chain.some((h: any) => h.proxyProfileId && !h.proxyConfig)) return { refused: 'proxyMissing' };
  if (chain.some((h: any) => proxyMod.findMissingProxyIdentityId(h.proxyConfig, identities))) return { refused: 'proxyIdentityMissing' };
  if (chain.some((h: any) => proxyMod.findIncompleteProxyIdentityId(h.proxyConfig, identities))) return { refused: 'proxyIdentityIncomplete' };

  // The first hop's own usable proxy, else the target's.
  let chosen: any;
  const first = chain[0];
  if (first && proxyMod.hasUsableProxyConfig(first.proxyConfig)) {
    if (proxyMod.hasUnreadableProxyCredential(first.proxyConfig, identities)) return { refused: 'proxyUnreadable' };
    chosen = first.proxyConfig;
  } else if (E.proxyConfig) {
    if (proxyMod.hasUnreadableProxyCredential(E.proxyConfig, identities)) return { refused: 'proxyUnreadable' };
    chosen = E.proxyConfig;
  }
  let proxy = null;
  if (chosen) {
    if (chosen.type === 'command') return { refused: 'proxyCommand' };
    if (!['http', 'socks5'].includes(chosen.type) || !proxyMod.isCompleteProxyConfig(chosen)) return { refused: 'proxyIncomplete' };
    const a = proxyMod.resolveProxyConfigAuth(chosen, identities);
    proxy = { type: a.type, host: String(a.host).trim(), port: Number(a.port), username: a.username ?? null, password: a.password || null };
  }
  return { hops: [...chain.map((h: any) => hopAuth(snap, h)), hopAuth(snap, E)], proxy };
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

const PLACEHOLDER = 'enc:v1:' + Buffer.concat([Buffer.from('v10'), Buffer.alloc(28, 7)]).toString('base64');
const U = undefined;
function maybe(r: R, o: any, k: string, choices: readonly unknown[]) {
  const v = r.pick(choices);
  if (v !== undefined) o[k] = v;
}

const HOST_IDS = ['h0', 'h1', 'h2', 'h3', 'h4', 'h5'];

function randomProxyConfig(r: R): any {
  const c: any = { type: r.pick(['socks5', 'socks5', 'http', 'http', 'command', 'ftp']) };
  // The desktop always writes both (ProxyConfig requires them).
  c.host = r.pick(['p.example', 'p.example', ' p.example ', '']);
  c.port = r.pick([1080, 3128, '8080', 0, 70000, 1.5]);
  if (c.type === 'command') maybe(r, c, 'command', ['nc %h %p', '  ', U]);
  if (r.chance(0.3)) {
    c.identityId = r.pick(['pi', 'pi', 'pj', 'missing', '']);
  } else {
    maybe(r, c, 'username', [U, 'pu', ' pu ', '', '  ']);
    maybe(r, c, 'password', [U, 'ppw', '', PLACEHOLDER]);
  }
  return c;
}

function randomProxy(r: R, o: any, group = false) {
  maybe(r, o, 'proxyProfileId', [U, U, U, 'px', 'py', 'gone', '']);
  // Group folding applies a config's keys in object order, so a group with
  // both would depend on key order. The desktop's editors never write both.
  if (group && 'proxyProfileId' in o) return;
  if (r.chance(0.25)) o.proxyConfig = randomProxyConfig(r);
}

function randomSnapshot(r: R): Snap {
  const identities = ['i1', 'pi', 'pj'].map((id) => {
    const i: any = { id, label: id };
    maybe(r, i, 'username', ['ops', 'pu', '', '  ', U]);
    maybe(r, i, 'password', ['ipw', '', PLACEHOLDER, U, null]);
    return i;
  });
  const keys = [{ id: 'k1', label: 'a', type: 'ED25519', privateKey: r.pick(['PEM-1', PLACEHOLDER]) }];
  const proxyProfiles = ['px', 'py'].map((id) => ({ id, label: id, config: randomProxyConfig(r) }));
  const groupConfigs = ['A', 'A/B'].map((path) => {
    const g: any = { path };
    randomProxy(r, g, true);
    if (r.chance(0.3)) g.hostChain = { hostIds: Array.from({ length: r.int(3) }, () => r.pick([...HOST_IDS, 'missing'])) };
    maybe(r, g, 'username', [U, 'gu']);
    maybe(r, g, 'password', [U, 'gpw']);
    maybe(r, g, 'port', [U, 2222]);
    return g;
  });
  const hosts = HOST_IDS.map((id) => {
    const h: any = { id, label: r.pick([id.toUpperCase(), '', '  ']), hostname: `${id}.example` };
    maybe(r, h, 'group', [U, '', 'A', 'A/B', 'Z']);
    maybe(r, h, 'protocol', [U, U, U, 'ssh', 'telnet', 'mosh', 'serial', '', null]);
    maybe(r, h, 'username', [U, 'u', '', 'root']);
    maybe(r, h, 'password', [U, 'pw', PLACEHOLDER]);
    maybe(r, h, 'identityId', [U, U, 'i1']);
    maybe(r, h, 'identityFileId', [U, U, 'k1']);
    maybe(r, h, 'port', [U, 22, 2200, 0]);
    maybe(r, h, 'authPolicyVersion', [U, 1]);
    randomProxy(r, h);
    maybe(r, h, 'directProxy', [U, U, U, true, false]);
    if (r.chance(0.45)) {
      h.hostChain = { hostIds: Array.from({ length: r.int(4) }, () => r.pick([...HOST_IDS.filter((x) => x !== id), 'missing'])) };
    }
    if (r.chance(0.2)) {
      h.keepaliveOverride = true;
      h.keepaliveInterval = r.pick([0, 15]);
    }
    return h;
  });
  const settings: any = {};
  maybe(r, settings, 'defaultProxyProfileId', [U, U, 'px', ' py ', 'gone', '']);
  if (r.chance(0.3)) settings.terminalSettings = { keepaliveInterval: 20, keepaliveCountMax: 5 };
  return { hosts, keys, identities, groupConfigs, proxyProfiles, settings };
}

const CASES = Number(process.env.YUTTY_ROUTE_CASES ?? 400);

test('proxies and jump hosts resolve as the desktop resolves them', () => {
  const seen = new Map<string, number>();
  const note = (k: string) => seen.set(k, (seen.get(k) ?? 0) + 1);
  for (let seed = 1; seed <= CASES; seed++) {
    const r = rng(seed);
    const snap = randomSnapshot(r);
    const ids = [...HOST_IDS, 'nope'];
    const got = yutty(ids.map((hostId) => ({ op: 'route', snapshot: snap, hostId })));
    ids.forEach((hostId, i) => {
      const want = desktop(snap, hostId);
      const ctx = `seed ${seed} host ${hostId}\n${JSON.stringify(snap)}`;
      assert.deepEqual(got[i], want, ctx);
      if (want.refused) {
        note(`refused:${want.refused}`);
      } else {
        note(`hops:${want.hops.length}`);
        note(want.proxy ? `proxy:${want.proxy.type}${want.hops.length > 1 ? ':via-chain' : ''}` : 'direct');
        if (want.proxy?.username) note('proxy:auth');
      }
    });
  }
  // The random vaults must actually reach every interesting branch.
  for (const k of [
    'refused:jumpHost', 'refused:proxyMissing', 'refused:proxyIdentityMissing', 'refused:proxyIdentityIncomplete',
    'refused:proxyUnreadable', 'refused:proxyIncomplete', 'refused:proxyCommand', 'refused:telnet',
    'hops:1', 'hops:2', 'hops:3', 'direct', 'proxy:socks5', 'proxy:http', 'proxy:socks5:via-chain', 'proxy:auth',
  ]) {
    assert.ok(seen.get(k), `never exercised ${k}: ${JSON.stringify(Object.fromEntries(seen))}`);
  }
});
