// `pnpm gen renderer --keep 2d|3d [--dry-run] [--force]`: removes the other renderer.
// Every edit is computed and checked first, so a failed run leaves the tree untouched.
import { execFileSync, spawnSync } from 'node:child_process';
import { existsSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const ROOT = fileURLToPath(new URL('../../../', import.meta.url));
const USAGE = 'usage: pnpm gen renderer --keep 2d|3d [--dry-run] [--force]';

const RENDERERS = {
  '2d': { dir: 'packages/renderer-pixi', pkg: '@repo/renderer-pixi', load: 'load2d' },
  '3d': { dir: 'packages/renderer-three', pkg: '@repo/renderer-three', load: 'load3d' },
};

const WEB_PACKAGE = 'apps/web/package.json';
const WORKSPACE = 'pnpm-workspace.yaml';

/**
 * pnpm refuses a patch of a package no workspace uses, so a renderer's patches go with it. `block` is removed
 * from pnpm-workspace.yaml as written; the `patchedDependencies:` key stays for the other renderer's patch.
 */
const PATCHES = {
  '2d': [{ file: 'patches/pixi.js@8.23.0.patch', block: '  pixi.js@8.23.0: patches/pixi.js@8.23.0.patch\n' }],
  '3d': [{ file: 'patches/three@0.187.0.patch', block: '  three@0.187.0: patches/three@0.187.0.patch\n' }],
};

/** Files with `// gen:renderer-*` marker blocks. */
const MARKED = ['apps/web/src/app/renderer.ts'];

/** What replaces the `gen:renderer-select` block. */
const staticSelect = (kind) =>
  `export const loadRenderer: (search: string, touch: boolean) => Promise<RendererAdapter> = ${RENDERERS[kind].load};\n`;

/** Lines elsewhere that name one renderer. Each must still exist, as written. */
const REFS = {
  '2d': [{ file: 'eslint.config.mjs', line: "      'packages/renderer-pixi/src/**/*.ts'," }],
  '3d': [
    { file: 'eslint.config.mjs', line: "      'packages/renderer-three/src/**/*.ts'," },
    {
      file: 'apps/web/vite.config.ts',
      line: "  '/three/build/three.core.js': 'three-core',",
    },
  ],
};

function removeBlock(file, text, block) {
  const lf = text.replace(/\r\n/g, '\n');
  if (!lf.includes(block)) throw new Error(`${file}: expected the block ${JSON.stringify(block)} (update PATCHES)`);
  return lf.replace(block, '');
}

function parse(args) {
  const opts = { keep: '', dryRun: false, force: false };
  for (let i = 0; i < args.length; i++) {
    const arg = args[i];
    if (arg === '--keep') opts.keep = args[++i] ?? '';
    else if (arg.startsWith('--keep=')) opts.keep = arg.slice('--keep='.length);
    else if (arg === '--dry-run') opts.dryRun = true;
    else if (arg === '--force') opts.force = true;
    else throw new Error(`unknown argument "${arg}"\n${USAGE}`);
  }
  if (!Object.hasOwn(RENDERERS, opts.keep)) throw new Error(USAGE);
  return opts;
}

const read = (file) => readFileSync(`${ROOT}${file}`, 'utf8');

/** Drops `drop`'s blocks, unwraps `keep`'s, and swaps the select block for a static one. */
function editMarked(file, text, keep, drop) {
  const marker = /^\s*\/\/ gen:renderer-(2d|3d|select):(begin|end)\s*$/;
  const seen = new Set();
  let open = '';
  let out = '';
  // Keep each line's own ending, so a CRLF checkout stays CRLF.
  for (const line of text.split(/(?<=\n)/)) {
    const m = marker.exec(line);
    if (m) {
      const [, name, edge] = m;
      if (edge === 'begin' ? open !== '' : open !== name) throw new Error(`${file}: unbalanced gen:renderer-${name}`);
      open = edge === 'begin' ? name : '';
      if (edge === 'begin') {
        seen.add(name);
        if (name === 'select') out += staticSelect(keep);
      }
    } else if (open !== drop && open !== 'select') {
      out += line;
    }
  }
  if (open !== '') throw new Error(`${file}: gen:renderer-${open} has no end marker`);
  for (const name of [keep, drop, 'select']) {
    if (!seen.has(name)) throw new Error(`${file}: no gen:renderer-${name} block`);
  }
  // A dropped block can leave two blank lines behind.
  return out.replace(/(\r?\n)(?:\r?\n){2,}/g, '$1$1').replace(/(\r?\n)(?:\r?\n)+$/, '$1');
}

function removeDependency(text, pkg) {
  const json = JSON.parse(text);
  if (!json.dependencies?.[pkg]) throw new Error(`${WEB_PACKAGE}: no dependency "${pkg}"`);
  delete json.dependencies[pkg];
  return `${JSON.stringify(json, null, 2)}\n`;
}

function removeLine(file, text, line) {
  const lines = text.split(/(?<=\n)/);
  const at = lines.findIndex((l) => l.replace(/\r?\n$/, '') === line);
  if (at < 0) throw new Error(`${file}: expected the line ${JSON.stringify(line)} (update REFS in this script)`);
  lines.splice(at, 1);
  return lines.join('');
}

export function run(args) {
  const { keep, dryRun, force } = parse(args);
  const drop = keep === '2d' ? '3d' : '2d';
  const kept = RENDERERS[keep];
  const dropped = RENDERERS[drop];

  if (!existsSync(`${ROOT}${kept.dir}`)) {
    throw new Error(`cannot keep ${keep}: ${kept.dir} is gone (this repo is ${drop} only)`);
  }
  if (!existsSync(`${ROOT}${dropped.dir}`)) {
    console.log(`already ${keep} only`);
    return;
  }
  // A dry run writes nothing, so it does not need a clean tree.
  if (!force && !dryRun) {
    const dirty = execFileSync('git', ['status', '--porcelain'], { cwd: ROOT, encoding: 'utf8' });
    if (dirty.trim() !== '') throw new Error('the working tree is not clean; commit first or pass --force');
  }

  const edits = new Map();
  const edit = (file, change) => edits.set(file, change(edits.get(file) ?? read(file)));
  edit(WEB_PACKAGE, (text) => removeDependency(text, dropped.pkg));
  for (const file of MARKED) edit(file, (text) => editMarked(file, text, keep, drop));
  for (const { file, line } of REFS[drop]) edit(file, (text) => removeLine(file, text, line));
  const patches = PATCHES[drop];
  for (const { block } of patches) edit(WORKSPACE, (text) => removeBlock(WORKSPACE, text, block));

  const prefix = dryRun ? '[dry run] ' : '';
  console.log(`${prefix}delete ${dropped.dir}/`);
  for (const { file } of patches) console.log(`${prefix}delete ${file}`);
  for (const file of edits.keys()) console.log(`${prefix}edit ${file}`);
  console.log(`${prefix}pnpm install`);
  if (dryRun) return;

  rmSync(`${ROOT}${dropped.dir}`, { recursive: true, force: true });
  for (const { file } of patches) rmSync(`${ROOT}${file}`, { force: true });
  for (const [file, text] of edits) writeFileSync(`${ROOT}${file}`, text);
  // The lockfile has to lose the removed package, also where CI=1 would freeze it.
  const install = spawnSync('pnpm', ['install', '--no-frozen-lockfile'], {
    cwd: ROOT,
    stdio: 'inherit',
    shell: process.platform === 'win32',
  });
  if (install.status !== 0) throw new Error('pnpm install failed; the files are already edited, run it again by hand');
  console.log(`\n${keep} only. Now run: pnpm check && pnpm --filter web build`);
}
