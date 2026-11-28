#!/usr/bin/env node
// Structure check for apps/rust-api.
// Reads `cargo metadata` (no build, no network) and the module source folders, and fails on any
// crate edge, crate name or module layout the rules do not allow. Rules are data: add a row to
// EDGE_RULES / LAYER_RULES below and nothing else.
//
// Why a Node script and not a bin crate: no extra crate to compile before the gate, no
// dependency to pin, and the repo's other structure checks are Node too.
import { execFileSync } from 'node:child_process';
import { existsSync, readdirSync, readFileSync, statSync } from 'node:fs';
import { basename, dirname, join, relative, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '../..');

// ---- Rules as data ----------------------------------------------------------------------------

// Crate kinds, from the folder under crates/. `port` is a modules/<m>_port folder.
// Name prefix of the crate per kind (the workspace uses rb_mod_ for modules).
const KINDS = {
  bin: { group: 'bins', prefix: 'rb_bin_' },
  kernel: { group: 'kernel', prefix: 'rb_kernel_' },
  infra: { group: 'infra', prefix: 'rb_infra_' },
  module: { group: 'modules', prefix: 'rb_mod_' },
  port: { group: 'modules', prefix: 'rb_mod_' },
  app: { group: 'app', prefix: 'rb_app', single: true },
  // Game boilerplate groups (docs/web-game-boilerplate.md §3, §3.2).
  sim: { group: 'sim', prefix: 'rb_sim_' },
  game: { group: 'game', prefix: 'rb_game_' },
};

// from kind -> kinds it may depend on. Same rules for dev-dependencies, except that
// kernel/testkit may be a dev-dependency of anyone. `own-port` / `other-port` are about ports.
const EDGE_RULES = [
  { from: 'bin', to: ['app', 'kernel', 'infra'], why: 'bins/* depend on app, kernel and infra only' },
  {
    from: 'app',
    to: ['module', 'port', 'kernel', 'infra'],
    why: 'app wires modules, ports, infra and kernel',
  },
  {
    from: 'module',
    to: ['own-port', 'other-port', 'kernel', 'infra'],
    why: "a module depends on kernel/*, infra/* and other modules' *_port, never on another module, app or bins",
  },
  {
    from: 'port',
    to: ['kernel'],
    why: 'a *_port crate depends on kernel/* (and serde) only, never on a module or infra',
  },
  {
    from: 'infra',
    to: ['kernel', 'infra'],
    why: 'infra/* depends on kernel/* (and sibling infra components), never on modules/* or app',
  },
  { from: 'kernel', to: ['kernel'], why: 'kernel/* depends on kernel/* only' },
  { from: 'sim', to: ['sim'], why: 'sim/* depends on sim/* only: pure, no kernel, infra or game (§3, §3.2)' },
];
// The testkit boots components for tests: kernel and infra, never modules/app (cycle).
const TESTKIT = 'rb_kernel_testkit';
const TESTKIT_MAY_USE = ['kernel', 'infra'];
// kernel/platform holds Deps (one Arc<dyn Trait> per infra component) and the Module trait.
const PLATFORM = 'rb_kernel_platform';
const PLATFORM_MAY_USE = ['kernel', 'infra'];

// External crates a *_port may use besides kernel (DTOs and topics, no logic, no I/O).
const PORT_EXTERNAL_ALLOWED = ['serde', 'serde_json', 'uuid', 'chrono', 'utoipa'];

// ---- Game boilerplate rules (docs/web-game-boilerplate.md §3.2, §3.5, §16.4) -------------------
//
// Targets are written as 'sim' (any sim/* crate), 'game/<folder>' (one game crate) or an exact
// crate name. A game/* folder or a game bin without a row here fails: add its row.
const ASYNC = ['tokio', 'async-trait', 'futures', 'futures-util', 'async-std', 'smol'];
const JSON_CRATES = ['serde_json'];
const WEB = ['axum', 'sqlx', 'utoipa', 'utoipa-axum', 'hyper', 'tower', 'tower-http'];
// Infra the game server may reuse (§16.4); rb_infra_queue with the Redis driver only.
const GAME_SAFE_API = [
  'rb_kernel_core',
  'rb_infra_security',
  'rb_infra_observability',
  'rb_infra_cache',
  'rb_infra_storage',
  'rb_infra_queue',
];
const GAME_RULES = {
  ticket: { to: [], deny: [...ASYNC, ...JSON_CRATES, ...WEB], src: 'clockless' },
  room: { to: ['sim'], deny: [...ASYNC, ...JSON_CRATES, ...WEB, 'chrono'], src: 'clockless', noTokio: true },
  shard: { to: ['sim', 'game/room'], deny: [...ASYNC, ...JSON_CRATES, ...WEB], noTokio: true },
  net: { to: ['sim'], deny: [...JSON_CRATES, ...WEB], src: 'threadless' },
  host: {
    to: ['sim', 'game/room', 'game/shard', 'game/net', 'game/ticket'],
    deny: [...JSON_CRATES, ...WEB],
    src: 'threadless',
  },
  app: {
    to: ['sim', 'game/ticket', 'game/room', 'game/shard', 'game/net', 'game/host', ...GAME_SAFE_API],
    deny: WEB,
  },
};
// bins/<folder> of the game side: their own targets instead of the API bin rule.
const GAME_BINS = {
  game: { to: ['sim', 'game/*', ...GAME_SAFE_API], deny: WEB },
  wasm: { to: ['sim'], deny: [...ASYNC.filter((c) => c !== 'futures'), ...JSON_CRATES, ...WEB] },
  loadbot: { to: ['sim', 'game/ticket'], deny: [...JSON_CRATES, ...WEB] },
  contract_gen: { to: ['sim'], deny: [...ASYNC, ...JSON_CRATES, ...WEB] },
};
// An API module that may use a game crate (§3.2 last row).
const MODULE_GAME_EDGES = { matchmaking: ['game/ticket'] };
// External crates a sim/* crate may name (normal and build deps; dev-deps are free but never
// kernel/infra/game). A proc-macro crate (contract_derive) may also use the macro toolchain.
const SIM_EXTERNAL_ALLOWED = ['glam', 'libm', 'serde', 'postcard', 'rand_core', 'bitflags', 'ts-rs'];
const SIM_MACRO_ALLOWED = ['proc-macro2', 'quote', 'syn'];
// Everything `cargo tree -p <sim crate> --target wasm32-unknown-unknown -e normal` may list
// (transitive, §3.2 point 2). Grow it when a sim crate takes a new library, after review.
const SIM_TRANSITIVE_ALLOWED = [
  ...SIM_EXTERNAL_ALLOWED,
  ...SIM_MACRO_ALLOWED,
  'serde_core',
  'serde_derive',
  'unicode-ident',
  'ts-rs-macros',
  'thiserror',
  'thiserror-impl',
  // postcard 1.2 (server spec §5).
  'cobs',
];
// Source patterns per profile, checked on non-comment lines of src/ (clippy.toml of §8 covers sim
// and room too; this also covers ticket, net and host, which have none).
const SRC_RULES = {
  sim: [
    { re: /\bstd::thread\b|\bthread::spawn\b/, rule: 'sim/* starts no thread (§3.2)' },
    { re: /\b(Instant|SystemTime)::now\b/, rule: 'sim/* reads no wall clock: fixed dt (§3.2, ADR-0003)' },
    { re: /\b(HashMap|HashSet)\b/, rule: 'sim/* uses no HashMap/HashSet: BTreeMap or slot storage (§3.2, §8)' },
    { re: /\b(tokio|async\s+fn|\.await)\b/, rule: 'sim/* has no async (§3.2)' },
  ],
  clockless: [
    { re: /\bstd::thread\b|\bthread::(spawn|sleep)\b/, rule: 'this game crate starts no thread (§3.2)' },
    { re: /\b(Instant|SystemTime)::now\b/, rule: 'time is passed in, never read here (§3.2)' },
  ],
  threadless: [{ re: /\bthread::spawn\b/, rule: 'game/net and game/host run on tokio, no std::thread (§3.2)' }],
};

// Module src/ layout.
const MODULE_LAYERS = ['domain', 'app', 'infra', 'http'];
// layer -> import pattern it must not contain (checked on non-comment lines).
const LAYER_RULES = [
  {
    layer: 'domain',
    re: /\b(crate::(app|infra|http)\b|axum\b|sqlx\b|utoipa\b)/,
    rule: 'domain imports no layer and no I/O library',
  },
  {
    layer: 'app',
    re: /\b(crate::http\b|axum\b|utoipa\b|sqlx\b)/,
    rule: 'app never imports axum, utoipa, sqlx or http',
  },
  { layer: 'infra', re: /\bcrate::http\b/, rule: 'infra and http never import each other' },
  { layer: 'http', re: /\bcrate::infra\b/, rule: 'infra and http never import each other' },
];
const HTTP_SPECIAL_FILES = ['mod', 'routes', 'schemas'];
const SNAKE = /^[a-z][a-z0-9]*(_[a-z0-9]+)*$/;

// ---- Helpers ----------------------------------------------------------------------------------

const errors = [];
const fail = (crate, what, rule) => errors.push({ crate, what, rule });
// Paths are compared and printed with '/' on every OS: path.relative returns '\' on Windows.
const posixPath = (p) => p.split(sep).join('/');
const rel = (p) => posixPath(relative(root, p));

const meta = JSON.parse(
  execFileSync('cargo', ['metadata', '--format-version', '1', '--no-deps', '--offline'], {
    cwd: root,
    encoding: 'utf8',
    maxBuffer: 64 * 1024 * 1024,
  }),
);

function classify(pkg) {
  const parts = posixPath(relative(join(root, 'crates'), dirname(pkg.manifest_path))).split('/');
  const [group, folder] = parts;
  if (group === 'app' && parts.length === 1) return { kind: 'app', folder: 'app' };
  if (parts.length !== 2) return { kind: null, folder };
  const hit = Object.entries(KINDS).find(([kind, k]) => k.group === group && kind !== 'port' && kind !== 'app');
  if (!hit) return { kind: null, folder };
  const kind = hit[0] === 'module' && folder.endsWith('_port') ? 'port' : hit[0];
  return { kind, folder };
}

const crates = new Map(); // name -> { pkg, kind, folder, dir }
for (const pkg of meta.packages) {
  crates.set(pkg.name, { pkg, ...classify(pkg), dir: dirname(pkg.manifest_path) });
}

// ---- Rule: crate placement and naming --------------------------------------

for (const [name, c] of crates) {
  const where = rel(c.dir);
  if (!c.kind) {
    fail(name, where, 'a crate lives in crates/{bins,kernel,infra,modules,sim,game}/<name> or crates/app (§3)');
    continue;
  }
  if (c.kind === 'game' && !GAME_RULES[c.folder])
    fail(name, where, `unknown game crate: add a GAME_RULES row (${Object.keys(GAME_RULES).join(', ')})`);
  if (c.kind !== 'app' && !SNAKE.test(c.folder)) fail(name, where, 'crate folders are snake_case');
  const k = KINDS[c.kind];
  const want = k.single ? k.prefix : k.prefix + c.folder;
  if (name !== want) fail(name, where, `crate name must be ${want} (rb_<group>_<folder>)`);
  if (c.kind === 'port') {
    const owner = c.folder.slice(0, -'_port'.length);
    if (!crates.has(KINDS.module.prefix + owner))
      fail(name, where, `a *_port crate needs its module crates/modules/${owner}`);
  }
}

// ---- Rule: dependency edges ---------------------------------------------------------

function edgeTarget(from, to) {
  if (to.kind === 'port') {
    const owner = to.folder.slice(0, -'_port'.length);
    return from.kind === 'module' && from.folder === owner ? 'own-port' : 'other-port';
  }
  return to.kind;
}

// sim/* layers (§3.5): a sim crate depends on sim crates of a lower layer only; the base layer
// may use itself (contract uses contract_derive). A folder not listed is layer 1, like world.
const SIM_LAYERS = { math: 0, rng: 0, contract_derive: 0, contract: 0, world: 1, netcode: 2 };
const simLayer = (c) => SIM_LAYERS[c.folder] ?? 1;

// The game-side profile of a crate (sim/*, game/*, bins/{game,wasm,loadbot}), or null for the API.
function gameProfile(c) {
  if (c.kind === 'sim') return { label: 'sim/*', to: ['sim'], src: 'sim', noTokio: true };
  if (c.kind === 'game') return GAME_RULES[c.folder] && { label: `game/${c.folder}`, ...GAME_RULES[c.folder] };
  if (c.kind === 'bin' && GAME_BINS[c.folder]) return { label: `bins/${c.folder}`, ...GAME_BINS[c.folder] };
  return null;
}
const matches = (to, pattern) =>
  pattern === 'sim'
    ? to.kind === 'sim'
    : pattern === 'game/*'
      ? to.kind === 'game'
      : pattern.startsWith('game/')
        ? to.kind === 'game' && to.folder === pattern.slice(5)
        : to.pkg.name === pattern;
const isProcMacro = (c) => c.pkg.targets.some((t) => t.kind.includes('proc-macro'));

for (const [name, from] of crates) {
  if (!from.kind) continue;
  const profile = gameProfile(from);
  for (const dep of from.pkg.dependencies) {
    const to = crates.get(dep.name);
    const dev = dep.kind === 'dev';
    const tag = dev ? ' (dev)' : '';
    if (profile) {
      if (!to) {
        if (dev) continue;
        if (from.kind === 'sim') {
          const ok = [...SIM_EXTERNAL_ALLOWED, ...(isProcMacro(from) ? SIM_MACRO_ALLOWED : [])];
          if (!ok.includes(dep.name))
            fail(name, `depends on external crate ${dep.name}`, `sim/* allows ${ok.join(', ')} only (§3.2)`);
        } else if (profile.deny?.includes(dep.name)) {
          fail(name, `depends on ${dep.name}`, `${profile.label} must not use ${dep.name} (§3.2)`);
        }
        continue;
      }
      if (!to.kind) continue;
      if (dev && dep.name === TESTKIT && from.kind !== 'sim') continue;
      if (!profile.to.some((p) => matches(to, p))) {
        fail(
          name,
          `depends on ${dep.name}${tag}`,
          `${profile.label} may depend on ${profile.to.join(', ') || 'no workspace crate'} only (§3.2, §3.5)`,
        );
        continue;
      }
      if (from.kind === 'sim' && to.kind === 'sim') {
        const [a, b] = [simLayer(from), simLayer(to)];
        if (!(b < a || (a === 0 && b === 0)))
          fail(
            name,
            `depends on ${dep.name}${tag}`,
            'sim/* depends on lower layers only: math/rng/contract <- world <- netcode (§3.5)',
          );
      }
      continue;
    }
    if (to && (to.kind === 'sim' || to.kind === 'game')) {
      const extra = from.kind === 'module' ? (MODULE_GAME_EDGES[from.folder] ?? []) : [];
      if (!extra.some((p) => matches(to, p)))
        fail(
          name,
          `depends on ${dep.name}${tag}`,
          'the API never uses sim/* or game/*; only modules/matchmaking uses rb_game_ticket (§3.2)',
        );
      continue;
    }
    if (!to) {
      if (from.kind === 'port' && !dev && !PORT_EXTERNAL_ALLOWED.includes(dep.name)) {
        fail(
          name,
          `depends on external crate ${dep.name}`,
          `a *_port crate has DTOs only: allowed ${PORT_EXTERNAL_ALLOWED.join(', ')}`,
        );
      }
      continue;
    }
    if (!to.kind) continue;
    if (dep.name === TESTKIT) {
      if (!dev)
        fail(name, `depends on ${dep.name} in [dependencies]`, 'kernel/testkit is a [dev-dependencies] entry only');
      continue;
    }
    if (name === TESTKIT) {
      if (!TESTKIT_MAY_USE.includes(to.kind))
        fail(
          name,
          `depends on ${dep.name} (${to.kind})`,
          'testkit depends on kernel/* and infra/* only (a module or app would be a cycle)',
        );
      continue;
    }
    if (name === PLATFORM && !dev) {
      if (!PLATFORM_MAY_USE.includes(to.kind))
        fail(name, `depends on ${dep.name} (${to.kind})`, 'kernel/platform depends on kernel/* and infra/* only');
      continue;
    }
    if (to.kind === 'bin') {
      fail(name, `depends on ${dep.name}${tag}`, 'nothing depends on bins/*');
      continue;
    }
    if (to.kind === 'app' && from.kind !== 'bin') {
      fail(name, `depends on ${dep.name}${tag}`, 'only bins/* depend on app');
      continue;
    }
    const rule = EDGE_RULES.find((r) => r.from === from.kind);
    if (!rule.to.includes(edgeTarget(from, to))) {
      fail(name, `depends on ${dep.name}${tag}`, `${rule.why}`);
    }
  }
}

// ---- Rule: module folder layout -----------------------------------------------------

const list = (dir) => (existsSync(dir) ? readdirSync(dir) : []);
const isDir = (p) => existsSync(p) && statSync(p).isDirectory();
const stem = (f) => f.replace(/\.rs$/, '');

function rsFiles(dir) {
  const out = [];
  for (const f of list(dir)) {
    const p = join(dir, f);
    if (isDir(p)) out.push(...rsFiles(p));
    else if (f.endsWith('.rs')) out.push(p);
  }
  return out;
}

const code = (file) =>
  readFileSync(file, 'utf8')
    .split('\n')
    .map((l, i) => [i + 1, l])
    .filter(([, l]) => !l.trim().startsWith('//'));

for (const [name, c] of crates) {
  if (!c.kind) continue;
  const src = join(c.dir, 'src');
  for (const f of rsFiles(src)) {
    const base = stem(basename(f));
    if (!SNAKE.test(base)) fail(name, rel(f), 'files and modules are snake_case');
  }
  if (c.kind !== 'module') continue;

  if (!existsSync(join(src, 'lib.rs'))) fail(name, rel(join(src, 'lib.rs')), 'a module has src/lib.rs (the Module)');
  for (const entry of list(src)) {
    if (entry === 'lib.rs') continue;
    if (!MODULE_LAYERS.includes(stem(entry)))
      fail(name, `src/${entry}`, `module src/ holds lib.rs and ${MODULE_LAYERS.join(', ')} only`);
  }
  for (const layer of MODULE_LAYERS) {
    const dir = join(src, layer);
    const files = isDir(dir) ? rsFiles(dir) : existsSync(`${dir}.rs`) ? [`${dir}.rs`] : [];
    for (const f of files) {
      for (const [n, line] of code(f)) {
        for (const r of LAYER_RULES.filter((x) => x.layer === layer)) {
          if (r.re.test(line)) fail(name, `${rel(f)}:${n}  ${line.trim()}`, r.rule);
        }
      }
    }
  }
  // One operation per file in http/: at most one #[utoipa::path] per file, none in the shared files.
  const http = join(src, 'http');
  for (const f of isDir(http) ? rsFiles(http) : []) {
    const base = stem(basename(f));
    const n = code(f).filter(([, l]) => /#\[utoipa::path\b/.test(l)).length;
    if (n > 1) fail(name, `${rel(f)} has ${n} operations`, 'http/ has one file per operation');
    if (n > 0 && HTTP_SPECIAL_FILES.includes(base))
      fail(name, `${rel(f)} declares an operation`, 'routes.rs, schemas.rs and mod.rs hold no operation');
  }
  // app/ is flat: one use case per file.
  const app = join(src, 'app');
  for (const f of isDir(app) ? list(app) : []) {
    if (isDir(join(app, f))) fail(name, `src/app/${f}/`, 'app/ is a flat folder, one use case per file');
  }
}

// ---- Rule: SQL that sorts or filters past an index ---------------------------------

// A file that selects `col::text AS name` (or `col::text`, named `col`) and then sorts by the bare
// `name` sorts by that text output column, not the indexed column: Postgres resolves a bare
// ORDER BY / DISTINCT ON name to an output column first. And `col::text = ANY($1)` compares an
// expression that no index on `col` serves; bind a typed array (`col = ANY($1::uuid[])`).
const TEXT_OUTPUT = /\b(?:[a-z_]\w*\.)?([a-z_]\w*)::text(?:\s+AS\s+([a-z_]\w*))?(?=\s*(?:,|\bFROM\b|"|\\|$))/gi;
const SORT_LIST = /\bORDER\s+BY\s+([\s\S]*?)(?=\bLIMIT\b|\bOFFSET\b|\bFOR\b|\)|"|;|$)|\bDISTINCT\s+ON\s*\(([^)]*)\)/gi;
const TEXT_ANY = /\b[a-z_]\w*::text\s*(?:=|<>|!=)\s*(?:ANY|ALL)\s*\(/gi;

for (const [name, c] of crates) {
  if (!c.kind) continue;
  for (const f of rsFiles(join(c.dir, 'src'))) {
    const text = readFileSync(f, 'utf8')
      .split('\n')
      .map((l) => (l.trim().startsWith('//') ? '' : l))
      .join('\n');
    const lineOf = (i) => text.slice(0, i).split('\n').length;
    const outputs = new Set();
    for (const m of text.matchAll(TEXT_OUTPUT)) outputs.add((m[2] ?? m[1]).toLowerCase());
    for (const m of text.matchAll(SORT_LIST)) {
      for (const raw of (m[1] ?? m[2]).split(',')) {
        const item = raw
          .replace(/\\/g, ' ')
          .replace(/\b(ASC|DESC|NULLS\s+FIRST|NULLS\s+LAST)\b/gi, ' ')
          .trim();
        if (/^[a-z_]\w*$/i.test(item) && outputs.has(item.toLowerCase()))
          fail(
            name,
            `${rel(f)}:${lineOf(m.index)}  sorts by \`${item}\`, a ::text output column`,
            'qualify the sort column (`users.id`) so the sort uses its index',
          );
      }
    }
    for (const m of text.matchAll(TEXT_ANY))
      fail(
        name,
        `${rel(f)}:${lineOf(m.index)}  ${m[0]}`,
        'bind a typed array (`col = ANY($1::uuid[])`, rb_kernel_db::uuids) so the index serves it',
      );
  }
}

// ---- Rule: game-side sources (§3.2) -----------------------------------------------------------

for (const [name, c] of crates) {
  const profile = gameProfile(c);
  const rules = profile?.src ? SRC_RULES[profile.src] : null;
  if (!rules) continue;
  for (const f of rsFiles(join(c.dir, 'src'))) {
    for (const [n, line] of code(f)) {
      for (const r of rules) if (r.re.test(line)) fail(name, `${rel(f)}:${n}  ${line.trim()}`, r.rule);
    }
  }
}

// ---- Rule: sim state determinism (docs/specs/client.md §2.3) ----------------------------------

// Sim state has the same layout on wasm32 and 64-bit hosts, so no struct field is usize/isize.
const SIZED_STATE_CRATES = ['world', 'contract'];
const STRUCT_START = /^\s*(pub(\([a-z]+\))?\s+)?struct\s/;

for (const [name, c] of crates) {
  if (c.kind !== 'sim') continue;
  for (const f of rsFiles(join(c.dir, 'src'))) {
    let inStruct = false;
    let depth = 0;
    for (const [n, line] of code(f)) {
      const text = line.replace(/\/\/.*$/, '');
      if (c.folder === 'world' && /\bmul_add\b/.test(text))
        fail(name, `${rel(f)}:${n}  ${line.trim()}`, 'rb_sim_world uses no mul_add: explicit a*b+c (§8)');
      if (!SIZED_STATE_CRATES.includes(c.folder)) continue;
      if (!inStruct && STRUCT_START.test(text)) {
        inStruct = true;
        depth = 0;
      }
      if (!inStruct) continue;
      if (/\b(usize|isize)\b/.test(text))
        fail(name, `${rel(f)}:${n}  ${line.trim()}`, 'no usize/isize in sim state (wasm32 vs 64-bit, §8)');
      const opened = (text.match(/\{/g) ?? []).length;
      const closed = (text.match(/\}/g) ?? []).length;
      depth += opened - closed;
      // The block ends at its closing brace; a tuple or unit struct ends at `;` with no brace open.
      if (depth <= 0 && (closed > 0 || /;\s*$/.test(text))) inStruct = false;
    }
  }
}

// ---- Rule: transitive dependencies of the game side (§3.2 point 2) ----------------------------

// `cargo tree -p` resolves features as a build of that crate alone, so the API's features (queue
// postgres, ...) do not leak into the answer.
function tree(pkg, target) {
  const args = ['tree', '-p', pkg, '-e', 'normal', '--prefix', 'none', '--format', '{p}', '--offline'];
  if (target) args.push('--target', target);
  const out = execFileSync('cargo', args, { cwd: root, encoding: 'utf8', maxBuffer: 64 * 1024 * 1024 });
  return new Set(
    out
      .split('\n')
      .map((l) => l.trim().split(' ')[0])
      .filter(Boolean),
  );
}

for (const [name, c] of crates) {
  const profile = gameProfile(c);
  if (!profile) continue;
  if (c.kind === 'sim' && !isProcMacro(c)) {
    for (const dep of tree(name, 'wasm32-unknown-unknown')) {
      if (dep === name || crates.get(dep)?.kind === 'sim') continue;
      if (!SIM_TRANSITIVE_ALLOWED.includes(dep))
        fail(
          name,
          `pulls ${dep} on wasm32 (cargo tree)`,
          'sim/* transitive deps stay in SIM_TRANSITIVE_ALLOWED (§3.2)',
        );
    }
  }
  const all = tree(name);
  if (profile.noTokio && all.has('tokio'))
    fail(name, 'pulls tokio (cargo tree)', `${profile.label} has no tokio, even transitively (§3.2)`);
  for (const w of ['axum', 'sqlx', 'utoipa'])
    if (all.has(w)) fail(name, `pulls ${w} (cargo tree)`, `${profile.label} never pulls the web stack (§1.10, §16.4)`);
}

// ---- Report -----------------------------------------------------------------------------------

// One line per violation (`pnpm check` prints the lines after the `  ✗ ` marker).
if (errors.length) {
  console.error(`check:structure: ${errors.length} violation(s)`);
  for (const e of errors) console.error(`  ✗ ${e.crate}: ${e.what}  (rule: ${e.rule})`);
  process.exit(1);
}
console.log(`check:structure: ok (${crates.size} crates)`);
