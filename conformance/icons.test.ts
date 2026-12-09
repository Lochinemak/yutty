// Host icons (docs/protocol/host-icons.md) against the desktop's own
// functions: OS-name normalization, post-login detection, how a host's
// fields turn into a picture, and what the icon editor writes.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { join } from 'node:path';

import { NETCATTY_DIR, RUST_DIR, buildYutty } from './lib/oracle.ts';

const host = await import(`${NETCATTY_DIR}/domain/host.ts`);
const icon = await import(`${NETCATTY_DIR}/domain/hostIcon.ts`);
const detection = await import(`${NETCATTY_DIR}/components/terminal/runtime/terminalDistroDetection.ts`);

buildYutty();
const CLI = join(RUST_DIR, 'target/debug/yutty-vault-cli');
const CASES = Number(process.env.YUTTY_CONFORMANCE_CASES ?? 600);

function yutty(reqs: object[]): any[] {
  const out = execFileSync(CLI, ['crdt'], { input: JSON.stringify(reqs), encoding: 'utf8', maxBuffer: 1 << 30 });
  return JSON.parse(out).map((a: any) => {
    if (a.error) throw new Error(`yutty: ${a.error}`);
    return a.ok;
  });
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

const NAMES = [
  '', ' ', 'linux', 'Linux', 'GNU/Linux', 'ubuntu', 'Ubuntu 22.04', 'debian', 'raspbian', 'centos', 'rocky', 'fedora',
  'arch', 'archarm', 'manjaro', 'manjaro-arm', 'alpine', 'amzn', 'Amazon Linux', 'aws', 'opensuse-leap', 'sles', 'suse',
  'rhel', 'Red Hat', 'redhat', 'almalinux', 'ol', 'oracle', 'kali', 'alinux', 'aliyun', 'Alibaba Cloud Linux',
  'openeuler', 'Open Euler', 'nixos', 'gentoo', 'void', 'Darwin', 'darwin', 'macOS', 'Mac OS X', 'Darwin Kernel Version',
  'FreeBSD', 'freebsd', 'windows', 'Windows', 'win32', 'openssh_for_windows', 'OpenSSH_for_Windows_9.5',
  'openssh_for_windowsx', 'cisco', 'Cisco', 'juniper', 'h3c', 'hpe', 'ruijie', 'zyxel', 'Cisco IOS', 'plan9', 'архлинукс',
  ' ubuntu ', 'ARCH\tLINUX',
];

test('OS names normalize the same way', () => {
  const ys = yutty(NAMES.map((raw) => ({ op: 'normalizeOs', raw })));
  NAMES.forEach((raw, n) => assert.equal(ys[n], host.normalizeDistroId(raw), JSON.stringify(raw)));
});

const IDENTS = [
  'SSH-2.0-OpenSSH_9.6p1 Ubuntu-3ubuntu13', 'SSH-2.0-OpenSSH_for_Windows_8.1', 'SSH-2.0-OpenSSH_for_Windows',
  'SSH-2.0-openssh_for_windows_9.5', 'SSH-2.0-OpenSSH_for_WindowsX', 'SSH-2.0-dropbear_2022.83', 'SSH-2.0-Cisco-1.25',
  'SSH-1.99-Cisco-1.25', 'SSH-2.0-CiscoIOS_15', 'SSH-2.0-CISCO_WLC', 'SSH-2.0-cisco_wlc', 'SSH-2.0-HUAWEI-1.5',
  'SSH-2.0-huawei_x', 'SSH-2.0-VRP-3.3', 'SSH-2.0-H3C-1.0', 'SSH-2.0-Comware-7.1.064', 'SSH-2.0-3Com OS',
  'SSH-2.0-3ComOS', 'SSH-2.0-mpSSH_0.2.1', 'SSH-2.0-ROSSSH', 'SSH-2.0-rosssh', 'SSH-2.0-ROSSSHx', 'SSH-2.0-FortiSSH_2.5',
  'SSH-2.0-PaloAltoNetworks_0.2', 'SSH-2.0-Zyxel SSH server', 'SSH-2.0-ZyxelSSH', 'SSH-2.0-RGOS_SSH', 'SSH-2.0-RGOS_SSHD',
  'SSH-2.0-NetScreen', 'SSH-2.0-russh_0.66.1', 'SSH-2.0-TERM-SSHD', 'SSH-2.0-BHostSSH_1', 'SSH-2.0-JUNOS', '',
];
const PROBES: (string | null)[] = [
  null, '', 'NAME="Rocky Linux"\nID="rocky"\nID_LIKE="rhel centos fedora"\n', 'ID=nixos\r\nNAME=NixOS\r\n',
  'ID=ubuntu\n', 'ID="ol"\n', 'ID=opensuse-leap\n', 'ID=alinux\n', 'PRETTY_NAME="x"\nID=debian', 'ID=\n',
  'Darwin mac.local 23.1.0 Darwin Kernel Version 23.1.0', 'FreeBSD box 14.0-RELEASE', 'Linux pi 6.1.0 aarch64 GNU/Linux',
  'command not found', ' ID=arch', 'id=arch\n', 'ID="debian\rNAME=x', 'ID=dé\nID=fedora', 'Linux_x', 'linux',
];

/** The desktop's detection, run with a fake backend. */
async function desktopDetect(ident: string, probe: string | null, h: any): Promise<{ os: string | null; probed: boolean }> {
  let os: string | null = null;
  let probed = false;
  const ctx: any = {
    host: { id: 'h', ...h },
    terminalBackend: {
      getSessionRemoteInfo: async () => ({ remoteSshVersion: ident }),
      getSessionDistroInfo: async () => {
        probed = true;
        return probe === null ? { success: false } : { success: true, stdout: probe };
      },
    },
    onOsDetected: (_: string, d: string) => { os = host.normalizeDistroId(d) || d; },
  };
  const token = detection.registerConnectionToken('s');
  await detection.runDistroDetection(ctx, 's', token);
  return { os, probed };
}

test('detection after login finds the same OS and probes the same servers', async () => {
  const hosts = [{}, { distro: 'debian' }, { distro: 'huawei' }, { deviceType: 'network' }];
  const cases: { ident: string; probe: string | null; h: any }[] = [];
  for (const ident of IDENTS) for (const probe of PROBES) for (const h of hosts) cases.push({ ident, probe, h });
  const skips = yutty(hosts.map((h) => ({ op: 'hostIcon', host: h }))).map((a) => a.skipProbe);
  const ys = yutty(cases.map(({ ident, probe, h }) => ({
    op: 'detectOs', ident, probeOutput: probe, skipProbe: skips[hosts.indexOf(h)],
  })));
  for (const [n, c] of cases.entries()) {
    const d = await desktopDetect(c.ident, c.probe, c.h);
    assert.deepEqual(ys[n], d, JSON.stringify(c));
  }
});

const pool = {
  distro: [undefined, '', 'ubuntu', 'Ubuntu', 'rhel', 'huawei', 'nonsense'],
  distroMode: [undefined, 'auto', 'manual', 'other'],
  manualDistro: [undefined, '', 'alpine', 'macos', 'cisco', 'bogus'],
  iconMode: [undefined, 'auto', 'custom', 'weird'],
  iconId: [undefined, 'server', 'database', 'server-cog', 'rocket', ''],
  iconColorMode: [undefined, 'auto', 'manual', 'x'],
  iconColor: [undefined, 'blue', 'teal', 'zinc', 'gold', ''],
  iconColorCustom: [undefined, '#00ff88', '#ABCDEF', '#abc', 'red', ''],
};

function randomHost(r: ReturnType<typeof rng>) {
  const h: any = { id: 'h1', label: 'h', hostname: '10.0.0.1', port: 22, username: 'u', tags: [], os: 'linux' };
  for (const [k, vs] of Object.entries(pool)) {
    const v = r.pick(vs as unknown[]);
    if (v !== undefined) h[k] = v;
  }
  return h;
}

/** The desktop's picture for a host, in the CLI's shape. */
function desktopIcon(h: any) {
  const custom = icon.resolveHostIconAppearance(h);
  const color = icon.resolveHostIconColorAppearance(h);
  const manualColor = color ? (color.colorId ?? color.colorHex) : null;
  return {
    os: host.getEffectiveHostDistro(h),
    glyph: custom ? custom.iconId : null,
    color: manualColor,
    customColor: !!color && !color.colorId,
  };
}

test('a host\'s fields mean the same picture', () => {
  const r = rng(0x1c0);
  const hs = Array.from({ length: CASES }, () => randomHost(r));
  const ys = yutty(hs.map((h) => ({ op: 'hostIcon', host: h })));
  hs.forEach((h, n) => {
    const { manual: _m, skipProbe: _s, ...y } = ys[n];
    assert.deepEqual(y, desktopIcon(h), JSON.stringify(h));
  });
});

test('what Yutty\'s icon editor writes is what the desktop would keep and show', () => {
  const r = rng(0xed1c);
  const sources = ['auto', 'os:ubuntu', 'os:alpine', 'os:cisco', 'os:freebsd', 'glyph:server', 'glyph:database', 'glyph:zap'];
  const colors = ['auto', 'palette:blue', 'palette:teal', 'palette:zinc', 'custom:#00FF88', 'custom:#123abc'];
  const edits = Array.from({ length: CASES }, () => {
    const h = randomHost(r);
    return { h, iconSource: r.pick(sources), iconColor: r.pick(colors) };
  });
  const after = yutty(edits.map(({ h, iconSource, iconColor }) => ({
    op: 'hostEdit',
    snapshot: { hosts: [h], keys: [], identities: [] },
    input: { id: 'h1', label: h.label, hostname: h.hostname, port: 22, username: h.username, iconSource, iconColor },
    now: 10,
  })));
  after.forEach((snap: any, n: number) => {
    const { iconSource, iconColor } = edits[n];
    const saved = snap.hosts[0];
    const where = `${JSON.stringify(edits[n])}\n${JSON.stringify(saved)}`;
    const fields = ['iconMode', 'iconId', 'iconColorMode', 'iconColor', 'iconColorCustom'];
    // The desktop's sanitizer leaves the icon fields as Yutty wrote them.
    const pick = (o: any) => Object.fromEntries(fields.filter((f) => o[f] !== undefined).map((f) => [f, o[f]]));
    assert.deepEqual(pick(icon.sanitizeHostIconFields(saved)), pick(saved), where);
    // And shows what the user chose.
    const d = desktopIcon(saved);
    const [kind, id] = iconSource.split(':');
    if (kind === 'glyph') assert.equal(d.glyph, id, where);
    else assert.equal(d.glyph, null, where);
    if (kind === 'os') assert.equal(d.os, id, where);
    if (kind === 'auto') assert.equal(d.os, host.normalizeDistroId(saved.distro), where);
    const [ckind, cval] = iconColor.split(':');
    if (ckind === 'auto') assert.equal(d.color, null, where);
    if (ckind === 'palette') assert.equal(d.color, cval, where);
    if (ckind === 'custom') assert.equal(d.color, cval.toLowerCase(), where);
  });
});
