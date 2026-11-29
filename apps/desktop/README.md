# apps/desktop

A Tauri 2 shell (Windows, macOS, Linux) around the web client. The game is not rebuilt here: the window loads
the web app, plus one extra script that registers the Tauri adapter for `@repo/platform`
([docs/specs/multiplatform.md](../../docs/specs/multiplatform.md)). Game code does not change.

| Part          | Where                                  | What it does                                                                                                            |
| ------------- | -------------------------------------- | ----------------------------------------------------------------------------------------------------------------------- |
| Adapter       | `src/shell.ts`                         | `registerPlatform({ id: 'tauri', … })`: storage in the store plugin, lifecycle from the window's focus and close events |
| Dev page      | `vite.config.ts`                       | the web app's own dev server (its config, its HMR) with the adapter's script put ahead of the game's                    |
| Served build  | `scripts/build-frontend.mjs` → `dist/` | `apps/web/dist` plus `shell.js` (`vite.shell.config.ts`), the script added ahead of the game's                          |
| Shell process | `src-tauri/`                           | `tauri.conf.json`, `src/lib.rs` (window and store plugin), `capabilities/default.json`                                  |

- `dist/` and `src-tauri/target/` are build output and gitignored.
- `src-tauri` is a Cargo workspace of its own (its own `Cargo.lock`), so `apps/rust-api` keeps its dependency
  rules and lock file. Its `rust-toolchain.toml` pins the same Rust as `apps/rust-api`. `pnpm check` runs its fmt
  and clippy (`fmt-desktop`, `clippy-desktop`); `pnpm --filter desktop build` compiles it.
- The identifier is the placeholder `com.example.gameboilerplate`. Change it before signing or notarizing.

## Dev

```sh
nvm use                 # Node from .nvmrc, the pnpm the root pins
pnpm install
pnpm generate           # once per checkout: the render contract and the WASM sim
pnpm --filter desktop dev
```

`dev` starts the dev server on <http://127.0.0.1:1420> and `tauri dev` on top of it. It compiles the shell in
debug mode the first time (a few minutes), then opens the game window. The URL parameters of the web client
work the same: <http://127.0.0.1:1420/?renderer=2d>, `?renderer=3d`.

Without Tauri (a browser tab on that URL) the adapter is not supported and the game runs on the web platform,
which is handy for DevTools.

## Build

```sh
pnpm --filter desktop build
```

1. `vite build` with `vite.shell.config.ts` → `dist/shell.js` (the adapter's bundle).
2. `pnpm --filter web build` → `apps/web/dist`.
3. That build is copied into `dist/`, with `<script type="module" src="/shell.js">` added ahead of the game's
   script in `index.html`. `dist/` is the `frontendDist` of `tauri.conf.json`.
4. `tauri build` → `src-tauri/target/release/bundle/`:

| OS      | Output                                               |
| ------- | ---------------------------------------------------- |
| macOS   | `macos/Game.app`, `dmg/Game_x.y.z_aarch64.dmg`       |
| Windows | `nsis/Game_x.y.z_x64-setup.exe` (or `-arm64`)        |
| Linux   | `deb/`, `rpm/`, `appimage/Game_x.y.z_amd64.AppImage` |

A cross compile is not set up: each OS builds its own package.

The web client's URL parameters reach the packaged app as a `?…` argument: `open -a Game.app --args
"?renderer=2d"` (or `Game.app/Contents/MacOS/Game "?renderer=2d"`), `Game.exe "?renderer=2d"`,
`./game "?renderer=2d"`.

### macOS

Xcode Command Line Tools (`xcode-select --install`), Rust stable, Node and pnpm. A release `.app` is not
signed: it opens from Finder with a right-click → Open, or `xattr -dr com.apple.quarantine <path>.app` after
it was copied from another machine.

### Windows

1. Install [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-studio-build-tools/) with the
   **Desktop development with C++** workload (MSVC and the Windows SDK), and [WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/)
   (Windows 11 has it; the installer offers it otherwise).
2. Install Rust with `rustup` (`x86_64-pc-windows-msvc` is the default host) and Node; `nvm use`, then the
   steps under [Build](#build).
3. The output is `src-tauri/target\release\bundle\nsis\`. A debug build (`tauri build --debug`) needs nothing
   else; a release build signs only with a certificate you provide to the NSIS bundler.

### Linux

1. Install the webview and packaging dependencies (Debian/Ubuntu names; other distributions name them alike):

   ```sh
   sudo apt install libwebkit2gtk-4.1-dev build-essential curl wget file libxdo-dev \
     libssl-dev libayatana-appindicator3-dev librsvg2-dev patchelf
   ```

   (`libxdo-dev` is needed by the AppImage bundler; `patchelf` by the AppImage.)

2. Rust stable with `rustup`, Node, `nvm use`, then the steps under [Build](#build).
3. The output is under `src-tauri/target/release/bundle/`. AppImage needs a toolchain per target architecture
   (`x86_64` here; add `--target aarch64-unknown-linux-gnu` and the `librsvg2-dev` of that architecture for ARM).

## What differs from the browser

- **CSP**: `tauri.conf.json` allows scripts, styles, workers and images from the app only, and network calls to
  any `https:` / `wss:` host plus `localhost` and `127.0.0.1` over plain `http` / `ws`. A build that talks to a
  server over plain `http` elsewhere must add it to `connect-src`. `'unsafe-eval'` is there for PixiJS
  ([why](../../docs/decisions.md)).
- **Storage** is `platform.json` in the app's config directory (`store` plugin), one JSON file per key set.
  A write the store refuses is kept in memory for the run, like a browser that refuses site data.
- **Lifecycle**: the page is not visible while the window has no focus or is being closed, besides the
  webview's own visibility; the game pauses and resumes on those changes. The engine's own `blur` listener
  releases the sticks either way.
- **Tier B**: the page is served from the custom `tauri://` (or `http://tauri.localhost`) protocol, which is
  not cross-origin isolated, so the sim runs in a worker with `postMessage`, not `SharedArrayBuffer`.
- **Online play**: `VITE_API_URL` is baked into the web build. For a desktop build that talks to a server,
  set it in `apps/web/.env.production` (or the environment) before `pnpm --filter desktop build`, as for a
  web deploy.
