// Build-time variables of the web client (apps/web/.env.example).
interface ImportMetaEnv {
  /** Origin of bins/api, without `/v1`. Unset: `<page protocol>//<page host>:7001`. */
  readonly VITE_API_URL?: string;
  /** `1`: build the agent debug API (`window.__agent`, docs/debug.md) into a production build. Never on a
   *  deployed build: scripts/build-pages.sh refuses it. Dev builds always have it. */
  readonly VITE_AGENT_DEBUG?: string;
}
