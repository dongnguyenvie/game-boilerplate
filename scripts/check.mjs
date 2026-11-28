#!/usr/bin/env node
// `pnpm check`: the fast gate (docs/worker-rules.md). Format, lint, clippy, types, structure and
// naming conventions; it runs no test, no bench and no build.
//
//   pnpm check                     every step
//   pnpm check --scope rust|web    the Rust steps or the TypeScript/repo steps only
//   pnpm check --only fmt,clippy   named steps only (names below)
//   pnpm check --list              the step names
//
// `contract-gen` writes @repo/contract's generated layout, so the tsc steps wait for it.
// The cargo steps run one after another (they share the target dir lock); the Node steps run at
// the same time beside them. Each failure is printed as one line `<step>  <file:line>  <message>`,
// then one summary line per step.
import { spawn } from 'node:child_process';
import { existsSync, readdirSync } from 'node:fs';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const rustDir = join(root, 'apps/rust-api');
// The Tauri shell: a Cargo workspace of its own (its own lock file and toolchain pin).
const desktopDir = join(root, 'apps/desktop/src-tauri');
const WASM = 'wasm32-unknown-unknown';
// Crate folders (under apps/rust-api/crates) whose crates are linted for wasm32 too (§3.3).
const WASM_GROUPS = ['sim/', 'bins/wasm'];

const bin = (name) => join(root, 'node_modules/.bin', process.platform === 'win32' ? `${name}.cmd` : name);
const rel = (p) => relative(root, p).split('\\').join('/');

function run(cmd, args, cwd = root) {
  return new Promise((done) => {
    // Only the `.cmd` shims of node_modules/.bin need a shell on Windows; a shell would also split an
    // executable path with a space (node under `Program Files`).
    const shell = cmd.endsWith('.cmd');
    const child = spawn(shell ? `"${cmd}"` : cmd, args, { cwd, shell, env: process.env });
    let out = '';
    child.stdout.on('data', (d) => (out += d));
    child.stderr.on('data', (d) => (out += d));
    child.on('error', (e) => done({ code: 127, out: `${cmd}: ${e.message}` }));
    child.on('close', (code) => done({ code: code ?? 1, out }));
  });
}

// ---- Parsers: tool output -> one line per failure -----------------------------------------------

const lines = (out) => out.split(/\r?\n/).filter((l) => l.trim());
const fallback = (out) => {
  const l = lines(out);
  return l.length ? l.slice(-15) : ['failed with no output'];
};

const parsers = {
  fmt: (out) => {
    const files = [...out.matchAll(/^Diff in (.+?):(\d+):/gm)].map(
      (m) => `${rel(m[1])}:${m[2]}  not formatted (cargo fmt --all)`,
    );
    return files.length ? [...new Set(files)] : fallback(out);
  },
  // `--message-format short`: `path:line:col: error: message`, the path relative to the workspace.
  clippy: (out, cwd = rustDir) => {
    const hits = lines(out)
      .filter((l) => /^[^\s].*:\d+:\d+: (error|warning)/.test(l))
      .map((l) => l.replace(/^(.+?):(\d+):\d+: /, (_, f, n) => `${rel(join(cwd, f))}:${n}  `));
    if (hits.length) return [...new Set(hits)];
    const errs = lines(out).filter((l) => /^error/.test(l));
    return errs.length ? errs : fallback(out);
  },
  // The rust-api tools print `<name>: <problem>` lines, then `<name>: N problem(s)`.
  tool: (out) => {
    const hits = lines(out).filter((l) => /^check:[\w-]+: /.test(l) && !/: \d+ problem\(s\)$|: warning: /.test(l));
    return hits.length ? hits : fallback(out);
  },
  structure: (out) => {
    const hits = lines(out).filter((l) => l.startsWith('  ✗ '));
    return hits.length ? hits.map((l) => l.slice(4)) : fallback(out);
  },
  lslint: (out) => {
    const hits = lines(out).filter((l) => !/^\d+ (error|file)/.test(l));
    return hits.length ? hits : fallback(out);
  },
  prettier: (out) => {
    const hits = lines(out)
      .filter((l) => /^\[(warn|error)\] /.test(l) && !/Code style issues|Forgot to run/.test(l))
      .map((l) => `${l.replace(/^\[(warn|error)\] /, '')}  not formatted (pnpm format)`);
    return hits.length ? hits : fallback(out);
  },
  eslint: (out) => {
    try {
      const hits = [];
      for (const f of JSON.parse(out.slice(out.indexOf('[')))) {
        for (const m of f.messages)
          hits.push(`${rel(f.filePath)}:${m.line ?? 0}  ${m.message} (${m.ruleId ?? 'parse'})`);
      }
      return hits.length ? hits : fallback(out);
    } catch {
      return fallback(out);
    }
  },
  contract: (out) => {
    const hits = lines(out).filter((l) => l.startsWith('check-contract: ') || /^error/.test(l));
    return hits.length ? hits : fallback(out);
  },
  // `--pretty false`: `file(line,col): error TSxxxx: message`.
  tsc: (out, cwd) => {
    const hits = lines(out)
      .filter((l) => /\(\d+,\d+\): error TS/.test(l))
      .map((l) => l.replace(/^(.+?)\((\d+),\d+\): error /, (_, f, n) => `${rel(join(cwd, f))}:${n}  `));
    return hits.length ? hits : fallback(out);
  },
};

// ---- Steps --------------------------------------------------------------------------------------

const cargoMeta = async () => {
  const r = await run('cargo', ['metadata', '--format-version', '1', '--no-deps', '--offline'], rustDir);
  if (r.code !== 0) return null;
  return JSON.parse(r.out.slice(r.out.indexOf('{')));
};

// TypeScript projects: every apps/* and packages/* with a tsconfig.json, and its e2e/ folder when that
// has one of its own (the Playwright suites, outside the package's tsconfig).
function tsPackages() {
  const out = [];
  for (const group of ['apps', 'packages']) {
    const dir = join(root, group);
    if (!existsSync(dir)) continue;
    for (const name of readdirSync(dir)) {
      if (existsSync(join(dir, name, 'tsconfig.json'))) out.push(join(dir, name));
      if (existsSync(join(dir, name, 'e2e/tsconfig.json'))) out.push(join(dir, name, 'e2e'));
    }
  }
  return out;
}

// The rust-api checks written in Node (package.json `check:*` there).
const RUST_TOOLS = ['migrations', 'schema-names', 'user-data'];

async function steps() {
  const meta = await cargoMeta();
  const wasmCrates = (meta?.packages ?? [])
    .filter((p) => {
      const at = rel(dirname(p.manifest_path)).replace(/^apps\/rust-api\/crates\//, '');
      return WASM_GROUPS.some((g) => (g.endsWith('/') ? at.startsWith(g) : at === g));
    })
    .filter((p) => !p.targets.some((t) => t.kind.includes('proc-macro')))
    .map((p) => p.name);

  const rust = [
    { name: 'fmt', parse: parsers.fmt, cmd: 'cargo', args: ['fmt', '--all', '--check'], cwd: rustDir },
    {
      name: 'clippy',
      parse: parsers.clippy,
      cmd: 'cargo',
      args: ['clippy', '--workspace', '--all-targets', '--message-format', 'short', '--', '-D', 'warnings'],
      cwd: rustDir,
    },
    // The game server with `/debug/*` compiled in (docs/debug.md); the workspace clippy above has no features.
    {
      name: 'clippy-agent-debug',
      parse: parsers.clippy,
      cmd: 'cargo',
      args: [
        'clippy',
        '-p',
        'rb_bin_game',
        '--all-targets',
        '--features',
        'rb_bin_game/agent-debug',
        '--message-format',
        'short',
        '--',
        '-D',
        'warnings',
      ],
      cwd: rustDir,
    },
  ];
  if (existsSync(join(desktopDir, 'Cargo.toml'))) {
    rust.push(
      { name: 'fmt-desktop', parse: parsers.fmt, cmd: 'cargo', args: ['fmt', '--all', '--check'], cwd: desktopDir },
      {
        name: 'clippy-desktop',
        parse: (out) => parsers.clippy(out, desktopDir),
        cmd: 'cargo',
        args: ['clippy', '--all-targets', '--message-format', 'short', '--', '-D', 'warnings'],
        cwd: desktopDir,
      },
    );
  }
  if (wasmCrates.length) {
    rust.push({
      name: 'clippy-wasm32',
      parse: parsers.clippy,
      cmd: 'cargo',
      args: [
        'clippy',
        '--target',
        WASM,
        ...wasmCrates.flatMap((c) => ['-p', c]),
        '--message-format',
        'short',
        '--',
        '-D',
        'warnings',
      ],
      cwd: rustDir,
    });
  }

  // First of the Node-side steps: every tsc step reads the layout it generates (and it fails when
  // the committed contract.fingerprint does not match the Rust contract).
  const contractGen = {
    name: 'contract-gen',
    scope: 'web',
    parse: parsers.contract,
    cmd: 'cargo',
    args: [
      'run',
      '-q',
      '--manifest-path',
      join(rustDir, 'Cargo.toml'),
      '-p',
      'rb_bin_contract_gen',
      '--',
      '--out-ts',
      join(root, 'packages/contract/src/gen'),
      '--fingerprint',
      join(rustDir, 'crates/sim/contract/contract.fingerprint'),
      '--check',
    ],
    // Run in the rust dir, so rust-toolchain.toml and .cargo/config.toml apply.
    cwd: rustDir,
  };

  const node = [
    contractGen,
    {
      name: 'structure',
      scope: 'rust',
      parse: parsers.structure,
      cmd: process.execPath,
      args: [join(rustDir, 'tools/check_structure/check-structure.mjs')],
      cwd: rustDir,
    },
    ...RUST_TOOLS.map((t) => ({
      name: `check:${t}`,
      scope: 'rust',
      parse: parsers.tool,
      cmd: process.execPath,
      args: [join(rustDir, `tools/check_${t.replace(/-/g, '_')}/check-${t}.mjs`)],
      cwd: rustDir,
    })),
    { name: 'ls-lint', scope: 'web', parse: parsers.lslint, cmd: bin('ls-lint'), args: [] },
    {
      name: 'prettier',
      scope: 'web',
      parse: parsers.prettier,
      cmd: bin('prettier'),
      args: ['--check', '--log-level', 'warn', '.'],
    },
    { name: 'eslint', scope: 'web', parse: parsers.eslint, cmd: bin('eslint'), args: ['--format', 'json', '.'] },
    ...tsPackages().map((dir) => ({
      name: `tsc ${rel(dir)}`,
      scope: 'web',
      parse: (out) => parsers.tsc(out, dir),
      cmd: bin('tsc'),
      args: ['--noEmit', '--pretty', 'false', '-p', 'tsconfig.json'],
      cwd: dir,
    })),
  ];
  return { rust: rust.map((s) => ({ ...s, scope: 'rust' })), node, metaOk: !!meta };
}

// ---- Main ---------------------------------------------------------------------------------------

const argv = process.argv.slice(2);
const flag = (n) => {
  const i = argv.indexOf(n);
  return i >= 0 ? argv[i + 1] : undefined;
};
const scope = flag('--scope');
const only = flag('--only')?.split(',');

const { rust, node, metaOk } = await steps();
const pick = (s) =>
  (!scope || s.scope === scope) && (!only || only.some((o) => s.name === o || s.name.startsWith(`${o} `)));
const rustSteps = rust.filter(pick);
const nodeSteps = node.filter(pick);

if (argv.includes('--list')) {
  for (const s of [...rust, ...node]) console.log(`${s.name}  (${s.scope})`);
  process.exit(0);
}

const results = [];
const exec = async (s) => {
  const t = Date.now();
  const r = await run(s.cmd, s.args, s.cwd);
  const res = { name: s.name, ok: r.code === 0, ms: Date.now() - t, fails: r.code === 0 ? [] : s.parse(r.out) };
  results.push(res);
  const mark = res.ok ? 'ok  ' : 'FAIL';
  console.log(`${mark} ${s.name} (${(res.ms / 1000).toFixed(1)}s)`);
  return res;
};

const t0 = Date.now();
if (!metaOk && (scope ?? 'rust') === 'rust') {
  results.push({
    name: 'cargo metadata',
    ok: false,
    ms: 0,
    fails: ['cargo metadata failed (run cargo fetch in apps/rust-api)'],
  });
}
// Settles when contract-gen is done (at once when it is not selected). A failure does not skip tsc.
const contractStep = nodeSteps.find((s) => s.name === 'contract-gen');
const generated = contractStep ? exec(contractStep) : Promise.resolve();
await Promise.all([
  (async () => {
    for (const s of rustSteps) await exec(s);
  })(),
  generated,
  ...nodeSteps
    .filter((s) => s !== contractStep)
    .map(async (s) => {
      if (s.name.startsWith('tsc ')) await generated;
      await exec(s);
    }),
]);

const failed = results.filter((r) => !r.ok);
if (failed.length) {
  console.log('');
  for (const r of failed) for (const f of r.fails) console.log(`${r.name}  ${f}`);
  console.log(`\npnpm check: ${failed.length} step(s) failed: ${failed.map((r) => r.name).join(', ')}`);
  process.exit(1);
}
console.log(`\npnpm check: ok, ${results.length} steps in ${((Date.now() - t0) / 1000).toFixed(1)}s`);
