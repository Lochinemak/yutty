// Encryption envelope interop: each side must decrypt what the other wrote.
import { test, before } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { buildYutty, enc, scratch, yutty } from './lib/oracle.ts';

before(buildYutty);

// Strings chosen to break naive encoders: astral plane, lone-ish CJK, quotes,
// control characters, a `__proto__` key and an integer-like key.
const tricky = {
  hosts: [
    { id: 'h-\u{1F600}', label: '宽字符 "quoted" \\ back', hostname: 'a.example', username: 'root', tags: ['\u0001', '～'], os: 'linux' },
  ],
  keys: [],
  snippets: [],
  customGroups: ['ops/\u{1F680}', 'ops/～'],
  settings: { '__proto__': { x: 1 }, '10': 'ten', nested: { empty: {}, list: [] } },
  syncedAt: 1733650000000,
};

for (const password of ['correct horse', 'pässwörd ✓ 密码 \u{1F511}']) {
  test(`desktop → yutty (${password.length} chars)`, async () => {
    const file = await enc.encryptPayload(JSON.parse(JSON.stringify(tricky)), password, 'desk', 'Desktop', '9.9.9');
    const dir = scratch();
    const path = join(dir, 'vault.json');
    writeFileSync(path, JSON.stringify(file, null, 2));
    const plain = yutty(['decrypt', path], password);
    assert.deepEqual(JSON.parse(plain), JSON.parse(JSON.stringify(tricky)));
  });

  test(`yutty → desktop (${password.length} chars)`, async () => {
    const dir = scratch();
    const plainPath = join(dir, 'plain.json');
    const out = join(dir, 'vault.json');
    writeFileSync(plainPath, JSON.stringify(tricky));
    yutty(['encrypt', plainPath, out, '--device-id', 'yutty-a', '--version', '4'], password);
    const file = JSON.parse(readFileSync(out, 'utf8'));
    assert.equal(file.meta.version, 4);
    assert.equal(file.meta.algorithm, 'AES-256-GCM');
    const back = await enc.decryptPayload(file, password);
    assert.deepEqual(back, JSON.parse(JSON.stringify(tricky)));
  });
}

test('wrong password fails on both sides', async () => {
  const file = await enc.encryptPayload({ hosts: [], keys: [], snippets: [], customGroups: [], syncedAt: 0 }, 'right', 'd', 'D', '1');
  const dir = scratch();
  const path = join(dir, 'v.json');
  writeFileSync(path, JSON.stringify(file));
  assert.throws(() => yutty(['decrypt', path], 'wrong'));
  await assert.rejects(enc.decryptPayload(file, 'wrong'));
});
