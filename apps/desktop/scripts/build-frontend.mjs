// Builds what Tauri serves: apps/desktop/dist = the web app's production build, with the shell adapter's
// bundle added ahead of the game's script in index.html. The web build itself is not touched.
import { spawnSync } from 'node:child_process';
import { cpSync, readFileSync, readdirSync, statSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const app = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const web = resolve(app, '../web');
const dist = join(app, 'dist');

const bin = (name) => join(app, 'node_modules/.bin', process.platform === 'win32' ? `${name}.cmd` : name);
const run = (cmd, args) => {
  const r = spawnSync(cmd, args, { stdio: 'inherit', shell: cmd.endsWith('.cmd') });
  if (r.status !== 0) process.exit(r.status ?? 1);
};

run(bin('vite'), ['build', '--config', 'vite.shell.config.ts']); // → dist/shell.js
run(process.platform === 'win32' ? 'pnpm.cmd' : 'pnpm', ['--filter', 'web', 'build']);

// Around the shell's file: the vite build emptied dist/ first.
cpSync(join(web, 'dist'), dist, { recursive: true });

const index = join(dist, 'index.html');
const html = readFileSync(index, 'utf8');
const game = html.indexOf('<script type="module"');
if (game < 0) throw new Error(`${index}: no module script to put the shell ahead of`);
writeFileSync(index, `${html.slice(0, game)}<script type="module" src="/shell.js"></script>\n    ${html.slice(game)}`);

let bytes = 0;
for (const file of readdirSync(dist, { recursive: true })) {
  const size = statSync(join(dist, file)).size;
  bytes += size;
}
console.log(`desktop: frontend in apps/desktop/dist (${(bytes / 1024).toFixed(0)} KiB)`);
