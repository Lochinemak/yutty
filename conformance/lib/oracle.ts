// Loads the desktop's sync modules from a local Netcatty checkout. They are
// executed as a black-box oracle; nothing from them is copied into Yutty.
import { execFileSync } from 'node:child_process';
import { mkdtempSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

export const NETCATTY_DIR = process.env.NETCATTY_DIR ?? '';
if (!NETCATTY_DIR) throw new Error('set NETCATTY_DIR to a Netcatty checkout');

export const cs = await import(`${NETCATTY_DIR}/domain/convergentSync/index.ts`);
export const enc = await import(`${NETCATTY_DIR}/infrastructure/services/EncryptionService.ts`);

const here = dirname(fileURLToPath(import.meta.url));
export const RUST_DIR = resolve(here, '../../rust');
const CLI = join(RUST_DIR, 'target/debug/yutty-vault-cli');

export const PASSWORD_ENV = 'YUTTY_CONFORMANCE_PW';

/** Runs the Yutty CLI with the master password passed through the environment. */
export function yutty(args: string[], password: string): string {
  return execFileSync(CLI, [...args, '--password-env', PASSWORD_ENV], {
    env: { ...process.env, [PASSWORD_ENV]: password },
    encoding: 'utf8',
    stdio: ['ignore', 'pipe', 'pipe'],
  });
}

export function buildYutty(): void {
  execFileSync('cargo', ['build', '-q', '-p', 'yutty-vault-cli'], { cwd: RUST_DIR, stdio: 'inherit' });
}

export function scratch(): string {
  return mkdtempSync(join(tmpdir(), 'yutty-conf-'));
}
