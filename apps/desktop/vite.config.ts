import { fileURLToPath } from 'node:url';
import { defineConfig, mergeConfig, type Plugin } from 'vite';
import webConfig from '../web/vite.config';

const shell = fileURLToPath(new URL('./src/shell.ts', import.meta.url));

/**
 * The adapter must be registered before the game's first `detect()` (docs/specs/multiplatform.md). The web
 * app's page cannot carry it, so the shell adds its own module script ahead of the game's. The registry
 * sits on `globalThis`, so the two bundles reach the same one.
 */
function injectShell(): Plugin {
  const tag = `<script type="module" src="/@fs/${shell.split('\\').join('/')}"></script>`;
  return {
    name: 'desktop:shell',
    transformIndexHtml(html) {
      return html.replace('<script type="module"', `${tag}\n    <script type="module"`);
    },
  };
}

// Dev serves the web app itself (its root, config and dev server) with the shell's script added, so
// HMR and the isolation headers are the web app's. `pnpm build` does not use this config: it serves
// the web app's own production build (scripts/build-frontend.mjs).
export default defineConfig((env) =>
  mergeConfig(webConfig(env), {
    root: fileURLToPath(new URL('../web', import.meta.url)),
    plugins: [injectShell()],
    server: { port: 1420, strictPort: true, host: '127.0.0.1' },
  }),
);
