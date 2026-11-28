// Five pooled rows filled from Kill events; each row shows for 4 s.

const ROWS = 5;
const SHOW_MS = 4000;

export class Killfeed {
  readonly root: HTMLElement;
  private readonly rows: HTMLElement[] = [];
  private readonly until = new Float64Array(ROWS);
  private next = 0;

  /** `names` is the HUD's per-slot name table; it is read at each kill, so renames show. */
  constructor(private readonly names: readonly string[]) {
    this.root = document.createElement('div');
    this.root.className = 'hud-killfeed';
    for (let i = 0; i < ROWS; i++) {
      const row = document.createElement('div');
      row.className = 'hud-kill';
      row.hidden = true;
      this.rows.push(row);
      this.root.append(row);
    }
  }

  push(killer: number, victim: number, nowMs: number): void {
    const row = this.rows[this.next] as HTMLElement;
    // Rare: concatenating on a kill is the accepted exception.
    row.textContent = `${this.names[killer] ?? '?'} ⟶ ${this.names[victim] ?? '?'}`;
    row.hidden = false;
    this.root.append(row);
    this.until[this.next] = nowMs + SHOW_MS;
    this.next = (this.next + 1) % ROWS;
  }

  update(nowMs: number): void {
    for (let i = 0; i < ROWS; i++) {
      const row = this.rows[i] as HTMLElement;
      if (!row.hidden && nowMs > (this.until[i] as number)) row.hidden = true;
    }
  }
}
