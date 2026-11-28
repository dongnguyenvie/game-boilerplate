// The HUD (spec §11): DOM built once, written at 12 Hz only where a value changed.
import './hud.css';

import { C, Event, EventKind, FrameHeader, PlayerStats, StatsHead } from '@repo/contract';
import type { FrameContext, RenderStats } from '@repo/engine';

import { Killfeed } from './killfeed';
import { BOT_NAME, HELP_KEYS, HELP_TOUCH, HUMAN_NAME, PCT_SCALE, YOU_NAME, count, dec1, int } from './strings';

const UPDATE_MS = 80;
const PLAYERS = 8;
const MAX_HP = 100;

/** A text node with its last written value. */
class Cell {
  private last = '';
  constructor(readonly el: HTMLElement) {}
  set(v: string): void {
    if (v !== this.last) {
      this.last = v;
      this.el.textContent = v;
    }
  }
}

function el<K extends keyof HTMLElementTagNameMap>(tag: K, cls: string, parent: HTMLElement): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  parent.append(e);
  return e;
}

const DEBUG_ROWS = [
  'fps',
  'frame p50 / p95 ms',
  'acquire / draw ms',
  'tick avg / max µs',
  'tier / backend',
  'draw calls',
  'triangles',
  'visible / total',
  'torn / stale / lost',
  'ticks dropped / snaps skipped',
  'input dropped',
] as const;

export class Hud {
  private readonly root: HTMLElement;
  private readonly hpFill: HTMLElement;
  private hpLast = '';
  private readonly respawn: Cell;
  private readonly respawnEl: HTMLElement;
  private readonly help: HTMLElement;
  private readonly rows: HTMLTableRowElement[] = [];
  /** Per slot: the shown name (`You`, `BOT n`, `Pn`), from the player flags of the frame. */
  private readonly names: string[] = [];
  private readonly nameCells: Cell[] = [];
  private readonly kills: Cell[] = [];
  private readonly deaths: Cell[] = [];
  private readonly killfeed = new Killfeed(this.names);
  private readonly debugEl: HTMLTableElement;
  private readonly debug: Cell[] = [];
  private debugOn = false;
  private lastUpdate = -Infinity;
  private readonly ev = new Uint32Array(Event.WORDS);
  private readonly evF32 = new Float32Array(this.ev.buffer);

  constructor(
    root: HTMLElement,
    private readonly localPlayer: number,
  ) {
    this.root = root;
    const hp = el('div', 'hud-hp', root);
    this.hpFill = el('div', 'hud-hp-fill', hp);
    this.respawnEl = el('div', 'hud-respawn', root);
    this.respawnEl.hidden = true;
    this.respawn = new Cell(this.respawnEl);

    const board = el('table', 'hud-board', root);
    for (let p = 0; p < PLAYERS; p++) {
      const tr = el('tr', p === localPlayer ? 'hud-me' : '', board);
      const name = p === localPlayer ? YOU_NAME : (HUMAN_NAME[p] as string);
      this.names.push(name);
      const cell = new Cell(el('td', '', tr));
      cell.set(name);
      this.nameCells.push(cell);
      this.kills.push(new Cell(el('td', '', tr)));
      this.deaths.push(new Cell(el('td', '', tr)));
      this.rows.push(tr);
    }
    root.append(this.killfeed.root);

    this.help = el('div', 'hud-help', root);
    this.help.textContent = HELP_KEYS;

    this.debugEl = el('table', 'hud-debug', root);
    this.debugEl.hidden = true;
    for (const name of DEBUG_ROWS) {
      const tr = el('tr', '', this.debugEl);
      el('td', '', tr).textContent = name;
      this.debug.push(new Cell(el('td', '', tr)));
    }
  }

  /** Which controls the help line describes. */
  setTouch(touch: boolean): void {
    this.help.textContent = touch ? HELP_TOUCH : HELP_KEYS;
  }

  toggleDebug(): void {
    this.debugOn = !this.debugOn;
    this.debugEl.hidden = !this.debugOn;
    this.lastUpdate = -Infinity;
  }

  frame(ctx: FrameContext, render: RenderStats): void {
    // Events every frame so the killfeed misses nothing.
    const ev = this.ev;
    while (ctx.events.next(ev, this.evF32)) {
      if (ev[Event.KIND] === EventKind.Kill)
        this.killfeed.push(ev[Event.A] as number, ev[Event.B] as number, ctx.nowMs);
    }
    if (ctx.nowMs - this.lastUpdate < UPDATE_MS) return;
    this.lastUpdate = ctx.nowMs;
    this.killfeed.update(ctx.nowMs);

    const f = ctx.pair.curr;
    const me = this.localPlayer;
    const hp = f.player(me, PlayerStats.HP);
    const pct = Math.max(0, Math.min(100, Math.round((hp * 100) / MAX_HP)));
    const scale = PCT_SCALE[pct] as string;
    if (scale !== this.hpLast) {
      this.hpLast = scale;
      this.hpFill.style.transform = scale;
    }
    const alive = (f.player(me, PlayerStats.FLAGS) & C.PLAYER_ALIVE) !== 0;
    const respawnTicks = f.player(me, PlayerStats.RESPAWN_TICKS);
    const hz = f.u32[FrameHeader.TICK_HZ] || 60;
    const showRespawn = !alive && respawnTicks > 0;
    if (this.respawnEl.hidden === showRespawn) this.respawnEl.hidden = !showRespawn;
    if (showRespawn) this.respawn.set(int(Math.ceil(respawnTicks / hz)));

    for (let p = 0; p < PLAYERS; p++) {
      // Online matches fill free slots with bots (D11); empty slots hide their row.
      const flags = f.player(p, PlayerStats.FLAGS);
      const row = this.rows[p] as HTMLTableRowElement;
      const shown = p === me || (flags & C.PLAYER_CONNECTED) !== 0;
      if (row.hidden === shown) row.hidden = !shown;
      const name =
        p === me ? YOU_NAME : (flags & C.PLAYER_BOT) !== 0 ? (BOT_NAME[p] as string) : (HUMAN_NAME[p] as string);
      this.names[p] = name;
      (this.nameCells[p] as Cell).set(name);
      (this.kills[p] as Cell).set(int(f.player(p, PlayerStats.KILLS)));
      (this.deaths[p] as Cell).set(int(f.player(p, PlayerStats.DEATHS)));
    }

    if (!this.debugOn) return;
    const pf = ctx.perf;
    const d = this.debug;
    d[0]!.set(int(pf.fps));
    d[1]!.set(`${dec1(pf.frameP50)} / ${dec1(pf.frameP95)}`);
    d[2]!.set(`${dec1(pf.acquireMs)} / ${dec1(pf.drawMs)}`);
    // Entity counts and tick µs go past the string table's 9999; the open debug panel may format.
    d[3]!.set(`${Math.round(pf.tickUsAvg)} / ${Math.round(pf.tickUsMax)}`);
    d[4]!.set(`${ctx.tier} / ${render.backend}`);
    d[5]!.set(int(render.drawCalls));
    d[6]!.set(int(render.triangles / 1000) + 'k');
    d[7]!.set(`${count(f.visibleCount)} / ${count(f.statsHeadWord(StatsHead.ENTITY_TOTAL))}`);
    d[8]!.set(`${int(pf.torn)} / ${int(pf.stale)} / ${int(pf.eventsLost)}`);
    d[9]!.set(`${int(pf.ticksDropped)} / ${int(pf.snapsSkipped)}`);
    d[10]!.set(int(pf.inputDropped));
  }

  dispose(): void {
    this.root.replaceChildren();
  }
}
