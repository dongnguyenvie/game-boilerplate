// Test helper: runs a check script against a stub tree. The checks resolve their root from
// their own location, so each run copies the script into <tmp>/apps/rust-api/tools/<dir>/ and builds
// the fixture files around it; the real repo is never read or written.
import { spawnSync } from 'node:child_process';
import { copyFileSync, mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));

export function sandbox() {
  const root = mkdtempSync(join(tmpdir(), 'rb-check-'));
  const app = join(root, 'apps/rust-api');
  mkdirSync(app, { recursive: true });
  // The contract check imports `yaml` from apps/rust-api/node_modules.
  symlinkSync(resolve(here, '../node_modules'), join(app, 'node_modules'));
  return {
    root,
    app,
    // write('apps/rust-api/crates/x/Cargo.toml', text) relative to the stub repo root
    write(rel, text) {
      const p = join(root, rel);
      mkdirSync(dirname(p), { recursive: true });
      writeFileSync(p, text);
    },
    // run('check_enums', 'check-enums.mjs') -> { status, out }
    run(dir, file) {
      const to = join(app, 'tools', dir);
      mkdirSync(to, { recursive: true });
      copyFileSync(join(here, dir, file), join(to, file));
      const r = spawnSync('node', [join(to, file)], { cwd: root, encoding: 'utf8' });
      return { status: r.status, out: `${r.stdout}${r.stderr}` };
    },
    done: () => rmSync(root, { recursive: true, force: true }),
  };
}
