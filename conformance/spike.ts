// M0 spike: proves the desktop's own sync modules load standalone from a
// local Netcatty checkout, so they can serve as the conformance oracle.
//
//   NETCATTY_DIR=/path/to/Netcatty node --import <netcatty>/node_modules/tsx/dist/esm/index.mjs spike.ts
const dir = process.env.NETCATTY_DIR;
if (!dir) throw new Error('set NETCATTY_DIR');

const cs = await import(`${dir}/domain/convergentSync/index.ts`);
const enc = await import(`${dir}/infrastructure/services/EncryptionService.ts`);

console.log('convergentSync exports:', Object.keys(cs).length);

const payload = { hosts: [], keys: [], snippets: [], customGroups: [], syncedAt: 0 };
const file = await enc.encryptPayload(payload, 'correct horse', 'device-a', 'Yutty spike', '0.0.0');
console.log('meta keys:', Object.keys(file.meta).sort().join(','));
const back = await enc.decryptPayload(file, 'correct horse');
console.log('round trip ok:', JSON.stringify(back) === JSON.stringify(payload));
