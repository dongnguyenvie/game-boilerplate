// The built sim (packages/sim-wasm/pkg) under Node, for the hash check and the wasm timings.
import { existsSync, readFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

export const root = resolve(dirname(fileURLToPath(import.meta.url)), '../..');

export async function loadSim() {
  const pkg = join(root, 'packages/sim-wasm/pkg');
  if (!existsSync(join(pkg, 'sim.js'))) {
    throw new Error('packages/sim-wasm/pkg is missing: run pnpm --filter rust-api build:wasm');
  }
  const raw = await import(pathToFileURL(join(pkg, 'sim.js')).href);
  await raw.default({ module_or_path: readFileSync(join(pkg, 'sim_bg.wasm')) });
  return raw;
}
