// Boots the single-player arena: engine (tier A worker), renderer, controls, camera and HUD (spec §12.1).
// `?online` opens the match lobby first and runs the predicted online sim (server spec §5.10.6).
import { C, Meta, Pose, StatsHead } from '@repo/contract';
import {
  Action,
  AimSource,
  createEngine,
  preloadSim,
  type Engine,
  type EngineFatal,
  type FrameContext,
  type NetListener,
  type RendererAdapter,
  type RenderStats,
  type ViewRect,
} from '@repo/engine';

import { FollowCamera } from '../features/arena-camera/follow-camera';
import { attachControls, type Controls } from '../features/controls/controls';
import { startsInTouch } from '../features/controls/touch-mode';
import { Hud } from '../features/hud/hud';
import { onlineBoot, type OnlineBoot } from '../features/match/online';
import { showFatal } from '../features/overlay/fatal-overlay';
import { readConfig, type AppConfig } from './config';
import { loadRenderer } from './renderer';

/** World units added around the visible rect before culling. */
const CULL_MARGIN = 4;
const TAU = Math.PI * 2;
/** World units from the player to the aim point of a stick direction (only the angle matters). */
const AIM_REACH = 8;

/** The agent debug API (docs/debug.md): dev builds and VITE_AGENT_DEBUG=1 only. Vite replaces both values at
 *  build time, so a production bundle drops the import and the module with it. */
const AGENT_DEBUG = import.meta.env.DEV || import.meta.env.VITE_AGENT_DEBUG === '1';
type AgentDebug = typeof import('../features/agent-debug/agent-debug');
const agentChunk: Promise<AgentDebug> | null = AGENT_DEBUG ? import('../features/agent-debug/agent-debug') : null;
let agent: AgentDebug | null = null;

export function start(canvas: HTMLCanvasElement | null, hudRoot: HTMLElement | null): void {
  if (!canvas) throw new Error('missing #game canvas');
  if (!hudRoot) throw new Error('missing #hud root');
  canvas.dataset.isolated = String(globalThis.crossOriginIsolated);
  void agentChunk?.then((m) => {
    m.install();
    agent = m;
  });
  const online = new URLSearchParams(location.search).has('online');
  if (online) warmUp(location.search);
  const run = online
    ? onlineBoot(hudRoot, location.search, (o) => boot(canvas, hudRoot, o))
    : boot(canvas, hudRoot).then(() => {});
  run.catch((err: unknown) => {
    const e = err instanceof Error ? err : new Error(String(err));
    showFatal({ kind: 'unsupported', message: e.message, stack: e.stack });
  });
}

/**
 * Online: loads the renderer chunk and the sim wasm while the player is in the lobby, so the boot after the ticket
 * does not wait for those downloads. A failure shows up again in the boot, which reports it.
 */
function warmUp(search: string): void {
  loadRenderer(search, startsInTouch(search)).catch(() => {});
  preloadSim();
}

/** Stops this boot's engine, controls and HUD. */
export type Teardown = () => void;

/** A booted engine: teardown, and (online) an in-place reconnect of the same session. */
export interface Booted {
  teardown: Teardown;
  netReconnect(url: string, ticket: Uint8Array): void;
}

async function boot(canvas: HTMLCanvasElement, hudRoot: HTMLElement, online?: OnlineBoot): Promise<Booted> {
  const touch = startsInTouch(location.search);
  const base = readConfig(location.search, touch);
  const cfg: AppConfig = online ? { ...base, sim: online.sim, localPlayer: online.localPlayer } : base;
  const appNet: NetListener | undefined = online?.onNet;
  const onNet: NetListener | undefined =
    appNet && agentChunk
      ? (info) => {
          agent?.onNet(info);
          appNet(info);
        }
      : appNet;
  // Not awaited here: the engine starts the sim while this chunk downloads.
  const rendererChunk = loadRenderer(location.search, touch);
  let renderer!: RendererAdapter;
  void rendererChunk.then(
    (r) => (renderer = r),
    () => {}, // createEngine reports it.
  );
  const me = cfg.localPlayer;
  const follow = new FollowCamera(cfg.zoom);
  const hud = new Hud(hudRoot, me);
  const rect: ViewRect = { cx: 0, cy: 0, halfW: 0, halfH: 0 };
  const aim = new Float32Array(2);
  const stats: RenderStats = { drawCalls: 0, triangles: 0, uploadMs: 0, backend: '' };
  let engine: Engine | null = null;
  let fatal = false;
  let lastCtx: FrameContext | null = null;
  let controls: Controls | null = null;

  const onFatal = (err: EngineFatal): void => {
    fatal = true;
    agent?.onFatal(err);
    engine?.stop();
    showFatal(err);
  };

  const onFrame = (ctx: FrameContext): void => {
    lastCtx = ctx;
    const { prev, curr, alpha } = ctx.pair;
    // Own pose, interpolated with the same rule as the shader.
    const at = me * Pose.WORDS;
    const mat = me * Meta.WORDS + Meta.FLAGS;
    const flagsPrev = prev.meta[mat] as number;
    const flagsCurr = curr.meta[mat] as number;
    const g = flagsPrev >>> C.META_GEN_SHIFT === flagsCurr >>> C.META_GEN_SHIFT && (flagsCurr & C.META_TELEPORT) === 0;
    const a = g ? alpha : 1;
    const px = prev.pose[at + Pose.X] as number;
    const py = prev.pose[at + Pose.Y] as number;
    const x = px + ((curr.pose[at + Pose.X] as number) - px) * a;
    const y = py + ((curr.pose[at + Pose.Y] as number) - py) * a;
    if (!g) follow.snap();
    follow.update(x, y, ctx.frameMs);

    renderer.setCamera(follow.state);
    renderer.viewRect(rect);
    engine!.setCullRect(rect.cx, rect.cy, rect.halfW + CULL_MARGIN, rect.halfH + CULL_MARGIN);

    const input = engine!.input;
    const st = input.state;
    let ax = x + Math.cos((curr.pose[at + Pose.ROT] as number) % TAU);
    let ay = y + Math.sin((curr.pose[at + Pose.ROT] as number) % TAU);
    if (st.aimSource === AimSource.Direction) {
      // A direction needs no renderer, so it is the same in 2D and 3D. (0, 0) keeps the facing.
      if (st.aimX !== 0 || st.aimY !== 0) {
        ax = x + st.aimX * AIM_REACH;
        ay = y + st.aimY * AIM_REACH;
      }
    } else if (st.pointerSeen && renderer.screenToWorld(st.pointerX, st.pointerY, aim)) {
      ax = aim[0] as number;
      ay = aim[1] as number;
    }
    if (input.takePressed(Action.ToggleDebug)) hud.toggleDebug();
    input.sample(ax, ay, x, y);
    controls?.frame();

    renderer.stats(stats);
    hud.frame(ctx, stats);
  };

  engine = await createEngine({
    canvas,
    renderer: rendererChunk,
    rendererOptions: cfg.renderer,
    sim: cfg.sim,
    localPlayer: me,
    profile: cfg.renderer.debug,
    onFrame,
    onFatal,
    ...(onNet ? { onNet } : {}),
  });
  const started = engine;
  const teardown: Teardown = () => {
    controls?.detach();
    observer.disconnect();
    hud.dispose();
    started.dispose();
  };
  const booted: Booted = { teardown, netReconnect: (url, ticket) => started.netReconnect(url, ticket) };
  const observer = new ResizeObserver(() => resize());
  if (fatal) return booted;
  if (cfg.renderer.debug) exposeProbe(engine, stats, me, () => lastCtx);
  void agentChunk?.then((m) =>
    m.attach({ engine: started, me, matchId: online?.matchId ?? null, stats, ctx: () => lastCtx }),
  );

  controls = attachControls(canvas, engine.input.state, location.search, (on) => hud.setTouch(on));
  const resize = (): void => {
    const { clientWidth: w, clientHeight: h } = canvas;
    renderer.resize(w, h, cfg.dprFor(w, h));
  };
  observer.observe(canvas);
  resize();
  engine.start();
  return booted;
}

/** What the browser tests read (`?debug` only, see apps/web/e2e). */
function exposeProbe(engine: Engine, stats: RenderStats, me: number, ctx: () => FrameContext | null): void {
  const tier = engine.tier;
  const read = (): object | null => {
    const c = ctx();
    if (!c) return null;
    const { curr, resync } = c.pair;
    const x = curr.pose[me * Pose.WORDS + Pose.X];
    return {
      tier,
      tick: curr.tick,
      resync,
      visible: curr.visibleCount,
      total: curr.statsHeadWord(StatsHead.ENTITY_TOTAL),
      playerX: x,
      /** Every player slot's x (the online tests watch the other player move). */
      playersX: Array.from({ length: 8 }, (_, i) => curr.pose[i * Pose.WORDS + Pose.X] ?? 0),
      render: { ...stats },
      perf: { ...c.perf },
    };
  };
  // Tier D only: exact ticks, for pictures of a known state.
  const step = (n: number): void => engine.stepTicks?.(n);
  Object.assign(window, { __game: { read, step } });
}
