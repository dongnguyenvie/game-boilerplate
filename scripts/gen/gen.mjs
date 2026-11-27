#!/usr/bin/env node
// `pnpm gen <target> [...]`: runs `targets/<target>.mjs`, which exports `run(args)`.
import { readdirSync } from 'node:fs';

const targetsDir = new URL('./targets/', import.meta.url);
const [target, ...args] = process.argv.slice(2);
const targets = readdirSync(targetsDir)
  .filter((f) => f.endsWith('.mjs'))
  .map((f) => f.slice(0, -4));

if (!target || !targets.includes(target)) {
  console.error(`usage: pnpm gen <target> [...]\ntargets: ${targets.join(', ')}`);
  process.exit(1);
}

const { run } = await import(new URL(`${target}.mjs`, targetsDir).href);
try {
  run(args);
} catch (error) {
  console.error(`gen ${target}: ${error instanceof Error ? error.message : String(error)}`);
  process.exit(1);
}
