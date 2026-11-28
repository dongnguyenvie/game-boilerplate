# Multiplatform targets

Integration branch: `feat/multiplatform-base`. Feature PRs target this branch and
auto-merge into it; this branch merges into `main` once all targets work.

## Targets
- Web: `apps/web` (existing, Vite).
- Desktop: `apps/desktop`, Tauri 2 (Windows, macOS, Linux) wrapping the web build
  ([README](../../apps/desktop/README.md)).
- Mobile: `apps/mobile`, Capacitor (iOS, Android) wrapping the web build.

## Shared
- `packages/platform`: adapter interface (storage, input/haptics, lifecycle,
  IAP/ads stubs) with web, tauri and capacitor implementations; game code only
  talks to this interface.
- Renderers (`renderer-pixi`, `renderer-three`), `engine`, `sim-wasm`, `contract`
  stay shared; the Rust server (`apps/rust-api`) is unchanged.

## `@repo/platform`

Source of truth: `packages/platform/src/platform.ts`. Game code calls `detect()` and uses only the result:

| Member        | API                                                                | Web implementation                                                  |
| ------------- | ------------------------------------------------------------------ | ------------------------------------------------------------------- |
| `id`          | `'web'` or the adapter's id                                        | `'web'`                                                             |
| `storage`     | `get(key)` → `string \| null`, `set(key, value)`, `remove(key)`; async, never reject | `localStorage`; what it refuses is kept in memory for this run |
| `lifecycle`   | `isVisible()`, `onVisibilityChange(fn)`, `onPause(fn)`, `onResume(fn)`; each `on…` returns an unlisten function and reports changes only | `visibilitychange`; pause and resume also follow `pagehide` / `pageshow`, once per change |
| `haptics`     | `vibrate(ms \| pattern)`; a no-op where missing                    | `navigator.vibrate`                                                 |
| `device`      | `os` (`ios`, `android`, `windows`, `macos`, `linux`, `unknown`), `isMobile`, `isDesktop`, `isTouch`, `safeAreaInsets()` | `os` from the user agent; `isTouch` is `(pointer: coarse)`; insets read from `env(safe-area-inset-*)` |
| `orientation` | `lock('portrait' \| 'landscape')` → `boolean`, `unlock()`; best effort, never throw or reject | `screen.orientation`                       |
| `iap`         | `purchase(productId)`, `restore()`                                 | stub: `'unsupported'`                                               |
| `ads`         | `showInterstitial(placementId)`, `showRewarded(placementId)`       | stub: `'unsupported'`                                               |

IAP and ad calls resolve to `'completed' | 'cancelled' | 'failed' | 'unsupported'`. No member belongs in a hot loop.

### Adding a shell

An adapter is `{ id, isSupported(), create() }`; both methods are synchronous, so plugins are loaded inside the
async methods. `registerPlatform(adapter)` puts it ahead of the earlier ones; `detect()` returns the first supported
adapter's platform, else the web one, and the same object ever after. `createWebPlatform()`, `unsupportedIap` and
`unsupportedAds` are exported, so an adapter can spread the web platform and replace what differs:

```ts
registerPlatform({
  id: 'tauri', // or 'capacitor'
  isSupported: () => '__TAURI_INTERNALS__' in globalThis,
  create: () => ({ ...createWebPlatform(), id: 'tauri', storage: tauriStorage }),
});
```

Spreading copies `device` by reference. To change part of it, build a new object that keeps `isTouch` a getter.

The adapter lives in `apps/desktop` or `apps/mobile`; game code does not change. It must be registered **before the
game's first `detect()`** (a later `registerPlatform` throws). `apps/web` calls `detect()` only once it runs, so the
shell has two ways: import the adapter module ahead of the game's entry in its own bundle, or put a module script
ahead of the game's in the page. The registry sits on `globalThis`, so a separately bundled adapter reaches the same
one. Registration must not wait on a top-level `await`.

### The Capacitor app

`apps/mobile` takes the second way: `scripts/build-www.mjs` copies the `apps/web` build and puts its separately
bundled adapter ahead of the game's script. The adapter replaces `storage`, `lifecycle`, `haptics` and `orientation`,
hides the status bar and keeps the web `device`. The page is not cross-origin isolated there, so the engine runs
tier B ([README](../../apps/mobile/README.md)).

### What stays on the DOM

- No game code reads `platform.lifecycle` yet: `apps/web` uses `storage` and `device`. The adapters' lifecycle is
  in place for code that needs it (saving on pause, for one). The Tauri adapter also counts a window without focus
  as not visible, so code that pauses on it must not do so in an online match, where the server keeps running.
- `packages/engine` listens to `visibilitychange`, window `blur` and input events itself: it pauses the sim and
  releases the sticks in any web view. A shell whose pause signal differs needs an engine change first.
- CSS keeps using `env(safe-area-inset-*)`; `safeAreaInsets()` is for code that needs numbers.
- `apps/web` still reads the viewport (`innerWidth`, `devicePixelRatio`) for the canvas, listens to pointer and key
  events for the touch/keyboard switch, and uses the Fullscreen API. All three are the same in every web view.

## Rules
- CI workflows stay `workflow_dispatch` only; gates run locally.
- No owner domains, IPs, hosts or emails (`pnpm check:strip`).
- Performance budgets in `docs/performance.md` apply per target.
