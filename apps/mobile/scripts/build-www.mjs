// Fills www/, the folder Capacitor copies into both native projects: the apps/web production build, unchanged but for
// one module script ahead of the game's, which registers the Capacitor platform (docs/specs/multiplatform.md).
//
//   MOBILE_QUERY='renderer=3d'      query string the game starts with (see apps/mobile/README.md)
//   VITE_API_URL=https://…          the API origin, read by the web build
import { execFileSync } from 'node:child_process';
import { cpSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { build } from 'vite';

const app = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const web = resolve(app, '../web');
const www = join(app, 'www');
const SHELL = 'capacitor-platform.js';

execFileSync('pnpm', ['--filter', 'web', 'build'], {
  cwd: app,
  stdio: 'inherit',
  shell: process.platform === 'win32',
});

rmSync(www, { recursive: true, force: true });
cpSync(join(web, 'dist'), www, { recursive: true });

await build({
  configFile: false,
  root: app,
  define: { __MOBILE_QUERY__: JSON.stringify((process.env.MOBILE_QUERY ?? '').replace(/^\?/, '')) },
  build: {
    target: 'es2022',
    outDir: www,
    emptyOutDir: false,
    modulePreload: false,
    lib: { entry: join(app, 'src/register.ts'), formats: ['es'], fileName: () => SHELL },
    // One file: the plugins' web fallbacks are dynamic imports.
    rollupOptions: { output: { inlineDynamicImports: true } },
  },
});

// Module scripts run in document order, so this one registers before the game's first detect().
const index = join(www, 'index.html');
const html = readFileSync(index, 'utf8');
const first = html.indexOf('<script type="module"');
if (first < 0) throw new Error('build-www: no module script in the web build');
writeFileSync(
  index,
  `${html.slice(0, first)}<script type="module" src="/${SHELL}"></script>\n    ${html.slice(first)}`,
);
