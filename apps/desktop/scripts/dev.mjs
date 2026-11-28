#!/usr/bin/env node
// `pnpm --filter desktop dev`: the dev server (vite.config.ts: the web app plus the shell's script) and
// `tauri dev` on top of it.
import { spawn } from 'node:child_process';
import { createConnection } from 'node:net';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const app = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const PORT = 1420;
const bin = (name) => join(app, 'node_modules/.bin', process.platform === 'win32' ? `${name}.cmd` : name);

/** `.cmd` shims need a shell; see scripts/check.mjs. */
const start = (cmd, args) => {
  const shell = cmd.endsWith('.cmd');
  return spawn(shell ? `"${cmd}"` : cmd, args, { cwd: app, shell, stdio: 'inherit' });
};
const whenServing = () =>
  new Promise((done) => {
    const tryOnce = () => {
      const socket = createConnection(PORT, '127.0.0.1');
      socket.on('connect', () => (socket.end(), done()));
      socket.on('error', () => setTimeout(tryOnce, 200));
    };
    tryOnce();
  });

const server = start(bin('vite'), []);
server.on('exit', (code) => process.exit(code ?? 1));
await whenServing();
const tauri = start(bin('tauri'), ['dev']);
// The window closing ends `tauri dev`; the server ends with it.
tauri.on('exit', (code) => (server.kill(), process.exit(code ?? 1)));
