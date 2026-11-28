# apps/mobile

The iOS and Android apps: [Capacitor 8](https://capacitorjs.com/docs) around the `apps/web` production build. The game
code is the web one. This package adds the Capacitor adapter of `@repo/platform`
([spec](../../docs/specs/multiplatform.md)).

| Path                        | Contents                                                              |
| --------------------------- | --------------------------------------------------------------------- |
| `src/capacitor-platform.ts` | the adapter (table below)                                             |
| `src/register.ts`           | registers it; bundled on its own as `www/capacitor-platform.js`       |
| `scripts/build-www.mjs`     | web build → `www/`, plus the adapter's `<script>` ahead of the game's |
| `capacitor.config.ts`       | app id, name, `webDir`                                                |
| `ios/`, `android/`          | the native projects, committed; edit them like any app project        |

| `platform` member | In the app                                                                 |
| ----------------- | -------------------------------------------------------------------------- |
| `storage`         | Preferences plugin (`UserDefaults`, `SharedPreferences`)                   |
| `lifecycle`       | App plugin `pause` / `resume`, combined with the page's visibility signals |
| `haptics`         | Haptics plugin; patterns are timed in the adapter                          |
| `orientation`     | ScreenOrientation plugin                                                   |
| `device`          | the web one (pointer media query, `env(safe-area-inset-*)`)                |
| `iap`, `ads`      | the stubs (`'unsupported'`)                                                |

The adapter hides the status bar when the game first asks for the platform. Touch controls are the web client's own
(twin sticks in `apps/web/src/features/controls`, on when `platform.device.isTouch`).

## Needs

- Everything the web build needs ([Quick start](../../README.md#quick-start)), including `pnpm generate`.
- iOS: macOS, Xcode 26 or later and an iOS Simulator runtime (`xcodebuild -downloadPlatform iOS` if
  `xcrun simctl list runtimes` is empty). The plugins come through Swift Package Manager: there is no CocoaPods step.
- Android: JDK 21 and the Android SDK (Android Studio installs both). Set `ANDROID_HOME`, or `sdk.dir` in
  `android/local.properties` (gitignored).

## Commands

From the repository root:

```sh
pnpm --filter mobile sync       # web build into www/, then cap sync (both platforms)
pnpm --filter mobile ios        # sync, then build and launch on a simulator or device you pick
pnpm --filter mobile android    # the same on Android
pnpm --filter mobile exec cap open ios       # or android: open the project in Xcode / Android Studio
```

Run `sync` after every change to the web client, a plugin or `capacitor.config.ts`. It rewrites
`ios/App/CapApp-SPM/Package.swift` and `android/capacitor.settings.gradle`, which hold pnpm store paths with the plugin
versions: commit them with a dependency change. A fresh clone needs `pnpm install` and `sync` before Xcode or Gradle
can build.

### iOS Simulator without the Xcode window

```sh
pnpm --filter mobile sync
cd apps/mobile
xcrun simctl list devices available                       # pick a name
xcodebuild -project ios/App/App.xcodeproj -scheme App -configuration Debug \
  -destination 'platform=iOS Simulator,name=<device>' -derivedDataPath ios/DerivedData build
xcrun simctl boot '<device>'
xcrun simctl install booted ios/DerivedData/Build/Products/Debug-iphonesimulator/App.app
xcrun simctl launch --console-pty booted com.example.gameboilerplate     # prints the page's console
xcrun simctl io booted screenshot shot.png                               # in another terminal
```

In a session that cannot show a window (an agent, SSH), `xcodebuild` can sit at `Resolve Package Graph` for good: it is
waiting on a keychain prompt. Add `-packageAuthorizationProvider netrc` to the command. The package is public, so it
needs no credentials. Keep `Package.resolved` (under `App.xcodeproj/project.xcworkspace`) committed.

### Android debug APK

```sh
pnpm --filter mobile sync
cd apps/mobile/android
./gradlew assembleDebug        # app/build/outputs/apk/debug/app-debug.apk
```

## Start options

The web client reads its options from the query string, and an app has no address bar. `MOBILE_QUERY` fixes it at
build time:

```sh
MOBILE_QUERY='renderer=3d&debug' pnpm --filter mobile sync
```

Without it, a phone starts single-player with the 2D renderer. `renderer=3d` picks three.js, `online` opens the match
lobby, and `debug` adds the probe the browser tests read. A sync without the variable clears it.

## What differs from the web

- **Tier B.** The app's local server sends no COOP/COEP headers, so the page has no `SharedArrayBuffer` and the engine
  uses transferred buffers.
- **Online play** needs two things set for the deploy. Build with the API origin
  (`VITE_API_URL=https://<api-origin> pnpm --filter mobile sync`), and add the app's page origins,
  `capacitor://localhost` (iOS) and `https://localhost` (Android), to the server's `CORS_ALLOWED_ORIGINS` and
  `GAME_ALLOWED_ORIGINS`. The game server URL must be `wss://`. Online play in the app has not been tried yet.

## Before a release

- Replace the placeholder `com.example.gameboilerplate` and the name `Game`
  ([fork guide](../../docs/new-project.md#3-rename)), and the template icons and splash images.
- Set signing in Xcode and Android Studio. Do not commit a team id, profile or keystore.
- iOS: add a privacy manifest. The Preferences plugin uses `UserDefaults`, which App Store review asks you to
  [declare](https://capacitorjs.com/docs/ios/privacy-manifest).
- Android: auto backup is on, as in the Capacitor template. It copies stored values, including a sign-in token.
