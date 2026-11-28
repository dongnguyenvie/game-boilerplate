import type { PlatformLifecycle, Unlisten } from '../platform';

export function webLifecycle(win: Window, doc: Document): PlatformLifecycle {
  const isVisible = (): boolean => doc.visibilityState !== 'hidden';

  /** Calls `listener` when paused changes. `pagehide` covers leaving a page that is still visible. */
  const watchPaused = (listener: (paused: boolean) => void): Unlisten => {
    let paused = !isVisible();
    const update = (next: boolean): void => {
      if (next === paused) return;
      paused = next;
      listener(next);
    };
    const onChange = (): void => update(!isVisible());
    const onHide = (): void => update(true);
    doc.addEventListener('visibilitychange', onChange);
    win.addEventListener('pagehide', onHide);
    // A page restored from the back/forward cache.
    win.addEventListener('pageshow', onChange);
    return () => {
      doc.removeEventListener('visibilitychange', onChange);
      win.removeEventListener('pagehide', onHide);
      win.removeEventListener('pageshow', onChange);
    };
  };

  return {
    isVisible,
    onVisibilityChange(listener) {
      const onChange = (): void => listener(isVisible());
      doc.addEventListener('visibilitychange', onChange);
      return () => doc.removeEventListener('visibilitychange', onChange);
    },
    onPause: (listener) =>
      watchPaused((paused) => {
        if (paused) listener();
      }),
    onResume: (listener) =>
      watchPaused((paused) => {
        if (!paused) listener();
      }),
  };
}
