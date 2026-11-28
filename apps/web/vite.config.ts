import { defineConfig } from 'vite';

// Cross-origin isolation, so SharedArrayBuffer works in dev and preview (tier A, spec §8).
const isolation = {
  'Cross-Origin-Opener-Policy': 'same-origin',
  'Cross-Origin-Embedder-Policy': 'require-corp',
};

/** Module path suffix → chunk name. `pnpm gen renderer --keep 2d` deletes three's line, which leaves
 *  an empty table. */
const VENDOR_CHUNKS: Record<string, string> = {
  // path suffix: chunk name
  '/three/build/three.core.js': 'three-core',
};

// `--mode noisolation` (pnpm dev:noisolation / preview:noisolation) serves without COOP/COEP, so the
// page has no SharedArrayBuffer and the engine picks tier B (spec §12.1).
export default defineConfig(({ mode }) => {
  const headers = mode === 'noisolation' ? {} : isolation;
  return {
    server: { headers },
    preview: { headers },
    worker: { format: 'es' },
    build: {
      target: 'es2022',
      // Splits a large renderer dependency out of its renderer's lazy chunk. Match single files only: a
      // broad vendor rule can pull shared helpers in and make one renderer load the other's chunk.
      rollupOptions: {
        output: {
          manualChunks: (id) => Object.entries(VENDOR_CHUNKS).find(([file]) => id.endsWith(file))?.[1],
        },
      },
    },
  };
});
