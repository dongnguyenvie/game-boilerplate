#!/usr/bin/env node
// check:migrations on apps/rust-api/migrations, the sqlx migrations:
//
//   - every file is <YYYYMMDDHHMMSS>_<module>_<what>.sql (a real UTC time, lowercase words joined
//     by `_`), the baseline is <timestamp>_baseline.sql and sorts first; no folder, no sqlx
//     `.up.sql` / `.down.sql` pair and no goose marker (migrations run forward only);
//   - no two files share a timestamp (the sqlx version);
//   - a migration already on origin/main is not edited, renamed or deleted (git diff against
//     origin/main, or MIGRATIONS_BASE_REF such as upstream/main in a fork; skipped with a warning
//     when git or the ref is unavailable).
import { spawnSync } from 'node:child_process';
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { basename, dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const NAME = 'check:migrations';
const BASE_REF = process.env.MIGRATIONS_BASE_REF || 'origin/main';
const MIGRATIONS = 'apps/rust-api/migrations';
const FILE = /^(\d{14})_([a-z0-9]+(?:_[a-z0-9]+)*)\.sql$/;

const root = resolve(dirname(fileURLToPath(import.meta.url)), '../../../..');
const dir = join(root, MIGRATIONS);
const problems = [];
const fail = (msg) => problems.push(msg);
const warn = (msg) => console.error(`${NAME}: warning: ${msg}`);

/** A real date and time in UTC: the 14 digits round-trip through Date. */
function realStamp(s) {
  const [y, mo, d, h, mi, se] = [s.slice(0, 4), ...s.slice(4).match(/../g)].map(Number);
  const t = new Date(Date.UTC(y, mo - 1, d, h, mi, se));
  return (
    t.getUTCFullYear() === y &&
    t.getUTCMonth() === mo - 1 &&
    t.getUTCDate() === d &&
    t.getUTCHours() === h &&
    t.getUTCMinutes() === mi &&
    t.getUTCSeconds() === se
  );
}

let entries;
try {
  entries = readdirSync(dir);
} catch (e) {
  console.error(`${NAME}: ${e.message}`);
  process.exit(1);
}

const byStamp = new Map();
const names = [];
for (const e of entries) {
  if (e === '.gitkeep') continue;
  if (statSync(join(dir, e)).isDirectory()) {
    fail(`${e}: a folder, migrations are .sql files`);
    continue;
  }
  const m = e.match(FILE);
  if (!m || /\.(up|down)\.sql$/.test(e)) {
    fail(`${e}: name is not <YYYYMMDDHHMMSS>_<module>_<what>.sql in lowercase snake_case`);
    continue;
  }
  if (!realStamp(m[1])) fail(`${e}: ${m[1]} is not a date and time`);
  if (!m[2].includes('_') && m[2] !== 'baseline')
    fail(`${e}: name needs <module>_<what> (only the baseline is a single word)`);
  if (/^--\s*\+goose\b/m.test(readFileSync(join(dir, e), 'utf8')))
    fail(`${e}: a goose marker; sqlx runs the whole file forward (no Up / Down sections)`);
  byStamp.set(m[1], [...(byStamp.get(m[1]) ?? []), e]);
  names.push(e);
}
for (const [stamp, fs] of byStamp) {
  if (fs.length > 1) fail(`timestamp ${stamp} is used by ${fs.join(', ')}`);
}
names.sort();
const baselines = names.filter((n) => n.endsWith('_baseline.sql'));
if (baselines.length !== 1) fail(`expected one <timestamp>_baseline.sql, found ${baselines.length}`);
else if (names[0] !== baselines[0]) fail(`${names[0]} sorts before ${baselines[0]}: the baseline comes first`);

checkPublished();

if (problems.length) {
  for (const p of problems) console.error(`${NAME}: ${p}`);
  console.error(`${NAME}: ${problems.length} problem(s)`);
  process.exit(1);
}
console.log(`${NAME}: ${names.length} migration(s), unique timestamps, baseline first`);

function git(...args) {
  return spawnSync('git', ['-C', root, ...args], { encoding: 'utf8' });
}

/** Fails on a change to a migration file that already exists on the base ref. */
function checkPublished() {
  if (git('rev-parse', '--verify', '--quiet', BASE_REF).status !== 0) {
    warn(`${BASE_REF} not found: skipped the check for edited published migrations`);
    return;
  }
  const committed = git('diff', '--name-status', '--no-renames', `${BASE_REF}...HEAD`, '--', MIGRATIONS);
  if (committed.status !== 0) {
    warn(`git diff failed (${committed.stderr.trim()}): skipped the check for edited published migrations`);
    return;
  }
  // The working tree too: an edit not committed yet.
  const dirty = git('diff', '--name-status', '--no-renames', 'HEAD', '--', MIGRATIONS);
  for (const line of `${committed.stdout}\n${dirty.stdout ?? ''}`.split('\n')) {
    const [status, path] = line.trim().split('\t');
    if (!path || status === 'A') continue;
    if (git('cat-file', '-e', `${BASE_REF}:${path}`).status === 0)
      fail(`${basename(path)}: already on ${BASE_REF} and was changed (${status}); add a new migration instead`);
  }
}
