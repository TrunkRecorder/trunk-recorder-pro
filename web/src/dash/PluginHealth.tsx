// How the plugins are doing: each one's results minute by minute, its
// queue, how long uploads take, the services it talks to (up, degraded,
// down), and its process (restarts, events it was too slow for). Installing
// them and their settings are in Setup, on its Plugins tab.

import { useEffect, useState } from "react";
import { openSetup, pluginOn, useApp, type AppState } from "../controller.ts";
import { Card, Fig, Figs, LiveSpark, Light, Stat, StackedBars, TimeSeries } from "../charts.tsx";
import { ago, bytes, clockAt, compact, dur, ms, num, pct } from "../fmt.ts";
import type { PluginInfo, SeriesData } from "../protocol.ts";
import { pluginCounted, reasonText, sinceLabel } from "./counts.ts";
import { copyRuntime, shownCopies, stateOf } from "../Plugins.tsx";
import { isRecording } from "../controller.ts";
import { ENDPOINT_LEVEL, highest, K, perIn, perLive, pluginHealth, recentAvg, total, useHistory } from "./data.ts";

/** "packetsSent" → "Packets sent", "bytes_out" → "Bytes out". */
function humanize(key: string): string {
  const words = key
    .replace(/[_-]+/g, " ")
    .replace(/([a-z\d])([A-Z])/g, "$1 $2")
    .replace(/([A-Z]+)([A-Z][a-z])/g, "$1 $2")
    .trim()
    .split(/\s+/)
    .map((w) => (/^[A-Z\d]{2,}$/.test(w) ? w : w.toLowerCase()));
  const text = words.join(" ");
  return text.charAt(0).toUpperCase() + text.slice(1);
}

/** An extra metric's value: a number compactly, text as it is, anything else as JSON. */
function extraValue(v: unknown): string {
  if (typeof v === "number") return compact(v);
  if (typeof v === "string") return v;
  if (typeof v === "boolean") return v ? "yes" : "no";
  return JSON.stringify(v);
}

/**
 * How long its calls took to get there (the recorder's delivery timing, the same for every
 * plugin): from a call's end to the plugin's success, and its parts (held by delay rules,
 * waiting, the plugin's own upload). Averages over the last 5 minutes when there were
 * deliveries then, else the hour, from the running totals; the hour's longest.
 */
function useDelivery(id: string) {
  const parts = ["delivered", "ageMs", "heldMs", "uploads", "uploadMs", "waitMs"] as const;
  const hour = useHistory([...parts, "age"].map((k) => K.plg(id, k)), "1h", 60);
  const recent = recentAvg(K.plg(id, "delivered"), 300) ?? 0;
  const per = (sum: (typeof parts)[number], of: "delivered" | "uploads") =>
    recent > 0 ? perLive(K.plg(id, sum), K.plg(id, of), 300) : perIn(hour, K.plg(id, sum), K.plg(id, of));
  const delivered = total(hour?.[K.plg(id, "delivered")]) ?? 0;
  return {
    span: recent > 0 ? "5 min" : "hour",
    delivered: Math.round(delivered),
    age: per("ageMs", "delivered"),
    held: per("heldMs", "delivered"),
    wait: per("waitMs", "uploads"),
    upload: per("uploadMs", "uploads"),
    longest: highest(hour?.[K.plg(id, "age")]),
  };
}

function PluginCard({ s, p: plugin }: { s: AppState; p: PluginInfo }) {
  // Its results this run, or since this browser's Reset counts.
  const p = pluginCounted(s, plugin);
  const counted = s.countsReset ? sinceLabel(s) : "This run";
  const on = pluginOn(s.config, p.id);
  const h = pluginHealth(s, p, on);
  const r = p.runtime;
  const m = r.metrics;
  const [open, setOpen] = useState(false);
  const copies = shownCopies(s.config, p.id);
  const hist = useHistory([K.plg(p.id, "ok"), K.plg(p.id, "failed"), K.plg(p.id, "queued"), K.plg(p.id, "age")], "24h", 96);
  const d = useDelivery(p.id);
  // The last hour, a column a minute: [ok, skipped, declined, failed, unreported].
  const nowM = Math.floor(Date.now() / 60_000) * 60;
  const minutes = Array.from({ length: 60 }, (_, i) => {
    const t = nowM - (59 - i) * 60;
    return r.minutes?.find((x) => x[0] === t)?.[1] ?? [0, 0, 0, 0, 0];
  });
  const tries = r.ok + r.failed;
  // Its own figures (simplestream's packetsSent, packetsDropped…), as they come.
  const extras = Object.entries(m?.extra ?? {}).filter(([, v]) => v !== null && v !== undefined && v !== "");
  return (
    <Card
      title={p.manifest?.name ?? p.id}
      level={h.level}
      why={h.why}
      actions={<span className="badge-kind">{p.manifest ? `v${p.manifest.version}` : p.id}</span>}
      className="plugin-card"
    >
      {!on ? (
        <p className="empty">
          Off.{" "}
          <button className="linkish" onClick={() => openSetup("plugins", "settings")}>
            Turn it on
          </button>
        </p>
      ) : (
        <>
          <div className="src-grid">
            <Stat label="Sent" value={compact(r.ok)} sub={<Figs inline items={[{ k: "Skipped", v: compact(r.skipped) }, r.declined > 0 && { k: "Declined", v: compact(r.declined), title: "Turned away by the service, as it means to" }, !!m?.bytesSent && { k: "Data", v: bytes(m.bytesSent) }]} />} hint={counted} />
            <Stat
              label="Failed"
              value={compact(r.failed)}
              level={r.failed > 0 ? "warn" : undefined}
              sub={tries ? <Figs inline items={[{ k: "Of tries", v: pct((100 * r.failed) / tries, 1), level: r.failed > 0 ? "warn" : undefined }]} /> : r.skipped + r.declined ? "none failed" : "none tried yet"}
              hint={r.lastFailure || undefined}
            />
            <Stat
              label="Waiting"
              value={m?.queued ?? "—"}
              level={(m?.queued ?? 0) > 20 ? "warn" : undefined}
              sub={m?.retrying ? <Figs inline items={[{ k: "To retry", v: m.retrying, level: "warn" }]} /> : m ? "queue clear" : "not reported"}
              spark={m?.queued !== undefined ? <LiveSpark k={K.plg(p.id, "queued")} color="var(--series-4)" lo={0} sinceS={600} /> : undefined}
            />
            <Stat
              label="Age at delivery"
              value={d.age !== null ? ms(d.age) : "—"}
              sub={
                d.age === null ? (
                  "none in the last hour"
                ) : (
                  <>
                    <span className="muted">{d.span === "5 min" ? "last 5 min" : "last hour"}</span>
                    <Figs
                      items={[
                        !!d.held && { k: "Held", v: ms(d.held) },
                        d.wait !== null && { k: "Waiting", v: ms(d.wait) },
                        d.upload !== null && { k: "Upload", v: ms(d.upload) },
                        d.longest !== null && { k: "Longest", v: ms(d.longest), title: "The hour's longest" },
                      ]}
                    />
                  </>
                )
              }
              spark={<LiveSpark k={K.plg(p.id, "age")} color="var(--series-1)" lo={0} sinceS={3600} />}
              hint={`From a call's end to ${p.manifest?.name ?? p.id}'s success, by this computer's clock: held by delay rules, waiting (files, its queue, failed tries) and its upload.${d.age !== null && d.upload === null ? " It doesn't say its own upload time (a plugin built on SDK 0.6 or later does), so only the age is known." : ""} Measured here; no service reports it.`}
            />
          </div>
          <div className="minutes">
            <StackedBars
              parts={minutes}
              colors={["var(--good)", "var(--muted-mark)", "var(--series-3)", "var(--critical)", "var(--warn)"]}
              labels={["sent", "skipped", "declined", "failed", "unreported"]}
              h={44}
              titles={minutes.map((c, i) => `${60 - i} min ago: ${c[0]} sent, ${c[1]} skipped, ${c[2]} declined, ${c[3]} failed${c[4] ? `, ${c[4]} unreported` : ""}`)}
            />
            <span className="muted small">last hour, per minute</span>
          </div>
          {copies.length > 1 && (
            <ul className="line-list" aria-label={`${p.manifest?.name ?? p.id} copies`}>
              {copies.map((k) => {
                const kr = copyRuntime(p, k.id);
                const ks = stateOf(p, k.enabled, isRecording(s.phase), kr ?? { state: "off", message: "" });
                const level = ks.tone === "off" ? "idle" : ks.tone;
                return (
                  <li key={k.id}>
                    <Light level={level} title={ks.text} />
                    <b>{k.name?.trim() || `Copy ${k.id}`}</b>
                    <Fig v={ks.text} level={level} />
                    {kr && kr.ok + kr.failed > 0 && <Fig v={compact(kr.ok)} u="sent" />}
                    {!!kr?.failed && <Fig v={compact(kr.failed)} u="failed" level="warn" title={kr.lastFailure || undefined} />}
                    {!!kr?.metrics?.queued && <Fig v={compact(kr.metrics.queued)} u="waiting" />}
                    {k.enabled && kr?.message && kr.message !== "running" && <span className={ks.tone === "ok" ? "muted small" : "warn small"}>{kr.message}</span>}
                  </li>
                );
              })}
            </ul>
          )}
          {(["failed", "declined", "skipped"] as const).map((o) => {
            const rows = (r.reasons ?? []).filter((x) => x.outcome === o);
            const of = r[o];
            return rows.length > 0 && (
              <div key={o} className="reasons">
                <span className="muted small">Why {o}, {counted.toLowerCase()}</span>
                <ul className="line-list">
                  {rows.map((x) => (
                    <li key={reasonText(x)}>
                      <Fig v={compact(x.calls)} level={o === "failed" ? "warn" : undefined} />
                      <span>{reasonText(x)}</span>
                      {of > 0 && <span className="muted small">{pct((100 * x.calls) / of, 0)}</span>}
                    </li>
                  ))}
                </ul>
              </div>
            );
          })}
          {m?.endpoints && m.endpoints.length > 0 && (
            <ul className="line-list">
              {m.endpoints.map((e) => (
                <li key={e.name}>
                  <Light level={ENDPOINT_LEVEL[e.state]} title={`${e.state}: down after 3 failures in a row, or 5 min without success`} />
                  <b>{e.name}</b>
                  <Fig v={e.state} level={ENDPOINT_LEVEL[e.state]} title="Down after 3 failures in a row, or 5 min without success" />
                  {e.latencyMs !== undefined && <Fig v={num(e.latencyMs / 1000, 1)} u="s" title="Latency" />}
                  {e.state !== "up" && e.lastOk ? <span className="muted small">last success {ago(e.lastOk)}</span> : null}
                  {e.lastError ? <span className="warn small">{e.lastError}</span> : null}
                </li>
              ))}
            </ul>
          )}
          {extras.length > 0 && (
            <div className="kv small" aria-label="What the plugin reports">
              {extras.map(([k, v]) => (
                <span key={k}>
                  {humanize(k)} <b>{extraValue(v)}</b>
                </span>
              ))}
            </div>
          )}
          <Figs
            items={[
              { k: "Last result", v: ago(r.lastResult ?? null) },
              { k: "Last success", v: ago(r.lastOk ?? null) },
              !!r.lastFail && { k: "Last failure", v: ago(r.lastFail), level: "warn" },
              { k: "Up", v: r.uptimeS ? dur(r.uptimeS) : "—" },
              !!r.restarts && { k: "Restarts", v: r.restarts, level: "warn" },
              !!r.dropped && { k: "Fell behind", v: compact(r.dropped), u: "events", level: "warn", title: "Events it was too slow to take" },
              !!r.unreported && { k: "Unreported", v: compact(r.unreported), u: "calls", level: "warn", title: "Calls it never reported on: each call's files waited an hour. An update of the plugin may fix it" },
            ]}
          />
          {r.lastFailure && <p className="why why-warn small">Last failure: {r.lastFailure}</p>}
          <button className="card-more" onClick={() => setOpen(!open)} aria-expanded={open}>
            {open ? "Less ▴" : "Last 24 h and log ▾"}
          </button>
          {open && (
            <div className="card-detail stack">
              <TimeSeries
                lines={[
                  { label: "Sent a minute", color: "var(--good)", data: hist?.[K.plg(p.id, "ok")] ?? null, mul: 60 },
                  { label: "Failed a minute", color: "var(--critical)", data: hist?.[K.plg(p.id, "failed")] ?? null, mul: 60, band: true },
                ]}
                zero
                height={130}
              />
              {hist?.[K.plg(p.id, "queued")] && <TimeSeries lines={[{ label: "Waiting", color: "var(--series-4)", data: hist[K.plg(p.id, "queued")], band: true }]} zero height={110} />}
              {hist?.[K.plg(p.id, "age")] && (
                <TimeSeries lines={[{ label: "Age at delivery, s", color: "var(--series-1)", data: hist[K.plg(p.id, "age")], band: true, mul: 0.001 }]} zero height={110} fmt={(x) => x.toFixed(1)} />
              )}
              <pre className="log-lines">
                {[...r.log].reverse().map((l, i) => (
                  <div key={i} className={`k-${l.level === "error" ? "error" : "plugin"}`}>
                    <span className="muted">{clockAt(l.time, true)}</span> {l.text}
                  </div>
                ))}
              </pre>
            </div>
          )}
        </>
      )}
    </Card>
  );
}

export function PluginHealthPage() {
  const s = useApp();
  const plugins = s.plugins?.plugins ?? [];
  const on = plugins.filter((p) => pluginOn(s.config, p.id));
  const off = plugins.filter((p) => !pluginOn(s.config, p.id));
  // (The address of the page plugins were once installed on: that's in Setup now.)
  const old = s.path[0] === "manage";
  useEffect(() => {
    if (old) openSetup("plugins", "install");
  }, [old]);
  return (
    <div className="page">
      {plugins.length === 0 ? (
        <p className="empty">
          No plugins installed.{" "}
          <button className="linkish" onClick={() => openSetup("plugins", "install")}>
            Find plugins
          </button>
        </p>
      ) : (
        <>
          <div className="card-grid wide">
            {on.map((p) => (
              <PluginCard key={p.id} s={s} p={p} />
            ))}
          </div>
          {off.length > 0 && (
            <p className="muted small">
              Off: {off.map((p) => p.manifest?.name ?? p.id).join(", ")}{" "}
              <button className="linkish" onClick={() => openSetup("plugins", "settings")}>
                Turn on in Setup
              </button>
            </p>
          )}
        </>
      )}
    </div>
  );
}
