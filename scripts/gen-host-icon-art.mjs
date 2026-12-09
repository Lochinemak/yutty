#!/usr/bin/env node
// Writes app/src/main/java/xyz/n631023/yutty/ui/hosts/HostIconArt.kt from
// the upstream icon packages: brand marks from Simple Icons (CC0-1.0) and
// glyphs from Lucide (ISC). Usage:
//
//   node scripts/gen-host-icon-art.mjs <node_modules dir with simple-icons and lucide-react>
//
// Re-run after bumping either package; the output is checked in.
import { readFileSync, writeFileSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const modules = process.argv[2];
if (!modules) throw new Error('usage: gen-host-icon-art.mjs <node_modules>');
const here = dirname(fileURLToPath(import.meta.url));
const out = join(here, '../app/src/main/java/xyz/n631023/yutty/ui/hosts/HostIconArt.kt');

// OS id → Simple Icons slug. Ids without a mark here fall back in HostIcons.kt.
const LOGOS = {
  linux: 'linux', ubuntu: 'ubuntu', debian: 'debian', centos: 'centos', rocky: 'rockylinux', fedora: 'fedora',
  arch: 'archlinux', alpine: 'alpinelinux', opensuse: 'opensuse', redhat: 'redhat', almalinux: 'almalinux',
  kali: 'kalilinux', alinux: 'alibabacloud', macos: 'apple', freebsd: 'freebsd', cisco: 'cisco',
  juniper: 'junipernetworks', huawei: 'huawei', mikrotik: 'mikrotik', fortinet: 'fortinet', paloalto: 'paloaltonetworks',
};
const GLYPHS = [
  'server', 'terminal', 'database', 'cloud', 'router', 'shield', 'code', 'box', 'globe', 'cpu', 'hard-drive', 'network',
  'wifi', 'lock', 'key', 'monitor', 'container', 'activity', 'zap', 'server-cog',
];

// App chrome (tabs and the vault page), by Lucide name.
const UI = [
  'vault', 'square-terminal', 'settings', 'server', 'key-round', 'arrow-left-right', 'braces', 'fingerprint-pattern',
  'chevron-right',
];

const svgPath = (file) => {
  const svg = readFileSync(file, 'utf8');
  const paths = [...svg.matchAll(/<path d="([^"]+)"/g)].map((m) => m[1]);
  if (paths.length !== 1) throw new Error(`${file}: expected one path`);
  return paths[0];
};

// Rewrites a path with every number separated, so arc flags squeezed
// together by optimizers ("a1 1 0 011 1") parse the same everywhere.
const ARGS = { m: 2, l: 2, h: 1, v: 1, c: 6, s: 4, q: 4, t: 2, a: 7, z: 0 };
function canonical(d) {
  const out = [];
  let i = 0;
  let cmd = null;
  const num = () => {
    const m = /^[\s,]*([+-]?(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?)/.exec(d.slice(i));
    if (!m) throw new Error(`bad number at ${i} in ${d}`);
    i += m[0].length;
    return m[1];
  };
  const flag = () => {
    const m = /^[\s,]*([01])/.exec(d.slice(i));
    if (!m) throw new Error(`bad flag at ${i} in ${d}`);
    i += m[0].length;
    return m[1];
  };
  while (true) {
    const ws = /^[\s,]*/.exec(d.slice(i));
    i += ws[0].length;
    if (i >= d.length) break;
    if (/[a-zA-Z]/.test(d[i])) {
      cmd = d[i++];
      out.push(cmd);
      if (cmd.toLowerCase() === 'z') continue;
    } else if (!cmd || cmd.toLowerCase() === 'z') {
      throw new Error(`number without a command in ${d}`);
    } else {
      out.push(cmd.toLowerCase() === 'm' ? (cmd === 'm' ? 'l' : 'L') : cmd);
    }
    const k = cmd.toLowerCase();
    const args = [];
    for (let j = 0; j < ARGS[k]; j++) args.push(k === 'a' && (j === 3 || j === 4) ? flag() : num());
    out.push(args.join(' '));
  }
  return out.join('');
}

const n = (v) => Number(v);
function toPath([tag, a]) {
  switch (tag) {
    case 'path': return a.d;
    case 'line': return `M${a.x1} ${a.y1}L${a.x2} ${a.y2}`;
    case 'polyline':
    case 'polygon': {
      const p = a.points.trim().split(/[\s,]+/);
      let d = `M${p[0]} ${p[1]}`;
      for (let i = 2; i < p.length; i += 2) d += `L${p[i]} ${p[i + 1]}`;
      return tag === 'polygon' ? `${d}Z` : d;
    }
    case 'circle':
    case 'ellipse': {
      const rx = n(a.r ?? a.rx), ry = n(a.r ?? a.ry), cx = n(a.cx), cy = n(a.cy);
      return `M${cx - rx} ${cy}a${rx} ${ry} 0 1 0 ${2 * rx} 0a${rx} ${ry} 0 1 0 ${-2 * rx} 0`;
    }
    case 'rect': {
      const x = n(a.x ?? 0), y = n(a.y ?? 0), w = n(a.width), h = n(a.height);
      const rx = Math.min(n(a.rx ?? a.ry ?? 0), w / 2), ry = Math.min(n(a.ry ?? a.rx ?? 0), h / 2);
      if (!rx) return `M${x} ${y}h${w}v${h}h${-w}Z`;
      return `M${x + rx} ${y}h${w - 2 * rx}a${rx} ${ry} 0 0 1 ${rx} ${ry}v${h - 2 * ry}a${rx} ${ry} 0 0 1 ${-rx} ${ry}`
        + `h${-(w - 2 * rx)}a${rx} ${ry} 0 0 1 ${-rx} ${-ry}v${-(h - 2 * ry)}a${rx} ${ry} 0 0 1 ${rx} ${-ry}Z`;
    }
    default: throw new Error(`unsupported element ${tag}`);
  }
}

const siVersion = JSON.parse(readFileSync(join(modules, 'simple-icons/package.json'), 'utf8')).version;
const luVersion = JSON.parse(readFileSync(join(modules, 'lucide-react/package.json'), 'utf8')).version;

const logos = Object.entries(LOGOS).map(([id, slug]) => [id, canonical(svgPath(join(modules, 'simple-icons/icons', `${slug}.svg`)))]);
const glyphs = [];
const lucide = async (id) => {
  const mod = await import(pathToFileURL(join(modules, 'lucide-react/dist/esm/icons', `${id}.js`)).href);
  return [id, mod.__iconNode.map((node) => canonical(toPath(node)))];
};
for (const id of GLYPHS) glyphs.push(await lucide(id));
const ui = [];
for (const id of UI) ui.push(await lucide(id));
const list = (rows) => rows.map(([id, ds]) => `        ${q(id)} to listOf(\n${ds.map((d) => `            ${q(d)},`).join('\n')}\n        ),`).join('\n');

const q = (s) => JSON.stringify(s);
const kt = `// Generated by scripts/gen-host-icon-art.mjs; do not edit.
//
// Brand marks: Simple Icons ${siVersion} (https://simpleicons.org), CC0-1.0.
// The marks are trademarks of their owners and identify their products only.
// Glyphs: Lucide ${luVersion} (https://lucide.dev), ISC License,
// Copyright (c) Lucide Contributors; portions (c) Cole Bemis (Feather, MIT).
package xyz.n631023.yutty.ui.hosts

internal object HostIconArt {
    /** 24×24 filled paths, by OS id. */
    val logos: Map<String, String> = mapOf(
${logos.map(([id, d]) => `        ${q(id)} to ${q(d)},`).join('\n')}
    )

    /** 24×24 paths stroked 2 wide with round ends, by glyph id. */
    val glyphs: Map<String, List<String>> = mapOf(
${list(glyphs)}
    )

    /** App chrome icons, same drawing as [glyphs], by Lucide name. */
    val ui: Map<String, List<String>> = mapOf(
${list(ui)}
    )
}
`;
writeFileSync(out, kt);
console.log(`wrote ${out}`);
