// What touch mode adds over the canvas: the two sticks (a base and a knob each, moved by transform
// only), faint resting rings, a rotate hint in portrait and a fullscreen button. Plain DOM, so it
// works with either renderer. CSS shows it only while <html> has the `touch` class.
import './touch.css';

import type { TouchDevice, TouchStick } from '@repo/engine';

function div(cls: string, parent: HTMLElement): HTMLDivElement {
  const e = document.createElement('div');
  e.className = cls;
  parent.append(e);
  return e;
}

class StickView {
  private readonly base: HTMLDivElement;
  private readonly knob: HTMLDivElement;
  private shown = false;

  constructor(parent: HTMLElement) {
    this.base = div('touch-base', parent);
    this.knob = div('touch-knob', parent);
    this.base.hidden = this.knob.hidden = true;
  }

  /** The transform strings are made only on frames where a finger moved. */
  draw(s: TouchStick): void {
    if (s.active !== this.shown) {
      this.shown = s.active;
      this.base.hidden = this.knob.hidden = !s.active;
    }
    if (!s.active) return;
    this.base.style.transform = `translate3d(${s.originX}px,${s.originY}px,0)`;
    this.knob.style.transform = `translate3d(${s.originX + s.knobX}px,${s.originY + s.knobY}px,0)`;
  }
}

export class TouchOverlay {
  private readonly root: HTMLDivElement;
  private readonly move: StickView;
  private readonly aim: StickView;
  private drawn = -1;

  constructor(
    parent: HTMLElement,
    private readonly device: TouchDevice,
  ) {
    this.root = div('touch-ui', parent);
    div('touch-rest touch-rest-move', this.root);
    div('touch-rest touch-rest-aim', this.root);
    this.move = new StickView(this.root);
    this.aim = new StickView(this.root);
    div('touch-rotate', this.root).textContent = 'Rotate to landscape for a wider view';
    // iPhone Safari has no element fullscreen: no button there.
    if (document.fullscreenEnabled && typeof document.documentElement.requestFullscreen === 'function') {
      const button = document.createElement('button');
      button.type = 'button';
      button.className = 'touch-fullscreen';
      button.textContent = '⛶';
      button.setAttribute('aria-label', 'Toggle fullscreen');
      button.addEventListener('click', toggleFullscreen);
      this.root.append(button);
    }
  }

  frame(): void {
    const v = this.device.version;
    if (v === this.drawn) return;
    this.drawn = v;
    this.move.draw(this.device.move);
    this.aim.draw(this.device.aim);
  }

  dispose(): void {
    this.root.remove();
  }
}

function toggleFullscreen(): void {
  const done = document.fullscreenElement ? document.exitFullscreen() : document.documentElement.requestFullscreen();
  done.catch((e: unknown) => console.warn('fullscreen refused', e));
}
