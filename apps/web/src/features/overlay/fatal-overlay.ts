// Full-screen error overlay with a reload button (minimal recovery, spec §8.6).
import type { EngineFatal } from '@repo/engine';

export function showFatal(err: EngineFatal): void {
  if (document.getElementById('fatal')) return;
  const box = document.createElement('div');
  box.id = 'fatal';
  box.setAttribute('role', 'alert');
  box.style.cssText =
    'position:fixed;inset:0;display:flex;flex-direction:column;align-items:center;justify-content:center;' +
    'gap:12px;background:rgba(10,12,16,0.92);color:#f2f4f8;font:14px/1.4 system-ui,sans-serif;z-index:10;' +
    'padding:24px;text-align:center';
  const title = document.createElement('strong');
  title.textContent = `The game stopped (${err.kind})`;
  const msg = document.createElement('pre');
  msg.textContent = err.message;
  msg.style.cssText = 'max-width:720px;white-space:pre-wrap;margin:0;color:#c8ccd4';
  const btn = document.createElement('button');
  btn.textContent = 'Reload';
  btn.style.cssText = 'padding:8px 18px;font:inherit;cursor:pointer';
  btn.addEventListener('click', () => location.reload());
  box.append(title, msg, btn);
  document.body.append(box);
  console.error(err.message, err.stack ?? '');
}
