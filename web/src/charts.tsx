// The dashboard's chart parts: small, hand-drawn SVG (canvas for the big
// heatmap), coloured from the theme's tokens (styles.css) so they follow
// light and dark. Thin marks, recessive axes, a tooltip on hover.

import { useEffect, useId, useMemo, useRef, useState, type ReactNode } from "react";
import { systemColor } from "./config.ts";
import { axisAt, clockAt, ticks } from "./fmt.ts";
import { useSeries } from "./series.ts";
import type { Config, SeriesData } from "./protocol.ts";

export type Level = "ok" | "warn" | "bad" | "idle";

/**
 * How a figure reads by its `zone`, [warn, bad] (dash/data.ts's ZONES and METER_ZONES): from each line up when high is
 * bad (warn < bad), under each when low is. Undefined with no figure.
 */
export function levelOf(v: number | null | undefined, [warn, bad]: readonly [number, number]): "ok" | "warn" | "bad" | undefined {
  if (v === null || v === undefined || Number.isNaN(v)) return undefined;
  const past = (line: number) => (warn < bad ? v >= line : v < line);
  return past(bad) ? "bad" : past(warn) ? "warn" : "ok";
}

/** A value's place between lo and hi, clamped to [0, 1]. */
const unit = (v: number, lo: number, hi: number) => (hi > lo ? Math.min(1, Math.max(0, (v - lo) / (hi - lo))) : 0.5);

// ── status ───────────────────────────────────────────────────────────────────

const LEVEL_TEXT: Record<Level, string> = { ok: "OK", warn: "Needs attention", bad: "Problem", idle: "Idle" };

/** A status light, with its meaning for screen readers and on hover. */
export function Light({ level, title }: { level: Level; title?: string }) {
  return <span className={`light light-${level}`} role="img" aria-label={title ?? LEVEL_TEXT[level]} title={title ?? LEVEL_TEXT[level]} />;
}

/** A system's mark: its colour, square (a status light is round, and wears no system's colour). */
export function SystemDot({ color }: { color: string }) {
  return <span className="sys-dot" style={{ background: color }} />;
}

/**
 * A system named wherever it's shown: its mark, its name (and what follows,
 * a site), and a light when something's wrong with it, the why on hover.
 */
export function SystemTag({ config, name, health, children }: { config: Config | null | undefined; name: string; health?: { level: Level; why: string }; children?: ReactNode }) {
  return (
    <span className="sys-tag">
      <SystemDot color={systemColor(config, name)} />
      {name}
      {children}
      {health && (health.level === "warn" || health.level === "bad") && <Light level={health.level} title={health.why} />}
    </span>
  );
}

/** ▲ / ▼ and how much, coloured by whether that direction is good. */
export function Trend({ delta, goodUp = true, text, title }: { delta: number | null; goodUp?: boolean; text?: string; title?: string }) {
  if (delta === null || !Number.isFinite(delta)) return null;
  const flat = Math.abs(delta) < 0.05;
  const good = flat ? null : delta > 0 === goodUp;
  return (
    <span className={`trend ${flat ? "flat" : good ? "good" : "bad"}`} title={title}>
      {flat ? "▶" : delta > 0 ? "▲" : "▼"} {text ?? `${Math.round(Math.abs(delta) * 100)}%`}
    </span>
  );
}

// ── figures ──────────────────────────────────────────────────────────────────

/** A big number: label, value with its unit, a line under it, optionally a trend and a sparkline. */
export function Stat(props: {
  label: string;
  value: ReactNode;
  unit?: string;
  sub?: ReactNode;
  trend?: ReactNode;
  spark?: ReactNode;
  level?: Level;
  hint?: string;
  size?: "hero" | "kpi" | "small";
  onClick?: () => void;
}) {
  const Tag = props.onClick ? "button" : "div";
  return (
    <Tag className={`stat stat-${props.size ?? "kpi"}${props.level ? ` stat-${props.level}` : ""}${props.onClick ? " clickable" : ""}`} onClick={props.onClick} title={props.hint}>
      <div className="stat-label">
        {props.level && props.level !== "ok" && props.level !== "idle" ? <Light level={props.level} /> : null}
        {props.label}
      </div>
      <div className="stat-value">
        {props.value}
        {props.unit && <span className="stat-unit">{props.unit}</span>}
        {props.trend}
      </div>
      {props.spark && <div className="stat-spark">{props.spark}</div>}
      {props.sub && <div className="stat-sub">{props.sub}</div>}
    </Tag>
  );
}

/**
 * A bar from 0 to `max`, filled to `value`, coloured by `zones` ([warn,
 * bad] thresholds, `levelOf`). The track shows the zones faintly.
 */
export function Meter(props: { value: number | null; max: number; zones?: [number, number]; label?: string; title?: string }) {
  const v = props.value ?? 0;
  const f = unit(v, 0, props.max);
  const z = props.zones;
  const level = (z && levelOf(props.value, z)) ?? "ok";
  return (
    <div className="meter" title={props.title} role="meter" aria-valuenow={props.value ?? undefined} aria-valuemin={0} aria-valuemax={props.max} aria-label={props.label}>
      <div className={`meter-fill fill-${level}`} style={{ width: `${(f * 100).toFixed(1)}%` }} />
      {z && <div className="meter-zone" style={{ left: `${unit(z[0], 0, props.max) * 100}%` }} />}
    </div>
  );
}

// ── lines ────────────────────────────────────────────────────────────────────

/** Points with gaps (null) as SVG path data. */
function pathOf(xs: number[], ys: (number | null)[]): string {
  let d = "";
  let pen = false;
  for (let i = 0; i < ys.length; i++) {
    const y = ys[i];
    if (y === null || !Number.isFinite(y)) {
      pen = false;
      continue;
    }
    d += `${pen ? "L" : "M"}${xs[i].toFixed(1)},${y.toFixed(1)}`;
    pen = true;
  }
  return d;
}

/**
 * A small line: no axes, the last value dotted. `band`: a range drawn
 * behind it (what's usual), `lo` / `hi`: the scale (defaults: the data's).
 */
export function Sparkline(props: {
  v: (number | null)[];
  w?: number;
  h?: number;
  color?: string;
  band?: [number, number] | null;
  lo?: number;
  hi?: number;
  /** The smallest span the scale shows (a 0.01 ppm wobble stays flat). */
  minSpan?: number;
  area?: boolean;
  title?: string;
}) {
  const w = props.w ?? 160;
  const h = props.h ?? 36;
  const vals = props.v.filter((x): x is number => x !== null && Number.isFinite(x));
  if (vals.length < 2) return <svg className="spark" viewBox={`0 0 ${w} ${h}`} preserveAspectRatio="none" aria-hidden="true" />;
  let lo = props.lo ?? Math.min(...vals, ...(props.band ? [props.band[0]] : []));
  let hi = props.hi ?? Math.max(...vals, ...(props.band ? [props.band[1]] : []));
  const span = Math.max(props.minSpan ?? 0, 1e-9);
  if (hi - lo < span) {
    const mid = (hi + lo) / 2;
    lo = props.lo ?? mid - span / 2;
    hi = props.hi ?? lo + span;
  }
  const pad = 3;
  const xs = props.v.map((_, i) => (i / Math.max(1, props.v.length - 1)) * (w - pad * 2) + pad);
  const y = (x: number) => h - pad - unit(x, lo, hi) * (h - pad * 2);
  const ys = props.v.map((x) => (x === null || !Number.isFinite(x) ? null : y(x)));
  const color = props.color ?? "var(--series-1)";
  const lastI = ys.findLastIndex((x) => x !== null);
  const line = pathOf(xs, ys);
  const first = ys.findIndex((x) => x !== null);
  const area = props.area !== false && first >= 0 ? `${line}L${xs[lastI].toFixed(1)},${h - pad}L${xs[first].toFixed(1)},${h - pad}Z` : "";
  return (
    <svg className="spark" viewBox={`0 0 ${w} ${h}`} preserveAspectRatio="none" role="img" aria-label={props.title ?? "trend"}>
      {props.title && <title>{props.title}</title>}
      {props.band && <rect className="spark-band" x={0} width={w} y={y(props.band[1])} height={Math.max(1, y(props.band[0]) - y(props.band[1]))} />}
      {area && <path d={area} fill={color} opacity={0.12} stroke="none" />}
      <path d={line} fill="none" stroke={color} strokeWidth={2} strokeLinejoin="round" strokeLinecap="round" vectorEffect="non-scaling-stroke" />
      {lastI >= 0 && <circle cx={xs[lastI]} cy={ys[lastI]!} r={3} fill={color} className="spark-dot" />}
    </svg>
  );
}

/** A sparkline of a live series (the last `sinceS` seconds), optionally scaled (`mul`: per second → per minute). */
export function LiveSpark(props: { k: string; sinceS?: number; mul?: number; color?: string; band?: [number, number] | null; lo?: number; hi?: number; minSpan?: number; h?: number; title?: string }) {
  const { v } = useSeries(props.k, props.sinceS ?? 600);
  const m = props.mul ?? 1;
  return <Sparkline v={m === 1 ? v : v.map((x) => x * m)} color={props.color} band={props.band} lo={props.lo} hi={props.hi} minSpan={props.minSpan} h={props.h} title={props.title} />;
}

export interface Line {
  label: string;
  color: string;
  /** From the history (`t0`, `stepS`), or live points (`t`). */
  data: SeriesData | { t: number[]; v: number[] } | null;
  /** Draw the lowest–highest band of each step (history only). */
  band?: boolean;
  dashed?: boolean;
  mul?: number;
  /** On a scale of its own, read off the right edge (a line in other units, or of another size). */
  right?: boolean;
}

/** (t, v) points of a line, scaled. */
function points(l: Line): { t: number[]; v: (number | null)[]; lo: (number | null)[]; hi: (number | null)[] } {
  const m = l.mul ?? 1;
  const s = (x: number | null) => (x === null ? null : x * m);
  if (!l.data) return { t: [], v: [], lo: [], hi: [] };
  if ("t0" in l.data) {
    const d = l.data;
    return { t: d.v.map((_, i) => d.t0 + i * d.stepS + d.stepS / 2), v: d.v.map(s), lo: d.lo.map(s), hi: d.hi.map(s) };
  }
  return { t: l.data.t, v: l.data.v.map(s), lo: [], hi: [] };
}

/**
 * An element's width in px, kept as it's resized: a chart draws in real
 * pixels, so its text and dots aren't stretched to fit (`fallback` until
 * measured, and when rendered on the server). Give the returned ref to the
 * element to measure.
 */
export function useWidth(fallback: number): [(el: Element | null) => void, number] {
  const [el, setEl] = useState<Element | null>(null);
  const [w, setW] = useState(fallback);
  useEffect(() => {
    if (!el) return;
    const ro = new ResizeObserver(([e]) => {
      const cw = Math.round(e.contentRect.width);
      if (cw > 0) setW(cw);
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, [el]);
  return [setEl, w];
}

/**
 * The finest step `fmt` writes differently around `v`: one whose every
 * neighbour reads apart (so a rounding boundary alone doesn't count).
 */
export function resolution(fmt: (v: number) => string, v: number): number {
  for (let e = -6; e <= 9; e++) {
    const r = 10 ** e;
    if (fmt(v) !== fmt(v + r) && fmt(v + r) !== fmt(v + 2 * r) && fmt(v + 2 * r) !== fmt(v + 3 * r)) return r;
  }
  return 1;
}

/**
 * A y axis's ticks from `lo` to `hi`, none closer than `fmt` writes apart:
 * a narrow span widened to whole steps of its resolution, so two ticks never
 * read the same (0.2 ms apart under a whole-ms format).
 */
export function axisTicks(lo: number, hi: number, fmt: (v: number) => string, n = 4): number[] {
  // (The coarser end's: a format may write tenths below 100 and whole numbers above.)
  const res = Math.max(resolution(fmt, lo), resolution(fmt, hi));
  if (hi - lo < 2 * res) {
    lo = Math.floor(lo / res) * res;
    hi = Math.max(lo + res, Math.ceil(hi / res) * res);
  }
  const on = (v: number) => Math.abs(v / res - Math.round(v / res)) < 1e-6;
  const yt = ticks(lo, hi, n).filter(on);
  return yt.length >= 2 ? yt : [lo, hi];
}

/**
 * A time chart: one y axis, a hairline grid, a crosshair and the values
 * under it on hover. `zero`: start the axis at 0. `fmt`: how values read.
 * `marks`: horizontal reference lines (a threshold, the usual).
 */
export function TimeSeries(props: { lines: Line[]; height?: number; fmt?: (v: number) => string; zero?: boolean; lo?: number; hi?: number; marks?: { v: number; label: string }[]; empty?: string }) {
  const H = props.height ?? 160;
  // (Drawn in the width it's shown at: text and dots keep their shape.)
  const [measure, W] = useWidth(640);
  const twoScales = props.lines.some((l) => l.right) && props.lines.some((l) => !l.right);
  const L = 44;
  const R = twoScales ? 44 : 8;
  const T = 8;
  const B = 20;
  const fmt = props.fmt ?? ((v: number) => (Math.abs(v) >= 100 ? v.toFixed(0) : v.toFixed(1)));
  const pts = useMemo(() => props.lines.map(points), [props.lines]);
  const [hover, setHover] = useState<number | null>(null);
  const ref = useRef<SVGSVGElement>(null);
  // (A line's band counts toward its scale only when drawn: a spike's highest a minute, unshown, would squash the rest flat.)
  const valuesOf = (right: boolean) =>
    pts.flatMap((p, k) => (!!props.lines[k].right === right || !twoScales ? [...p.v, ...(props.lines[k].band ? [...p.lo, ...p.hi] : [])] : [])).filter((x): x is number => x !== null && Number.isFinite(x));
  const all = valuesOf(false);
  // The span with data (a week's chart of a new install shows its hours, not six empty days).
  const ts = pts.flatMap((p) => p.t.filter((_, i) => p.v[i] !== null));
  if (!all.length || ts.length < 1) return <div ref={measure} className="chart-empty" style={{ height: H }}>{props.empty ?? "Collecting data…"}</div>;
  // A side's ticks and range: the left's takes the marks and the fixed ends, the right's starts at 0 when the left's does.
  const scale = (vs: number[], left: boolean) => {
    const marks = left ? (props.marks ?? []).map((m) => m.v) : [];
    let lo = (left ? props.lo : undefined) ?? Math.min(...vs, ...marks);
    let hi = (left ? props.hi : undefined) ?? Math.max(...vs, ...marks);
    if (props.zero) lo = Math.min(0, lo);
    if (hi === lo) {
      hi += 1;
      lo -= props.zero ? 0 : 1;
    }
    const yt = axisTicks(lo, hi, fmt);
    return { yt, lo: Math.min(lo, yt[0] ?? lo), hi: Math.max(hi, yt[yt.length - 1] ?? hi) };
  };
  const { yt, lo, hi } = scale(all, true);
  const rightVs = twoScales ? valuesOf(true) : [];
  const rs = rightVs.length ? scale(rightVs, false) : { yt: [] as number[], lo, hi };
  // A history point is its step's middle: the axis takes in the whole of the first and last
  // steps, so one day's or one week's point reads as a day or a week, not as a few minutes (#389).
  const half = Math.max(0, ...props.lines.map((l) => (l.data && "t0" in l.data ? l.data.stepS / 2 : 0)));
  let t0 = Math.min(...ts) - half;
  let t1 = Math.max(...ts) + half;
  if (t1 - t0 < 120) {
    // One or two live points: a few minutes either side, so they sit in the middle.
    t0 -= 120;
    t1 += 120;
  }
  const x = (t: number) => L + unit(t, t0, t1) * (W - L - R);
  const y = (v: number) => T + (1 - unit(v, lo, hi)) * (H - T - B);
  const yr = (v: number) => T + (1 - unit(v, rs.lo, rs.hi)) * (H - T - B);
  const yOf = (k: number) => (twoScales && props.lines[k].right ? yr : y);
  // With two scales, each side's numbers in its line's colour.
  const sideColor = (right: boolean) => (twoScales ? props.lines.find((l) => !!l.right === right)?.color : undefined);
  const span = t1 - t0;
  const xt = [0, 0.25, 0.5, 0.75, 1].map((f) => t0 + f * span);
  const onMove = (e: React.MouseEvent) => {
    const r = ref.current?.getBoundingClientRect();
    if (!r) return;
    const fx = ((e.clientX - r.left) / r.width) * W;
    setHover(t0 + unit(fx, L, W - R) * span);
  };
  // The nearest point of each line to the hovered time.
  const near = hover === null ? null : pts.map((p) => {
    let best = -1;
    for (let i = 0; i < p.t.length; i++) if (p.v[i] !== null && (best < 0 || Math.abs(p.t[i] - hover) < Math.abs(p.t[best] - hover))) best = i;
    return best;
  });
  const ht = near && near[0] >= 0 ? pts[0].t[near[0]] : hover;
  // The values beside the crosshair, not on it: on the side with more room,
  // and in the half of the plot away from the points it reads (#79).
  const tipAt = (() => {
    if (!near || ht === null) return null;
    const ys = near.flatMap((i, k) => (i >= 0 && pts[k].v[i] !== null ? [yOf(k)(pts[k].v[i]!)] : []));
    const high = ys.length > 0 && ys.reduce((a, b) => a + b, 0) / ys.length < (T + H - B) / 2;
    const cx = x(ht);
    return { cx, flip: cx > (L + W - R) / 2, high };
  })();
  return (
    <div className="ts" ref={measure}>
      {/* (A single line's too: its label says what it is, and in what unit.) */}
      {props.lines.length > 0 && (
        <div className="legend">
          {props.lines.map((l) => (
            <span key={l.label}>
              <i style={{ background: l.color }} className={l.dashed ? "dashed" : ""} />
              {l.label}
            </span>
          ))}
        </div>
      )}
      <div className="ts-plot">
        <svg ref={ref} viewBox={`0 0 ${W} ${H}`} className="ts-svg" style={{ height: H }} onMouseMove={onMove} onMouseLeave={() => setHover(null)} role="img" aria-label={props.lines.map((l) => l.label).join(", ")}>
          {yt.map((v) => (
            <g key={v}>
              <line x1={L} x2={W - R} y1={y(v)} y2={y(v)} className="grid" vectorEffect="non-scaling-stroke" />
              <text x={L - 6} y={y(v) + 4} textAnchor="end" className="axis" style={{ fill: sideColor(false) }}>
                {fmt(v)}
              </text>
            </g>
          ))}
          {rs.yt.map((v) => (
            <text key={v} x={W - R + 6} y={yr(v) + 4} textAnchor="start" className="axis" style={{ fill: sideColor(true) }}>
              {fmt(v)}
            </text>
          ))}
          {xt.map((t, i) => (
            <text key={i} x={x(t)} y={H - 4} textAnchor={i === 0 ? "start" : i === 4 ? "end" : "middle"} className="axis">
              {axisAt(t, span)}
            </text>
          ))}
          {(props.marks ?? []).map((m) => (
            <g key={m.label}>
              <line x1={L} x2={W - R} y1={y(m.v)} y2={y(m.v)} className="mark-line" vectorEffect="non-scaling-stroke" />
              <text x={W - R - 2} y={y(m.v) - 4} textAnchor="end" className="axis">
                {m.label}
              </text>
            </g>
          ))}
          {pts.map((p, k) => {
            const l = props.lines[k];
            const y = yOf(k);
            const xs = p.t.map(x);
            const bandD =
              l.band && p.lo.length
                ? (() => {
                    // A band per run of points (gaps break it).
                    let d = "";
                    let run: number[] = [];
                    const flush = () => {
                      if (run.length > 1) d += `M${run.map((i) => `${xs[i].toFixed(1)},${y(p.hi[i]!).toFixed(1)}`).join("L")}L${[...run].reverse().map((i) => `${xs[i].toFixed(1)},${y(p.lo[i]!).toFixed(1)}`).join("L")}Z`;
                      run = [];
                    };
                    for (let i = 0; i < p.t.length; i++) {
                      if (p.lo[i] === null || p.hi[i] === null) flush();
                      else run.push(i);
                    }
                    flush();
                    return d;
                  })()
                : "";
            return (
              <g key={l.label}>
                {bandD && <path d={bandD} fill={l.color} opacity={0.12} />}
                <path d={pathOf(xs, p.v.map((v) => (v === null ? null : y(v))))} fill="none" stroke={l.color} strokeWidth={2} strokeDasharray={l.dashed ? "4 3" : undefined} strokeLinejoin="round" strokeLinecap="round" vectorEffect="non-scaling-stroke" />
                {/* A point with no neighbour draws no line: a dot instead. */}
                {p.v.map((v, i) =>
                  v !== null && (i === 0 || p.v[i - 1] === null) && (i === p.v.length - 1 || p.v[i + 1] === null) ? <circle key={i} cx={xs[i]} cy={y(v)} r={3} fill={l.color} /> : null,
                )}
              </g>
            );
          })}
          {ht !== null && (
            <line x1={x(ht)} x2={x(ht)} y1={T} y2={H - B} className="crosshair" vectorEffect="non-scaling-stroke" />
          )}
          {near &&
            near.map((i, k) =>
              i >= 0 && pts[k].v[i] !== null ? <circle key={k} cx={x(pts[k].t[i])} cy={yOf(k)(pts[k].v[i]!)} r={4} fill={props.lines[k].color} className="ts-dot" /> : null,
            )}
        </svg>
        {near && ht !== null && tipAt && (
          <div
            className={`ts-tip${tipAt.flip ? " flip" : ""}`}
            style={{ ...(tipAt.flip ? { right: `${(100 - unit(tipAt.cx, 0, W) * 100).toFixed(1)}%` } : { left: `${(unit(tipAt.cx, 0, W) * 100).toFixed(1)}%` }), ...(tipAt.high ? { bottom: B + 4 } : { top: T }) }}
          >
            <b>{span > 8 * 86400 ? axisAt(ht, span, true) : clockAt(ht, span < 3600)}</b>
            {near.map((i, k) =>
              i >= 0 && pts[k].v[i] !== null ? (
                <div key={k}>
                  <i style={{ background: props.lines[k].color }} />
                  {props.lines[k].label}: {fmt(pts[k].v[i]!)}
                  {pts[k].lo[i] != null && pts[k].hi[i] != null && pts[k].lo[i] !== pts[k].hi[i] ? (
                    <span className="muted">
                      {" "}
                      ({fmt(pts[k].lo[i]!)}–{fmt(pts[k].hi[i]!)})
                    </span>
                  ) : null}
                </div>
              ) : null,
            )}
          </div>
        )}
      </div>
    </div>
  );
}

// ── cells ────────────────────────────────────────────────────────────────────

/** Steps of the sequential ramps in styles.css (--seq-*, --hot-*). */
const STEPS = 6;

/** The ramp step for `v` in [0, max] (0 is the faintest that still shows). */
export function stepOf(v: number, max: number): number {
  if (!(v > 0) || !(max > 0)) return 0;
  return Math.min(STEPS - 1, 1 + Math.floor(unit(v, 0, max) * (STEPS - 1.0001)));
}

/** A cell's paint: a colour of styles.css (`--name`) and how opaque. */
interface Paint {
  color: string;
  alpha?: number;
}

/** The colours on the page now (the theme's: drawn again when it changes). */
function painter(): (name: string) => string {
  const got = new Map<string, string>();
  return (name) => {
    let c = got.get(name);
    if (c === undefined) got.set(name, (c = cssVar(name)));
    return c;
  };
}

/**
 * Drawn again when the canvas changes size or the theme changes: one observer
 * and one theme listener for every canvas on the page (a table can have
 * hundreds of strips). `draw` is drawn now; the cleanup stops it.
 */
const redraws = new Map<Element, () => void>();
let resized: ResizeObserver | null = null;
function drawn(el: Element, draw: () => void): () => void {
  draw();
  if (typeof ResizeObserver === "undefined") return () => {};
  if (!resized) {
    resized = new ResizeObserver((es) => es.forEach((e) => redraws.get(e.target)?.()));
    matchMedia("(prefers-color-scheme: dark)").addEventListener("change", () => redraws.forEach((d) => d()));
  }
  redraws.set(el, draw);
  resized.observe(el);
  return () => {
    redraws.delete(el);
    resized?.unobserve(el);
  };
}

/**
 * A row of `n` cells, each painted by `paint`, on one canvas: a table's rows
 * of hour strips (168 cells at 7 days) are hundreds of elements, not tens of
 * thousands, re-rendered on every message (#449). Hover tells the cell's
 * `title`; a click, `onCell`.
 */
function Cells(props: { n: number; paint: (i: number) => Paint; deps: readonly unknown[]; gap: number; radius: number; h: number; title?: (i: number) => string; onCell?: (i: number) => void; label: string; className: string }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const [tip, setTip] = useState<{ i: number; x: number; w: number } | null>(null);
  const { n, gap, radius, h } = props;
  useEffect(() => {
    const cv = canvas.current;
    if (!cv) return;
    return drawn(cv, () => {
      const dpr = window.devicePixelRatio || 1;
      const w = cv.clientWidth;
      cv.width = Math.round(w * dpr);
      cv.height = Math.round(h * dpr);
      const g = cv.getContext("2d");
      if (!g || !n) return;
      g.scale(dpr, dpr);
      // (No gap where the cells would be thinner than a pixel.)
      const gp = (w - gap * (n - 1)) / n >= 1 ? gap : 0;
      const cw = (w - gp * (n - 1)) / n;
      const css = painter();
      for (let i = 0; i < n; i++) {
        const p = props.paint(i);
        g.globalAlpha = p.alpha ?? 1;
        g.fillStyle = css(p.color);
        const x = i * (cw + gp);
        g.beginPath();
        if (radius && cw > 2 * radius && g.roundRect) g.roundRect(x, 0, cw, h, radius);
        else g.rect(x, 0, Math.max(cw, 1), h);
        g.fill();
      }
    });
  }, [n, gap, radius, h, ...props.deps]);
  const at = (e: React.MouseEvent<HTMLCanvasElement>) => {
    const r = e.currentTarget.getBoundingClientRect();
    const i = Math.floor(((e.clientX - r.left) / r.width) * n);
    return { i: Math.min(n - 1, Math.max(0, i)), x: e.clientX - r.left, w: r.width };
  };
  return (
    // (As wide as its cells a pixel each and their gaps, at least: as the cells were laid out before.)
    <div className={props.className} style={{ minWidth: n ? n + gap * (n - 1) : undefined }}>
      <canvas
        ref={canvas}
        style={{ width: "100%", height: h, cursor: props.onCell ? "pointer" : undefined }}
        role="img"
        aria-label={props.label}
        onMouseMove={props.title ? (e) => setTip(at(e)) : undefined}
        onMouseLeave={() => setTip(null)}
        onClick={props.onCell ? (e) => props.onCell!(at(e).i) : undefined}
      />
      {tip && props.title && (
        // (Toward the middle: past it, it'd run off the card.)
        <div className="tip" style={{ ...(tip.x > tip.w / 2 ? { right: tip.w - tip.x + 12 } : { left: tip.x + 12 }), top: h + 4 }}>
          {props.title(tip.i)}
        </div>
      )}
    </div>
  );
}

/**
 * One row of cells, each coloured by its value on a one-hue ramp ("seq":
 * activity, blue; "hot": trouble, orange→red). Null: nothing measured.
 */
export function HeatStrip(props: { v: readonly (number | null)[]; max?: number; ramp?: "seq" | "hot"; title?: (i: number) => string; h?: number; onCell?: (i: number) => void; label?: string }) {
  const { v } = props;
  const max = props.max ?? v.reduce<number>((m, x) => (x !== null && x > m ? x : m), 0);
  const ramp = props.ramp ?? "seq";
  const paint = (i: number): Paint => {
    const x = v[i];
    if (x === null) return { color: "--cell-empty" };
    const k = stepOf(x, max);
    // (Nothing wrong: the ok colour, faint.)
    return ramp === "hot" && k === 0 ? { color: "--ok", alpha: 0.55 } : { color: `--${ramp}-${k}` };
  };
  return <Cells className="heatstrip" n={v.length} paint={paint} deps={[v, max, ramp]} gap={2} radius={2} h={props.h ?? 14} title={props.title} onCell={props.onCell} label={props.label ?? "activity"} />;
}

const LEVEL_PAINT: Record<Level | "none", Paint> = { ok: { color: "--ok", alpha: 0.65 }, warn: { color: "--warn" }, bad: { color: "--bad" }, idle: { color: "--cell-empty", alpha: 0 }, none: { color: "--cell-empty" } };

/** A state over time, a cell each: ok / warn / bad / unknown (null). */
export function Ribbon(props: { cells: readonly (Level | null)[]; title?: (i: number) => string; h?: number; label?: string }) {
  const { cells } = props;
  return <Cells className="ribbon" n={cells.length} paint={(i) => LEVEL_PAINT[cells[i] ?? "none"]} deps={[cells]} gap={1} radius={1} h={props.h ?? 12} title={props.title} label={props.label ?? "history"} />;
}

/** Columns of stacked parts (`parts[i]`: each column's values, in `colors` order), with a 2px gap between parts. */
export function StackedBars(props: { parts: number[][]; colors: string[]; labels: string[]; h?: number; titles?: string[]; max?: number }) {
  const H = props.h ?? 60;
  const n = props.parts.length;
  const max = props.max ?? Math.max(1, ...props.parts.map((p) => p.reduce((a, b) => a + b, 0)));
  const W = Math.max(n * 6, 120);
  const bw = Math.min(24, (W / Math.max(1, n)) * 0.75);
  return (
    <div>
      <svg viewBox={`0 0 ${W} ${H}`} className="bars" preserveAspectRatio="none" style={{ height: H }} role="img" aria-label={props.labels.join(", ")}>
        <line x1={0} x2={W} y1={H - 0.5} y2={H - 0.5} className="baseline" vectorEffect="non-scaling-stroke" />
        {props.parts.map((p, i) => {
          let y0 = H;
          const cx = (i + 0.5) * (W / Math.max(1, n));
          return (
            <g key={i}>
              {props.titles && <title>{props.titles[i]}</title>}
              {p.map((v, k) => {
                if (!(v > 0)) return null;
                const hgt = (v / max) * (H - 2);
                y0 -= hgt;
                const r = <rect key={k} x={cx - bw / 2} y={y0} width={bw} height={Math.max(0.5, hgt - (y0 > 0.5 ? 1 : 0))} fill={props.colors[k]} rx={1} />;
                return r;
              })}
            </g>
          );
        })}
      </svg>
      <div className="legend small">
        {props.labels.map((l, k) => (
          <span key={l}>
            <i style={{ background: props.colors[k] }} />
            {l}
          </span>
        ))}
      </div>
    </div>
  );
}

/** Counts per bin, with the bins' labels under them. */
export function Histogram(props: { counts: number[]; labels: string[]; color?: string; h?: number; title?: string }) {
  const max = Math.max(1, ...props.counts);
  const total = props.counts.reduce((a, b) => a + b, 0);
  return (
    <div className="hist" role="img" aria-label={props.title ?? "histogram"}>
      <div className="hist-bars" style={{ height: props.h ?? 90 }}>
        {props.counts.map((c, i) => (
          <div key={i} className="hist-col" title={`${props.labels[i]}: ${c} (${total ? Math.round((100 * c) / total) : 0}%)`}>
            <span className="hist-n">{c ? c : ""}</span>
            <span className="hist-bar" style={{ height: `${(c / max) * 100}%`, background: props.color ?? "var(--series-1)" }} />
          </div>
        ))}
      </div>
      <div className="hist-labels">
        {props.labels.map((l, i) => (
          <span key={i}>{l}</span>
        ))}
      </div>
    </div>
  );
}

// ── a heatmap (canvas: up to 40 × 168 cells) ─────────────────────────────────

function cssVar(name: string): string {
  return getComputedStyle(document.documentElement).getPropertyValue(name).trim() || "#888";
}

/**
 * Rows × columns of counts, a cell each, on the activity ramp. Hover says
 * the row, the column and the value; a click picks the row.
 */
export function Heatmap(props: { rows: { label: string; sub?: string; v: number[] }[]; colLabel: (i: number) => string; valueText: (v: number) => string; onRow?: (i: number) => void; rowH?: number }) {
  const rowH = props.rowH ?? 16;
  const cols = props.rows[0]?.v.length ?? 0;
  const canvas = useRef<HTMLCanvasElement>(null);
  const [tip, setTip] = useState<{ r: number; c: number; x: number; y: number; w: number; h: number } | null>(null);
  const max = Math.max(1, ...props.rows.flatMap((r) => r.v));
  useEffect(() => {
    const cv = canvas.current;
    if (!cv) return;
    return drawn(cv, () => {
      const dpr = window.devicePixelRatio || 1;
      const w = cv.clientWidth;
      const h = props.rows.length * rowH;
      cv.width = Math.round(w * dpr);
      cv.height = Math.round(h * dpr);
      const g = cv.getContext("2d");
      if (!g) return;
      g.scale(dpr, dpr);
      const ramp = Array.from({ length: STEPS }, (_, i) => cssVar(`--seq-${i}`));
      const empty = cssVar("--cell-empty");
      const cw = w / Math.max(1, cols);
      props.rows.forEach((r, ri) => {
        r.v.forEach((v, ci) => {
          g.fillStyle = v > 0 ? ramp[stepOf(v, max)] : empty;
          g.fillRect(ci * cw + 0.5, ri * rowH + 1, Math.max(1, cw - 1), rowH - 2);
        });
      });
    });
  }, [props.rows, rowH, cols, max]);
  const onMove = (e: React.MouseEvent<HTMLCanvasElement>) => {
    const r = e.currentTarget.getBoundingClientRect();
    const c = Math.floor(((e.clientX - r.left) / r.width) * cols);
    const ri = Math.floor((e.clientY - r.top) / rowH);
    if (ri >= 0 && ri < props.rows.length && c >= 0 && c < cols) setTip({ r: ri, c, x: e.clientX - r.left, y: e.clientY - r.top, w: r.width, h: r.height });
    else setTip(null);
  };
  return (
    <div className="heatmap">
      <div className="heatmap-labels">
        {props.rows.map((r, i) => (
          <button key={i} className="heatmap-row" style={{ height: rowH }} onClick={props.onRow ? () => props.onRow!(i) : undefined} title={r.sub ? `${r.label} — ${r.sub}` : r.label}>
            {r.label}
          </button>
        ))}
      </div>
      <div className="heatmap-plot">
        <canvas ref={canvas} style={{ width: "100%", height: props.rows.length * rowH }} onMouseMove={onMove} onMouseLeave={() => setTip(null)} onClick={() => tip && props.onRow?.(tip.r)} role="img" aria-label="activity by hour" />
        {tip && (
          // (Toward the middle: past it, it'd run off the card.)
          <div className="tip" style={{ ...(tip.x > tip.w / 2 ? { right: tip.w - tip.x + 12 } : { left: tip.x + 12 }), ...(tip.y > tip.h / 2 && tip.h > 120 ? { bottom: tip.h - tip.y + 8 } : { top: tip.y + 8 }) }}>
            <b>{props.rows[tip.r].label}</b>
            <div>{props.colLabel(tip.c)}</div>
            <div>{props.valueText(props.rows[tip.r].v[tip.c])}</div>
          </div>
        )}
      </div>
    </div>
  );
}

// ── who's connected with whom ────────────────────────────────────────────────

export interface Node {
  id: string;
  label: string;
  sub?: string;
  weight: number;
  color?: string;
}

/**
 * Two columns of nodes and weighted links between them (radios ↔
 * talkgroups). Hover a node: its links stand out, the rest fade.
 */
export function Bipartite(props: { left: Node[]; right: Node[]; edges: { a: string; b: string; w: number }[]; onClick?: (n: Node, side: "left" | "right") => void; leftTitle?: string; rightTitle?: string }) {
  const [hot, setHot] = useState<string | null>(null);
  const rowH = 22;
  const H = Math.max(props.left.length, props.right.length) * rowH + 8;
  const W = 640;
  const xl = 200;
  const xr = W - 200;
  const yl = (i: number) => 4 + rowH * i + rowH / 2 + ((Math.max(props.left.length, props.right.length) - props.left.length) * rowH) / 2;
  const yr = (i: number) => 4 + rowH * i + rowH / 2 + ((Math.max(props.left.length, props.right.length) - props.right.length) * rowH) / 2;
  const li = new Map(props.left.map((n, i) => [n.id, i]));
  const ri = new Map(props.right.map((n, i) => [n.id, i]));
  const maxW = Math.max(1, ...props.edges.map((e) => e.w));
  const linked = (id: string) => !hot || hot === id || props.edges.some((e) => (e.a === hot && e.b === id) || (e.b === hot && e.a === id));
  const gid = useId();
  return (
    <div className="bip">
      <div className="bip-titles small muted">
        <span>{props.leftTitle}</span>
        <span>{props.rightTitle}</span>
      </div>
      <svg viewBox={`0 0 ${W} ${H}`} style={{ width: "100%", height: H }} role="img" aria-label="who talks on what">
        <defs>
          <linearGradient id={`${gid}g`} x1="0" x2="1">
            <stop offset="0" stopColor="var(--series-1)" />
            <stop offset="1" stopColor="var(--series-3)" />
          </linearGradient>
        </defs>
        {props.edges.map((e, k) => {
          const a = li.get(e.a);
          const b = ri.get(e.b);
          if (a === undefined || b === undefined) return null;
          const on = !hot || e.a === hot || e.b === hot;
          const y1 = yl(a);
          const y2 = yr(b);
          return (
            <path
              key={k}
              d={`M${xl},${y1} C${(xl + xr) / 2},${y1} ${(xl + xr) / 2},${y2} ${xr},${y2}`}
              fill="none"
              stroke={`url(#${gid}g)`}
              strokeWidth={1 + (e.w / maxW) * 6}
              opacity={on ? 0.55 : 0.06}
            >
              <title>{`${props.left[a].label} ↔ ${props.right[b].label}: ${e.w}`}</title>
            </path>
          );
        })}
        {props.left.map((n, i) => (
          <g key={n.id} className={`bip-node${linked(n.id) ? "" : " faded"}`} onMouseEnter={() => setHot(n.id)} onMouseLeave={() => setHot(null)} onClick={() => props.onClick?.(n, "left")}>
            {n.sub && <title>{`${n.label} — ${n.sub}`}</title>}
            <rect x={0} y={yl(i) - rowH / 2 + 2} width={xl - 8} height={rowH - 4} rx={4} className="bip-hit" />
            <text x={xl - 14} y={yl(i) + 4} textAnchor="end" className="bip-label">
              {n.label}
            </text>
            <circle cx={xl - 4} cy={yl(i)} r={4 + Math.min(4, Math.sqrt(n.weight) / 2)} fill={n.color ?? "var(--series-1)"} className="ring" />
          </g>
        ))}
        {props.right.map((n, i) => (
          <g key={n.id} className={`bip-node${linked(n.id) ? "" : " faded"}`} onMouseEnter={() => setHot(n.id)} onMouseLeave={() => setHot(null)} onClick={() => props.onClick?.(n, "right")}>
            {n.sub && <title>{`${n.label} — ${n.sub}`}</title>}
            <rect x={xr + 8} y={yr(i) - rowH / 2 + 2} width={W - xr - 8} height={rowH - 4} rx={4} className="bip-hit" />
            <circle cx={xr + 4} cy={yr(i)} r={4 + Math.min(4, Math.sqrt(n.weight) / 2)} fill={n.color ?? "var(--series-3)"} className="ring" />
            <text x={xr + 14} y={yr(i) + 4} className="bip-label">
              {n.label}
            </text>
          </g>
        ))}
      </svg>
    </div>
  );
}

/**
 * One radio at the centre, the talkgroups it uses on the inner ring and
 * the radios it's heard with on the outer, each sized by how often.
 */
export function RadialEgo(props: { center: { label: string; sub?: string }; inner: Node[]; outer: Node[]; onClick?: (n: Node, ring: "inner" | "outer") => void }) {
  const [hot, setHot] = useState<string | null>(null);
  const S = 420;
  const c = S / 2;
  const r1 = 95;
  const r2 = 175;
  const place = (ns: Node[], r: number, off: number) =>
    ns.map((n, i) => {
      const a = off + (i / Math.max(1, ns.length)) * Math.PI * 2 - Math.PI / 2;
      return { n, x: c + r * Math.cos(a), y: c + r * Math.sin(a), a };
    });
  const inner = place(props.inner, r1, 0);
  const outer = place(props.outer, r2, Math.PI / Math.max(2, props.outer.length));
  const maxI = Math.max(1, ...props.inner.map((n) => n.weight));
  const maxO = Math.max(1, ...props.outer.map((n) => n.weight));
  const node = (p: { n: Node; x: number; y: number; a: number }, ring: "inner" | "outer", max: number) => {
    const rad = 5 + (p.n.weight / max) * (ring === "inner" ? 11 : 8);
    const right = Math.cos(p.a) >= 0;
    return (
      <g key={`${ring}${p.n.id}`} className={`ego-node${hot && hot !== p.n.id ? " faded" : ""}`} onMouseEnter={() => setHot(p.n.id)} onMouseLeave={() => setHot(null)} onClick={() => props.onClick?.(p.n, ring)}>
        <title>{`${p.n.label}${p.n.sub ? ` — ${p.n.sub}` : ""}: ${p.n.weight}`}</title>
        <line x1={c} y1={c} x2={p.x} y2={p.y} className="ego-link" strokeWidth={1 + (p.n.weight / max) * 4} opacity={hot === p.n.id ? 0.9 : 0.35} stroke={ring === "inner" ? "var(--series-1)" : "var(--series-3)"} />
        <circle cx={p.x} cy={p.y} r={rad} fill={ring === "inner" ? "var(--series-1)" : "var(--series-3)"} className="ring" />
        <text x={p.x + (right ? rad + 4 : -rad - 4)} y={p.y + 4} textAnchor={right ? "start" : "end"} className="ego-label">
          {p.n.label}
        </text>
      </g>
    );
  };
  return (
    <svg viewBox={`-90 0 ${S + 180} ${S}`} className="ego" role="img" aria-label={`${props.center.label}: talkgroups and radios`}>
      <circle cx={c} cy={c} r={r1} className="ego-orbit" />
      <circle cx={c} cy={c} r={r2} className="ego-orbit" />
      {outer.map((p) => node(p, "outer", maxO))}
      {inner.map((p) => node(p, "inner", maxI))}
      <circle cx={c} cy={c} r={30} className="ego-center" />
      <text x={c} y={c + 2} textAnchor="middle" className="ego-center-label">
        {props.center.label}
      </text>
      {props.center.sub && (
        <text x={c} y={c + 16} textAnchor="middle" className="ego-center-sub">
          {props.center.sub}
        </text>
      )}
    </svg>
  );
}

// ── layout ───────────────────────────────────────────────────────────────────

/** What, inside a card, does something of its own when clicked. */
const OWN_CLICK = "a, button, input, select, textarea, label, summary, [role=button], [role=tab], [role=radio], canvas, .bip-node, .ego-node, .heatstrip, .opens, .card-detail";

/**
 * A card: title, a status light and why, actions, and a body. `open` /
 * `onToggle`: a part that expands for detail (remembered per `id`).
 */
/**
 * Text that may be long with nowhere to break (a SoapySDR source's label is
 * its device arguments): cut off with an ellipsis where it doesn't fit, the
 * whole of it on hover (#210). `title`: more than the text on hover (a source
 * shown by kind and name: its whole label).
 */
export function Clip({ text, className, title }: { text: string; className?: string; title?: string }) {
  return (
    <span className={`clip${className ? ` ${className}` : ""}`} title={title ?? text}>
      {text}
    </span>
  );
}

/** `text` at most `max` characters, the middle cut (an option in a list can't be cut by CSS); the whole goes in its title. */
export function shorten(text: string, max = 56): string {
  if (text.length <= max) return text;
  const head = Math.ceil((max - 1) * 0.6);
  return `${text.slice(0, head)}…${text.slice(text.length - (max - 1 - head))}`;
}

export function Card(props: { title: ReactNode; level?: Level; why?: string; onWhy?: () => void; actions?: ReactNode; children?: ReactNode; className?: string; onTitle?: () => void; detail?: ReactNode; id?: string }) {
  const key = props.id ? `trp.card.${props.id}` : null;
  const [open, setOpen] = useState(() => {
    try {
      return key ? localStorage.getItem(key) === "1" : false;
    } catch {
      return false;
    }
  });
  const toggle = () => {
    setOpen(!open);
    try {
      if (key) localStorage.setItem(key, open ? "0" : "1");
    } catch {
      // Not remembered.
    }
  };
  // A card that opens something opens it from anywhere on it, except what
  // does something of its own or text being selected.
  const go = props.onTitle;
  const onCard = go
    ? (e: React.MouseEvent) => {
        if (e.defaultPrevented || (e.target as Element).closest(OWN_CLICK) || window.getSelection()?.toString()) return;
        go();
      }
    : undefined;
  return (
    <section className={`card${props.level ? ` card-${props.level}` : ""}${go ? " card-opens" : ""}${props.className ? ` ${props.className}` : ""}`} onClick={onCard}>
      <header className="card-head">
        <div className="card-title">
          {props.level && props.level !== "idle" && <Light level={props.level} title={props.why} />}
          {props.onTitle ? (
            <button className="linkish" onClick={props.onTitle}>
              <h3 title={typeof props.title === "string" ? props.title : undefined}>{props.title}</h3>
            </button>
          ) : (
            <h3 title={typeof props.title === "string" ? props.title : undefined}>{props.title}</h3>
          )}
        </div>
        <div className="row">{props.actions}</div>
      </header>
      {/* (A warning that says where what it's about is listed links there.) */}
      {props.why && props.level && props.level !== "ok" && props.level !== "idle" && (
        <p className={`why why-${props.level}`}>
          {props.onWhy ? (
            <button className="linkish why-link" onClick={props.onWhy}>
              {props.why} <span aria-hidden="true">→</span>
            </button>
          ) : (
            props.why
          )}
        </p>
      )}
      {props.children}
      {props.detail && (
        <>
          <button className="card-more" onClick={toggle} aria-expanded={open}>
            {open ? "Less ▴" : "More ▾"}
          </button>
          {open && <div className="card-detail">{props.detail}</div>}
        </>
      )}
    </section>
  );
}

/** A row of choices (a time span, a system). */
export function Choice<T extends string>(props: { value: T; options: { v: T; label: string }[]; onChange: (v: T) => void; label?: string }) {
  return (
    <div className="choice" role="radiogroup" aria-label={props.label}>
      {props.options.map((o) => (
        <button key={o.v} role="radio" aria-checked={props.value === o.v} className={props.value === o.v ? "on" : ""} onClick={() => props.onChange(o.v)}>
          {o.label}
        </button>
      ))}
    </div>
  );
}

/**
 * A drilled-down page's way back up (to every system, every source, or the
 * system a talkgroup is on), with what picks within the page beside it (a
 * site). The same on every page that drills down.
 */
export function BackBar({ to, onBack, children }: { to: string; onBack: () => void; children?: ReactNode }) {
  return (
    <div className="row back-bar">
      <button className="btn ghost small" onClick={onBack}>
        ← {to}
      </button>
      {children}
    </div>
  );
}

/**
 * A number in a line of text, set apart from its words: the value bold and
 * in text colour, the unit small and muted. `level` colours the value
 * (a problem reads at a glance). Never write a figure into a sentence.
 */
export function Fig(props: { v: ReactNode; u?: string; level?: Level; title?: string }) {
  return (
    <span className={`fig${props.level && props.level !== "ok" && props.level !== "idle" ? ` fig-${props.level}` : ""}`} title={props.title}>
      <b>{props.v}</b>
      {props.u && <small>{props.u}</small>}
    </span>
  );
}

/**
 * Figures side by side, each a short muted label over (or beside, `inline`)
 * its value: the infographic way to say what a sentence would.
 * `{ k: "AutoTune", v: "+0.47", u: "ppm" }`.
 */
export function Figs(props: { items: ({ k: string; v: ReactNode; u?: string; level?: Level; title?: string } | null | false | undefined)[]; inline?: boolean }) {
  return (
    <dl className={`figs${props.inline ? " inline" : ""}`}>
      {props.items.filter((x): x is { k: string; v: ReactNode; u?: string; level?: Level; title?: string } => !!x).map((x) => (
        <div key={x.k} title={x.title}>
          <dt>{x.k}</dt>
          <dd>
            <Fig v={x.v} u={x.u} level={x.level} />
          </dd>
        </div>
      ))}
    </dl>
  );
}

/**
 * The longer why behind a label, out of the way: an ⓘ that shows it on
 * hover or focus. For the rare setting that can't be made obvious; first
 * try a clearer label, a picture or a better control.
 */
export function Info({ children, label = "More" }: { children: ReactNode; label?: string }) {
  return (
    // (Inside a label, a click on it mustn't tick the label's checkbox.)
    <span className="info" tabIndex={0} role="note" aria-label={label} onClick={(e) => e.preventDefault()}>
      <svg viewBox="0 0 16 16" aria-hidden="true">
        <circle cx="8" cy="8" r="6.5" fill="none" stroke="currentColor" strokeWidth="1.3" />
        <path d="M8 7v4.2M8 4.6v.1" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" />
      </svg>
      <span className="info-pop" role="tooltip">
        {children}
      </span>
    </span>
  );
}

/** A hint that grows intuition: what a figure means, what's normal. */
export function Hint({ children }: { children: ReactNode }) {
  return <p className="hint">{children}</p>;
}
