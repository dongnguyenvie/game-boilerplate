// The interface between game code and the shell it runs in: browser, Tauri or Capacitor
// (docs/specs/multiplatform.md). None of it is meant for hot loops: calls may allocate.

/** Removes the listener that returned it. Safe to call more than once. */
export type Unlisten = () => void;

/** String key/value storage that outlives the page. No method rejects. */
export interface PlatformStorage {
  /** null: nothing is stored under `key`. */
  get(key: string): Promise<string | null>;
  /** If the value cannot be persisted, it is kept for this run only. */
  set(key: string, value: string): Promise<void>;
  remove(key: string): Promise<void>;
}

/** Listeners hear changes only, not the state at the time they are added: read `isVisible()` for that. */
export interface PlatformLifecycle {
  isVisible(): boolean;
  onVisibilityChange(listener: (visible: boolean) => void): Unlisten;
  /** The app is going to the background or being left. Once until it resumes. */
  onPause(listener: () => void): Unlisten;
  /** The app is back after a pause. */
  onResume(listener: () => void): Unlisten;
}

export interface PlatformHaptics {
  /** `pattern`: milliseconds, or on/off durations. Does nothing where the device or shell cannot vibrate. */
  vibrate(pattern: number | readonly number[]): void;
}

export type PlatformOs = 'ios' | 'android' | 'windows' | 'macos' | 'linux' | 'unknown';

/** CSS px. */
export interface SafeAreaInsets {
  top: number;
  right: number;
  bottom: number;
  left: number;
}

export interface PlatformDevice {
  readonly os: PlatformOs;
  /** A phone or tablet OS. */
  readonly isMobile: boolean;
  /** A known desktop OS. Both flags are false when the OS is unknown. */
  readonly isDesktop: boolean;
  /** The primary pointer is coarse (a finger). Read at each access; a touchscreen laptop is false. */
  readonly isTouch: boolean;
  /** Read at each call: the insets change with rotation. Forces a style recalculation. */
  safeAreaInsets(): SafeAreaInsets;
}

export type OrientationKind = 'portrait' | 'landscape';

/** Best effort: neither method throws or rejects. */
export interface PlatformOrientation {
  /** false: the lock was refused or is not supported (a browser tab outside fullscreen, iOS Safari). */
  lock(orientation: OrientationKind): Promise<boolean>;
  unlock(): void;
}

/** The result of a store or ad call. `unsupported`: this platform has no implementation. */
export type MonetizationResult = 'completed' | 'cancelled' | 'failed' | 'unsupported';

export interface PlatformIap {
  purchase(productId: string): Promise<MonetizationResult>;
  restore(): Promise<MonetizationResult>;
}

export interface PlatformAds {
  showInterstitial(placementId: string): Promise<MonetizationResult>;
  showRewarded(placementId: string): Promise<MonetizationResult>;
}

export interface Platform {
  /** `web`, or the id of the registered adapter that made it. */
  readonly id: string;
  readonly storage: PlatformStorage;
  readonly lifecycle: PlatformLifecycle;
  readonly haptics: PlatformHaptics;
  readonly device: PlatformDevice;
  readonly orientation: PlatformOrientation;
  readonly iap: PlatformIap;
  readonly ads: PlatformAds;
}
