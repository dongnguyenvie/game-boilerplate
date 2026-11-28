#!/usr/bin/env node
// check:user-data: every table of
// apps/rust-api/migrations that holds a member-reference column is listed in the user-data registry
// (crates/modules/users/src/domain/registry.rs), and every listed table exists. A registry entry
// names its table in a `table: "<name>"` field. Without the registry the check warns and passes.
import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const NAME = 'check:user-data';
const app = resolve(dirname(fileURLToPath(import.meta.url)), '../..');
const migrations = join(app, 'migrations');
const registry = join(app, 'crates/modules/users/src/domain/registry.rs');
const registryRel = relative(app, registry);

const createTable = /CREATE TABLE (?:IF NOT EXISTS )?(?:"?public"?\.)?"?(\w+)"?\s*\(([\s\S]*?)\n\);/gi;
const dropTable = /DROP TABLE (?:IF EXISTS )?(?:"?public"?\.)?"?(\w+)"?/gi;
const addColumn = /ALTER TABLE (?:ONLY )?(?:"?public"?\.)?"?(\w+)"? ADD COLUMN (?:IF NOT EXISTS )?"?(\w+)"?\s+UUID/gi;
const uuidColumn = /^\s*"?(\w+)"?\s+UUID\b/gim;
// A uuid column that points at a member: `user_id`, `owner_user_id`, `swiper_id`, ...
const memberColumn =
  /^(user_id|\w+_user_id|owner_id|(swiper|target|blocker|blocked|reporter|reported|viewer|candidate|inviter|invitee|caller|callee|sender|user_low|user_high)_id)$/;
const registryRow = /table:\s*"(\w+)"/g;

/** Every table the migrations leave in place, with its member-reference columns. */
function memberTables() {
  const tables = new Map();
  const files = readdirSync(migrations)
    .filter((f) => f.endsWith('.sql'))
    .sort();
  for (const f of files) {
    const sql = readFileSync(join(migrations, f), 'utf8');
    for (const [, table, body] of sql.matchAll(createTable)) {
      const cols = [...body.matchAll(uuidColumn)].map((c) => c[1]).filter((c) => memberColumn.test(c));
      tables.set(table, cols);
    }
    for (const [, table, col] of sql.matchAll(addColumn)) {
      if (tables.has(table) && memberColumn.test(col)) tables.get(table).push(col);
    }
    for (const [, table] of sql.matchAll(dropTable)) tables.delete(table);
  }
  return tables;
}

const tables = memberTables();
const holding = [...tables].filter(([, cols]) => cols.length > 0);

if (!existsSync(registry)) {
  console.error(
    `${NAME}: warning: no registry (${registryRel}): ${holding.length} table(s) hold member ids, nothing checked yet`,
  );
  console.log(`${NAME}: no registry`);
  process.exit(0);
}

const listed = new Set([...readFileSync(registry, 'utf8').matchAll(registryRow)].map((m) => m[1]));
const problems = [];
for (const [t, cols] of [...holding].sort(([a], [b]) => a.localeCompare(b))) {
  if (!listed.has(t)) problems.push(`table ${t} holds member ids (${cols.join(', ')}) but is not in ${registryRel}`);
}
for (const t of [...listed].sort()) {
  if (!tables.has(t)) problems.push(`registry lists ${t}, which is not a table of migrations/`);
}

if (problems.length) {
  for (const p of problems) console.error(`${NAME}: ${p}`);
  console.error(`${NAME}: ${problems.length} problem(s)`);
  process.exit(1);
}
console.log(`${NAME}: ${tables.size} table(s), ${listed.size} listed`);
