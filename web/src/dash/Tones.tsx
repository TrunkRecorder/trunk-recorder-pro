// The tones a system's calls carried: pages, alert tones, warbles, digit
// strings, Morse IDs (the calls' `tone_patterns`), each heard pattern once
// per talkgroup, with the paging codes it may be and the system's signals it
// is: all as the recorder works them out (the tones log, stats/radio.rs).
// Add makes one a signal of the system (its config's `signals`, set on its
// card in Setup), by an id the call JSON and plugins use.

import { useState } from "react";
import { callsQuery, mayEdit, radioQuery, systemNamed, usePolled, useSelect, type AppState, type SystemRef } from "../controller.ts";
import { Card, Choice, Info } from "../charts.tsx";
import { ago } from "../fmt.ts";
import type { CallEntry, Conventional, SignalDef, System, ToneRow } from "../protocol.ts";
import { PlayButton } from "../PlayButton.tsx";
import { signalId } from "../rules.ts";
import { showTodo } from "../Setup.tsx";
import { draftSignal, SignalChips } from "../Signals.tsx";
import { unitIdText } from "../units.ts";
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

/**
 * The saved call a tones row was last heard on: the newest call on its
 * talkgroup that started by then (heard as it's sent, so after its call
 * started) carrying the same pattern, which the recorder describes as it did
 * the row's (one description for both). None: that call wasn't kept.
 */
export async function recordedToneCall(system: string, r: ToneRow): Promise<CallEntry | null> {
  const page = await callsQuery({ system, talkgroup: r.tg, to: (r.last + 1) * 1000, limit: 10 });
  return (page.entries ?? []).find((c) => heardOn(r, c)) ?? null;
}

/** Whether call `c` carries row `r`'s pattern, as its newest hearing. */
export const heardOn = (r: ToneRow, c: CallEntry): boolean => !!c.record.tone_patterns?.some((p) => p.pattern === r.pattern && p.text === r.text);

type Show = "heard" | "all" | "named";

/** The tones log's table (rows as the recorder sent them). */
export function ToneTable({ rows, system, at }: { rows: ToneRow[]; system: string; at: SystemRef | null }) {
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
              <td className="small">{x.radios.map((u) => u.name || unitIdText(mdc, u.unit)).join(", ") || "—"}</td>
              <td className="nowrap">
                <PlayButton spec={x} recorded={() => recordedToneCall(system, x)} />
                {x.signals.length ? (
                  <SignalChips system={system} ids={x.signals} />
                ) : at !== null ? (
                  <button
                    className="btn ghost small"
                    title="Make it a signal of this system, on this talkgroup: opened in Setup to look over first"
                    onClick={() => {
                      draftSignal(at, rowSignal(x));
                      showTodo(typeof at === "number" ? `signals-${system}` : `convsignals-${system}`);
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
}

export function Tones({ s, sys, hours }: { s: AppState; sys: DashSystem; hours: number }) {
  const [show, setShow] = useState<Show>("heard");
  const own = systemNamed(s.config, sys.name);
  const defs = own?.sys.signals ?? [];
  // Asked again when a pattern is heard, and when the signals change (the recorder names rows by them).
  const heard = s.events.findLast((e) => e.kind === "tonePattern" && e.system === sys.name)?.t ?? 0;
  const key = `tones:${sys.name}:${hours}:${heard}:${JSON.stringify(defs)}`;
  const r = usePolled(key, () => radioQuery({ what: "tones", system: sys.name, hours, limit: 500 }), running(s) ? 30_000 : 0);
  const rows = (r?.rows ?? []) as ToneRow[];
  const shown = rows.filter((x) => (show === "all" ? true : show === "named" ? x.signals.length > 0 : x.pattern !== "beep"));
  const beeps = rows.filter((x) => x.pattern === "beep").length;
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
            <button className="btn ghost small" onClick={() => showTodo(typeof own.at === "number" ? `signals-${sys.name}` : `convsignals-${sys.name}`)}>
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
            { v: "heard", label: `Heard ${rows.length - beeps}` },
            { v: "all", label: `With beeps ${rows.length}` },
            { v: "named", label: `Signals of ${sys.name} ${rows.filter((x) => x.signals.length).length}` },
          ]}
        />
      </div>
      {shown.length === 0 ? (
        <p className="empty">
          No tones heard in this span
          {show === "heard" && beeps ? <span title="Speech taken for a tone, or tones in the background"> · {beeps} beeps</span> : null}
          <Info>Pages, alert tones, DTMF and Morse IDs are found in the voice of every kind of call, and listed here as they're heard.</Info>
        </p>
      ) : (
        <ToneTable rows={shown.slice(0, 300)} system={sys.name} at={mayEdit() ? (own?.at ?? null) : null} />
      )}
      {shown.length > 300 && <p className="muted small">300 of {shown.length} shown.</p>}
    </Card>
  );
}
