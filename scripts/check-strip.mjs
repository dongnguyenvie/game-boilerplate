#!/usr/bin/env node
/**
 * `pnpm check:strip`: leftovers of this template and its demo in a game forked from it.
 *
 * A fork tool for docs/new-project.md: it greps the tracked files (contents and paths) for the
 * term list in scripts/strip-terms.mjs and fails while any non-advisory hit is left. In the repo the
 * list describes, it fails by design, so it is not part of `pnpm check`.
 *
 *   pnpm check:strip                              # every group, whole repo
 *   pnpm check:strip apps/rust-api apps/web       # only hits under these paths
 *   pnpm check:strip --group bypass               # one group (repeatable)
 *   pnpm check:strip --all                        # print every hit, not the first 40 per group
 *
 * Exit 1 when a failing group has a hit that ALLOW does not cover, 2 on bad arguments.
 */
import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync, statSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { ALLOW, GROUPS } from './strip-terms.mjs';

const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const SHOWN_PER_GROUP = 40;
const MAX_FILE_BYTES = 2 * 1024 * 1024;

const argv = process.argv.slice(2);
const only = new Set();
const scopes = [];
let showAll = false;
for (let i = 0; i < argv.length; i += 1) {
  const arg = argv[i];
  if (arg === '--') continue;
  if (arg === '--all') showAll = true;
  else if (arg === '--group') only.add(argv[++i] ?? '');
  else if (arg.startsWith('-')) fail(`unknown option ${arg}`);
  else scopes.push(arg.replace(/^\.\//, '').replace(/\/+$/, ''));
}
const groupNames = GROUPS.map((g) => g.name);
for (const name of only) {
  if (!groupNames.includes(name)) fail(`unknown group "${name}" (groups: ${groupNames.join(', ')})`);
}

function fail(message) {
  process.stderr.write(`check:strip: ${message}\n`);
  process.exit(2);
}

/** `**` any depth, `*` within one path segment; a pattern without a glob also matches as a folder. */
function globToRegExp(glob) {
  let body = '';
  for (let i = 0; i < glob.length; i += 1) {
    if (glob.startsWith('**/', i)) {
      body += '(?:.*/)?';
      i += 2;
    } else if (glob.startsWith('**', i)) {
      body += '.*';
      i += 1;
    } else if (glob[i] === '*') body += '[^/]*';
    else body += glob[i].replace(/[.+?^${}()|[\]\\]/g, '\\$&');
  }
  return new RegExp(`^${body}${glob.includes('*') ? '' : '(?:/.*)?'}$`);
}

/** A word, or a camelCase / snake_case part of an identifier, matched ignoring case. */
function wordRegExp(source) {
  return `(?:(?<![A-Za-z0-9])|(?<=[a-z0-9])(?=[A-Z]))(?i:${source})(?![a-z0-9])`;
}

const allowed = ALLOW.map((a) => ({
  path: globToRegExp(a.path),
  line: a.line ? new RegExp(a.line) : null,
}));
const inScope = (path) => scopes.length === 0 || scopes.some((s) => path === s || path.startsWith(`${s}/`));
const isAllowed = (path, text) => allowed.some((a) => a.path.test(path) && (!a.line || a.line.test(text)));

function trackedFiles() {
  const out = execFileSync('git', ['ls-files', '-z'], {
    cwd: REPO_ROOT,
    encoding: 'utf8',
    maxBuffer: 64 * 1024 * 1024,
  });
  return out.split('\0').filter(Boolean);
}

/** Text of a tracked file, or null when it is gone, too large or binary. */
function readText(path) {
  const full = join(REPO_ROOT, path);
  if (!existsSync(full) || !statSync(full).isFile() || statSync(full).size > MAX_FILE_BYTES) return null;
  const buffer = readFileSync(full);
  if (buffer.subarray(0, 8000).includes(0)) return null;
  return buffer.toString('utf8');
}

const files = trackedFiles();
const textCache = new Map();
const results = [];
for (const group of GROUPS) {
  if (only.size && !only.has(group.name)) continue;
  const regex = new RegExp(group.patterns.map((p) => (group.words ? wordRegExp(p) : `(?:${p})`)).join('|'));
  const hits = [];
  let allowedCount = 0;
  for (const path of files) {
    if (!inScope(path)) continue;
    if (regex.test(path)) {
      if (isAllowed(path, path)) allowedCount += 1;
      else hits.push({ path, line: 0, text: '(file path)' });
    }
    if (!textCache.has(path)) textCache.set(path, readText(path));
    const text = textCache.get(path);
    if (text === null || !regex.test(text)) continue;
    text.split('\n').forEach((line, index) => {
      if (!regex.test(line)) return;
      if (isAllowed(path, line)) allowedCount += 1;
      else hits.push({ path, line: index + 1, text: line.trim().slice(0, 160) });
    });
  }
  results.push({ group, hits, allowedCount });
}

let failing = 0;
for (const { group, hits, allowedCount } of results) {
  const fileCount = new Set(hits.map((h) => h.path)).size;
  const kind = group.advisory ? 'review' : 'fail';
  const allowedNote = allowedCount ? `, ${allowedCount} allowed` : '';
  process.stdout.write(`\n[${group.name}] ${kind}: ${hits.length} hits in ${fileCount} files${allowedNote}\n`);
  const shown = showAll ? hits : hits.slice(0, SHOWN_PER_GROUP);
  for (const h of shown) process.stdout.write(`  ${h.path}${h.line ? `:${h.line}` : ''}  ${h.text}\n`);
  if (shown.length < hits.length) process.stdout.write(`  … ${hits.length - shown.length} more (--all)\n`);
  if (!group.advisory) failing += hits.length;
}

if (failing === 0) {
  process.stdout.write('\ncheck:strip: no leftovers in the failing groups.\n');
  process.exit(0);
}
process.stdout.write(
  `\ncheck:strip: ${failing} leftovers. Remove them, or add a reviewed hit to ALLOW in scripts/strip-terms.mjs.\n`,
);
process.exit(1);
