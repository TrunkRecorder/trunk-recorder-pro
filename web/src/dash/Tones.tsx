// The tones a system's calls carried: pages, alert tones, warbles, digit
// strings, Morse IDs (the calls' `tone_patterns`), each heard pattern once
// per talkgroup, with the paging codes it may be and the system's signals it
// is: all as the recorder works them out (the tones log, stats/radio.rs).
// Add makes one a signal of the system (its config's `signals`, set on its
// card in Setup), by an id the call JSON and plugins use.

import { Fragment, memo, useMemo, useState } from "react";
import { callsQuery, mayEdit, radioQuery, systemNamed, usePolled, useSelect, type AppState, type SystemRef } from "../controller.ts";
import { Card, Choice, Info } from "../charts.tsx";
import { ago } from "../fmt.ts";
import type { CallEntry, Conventional, SignalDef, System, ToneRow } from "../protocol.ts";
import { PlayButton } from "../PlayButton.tsx";
import { signalId } from "../rules.ts";
import { showTodo } from "../Setup.tsx";
import { draftSignal, SignalChips, signalsAnchor } from "../Signals.tsx";
import { unitIdText } from "../units.ts";
import { Unit } from "./Calls.tsx";
import { running, type DashSystem } from "./data.ts";
import { TableWrap } from "../scrollRow.tsx";

const rowKey = (r: ToneRow) => `${r.tg}|${r.pattern}|${r.knox}|${r.digits}|${r.tones.join(",")}`;

/** A signal made from a row: what was heard, on its talkgroup, by its talkgroup's name (or its pattern's). */
export const rowSignal = (r: ToneRow): SignalDef => ({
  id: signalId(r.alphaTag || r.pattern),
  pattern: r.pattern,
  ...(r.tones.length ? { tonesHz: r.tones } : {}),
  ...(r.digits ? { digits: r.digits } : {}),
  ...(r.knox ? { knox: true } : {}),
  ...(r.lengths.length ? { lengthsS: r.lengths } : {}),
  talkgroups: [String(r.tg)],
});

/** The saved call filed at `path` (a tones row's `callPath`: the newest kept call it was heard on, as the recorder kept it). None: it's gone since. */
export async function recordedToneCall(path: string): Promise<CallEntry | null> {
  const page = await callsQuery({ path, limit: 1 });
  return page.entries?.[0] ?? null;
}

type Show = "heard" | "named";

/** The rows to list: every one, or only the system's signals. (A lone beep is only in the log when it was one.) */
export const tonesShown = (rows: ToneRow[], show: Show) => (show === "named" ? rows.filter((x) => x.signals.length > 0) : rows);

/** (None yet: the same none.) */
const NO_ROWS: never[] = [];

/** The tones log's table (rows as the recorder sent them): drawn again when they change, not on every message (#449). */
export const ToneTable = memo(function ToneTable({ rows, system, at }: { rows: ToneRow[]; system: string; at: SystemRef | null }) {
  const mdc = useSelect((x) => x.mdcUnits[system]);
  return (
    <TableWrap className="tall">
      <table className="calls">
        <thead>
          <tr>
            <th>Talkgroup</th>
            <th title="As the recorder heard it: tones, lengths, and a page's format by its timing">Heard</th>
            <th title="Paging codes these tones may be, likeliest first: Quick Call II's, with the pager code when Motorola's encoding plan pairs them">Likely</th>
            <th>Times</th>
            <th>Last</th>
            <th>Sent by</th>
            <th />
          </tr>
        </thead>
        <tbody>
          {rows.map((x) => (
            <tr key={rowKey(x)}>
              <td>
                {x.alphaTag || x.tg}
                {x.alphaTag && <span className="tag mono">{x.tg}</span>}
              </td>
              <td className="mono" title={x.frame ? "From the vocoder's tone frames (Phase 2's name tones to the nearest 31.25 Hz)" : "Measured in the audio"}>
                {x.text}
              </td>
              <td className="small">
                {x.ids.length ? (
                  <>
                    <b>{x.ids[0]}</b>
                    {x.ids.length > 1 && <span className="muted"> · {x.ids.slice(1).join(" · ")}</span>}
                  </>
                ) : x.pattern === "two_tone" ? (
                  <span className="muted" title="No Quick Call II pair (or other plan's) fits these tones">
                    custom tones
                  </span>
                ) : (
                  "—"
                )}
              </td>
              <td className="mono">{x.count}</td>
              <td className="small">{ago(x.last)}</td>
              <td className="small">
                {x.radios.length
                  ? x.radios.map((u, i) => (
                      <Fragment key={u.unit}>
                        {i > 0 && ", "}
                        <Unit id={unitIdText(mdc, u.unit)} alias={u.name ?? undefined} />
                      </Fragment>
                    ))
                  : "—"}
              </td>
              <td className="nowrap">
                {/* (No call it was heard on was kept: its tones.) */}
                <PlayButton spec={x} recorded={x.callPath ? () => recordedToneCall(x.callPath!) : undefined} />
                {x.signals.length ? (
                  <SignalChips system={system} ids={x.signals} />
                ) : at !== null ? (
                  <button
                    className="btn ghost small"
                    title="Make it a signal of this system, on this talkgroup: opened in Setup to look over first"
                    onClick={() => {
                      draftSignal(at, rowSignal(x));
                      showTodo(signalsAnchor(at, system));
                    }}
                  >
                    Add
                  </button>
                ) : null}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </TableWrap>
  );
  // (A conventional system's ref is made anew each time: alike by value.)
}, (a, b) => a.rows === b.rows && a.system === b.system && JSON.stringify(a.at) === JSON.stringify(b.at));

export function Tones({ s, sys, hours }: { s: AppState; sys: DashSystem; hours: number }) {
  const [show, setShow] = useState<Show>("heard");
  const own = systemNamed(s.config, sys.name);
  const defs = own?.sys.signals ?? [];
  // Asked again when a pattern is heard, and when the signals change (the recorder names rows by them).
  const heard = s.events.findLast((e) => e.kind === "tonePattern" && e.system === sys.name)?.t ?? 0;
  const key = `tones:${sys.name}:${hours}:${heard}:${JSON.stringify(defs)}`;
  const r = usePolled(key, () => radioQuery({ what: "tones", system: sys.name, hours, limit: 500 }), running(s) ? 30_000 : 0);
  const rows = (r?.rows ?? NO_ROWS) as ToneRow[];
  const listed = useMemo(() => tonesShown(rows, show), [rows, show]);
  const shown = useMemo(() => listed.slice(0, 300), [listed]);
  return (
    <Card title="Tones" id="tones">
      {own && (
        <div className="row">
          {defs.length ? (
            <span className="row" aria-label={`Signals of ${sys.name}`}>
              <span className="muted small">Signals</span>
              {defs.map((d) => (
                <span key={d.id} className="chip ok mono">
                  {d.id}
                </span>
              ))}
            </span>
          ) : (
            <span className="muted small">
              No signals yet<Info>Add one heard below, or type one in from a paging list on the system's card in Setup.</Info>
            </span>
          )}
          <span className="spacer" />
          {mayEdit() && (
            <button className="btn ghost small" onClick={() => showTodo(signalsAnchor(own.at, sys.name))}>
              Signals in Setup
            </button>
          )}
        </div>
      )}
      <div className="row">
        <Choice
          value={show}
          onChange={setShow}
          label="Show"
          options={[
            { v: "heard", label: `Heard ${rows.length}` },
            { v: "named", label: `Signals of ${sys.name} ${tonesShown(rows, "named").length}` },
          ]}
        />
      </div>
      {shown.length === 0 ? (
        <p className="empty">
          No tones heard in this span
          <Info>Pages, alert tones, DTMF and Morse IDs are found in the voice of every kind of call, and listed here as they're heard.</Info>
        </p>
      ) : (
        <ToneTable rows={shown} system={sys.name} at={mayEdit() ? (own?.at ?? null) : null} />
      )}
      {listed.length > 300 && <p className="muted small">300 of {listed.length} shown.</p>}
    </Card>
  );
}
