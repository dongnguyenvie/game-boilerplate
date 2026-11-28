#!/usr/bin/env node
// `pnpm --filter desktop build`: the frontend (scripts/build-frontend.mjs), then `tauri build`.
import { spawnSync } from 'node:child_process';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const app = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const node = (script) => spawnSync(process.execPath, [script], { cwd: app, stdio: 'inherit' });
const tauri = join(app, 'node_modules/.bin', process.platform === 'win32' ? 'tauri.cmd' : 'tauri');

node(join(app, 'scripts/build-frontend.mjs'));
const r = spawnSync(process.platform === 'win32' ? `"${tauri}"` : tauri, ['build'], {
  cwd: app,
  stdio: 'inherit',
  shell: process.platform === 'win32',
});
process.exit(r.status ?? 1);
