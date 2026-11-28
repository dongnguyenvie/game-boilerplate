// Procedural atlas: one white shape per Kind on a canvas, colored by the instance tint. Built once.
import { CanvasSource, Texture } from 'pixi.js';
import { Kind } from '@repo/contract';

import { KIND_SLOTS } from './shaders';

const SIZE = 256;
const CELL = 64;
const COLS = SIZE / CELL;
/** Shape radius inside a cell, leaving a transparent border against bleeding. */
const R = 30;
const BODY = '#ffffff';
const RIM = '#b4b4b4';

export interface Atlas {
  texture: Texture;
  /** `vec4(u, v, width, height)` per Kind. */
  frames: Float32Array;
  /** World units covered by a Kind's quad, `vec2` per Kind. Footprints match the 3D geometries. */
  sizes: Float32Array;
}

/** Quad edge in world units for a shape that fills the cell and has world radius `radius`. */
function fit(radius: number): number {
  return (radius * CELL) / R;
}

function polygon(g: CanvasRenderingContext2D, points: readonly number[]): void {
  g.beginPath();
  for (let i = 0; i < points.length; i += 2) g.lineTo(points[i] as number, points[i + 1] as number);
  g.closePath();
}

function circle(g: CanvasRenderingContext2D, r: number): void {
  g.beginPath();
  g.arc(0, 0, r, 0, Math.PI * 2);
}

function paint(g: CanvasRenderingContext2D): void {
  g.fill();
  g.stroke();
}

/** Draws `kind` centered on the origin (+x = rotation 0) and returns its quad edge in world units. */
function drawKind(g: CanvasRenderingContext2D, kind: number): number {
  switch (kind) {
    case Kind.Player:
      // 2 world units per cell: body radius 0.5 (the sim radius) plus a nose that shows the aim.
      polygon(g, [12, -9, 29, 0, 12, 9]);
      paint(g);
      circle(g, CELL / 4);
      paint(g);
      return 2;
    case Kind.Projectile:
      circle(g, R);
      g.fill();
      return fit(0.18);
    case Kind.DecoRock:
      polygon(g, [28, -6, 18, 22, -8, 29, -28, 10, -24, -18, -2, -29, 22, -22]);
      paint(g);
      return fit(0.45);
    case Kind.DecoTree:
      polygon(g, [30, 0, -18, 26, -18, -26]);
      paint(g);
      return fit(0.5);
    case Kind.DecoCrate:
      g.fillRect(-R, -R, R * 2, R * 2);
      g.strokeRect(-R + 2, -R + 2, R * 2 - 4, R * 2 - 4);
      return fit(0.3);
    case Kind.DecoCrystal:
      polygon(g, [R, 0, 0, 18, -R, 0, 0, -18]);
      paint(g);
      return fit(0.35);
    default:
      g.fillRect(-R, -R, R * 2, R * 2);
      return 0.3;
  }
}

export function makeAtlas(): Atlas {
  const canvas = document.createElement('canvas');
  canvas.width = SIZE;
  canvas.height = SIZE;
  const g = canvas.getContext('2d');
  if (!g) throw new Error('2D canvas is not available for the atlas');
  g.fillStyle = BODY;
  g.strokeStyle = RIM;
  g.lineWidth = 3;
  g.lineJoin = 'round';

  const frames = new Float32Array(KIND_SLOTS * 4);
  const sizes = new Float32Array(KIND_SLOTS * 2);
  for (let kind = 0; kind < KIND_SLOTS; kind++) {
    const x = (kind % COLS) * CELL;
    const y = Math.floor(kind / COLS) * CELL;
    g.setTransform(1, 0, 0, 1, x + CELL / 2, y + CELL / 2);
    const size = drawKind(g, kind);
    frames.set([x / SIZE, y / SIZE, CELL / SIZE, CELL / SIZE], kind * 4);
    sizes.set([size, size], kind * 2);
  }

  const source = new CanvasSource({ resource: canvas });
  return { texture: new Texture({ source }), frames, sizes };
}
