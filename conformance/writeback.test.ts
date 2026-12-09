// Write-back (M4) against the desktop's real sync runtime. The desktop's
// `syncConvergentProvidersUnlockedImpl` runs on a fake manager whose S3
// adapter reads and writes one in-memory object; Yutty's cycle is the CLI's
// `step` op in the same loop the app runs (SyncRepository.kt). The two are
// interleaved at random, including in the middle of each other's cycles.
//
// What must hold after both sides sync once more with nothing new:
//   * no write is lost: the final state contains every dot either side made;
//   * both sides hold the same state, and the desktop's vault equals it;
//   * every desktop cycle succeeded, and Yutty never needed the user.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { join } from 'node:path';

import { cs, enc, NETCATTY_DIR, RUST_DIR, buildYutty } from './lib/oracle.ts';

const rt = await import(`${NETCATTY_DIR}/infrastructure/services/cloudSync/convergentSyncRuntimeMethods.ts`);

buildYutty();
const CLI = join(RUST_DIR, 'target/debug/yutty-vault-cli');
const PW = 'shared master ✓';

function cli(req: object): any {
  const [a] = JSON.parse(execFileSync(CLI, ['crdt'], { input: JSON.stringify([req]), encoding: 'utf8', maxBuffer: 1 << 30 }));
  return a;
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
  return { next, pick: <T,>(xs: readonly T[]) => xs[Math.floor(next() * xs.length)] };
}

/** One S3 object. `etag` changes on every write, like S3's. */
class Store {
  text: string | null = null;
  etag = 0;
  ifMatch: boolean;
  puts = 0;
  constructor(ifMatch: boolean) { this.ifMatch = ifMatch; }
  put(text: string) { this.text = text; this.etag += 1; this.puts += 1; }
}

const EMPTY = {
  hosts: [], keys: [], identities: [], proxyProfiles: [], snippets: [], customGroups: [], snippetPackages: [],
  notes: [], noteGroups: [], portForwardingRules: [], groupConfigs: [],
};

const host = (id: string, label: string) => ({ id, label, hostname: `${id}.example.com`, port: 22, username: 'root', tags: [], os: 'linux' });

/** The desktop: its vault (what the UI edits) plus a fake CloudSyncManager. */
class Desktop {
  vault: any;
  replica: any;
  clock = 1_800_000_000_000;
  hooks: { afterDownload?: () => void; beforeUpload?: () => void } = {};
  failures: string[] = [];
  manager: any;

  constructor(store: Store, initial: any) {
    this.vault = { ...EMPTY, ...initial, syncedAt: this.clock };
    this.replica = cs.createConvergentSyncStateFromPayload(this.vault, 'desk-1', this.clock);
    const self = this;
    const adapter = {
      isAuthenticated: true, accountInfo: null, resourceId: null,
      signOut() {}, initializeSync: async () => null, deleteSync: async () => {}, getTokens: () => null,
      download: async () => {
        const text = store.text;
        const hook = self.hooks.afterDownload;
        self.hooks.afterDownload = undefined;
        hook?.();
        return text ? JSON.parse(text) : null;
      },
      upload: async (file: any) => {
        const hook = self.hooks.beforeUpload;
        self.hooks.beforeUpload = undefined;
        hook?.();
        store.put(JSON.stringify(file)); // the desktop never sends If-Match
        return 'resource';
      },
    };
    const baselines: Record<string, unknown> = {};
    this.manager = {
      masterPassword: PW,
      state: {
        securityState: 'UNLOCKED', syncState: 'IDLE',
        providers: {
          github: { provider: 'github', status: 'disconnected' }, google: { provider: 'google', status: 'disconnected' },
          onedrive: { provider: 'onedrive', status: 'disconnected' }, webdav: { provider: 'webdav', status: 'disconnected' },
          s3: { provider: 's3', status: 'connected' },
        },
        deviceId: 'desk-1', deviceName: 'Desk', syncStrategy: 'smartMerge',
        localVersion: 0, localUpdatedAt: 0, remoteVersion: 0, remoteUpdatedAt: 0,
        currentConflict: null, lastError: null, pendingLocalSync: false, convergentConflicts: [], syncHistory: [],
      },
      getConnectedAdapter: async () => adapter,
      loadConvergentReplica: async () => ({ schemaVersion: 2, state: self.replica, updatedAt: self.clock }),
      saveConvergentReplica: async (record: any) => { self.replica = record.state; },
      loadConvergentProviderBaseline: async (p: string) => baselines[p] ?? null,
      saveConvergentProviderBaseline: async (b: any) => { baselines[b.provider] = b; },
      commitRemoteInspection: async () => {},
      completeConvergentSyncDowngrade: () => {},
      updateProviderStatus(p: string, status: string, error?: string) {
        this.state.providers[p] = { ...this.state.providers[p], status, ...(error ? { error } : {}) };
      },
      emit: () => {}, notifyStateChange: () => {}, addSyncHistoryEntry: () => {},
      saveProviderConnection: async () => {}, saveSyncConfig: () => {}, exitBlockedState: () => {},
    };
  }

  async sync() {
    this.clock += 1000;
    const results: Map<string, any> = await rt.syncConvergentProvidersUnlockedImpl.call(this.manager, { ...this.vault, syncedAt: this.clock }, {
      now: () => this.clock,
      jitter: async () => {},
      applyPayload: async (payload: any, commit: () => Promise<void>) => { this.vault = payload; await commit(); },
    });
    const r = results.get('s3');
    if (!r?.success) this.failures.push(r?.error ?? 'no result');
  }

  edit(r: ReturnType<typeof rng>, n: number) {
    const hosts = [...this.vault.hosts];
    const pick = r.next();
    if (pick < 0.4 || hosts.length === 0) {
      hosts.push(host(`d${n}`, `desk ${n}`));
    } else if (pick < 0.85) {
      const i = Math.floor(r.next() * hosts.length);
      hosts[i] = { ...hosts[i], label: `desk edit ${n}` };
    } else {
      hosts.splice(Math.floor(r.next() * hosts.length), 1);
    }
    this.vault = { ...this.vault, hosts };
  }
}

/** Yutty: its replica state and the app's sync loop over the CLI. */
class Yutty {
  state: any = null;
  device = 'yutty-a1';
  now = 1_800_000_000_500;
  needsUser: string[] = [];

  constructor(private store: Store) {}

  /** Mirrors SyncRepository.writeBack: at most 3 uploads, verification by re-download. */
  sync(hooks: { afterDownload?: () => void; beforePut?: () => void } = {}) {
    let allowed: string | undefined;
    for (let round = 0; round < 6; round++) {
      const seenEtag = this.store.etag;
      const text = this.store.text;
      if (round === 0) hooks.afterDownload?.();
      this.now += 1000;
      const a = cli({ op: 'step', state: this.state, device: this.device, file: text, password: PW, now: this.now, allowedDeletions: allowed });
      if (a.error) throw new Error(`yutty step: ${a.error}`);
      this.state = a.ok.state;
      switch (a.ok.step) {
        case 'inSync': case 'noFile': case 'oldFormat': return a.ok.step;
        case 'confirm':
          // The harness plays the user and accepts; recorded so the test can assert it never happened.
          this.needsUser.push(a.ok.token);
          allowed = a.ok.token;
          continue;
        case 'upload':
          if (round === 0) hooks.beforePut?.();
          if (this.store.ifMatch && this.store.etag !== seenEtag) continue; // 412
          this.store.put(a.ok.file);
          continue;
      }
    }
    throw new Error('yutty did not converge in 6 rounds');
  }

  edit(r: ReturnType<typeof rng>, n: number) {
    const hosts = cs.materializeSyncPayloadFromConvergentState(cs.hydrateConvergentSyncState(JSON.stringify(this.state ?? stateJson(cs.createConvergentSyncState()))), { syncedAt: 0 }).hosts ?? [];
    const pick = r.next();
    let m: object;
    if (pick < 0.4 || hosts.length === 0) {
      m = { kind: 'entity-upsert', collection: 'hosts', entityId: `y${n}`, value: host(`y${n}`, `yutty ${n}`), position: hosts.length };
    } else if (pick < 0.85) {
      m = { kind: 'entity-field-set', collection: 'hosts', entityId: r.pick(hosts).id, field: 'label', value: `yutty edit ${n}` };
    } else {
      m = { kind: 'entity-delete', collection: 'hosts', entityId: r.pick(hosts).id };
    }
    this.now += 1;
    const a = cli({ op: 'apply', state: this.state, device: this.device, now: this.now, mutations: [m] });
    if (a.error) throw new Error(`yutty apply: ${a.error}`);
    this.state = a.ok;
  }
}

const stateJson = (s: unknown) => JSON.parse(cs.serializeConvergentSyncState(s));
const hydrate = (j: unknown) => cs.hydrateConvergentSyncState(JSON.stringify(j));
const vectorOf = (j: any) => hydrate(j).vector as Record<string, number>;

function dominates(a: Record<string, number>, b: Record<string, number>) {
  return Object.entries(b).every(([d, n]) => (a[d] ?? 0) >= n);
}

const CASES = Math.min(Number(process.env.YUTTY_WRITEBACK_CASES ?? 6), 40);
const STEPS = 14;

for (const ifMatch of [true, false]) {
  test(`desktop and Yutty converge with no lost writes (If-Match ${ifMatch ? 'honoured' : 'ignored'})`, { timeout: 30 * 60_000 }, async () => {
    for (let seed = 1; seed <= CASES; seed++) {
      const r = rng(seed * 7919 + (ifMatch ? 1 : 0));
      const store = new Store(ifMatch);
      const desk = new Desktop(store, { hosts: [host('d0', 'desk 0'), host('d00', 'desk 00')] });
      const yutty = new Yutty(store);
      await desk.sync();
      assert.equal(yutty.sync(), 'inSync');

      const seen: Record<string, number>[] = [];
      const note = () => {
        seen.push(desk.replica.vector);
        if (yutty.state) seen.push(vectorOf(yutty.state));
      };
      for (let k = 0; k < STEPS; k++) {
        const n = seed * 100 + k;
        const action = r.pick(['deskEdit', 'yuttyEdit', 'deskSync', 'yuttySync', 'yuttyInsideDesk', 'deskInsideYutty', 'yuttyInsideDeskUpload']);
        switch (action) {
          case 'deskEdit': desk.edit(r, n); break;
          case 'yuttyEdit': yutty.edit(r, n); break;
          case 'deskSync': await desk.sync(); break;
          case 'yuttySync': yutty.sync(); break;
          case 'yuttyInsideDesk':
            // Yutty syncs between the desktop's download and its upload.
            yutty.edit(r, n);
            desk.edit(r, n + 50);
            desk.hooks.afterDownload = () => { yutty.sync(); };
            await desk.sync();
            break;
          case 'yuttyInsideDeskUpload':
            yutty.edit(r, n);
            desk.edit(r, n + 50);
            desk.hooks.beforeUpload = () => { yutty.sync(); };
            await desk.sync();
            break;
          case 'deskInsideYutty': {
            // The desktop syncs between Yutty's download and its PUT.
            yutty.edit(r, n);
            desk.edit(r, n + 50);
            let pending: Promise<void> | undefined;
            yutty.sync({ beforePut: () => { pending = desk.sync(); } });
            await pending;
            break;
          }
        }
        note();
      }

      // Quiesce: nothing new, everyone syncs.
      yutty.sync();
      await desk.sync();
      yutty.sync();
      await desk.sync();
      note();

      const label = `seed ${seed}`;
      assert.deepEqual(desk.failures, [], `${label}: desktop cycles failed`);
      assert.deepEqual(yutty.needsUser, [], `${label}: Yutty asked to confirm deletions`);
      const final = vectorOf(yutty.state);
      for (const v of seen) assert.ok(dominates(final, v), `${label}: a write was lost: ${JSON.stringify(v)} ⊄ ${JSON.stringify(final)}`);
      assert.equal(cs.serializeConvergentSyncState(hydrate(yutty.state)), cs.serializeConvergentSyncState(desk.replica), `${label}: replicas differ`);
      const mine = cs.materializeSyncPayloadFromConvergentState(hydrate(yutty.state), { syncedAt: 0 });
      assert.ok(cs.cloudSyncPayloadsEqual(cs.stripConvergentSyncEnvelope(desk.vault), cs.stripConvergentSyncEnvelope(mine)), `${label}: the desktop's vault is not the merged state`);
      // The store holds it too, readable by the desktop's own decryptor.
      const file = JSON.parse(store.text!);
      const payload = await enc.decryptPayload(file, PW);
      assert.ok(dominates(cs.validateConvergentSyncPayload(file.meta, payload).vector, final), `${label}: store is behind`);
    }
  });
}

test('a restored Yutty replica stops instead of reusing its counters', async () => {
  const store = new Store(true);
  const desk = new Desktop(store, { hosts: [host('d0', 'desk 0')] });
  const yutty = new Yutty(store);
  await desk.sync();
  yutty.sync();
  const backup = yutty.state;
  const r = rng(5);
  yutty.edit(r, 1);
  yutty.sync();
  // Restore the older replica, same device ID, and write again.
  yutty.state = backup;
  yutty.edit(r, 2);
  assert.throws(() => yutty.sync(), /rolledBack/);
  await desk.sync();
  assert.deepEqual(desk.failures, []);
});
