// How well the radios capture the air: each source's noise floor, headroom
// (how close to clipping), frequency error against the control channels,
// dropped samples — then, for one source, its band: the floor across it, each
// channel's power above the floor, the waterfall, and how all of it went over
// time.

import { useState } from "react";
import { autoTuneOn, formatGain, formatMhz, placeText, SOURCE_KINDS, sourceIndex, sourceTitle, systemColor, usableHalfWidth } from "../config.ts";
import { can, mayEdit, releaseRadio, setView, tuneGain, tuneStop, useApp, useTopic, web, type AppState } from "../controller.ts";
import { BackBar, Card, Choice, Fig, Figs, Hint, Info, LiveSpark, Meter, Stat, TimeSeries, useWidth, type Line } from "../charts.tsx";
import { compact, dur, num, signed } from "../fmt.ts";
import type { ChannelSnapshot, GainSetting, Source, SourceStatus, StatsRange } from "../protocol.ts";
import { lossKinds } from "../rules.ts";
import { Waterfall, type CcMark } from "../Waterfall.tsx";
import { AdviceNote, useHeard, useSourceAdvice } from "../sourceAdvice.tsx";
import { THRESHOLDS } from "../problems.gen.ts";
import { deliveredRate, gainOff, K, onRadio, openedSerial, PROBLEM_LIGHT, problemsOf, recentAvg, running, runningSites, sourceHealth, sourceHover, sourceName, UNUSED_SOURCE_WHY, useHistory, useRanges, val } from "./data.ts";
import { adjacentCcMarks, ccMarks } from "./Systems.tsx";
import { systemChoices } from "./Calls.tsx";
import { channelWhat, quality } from "./Decode.tsx";
import { IqCaptureCard } from "./IqCapture.tsx";
import { sinceLabel, sourceCounts } from "./counts.ts";
import { TableWrap } from "../scrollRow.tsx";

/** A radio's gain as Setup has it, and what the radio is set to when that differs (`set`). */
export function gainLine(c: Source | undefined, set?: string | null): string {
  return set ? `${gainText(c)} · set to ${set}` : gainText(c);
}

/** A source's gain setting, as configured. */
function gainText(c: Source | undefined): string {
  if (!c) return "—";
  switch (c.type) {
    case "rtlsdr":
      return c.agc ? "AGC" : `${formatGain(c.gainDb)} dB`;
    case "spyserver":
      return `step ${c.gain}${c.digitalGainDb !== undefined ? ` · digital ${c.digitalGainDb} dB` : ""}`;
    case "usrp":
      return c.agc ? "AGC" : `${formatGain(c.gainDb)} dB${c.antenna ? ` · ${c.antenna}` : ""}`;
    case "airspy":
    case "hydrasdr":
      return c.gainMode === "manual" ? (c.agc ? `AGC (VGA ${c.vgaStep})` : `LNA ${c.lnaStep} · mixer ${c.mixerStep} · VGA ${c.vgaStep}`) : `${c.gainMode} ${c.gainStep}`;
    case "bladerf":
      return c.agc ? "AGC" : `${c.gainDb} dB${c.biasTee ? " · bias-T" : ""}`;
    case "hackrf":
      return `LNA ${c.lnaDb} · VGA ${c.vgaDb}${c.amp ? " · amp" : ""}${c.biasTee ? " · bias-T" : ""}`;
    case "soapy":
      return c.agc ? "AGC" : c.gainDb !== null ? `${formatGain(c.gainDb)} dB` : Object.entries(c.gains ?? {}).map(([k, v]) => `${k} ${formatGain(v)}`).join(" · ") || "default";
    case "file":
      return "capture file";
    case "stream":
      return "none (a stream)";
  }
}

/** One source: floor, headroom, frequency error, drops. `compact`: the overview's size. */
export function SourceCard({ s, src, i, compact: small }: { s: AppState; src: SourceStatus; i: number; compact?: boolean }) {
  const h = sourceHealth(s, src);
  const off = gainOff(s, src);
  // Its place in Setup now, for its name and gain (both taken while recording).
  const k = s.config ? sourceIndex(s.config, src.id) : -1;
  const noise = val(s, K.src(src, "noise"));
  const peak = val(s, K.src(src, "peak"));
  const clip = val(s, K.src(src, "clipPct"));
  const drops = recentAvg(K.src(src, "dropped"), 60) ?? 0;
  // A radio over the network: how late its samples came in the last second, against the link at its best.
  const late = val(s, K.src(src, "lateMs"));
  // Its totals since start, or since this browser's Reset counts.
  const n = sourceCounts(s, src);
  // A stream: audio, demodulated already — no band, gain, crystal or ADC to show.
  const audio = !!SOURCE_KINDS[src.settings.type]?.audio;
  const rate = deliveredRate(src.rateMeasured, src.rateHz);
  // Its rate off: the recorder's problem, at its level.
  const rateOff = problemsOf(s, "source", src.id).find((p) => p.what.kind === "rateOff");
  // Called by its title and kind ("Source 2 (roof) · SoapySDR"); its label, the radio (a SoapySDR's whole device arguments), on hover.
  const name = sourceName(s, src);
  const sn = openedSerial(src);
  // A radio (not a capture file or a stream) can be released while recording, to swap or look at it.
  const releasable = SOURCE_KINDS[src.settings.type].radio && mayEdit() && can("releaseRadio") && running(s) && !src.ended;
  return (
    <Card title={<span title={sourceHover(src)}>{name}</span>} level={h.level} why={h.why} onTitle={() => setView("rf", i)} actions={<>{sn && <span className="badge-kind" title={sn.first ? "Names no serial: the first free radio, this one" : "The serial it opened"}>SN {sn.serial}{sn.first ? " · first free" : ""}</span>}<span className="badge-kind">{audio ? `Audio · ${num(src.rateHz / 1e3, 0)} kHz` : `${formatMhz(src.centerHz, 3)} MHz · ${num(src.rateHz / 1e6, 2)} MS/s`}</span></>}>
      <div className={small ? "src-grid small" : "src-grid"}>
        <Stat
          label={audio ? "Quiet floor" : "Noise floor"}
          value={num(noise)}
          unit="dBFS"
          spark={<LiveSpark k={K.src(src, "noise")} color="var(--series-1)" minSpan={6} title={`${audio ? "Quiet floor" : "Noise floor"}, last 10 min`} />}
          hint={audio ? "Its audio's level between calls: a call opens when its rows' audio rises the squelch above it." : "Median power per FFT bin; rises with gain or interference."}
        />
        {!audio && (
        <div className="stat stat-kpi">
          <div className="stat-label">Headroom</div>
          <div className="stat-value">
            {peak === null ? "—" : num(-peak, 0)}
            <span className="stat-unit">dB</span>
          </div>
          <Meter value={peak === null ? null : peak + 60} max={60} zones={[54, 60 + THRESHOLDS.fullScaleDb]} title={`Peaks at ${num(peak)} dBFS`} label="peak level" />
          <div className="stat-sub">{clip ? <Figs inline items={[{ k: "Clipping", v: num(clip, 2), u: "%", level: off?.dir === "high" ? "warn" : undefined }]} /> : "No clipping"}</div>
        </div>
        )}
        {!audio && (
        <Stat
          label="Frequency error"
          value={src.errorPpm == null ? "—" : signed(src.errorPpm, 2)}
          unit="ppm"
          sub={
            <Figs
              items={[
                autoTuneOn(src.settings)
                  ? { k: src.tuneSeeded ? "AutoTune (last run)" : "AutoTune", v: signed(src.tunePpm ?? 0, 2), u: "ppm", title: "The correction AutoTune applies" }
                  : src.errorPpm == null
                    ? { k: "Needs", v: "digital signal", title: "Measured on a digital call or control channel (P25, NXDN)" }
                    : { k: "AutoTune", v: "off", title: "Not corrected" },
                src.clockPpm != null && { k: "Clock vs PC", v: signed(src.clockPpm, 2), u: "ppm", title: "The radio's sample clock against this computer's" },
              ]}
            />
          }
          spark={small ? undefined : <LiveSpark k={K.src(src, "ppm")} color="var(--series-2)" minSpan={1} title="Measured error, last 10 min" />}
          hint="Median of the last 20 measurements on control channels and digital calls. Steady: set ppm; drifting: temperature."
        />
        )}
        <Stat
          label="Dropped"
          value={compact(drops)}
          unit="samples/s"
          level={drops > 0 ? "bad" : undefined}
          sub={
            <Figs
              inline
              items={[
                { k: sinceLabel(s), v: compact(n.dropped), level: n.dropped > 0 ? "warn" : undefined },
                // Where they went, once any did: each kind as the log says it (the recorder's LossKind).
                ...lossKinds().map(({ kind, label, cause }) => n.lost[kind] > 0 && { k: label, v: compact(n.lost[kind]), title: cause[0].toUpperCase() + cause.slice(1) }),
                late !== null && { k: "Link delay", v: num(late, 0), u: "ms", title: "How late its samples came in the last second, against the network link at its best: late, not lost" },
              ]}
            />
          }
          hint="Samples lost; calls lose audio. Under it, where they were counted: reported by the driver, dropped because the decoder fell behind (Queue full), or reported by nobody and found against the clock (Unreported: often USB or a busy computer). Over the network, Link delay: how late its samples came, against the link at its best."
        />
      </div>
      {src.released && (
        <div className="row src-note">
          <span className="chip">Released</span>
          <span className="muted">Closed while the others record on: swap or look at it, then Resume. Stop or the next Start opens it again too.</span>
        </div>
      )}
      {releasable && (!small || src.released) && <ReleaseRadio s={s} src={src} />}
      {src.unused && !src.released && (
        <div className="row src-note">
          <span className="chip warn">Unused</span>
          <span className="muted">Probably removable</span>
          <Info label="Why unused">{UNUSED_SOURCE_WHY}</Info>
        </div>
      )}
      {off?.dir === "low" && (
        <div className="row src-note">
          <span className="chip">Suggestion</span>
          <span className="muted">{off.why}</span>
        </div>
      )}
      {k >= 0 && !audio && (!small || off) && mayEdit() && can("tuneGain") && running(s) && !src.ended && !src.released && <TuneGain s={s} id={src.id} off={off?.dir ?? null} />}
      {!small && (
        <div className="row src-facts">
          {/* (Gain: Setup's — the desktop recorder takes a new gain while recording.) */}
          <Figs
            inline
            items={[
              !audio && { k: "Gain", v: gainLine(k >= 0 ? s.config!.sources[k] : src.settings, src.gainSet) },
              { k: "Rate", v: rate.v, u: rate.u, level: rateOff && PROBLEM_LIGHT[rateOff.level] },
              // How its decoding keeps up: busy nearly all the time, it can't; with its queue full, blocks are dropped.
              src.decodingPct != null && { k: "Decoding", v: num(src.decodingPct, 0), u: "% busy", level: src.decodingPct >= 95 ? "bad" : src.decodingPct >= 80 ? "warn" : undefined, title: "The share of the time its decoding thread was busy, last few seconds" },
              src.queuePct != null && { k: "Queue", v: num(src.queuePct, 0), u: "% full", level: src.queuePct >= 100 ? "bad" : src.queuePct >= 50 ? "warn" : undefined, title: "Its queue to the decoder at its fullest, last few seconds: full, and blocks are dropped" },
              src.waitedMs != null && { k: "Waited", v: num(src.waitedMs, 0), u: "ms", title: "The longest a block took from its driver to its decoder, last few seconds" },
              n.errors > 0 && { k: "Errors", v: n.errors, level: "bad", title: src.lastError ?? undefined },
              // Failed, no samples since: for how long, and when it's tried again.
              src.downS != null && { k: "Down", v: dur(Date.now() / 1000 - src.downS), level: "bad" },
              src.downS != null && src.retryS != null && { k: "Retry in", v: dur(src.retryS - Date.now() / 1000) },
            ]}
          />
          {n.errors > 0 && src.lastError && <span className="muted small">{src.lastError}</span>}
        </div>
      )}
    </Card>
  );
}

/** Release / Resume for radio `src` while recording, and what's on it (what releasing it cuts). */
function ReleaseRadio({ s, src }: { s: AppState; src: SourceStatus }) {
  const on = onRadio(s, src);
  return (
    <div className="row src-note">
      {src.released ? (
        <button className="btn primary small" title="Open the radio again, at the centre and gain it had" onClick={() => releaseRadio(src.id, false)}>
          Resume
        </button>
      ) : (
        <button className="btn ghost small" title="Close the radio so it can be swapped or looked at; the other radios record on. Not saved." onClick={() => releaseRadio(src.id, true)}>
          Release
        </button>
      )}
      <span className="muted">{on.length ? `${src.released ? "Was on it" : "On it"}: ${on.join(", ")}` : "Nothing on it now"}</span>
    </div>
  );
}

/** A gain setting as the recorder writes it (gain::Setting's Display): "LNA 10 · MIX 7 · VGA 7", "linearity 14", "AMP off", "28 dB". */
export function gainSettingText(g: GainSetting | undefined): string {
  if (!g?.length) return "—";
  const stage: Record<string, string> = { lna: "LNA", mixer: "MIX", vga: "VGA", pga: "PGA" };
  return g.map(([k, v]) => (k === "amp" ? `AMP ${v > 0 ? "on" : "off"}` : stage[k] ? `${stage[k]} ${v}` : k === "step" ? `step ${v}` : `${v} dB`)).join(" · ");
}

/**
 * Source `id`'s gain tuned by what its systems decode (tuneGain, the
 * best kept): the button, then how it's going (`tune`) and how it ended. `off`:
 * the gain looks low or high (gainOff), so the button stands out.
 */
function TuneGain({ s, id, off }: { s: AppState; id: number; off: "low" | "high" | null }) {
  const t = s.tune;
  const busy = t?.phase === "running";
  const mine = t?.source === id ? t : null;
  if (mine && busy)
    return (
      <div className="row src-tune">
        <span className="chip warn">Tuning</span>
        <Figs
          inline
          items={[
            { k: "Elapsed", v: dur(mine.elapsedS), u: `of ~${dur(mine.estimateS)}` },
            { k: "Tried", v: mine.tried.length },
            { k: mine.now ? "Trying" : "From", v: gainSettingText(mine.now ?? mine.start) },
          ]}
        />
        <button className="btn ghost small" onClick={tuneStop} title="The radio goes back as it was">
          Stop
        </button>
      </div>
    );
  const kept = mine?.tried.filter((x) => x.kept).length ?? 0;
  return (
    <div className="row src-tune">
      <button className={off ? "btn primary small" : "btn ghost small"} disabled={busy} title={busy ? `Tuning ${t?.radio}` : "Try gains on the air, scored by decoding; keeps the best"} onClick={() => tuneGain(id)}>
        Tune gain
      </button>
      {mine && (
        <Figs
          inline
          items={[
            mine.phase === "done"
              ? mine.best
                ? { k: mine.applied ? "Kept" : "Best", v: gainSettingText(mine.best), level: mine.applied ? undefined : "warn", title: mine.tried.at(-1)?.cmp?.snr ? `SNR ${signed(mine.tried.at(-1)!.cmp!.snr!.diff, 1)} dB` : undefined }
                : { k: "Best", v: mine.outdated ? "changed since" : "as it is", title: "No gain tried decoded better" }
              : { k: "Tuning", v: mine.phase, level: mine.phase === "failed" ? "bad" : "warn", title: mine.error },
            { k: "Tried", v: mine.tried.length, title: `${kept} kept` },
            { k: "Took", v: dur(mine.elapsedS) },
          ]}
        />
      )}
      {mine?.error && <span className="muted small">{mine.error}</span>}
    </div>
  );
}

// ── coverage: the band ─────────────────────────────────────────────────────────────────

/** The radio bands, by their edges (Hz); anything between them gets a row per 100 MHz. */
const BANDS: { lo: number; hi: number; label: string }[] = [
  { lo: 0, hi: 88e6, label: "VHF low" },
  { lo: 136e6, hi: 174e6, label: "VHF" },
  { lo: 216e6, hi: 222e6, label: "220 MHz" },
  { lo: 380e6, hi: 520e6, label: "UHF" },
  { lo: 698e6, hi: 806e6, label: "700 MHz" },
  { lo: 806e6, hi: 902e6, label: "800 MHz" },
  { lo: 902e6, hi: 960e6, label: "900 MHz" },
];

/** The band a frequency is in, as a label. */
function bandOf(hz: number): string {
  const b = BANDS.find((b) => hz >= b.lo && hz < b.hi);
  return b ? b.label : `${Math.floor(hz / 1e8) * 100} MHz`;
}

/** One band's row: its sources' passbands, with the control channels, conventional channels and calls in it. */
function BandRow({ s, label, sources, ccs, conv, calls }: {
  s: AppState;
  label: string;
  sources: SourceStatus[];
  ccs: CcMark[];
  conv: { hz: number; name: string; label: string }[];
  calls: AppState["calls"];
}) {
  // Spans the passbands, and any channel off them; a bare channel or two gets 100 kHz either side.
  const edges = [...sources.flatMap((x) => [x.centerHz - x.rateHz / 2, x.centerHz + x.rateHz / 2]), ...ccs.map((c) => c.hz), ...conv.map((c) => c.hz), ...calls.map((c) => c.freqHz)];
  let lo = Math.min(...edges);
  let hi = Math.max(...edges);
  if (hi - lo < 200e3) [lo, hi] = [(lo + hi) / 2 - 100e3, (lo + hi) / 2 + 100e3];
  // (Drawn in the width it's shown at: its labels keep their shape.)
  const [measure, W] = useWidth(1000);
  const x = (hz: number) => ((hz - lo) / (hi - lo)) * W;
  return (
    <svg ref={measure} viewBox={`0 0 ${W} 74`} className="band-svg" role="img" aria-label={`${label}: sources and channels by frequency`}>
      <text x={2} y={10} className="axis">
        {label}
      </text>
      {sources.map((src, i) => {
        // Usable: half the band less the source's guard at each edge (as the recorder reckons it).
        const half = usableHalfWidth(src.rateHz, src.settings.guardHz);
        return (
          <g key={i}>
            <rect x={x(src.centerHz - src.rateHz / 2)} width={x(src.centerHz + src.rateHz / 2) - x(src.centerHz - src.rateHz / 2)} y={30} height={20} rx={4} className="band-src" />
            <rect x={x(src.centerHz - half)} width={x(src.centerHz + half) - x(src.centerHz - half)} y={30} height={20} rx={4} className="band-usable">
              <title>{`${sourceName(s, src)} (${src.label}): ${formatMhz(src.centerHz - src.rateHz / 2, 3)}–${formatMhz(src.centerHz + src.rateHz / 2, 3)} MHz (usable ${formatMhz(src.centerHz - half, 3)}–${formatMhz(src.centerHz + half, 3)})`}</title>
            </rect>
          </g>
        );
      })}
      {conv.map((c, i) => (
        <line key={`v${i}`} x1={x(c.hz)} x2={x(c.hz)} y1={30} y2={50} className="band-conv" vectorEffect="non-scaling-stroke">
          <title>{`${c.name}${c.label ? ` · ${c.label}` : ""} · ${formatMhz(c.hz)} MHz`}</title>
        </line>
      ))}
      {calls.map((c) => (
        <line key={`c${c.id}`} x1={x(c.freqHz)} x2={x(c.freqHz)} y1={22} y2={58} className={`band-call ${c.state}`} vectorEffect="non-scaling-stroke">
          <title>{`${c.systemName} TG ${c.alphaTag || c.talkgroup} · ${formatMhz(c.freqHz)} MHz · ${c.state}`}</title>
        </line>
      ))}
      {ccs.map((c) => (
        <g key={`${c.faint ? "a" : "cc"}${c.hz}`}>
          <line x1={x(c.hz)} x2={x(c.hz)} y1={14} y2={56} stroke={c.color} strokeWidth={c.faint ? 2 : 3} className={c.faint ? "band-adj" : undefined} vectorEffect="non-scaling-stroke">
            <title>{`${c.title} · ${formatMhz(c.hz)} MHz`}</title>
          </line>
        </g>
      ))}
      <text x={2} y={70} className="axis">
        {formatMhz(lo, 3)}
      </text>
      <text x={W - 2} y={70} textAnchor="end" className="axis">
        {formatMhz(hi, 3)} MHz
      </text>
    </svg>
  );
}

/**
 * Every source's passband, with the control channels, conventional channels
 * and calls on it: a row per radio band in use, each on its own axis, so a
 * UHF source and an 800 MHz one aren't slivers at the ends of one.
 */
function BandOverview({ s }: { s: AppState }) {
  if (!s.sources.length) return null;
  const adjacent = adjacentCcMarks(s);
  const ccs = [...ccMarks(s.config, runningSites(s.status?.systems ?? [])), ...adjacent];
  const conv = (s.config?.conventional ?? []).flatMap((c) => c.channels.filter((ch) => ch.enabled).map((ch) => ({ hz: ch.freqHz, name: c.shortName, label: ch.name })));
  // The bands in use, low to high; a source straddling two goes in the one its center's in.
  const lows = new Map<string, number>();
  for (const hz of [...s.sources.map((x) => x.centerHz), ...ccs.map((c) => c.hz), ...conv.map((c) => c.hz), ...s.calls.map((c) => c.freqHz)]) {
    const b = bandOf(hz);
    lows.set(b, Math.min(lows.get(b) ?? hz, hz));
  }
  const bands = [...lows.keys()].sort((a, b) => lows.get(a)! - lows.get(b)!);
  return (
    <Card title="Coverage" className="band">
      {bands.map((b) => (
        <BandRow
          key={b}
          s={s}
          label={b}
          sources={s.sources.filter((x) => bandOf(x.centerHz) === b)}
          ccs={ccs.filter((c) => bandOf(c.hz) === b)}
          conv={conv.filter((c) => bandOf(c.hz) === b)}
          calls={s.calls.filter((c) => bandOf(c.freqHz) === b)}
        />
      ))}
      <div className="legend small">
        <span>
          <i className="sw-src" />
          Source (darker: usable)
        </span>
        <span>
          <i className="sw-cc" />
          Control channel
        </span>
        {adjacent.length > 0 && (
          <span title="An adjacent site's control channel, labelled WACN:System:RFSS-site">
            <i className="sw-adj" />
            Adjacent site
          </span>
        )}
        <span>
          <i className="sw-rec" />
          Recording
        </span>
        <span>
          <i className="sw-mon" />
          Followed, not recorded
        </span>
        {conv.length > 0 && (
          <span>
            <i className="sw-conv" />
            Conventional
          </span>
        )}
      </div>
    </Card>
  );
}

/** The floor across the band (bars) and each channel's power above it (stems). */
function ChannelPlot({ profile, channels, src, color }: { profile: number[]; channels: ChannelSnapshot[]; src: SourceStatus; color: (sys: string) => string }) {
  const [measure, W] = useWidth(1000);
  const H = 180;
  const all = [...profile, ...channels.map((c) => c.powerDb)];
  const lo = Math.floor(Math.min(...profile) - 3);
  const hi = Math.ceil(Math.max(...all) + 3);
  const y = (db: number) => H - 18 - ((db - lo) / Math.max(1, hi - lo)) * (H - 30);
  const x = (hz: number) => ((hz - (src.centerHz - src.rateHz / 2)) / src.rateHz) * W;
  const bw = W / profile.length;
  return (
    <svg ref={measure} viewBox={`0 0 ${W} ${H}`} className="chplot" role="img" aria-label="noise floor and channel power">
      {profile.map((p, i) => (
        <rect key={i} x={i * bw + 1} width={bw - 2} y={y(p)} height={H - 18 - y(p)} className="floor-bar">
          <title>{`${formatMhz(src.centerHz - src.rateHz / 2 + (i + 0.5) * (src.rateHz / profile.length), 3)} MHz: floor ${num(p)} dBFS`}</title>
        </rect>
      ))}
      {channels.map((c) => (
        <g key={`${c.system}${c.freqHz}`}>
          <line x1={x(c.freqHz)} x2={x(c.freqHz)} y1={y(c.noiseDb)} y2={y(c.powerDb)} stroke={color(c.system)} strokeWidth={2} vectorEffect="non-scaling-stroke" />
          <circle cx={x(c.freqHz)} cy={y(c.powerDb)} r={c.kind === "control" ? 6 : 4} fill={color(c.system)} className="ring" />
          <title>{`${c.system} ${c.kind} · ${formatMhz(c.freqHz)} MHz · ${num(c.snrDb)} dB above the floor${c.offsetHz !== null ? ` · ${signed(c.offsetHz, 0)} Hz off` : ""}`}</title>
        </g>
      ))}
      <text x={4} y={H - 4} className="axis">
        {formatMhz(src.centerHz - src.rateHz / 2, 3)}
      </text>
      <text x={W - 4} y={H - 4} textAnchor="end" className="axis">
        {formatMhz(src.centerHz + src.rateHz / 2, 3)} MHz
      </text>
      <text x={4} y={12} className="axis">
        {hi} dBFS
      </text>
    </svg>
  );
}

/** A source's waterfall shown or not (remembered in this browser; on at first). */
function useWaterfallOn(i: number): [boolean, (on: boolean) => void] {
  const key = `trp.waterfall.${i}`;
  const [on, setOn] = useState(() => {
    try {
      return localStorage.getItem(key) !== "0";
    } catch {
      return true;
    }
  });
  const set = (v: boolean) => {
    setOn(v);
    try {
      localStorage.setItem(key, v ? "1" : "0");
    } catch {
      // Not remembered.
    }
  };
  return [on, set];
}

/**
 * A source's spectrum and waterfall, with the control channels and calls
 * marked. Its spectrum is only made (and sent) while it's shown.
 */
function SourceWaterfall({ s, i, title }: { s: AppState; i: number; title?: string }) {
  const src = s.sources[i];
  const [on, setOn] = useWaterfallOn(i);
  useTopic(on ? `spectrum:${i}` : null);
  const color = (sys: string) => systemColor(s.config, sys);
  const name = sourceName(s, src);
  return (
    <Card
      title={title ?? <span title={sourceHover(src)}>Waterfall · {name}</span>}
      className="wf-card"
      actions={
        <label className="toggle small">
          <input type="checkbox" checked={on} onChange={(e) => setOn(e.target.checked)} />
          <span>Show</span>
        </label>
      }
    >
      {on &&
        (s.spectra[i] ? (
          <Waterfall radio={s.spectra[i]} label={name} labelTitle={src.label} ccs={[...ccMarks(s.config, runningSites(s.status?.systems ?? [])), ...adjacentCcMarks(s)]} calls={s.calls} multi={systemChoices(s).length > 1} colorOf={color} />
        ) : (
          <div className="chart-empty">Waiting for the spectrum…</div>
        ))}
    </Card>
  );
}

function SourceDetail({ s, i }: { s: AppState; i: number }) {
  const src = s.sources[i];
  const [range, setRange] = useState<StatsRange>("24h");
  const ranges = useRanges();
  useTopic(`rf:${i}`);
  const k = (x: string) => K.src(src, x);
  const hist = useHistory([k("noise"), k("peak"), k("ppm"), k("tune"), k("dropped"), k("clipPct"), k("lateMs")].filter(Boolean), range, 360);
  // Over the network, its link's delay too: the recorder keeps it for no other source.
  const network = !!hist?.[k("lateMs")]?.v.some((v) => v !== null) || val(s, k("lateMs")) !== null;
  const d = s.rfDetail[i];
  const color = (sys: string) => systemColor(s.config, sys);
  const line = (key: string, label: string, c: string, extra: Partial<Line> = {}): Line => ({ label, color: c, data: hist?.[key] ?? null, ...extra });
  const offsets = (d?.channels ?? []).filter((c) => c.offsetHz !== null);
  const meanOffset = offsets.length ? offsets.reduce((a, c) => a + c.offsetHz! / c.freqHz, 0) / offsets.length : null;
  return (
    <div className="stack">
      <BackBar to="All sources" onBack={() => setView("rf")} />
      <SourceCard s={s} src={src} i={i} />
      <SourceWaterfall s={s} i={i} title="Waterfall" />
      <Card title="Across the band">
        {d ? <ChannelPlot profile={d.profile} channels={d.channels} src={src} color={color} /> : <div className="chart-empty">Measuring…</div>}
        <Hint>Bars: noise floor · Stems: channels (10+ dB above: clean)</Hint>
      </Card>
      {d && d.channels.length > 0 && (
        <Card title="Channels on this source">
          <TableWrap>
            <table className="calls">
              <thead>
                <tr>
                  <th>MHz</th>
                  <th>System</th>
                  <th>What</th>
                  <th>Power</th>
                  <th>Floor</th>
                  <th title="Power above the floor">SNR</th>
                  <th title="Carrier offset from nominal">Offset</th>
                  <th title="Eye opening (10+ clean) or phase error (under 10° clean)">Quality</th>
                </tr>
              </thead>
              <tbody>
                {d.channels.map((c) => (
                  <tr key={`${c.system}${c.freqHz}`}>
                    <td className="mono">{placeText(c.freqHz)}</td>
                    <td className="sys-name">
                      <span className="sys-dot" style={{ background: color(c.system) }} />
                      {c.system}
                    </td>
                    <td>{channelWhat(c)}</td>
                    <td className="mono">{num(c.powerDb)}</td>
                    <td className="mono">{num(c.noiseDb)}</td>
                    <td className="mono">
                      <span className={`snr ${c.snrDb >= 15 ? "ok" : c.snrDb >= 8 ? "warn" : "bad"}`}>{num(c.snrDb, 0)} dB</span>
                    </td>
                    <td className="mono">{c.offsetHz !== null ? `${signed(c.offsetHz, 0)} Hz` : "—"}</td>
                    <td className="mono">{quality(c)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </TableWrap>
          {meanOffset !== null && Math.abs(meanOffset * 1e6) > THRESHOLDS.ppmOff && (
            <p className="why why-warn">
              All carriers <Fig v={signed(meanOffset * 1e6, 1)} u="ppm" level="warn" /> off — set ppm or turn on AutoTune
            </p>
          )}
        </Card>
      )}
      <div className="row">
        <h2 className="section-title">Over time</h2>
        <span className="spacer" />
        <Choice value={range} options={ranges} onChange={setRange} label="Span" />
      </div>
      <div className="columns">
        <Card title="Noise floor and peaks, dBFS">
          <TimeSeries lines={[line(k("noise"), "Noise floor", "var(--series-1)", { band: true }), line(k("peak"), "Peak", "var(--series-2)")]} fmt={(v) => `${v.toFixed(0)}`} />
        </Card>
        <Card title="Frequency error, ppm">
          <TimeSeries lines={[line(k("ppm"), "Measured", "var(--series-2)", { band: true }), line(k("tune"), "Corrected", "var(--series-1)", { dashed: true })]} fmt={(v) => v.toFixed(2)} />
        </Card>
        <Card title="Dropped samples">
          {/* (Drops and clipping come in bursts: a band shows a step's worst, which its average hides.) */}
          <TimeSeries lines={[line(k("dropped"), "Dropped a second", "var(--critical)", { band: true })]} zero fmt={(v) => compact(v)} empty="No drops recorded." />
        </Card>
        <Card title="Clipping">
          <TimeSeries lines={[line(k("clipPct"), "Samples at full scale, %", "var(--serious)", { band: true })]} zero fmt={(v) => v.toFixed(2)} empty="No clipping recorded." />
        </Card>
        {network && (
          <Card title="Link delay, ms">
            {/* (A delay comes in bursts: a band shows a step's worst, which its average hides.) */}
            <TimeSeries lines={[line(k("lateMs"), "Later than the link at its best", "var(--series-3)", { band: true })]} zero fmt={(v) => v.toFixed(0)} empty="No delay recorded." />
          </Card>
        )}
      </div>
    </div>
  );
}

export function RfPage() {
  const s = useApp();
  const i = s.path[0] !== undefined ? Number(s.path[0]) : null;
  // (Suggested settings for the sources: said here, taken in Setup.)
  const adviceFor = running(s) && i === null ? s.config : null;
  const advice = useSourceAdvice(adviceFor, useHeard(adviceFor));
  if (!running(s) || !s.sources.length) {
    return (
      <div className="page">
        <p className="empty">Start recording to see the sources.</p>
        {s.config?.sources.map((src, k) => (
          <Card key={k} title={sourceTitle(s.config!, k)}>
            <Figs
              inline
              items={[
                { k: "Type", v: src.type },
                { k: "Centre", v: src.centerHz ? formatMhz(src.centerHz, 3) : "auto", u: src.centerHz ? "MHz" : undefined },
                { k: "Rate", v: num(src.rateHz / 1e6, 2), u: "MS/s" },
                { k: "Gain", v: gainText(src) },
              ]}
            />
          </Card>
        ))}
      </div>
    );
  }
  if (i !== null && s.sources[i]) return <SourceDetail s={s} i={i} />;
  return (
    <div className="page">
      {mayEdit() && <AdviceNote advice={advice} />}
      <BandOverview s={s} />
      {s.sources.map((src, k) => (
        <div key={k} className="src-row">
          <SourceCard s={s} src={src} i={k} />
          <SourceWaterfall s={s} i={k} />
        </div>
      ))}
      {!web && mayEdit() && <IqCaptureCard />}
    </div>
  );
}
