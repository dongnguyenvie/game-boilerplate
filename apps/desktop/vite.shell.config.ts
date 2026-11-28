// The shell adapter's own bundle: dist/shell.js. scripts/build-frontend.mjs then copies the web app's
// build in around it. Dev does not use it; there vite.config.ts loads src/shell.ts as a module.
import { fileURLToPath } from 'node:url';
import { defineConfig } from 'vite';

export default defineConfig({
  build: {
    target: 'es2022',
    outDir: 'dist',
    emptyOutDir: true,
    lib: { entry: fileURLToPath(new URL('./src/shell.ts', import.meta.url)), formats: ['es'] },
    rollupOptions: { output: { entryFileNames: 'shell.js' } },
  },
});
