// Plugin delays (the config's `pluginDelays`, and each system's): how long
// plugins wait for calls. Few people set any, so each place they're set is a
// disclosure: a system's card (its own rules), a plugin's card (its delay on
// every system) and the Plugins tab (every system's rules). Which rule wins
// is decided by the recorder (crates/trunk-pro/src/plugins/delay.rs);
// `inEffect` here follows the same rules, to show what they come to.

import { Fig, Figs, Info } from "./charts.tsx";
import { editList, systemAt, useApp, type SystemRef } from "./controller.ts";
import { useState } from "react";
import { minutes, talkgroupList } from "./fieldText.ts";
import { DraftInput, Field, TalkgroupHint } from "./inputs.tsx";
import type { Config, DelayRule, PluginInfo } from "./protocol.ts";
import { TableWrap } from "./scrollRow.tsx";

/** Where a list of rules is: every system's (the top of the config), or one system's. */
type Scope = "every" | SystemRef;

function rulesAt(c: Config, at: Scope): DelayRule[] {
  return (at === "every" ? c.pluginDelays : systemAt(c, at)?.pluginDelays) ?? [];
}

const editRules = (at: Scope, fn: (rules: DelayRule[]) => DelayRule[]) => editList(at, "pluginDelays", fn);

/** "none", "45 s", "2 min", "1 h 30 min". */
export function delayText(s: number): string {
  if (!(s > 0)) return "none";
  if (s < 60) return `${Math.round(s)} s`;
  const m = Math.round(s / 60);
  if (m < 60) return `${m} min`;
  return m % 60 ? `${Math.floor(m / 60)} h ${m % 60} min` : `${m / 60} h`;
}

// ── what's in effect: the recorder's rules ───────────────────────────────────

interface Rule {
  system: string | null;
  plugins: string[];
  talkgroups: string[];
  /** Not picked, of those. */
  except: string[];
  delayS: number;
}

const clean = (v: string[] | undefined) => [...new Set((v ?? []).map((x) => x.trim()).filter(Boolean))].sort();
const rule = (system: string | null, r: DelayRule): Rule => ({
  system,
  plugins: clean(r.plugins),
  talkgroups: clean(r.talkgroups),
  except: clean(r.exceptTalkgroups),
  delayS: r.delayS > 0 ? r.delayS : 0,
});

function allRules(c: Config): Rule[] {
  return [
    ...(c.pluginDelays ?? []).map((r) => rule(null, r)),
    ...[...c.systems, ...c.conventional].flatMap((s) => (s.pluginDelays ?? []).map((r) => rule(s.shortName, r))),
  ];
}

/** A rule's plugin `p` (an id, or a copy's label) covers `label`. */
const covers = (p: string, label: string) => p === label || label.replace(/#\d+$/, "") === p;

/** `a` picks only what `b` picks (talkgroups as written: within one that excepts some only when excepting those too). */
function within(a: Rule, b: Rule): boolean {
  return (
    (b.system === null || a.system === b.system) &&
    (!b.plugins.length || (a.plugins.length > 0 && a.plugins.every((p) => b.plugins.some((o) => covers(o, p))))) &&
    (!b.talkgroups.length || (a.talkgroups.length > 0 && a.talkgroups.every((t) => b.talkgroups.includes(t)))) &&
    b.except.every((t) => a.except.includes(t))
  );
}

/**
 * How long plugin `id` waits on system `system` for the talkgroups `tgs` (a
 * rule's list, as written), or (null) for those no rule names: a narrower
 * rule replaces what it narrows, then the longest wins.
 */
export function inEffect(c: Config, id: string, system: string, tgs: string[] | null): number {
  const picked = allRules(c).filter(
    (r) =>
      (r.system === null || r.system === system) &&
      (!r.plugins.length || r.plugins.some((p) => covers(p, id))) &&
      (!r.talkgroups.length || (tgs !== null && tgs.every((t) => r.talkgroups.includes(t)))) &&
      !(tgs !== null && tgs.some((t) => r.except.includes(t))),
  );
  const narrows = (a: Rule, b: Rule) => within(a, b) && !within(b, a);
  return Math.max(0, ...picked.filter((r) => !picked.some((o) => narrows(o, r))).map((r) => r.delayS));
}

/** The plugins on that take calls (what delays are for). */
function takers(c: Config, list: PluginInfo[]): PluginInfo[] {
  return list.filter((p) => c.plugins?.[p.id]?.enabled && p.manifest && (p.manifest.subscribe.includes("call.concluded") || p.manifest.subscribe.includes("audio")));
}

const nameOf = (list: PluginInfo[], id: string) => list.find((p) => p.id === id.replace(/#\d+$/, ""))?.manifest?.name ?? id;

// ── inputs ───────────────────────────────────────────────────────────────────

/** Which talkgroups a rule is for, as a plugin's settings pick them: every one, only some (less any excepted), or all but some. */
type TalkgroupMode = "all" | "only" | "allBut";

const modeOf = (r: DelayRule): TalkgroupMode => (r.talkgroups?.length ? "only" : r.exceptTalkgroups?.length ? "allBut" : "all");

/** A rule's talkgroups: the menu, and the lists it asks for. */
function TalkgroupsCell(props: { r: DelayRule; edit: (fn: (r: DelayRule) => void) => void }) {
  const { r, edit } = props;
  // A choice made before its list is typed in: the lists say which it is once they have something.
  const [chosen, setChosen] = useState<TalkgroupMode>("all");
  const listed = modeOf(r);
  const mode = listed === "all" ? chosen : listed;
  const choose = (m: TalkgroupMode) => {
    setChosen(m);
    // What was typed carries over: only 1001 becomes all but 1001, and back.
    const [only, except] = [r.talkgroups ?? [], r.exceptTalkgroups ?? []];
    const [a, b] = m === "all" ? [[], []] : m === "only" ? (mode === "allBut" ? [except, []] : [only, except]) : mode === "only" ? [[], only] : [[], except];
    edit((x) => {
      x.talkgroups = a;
      x.exceptTalkgroups = b;
    });
  };
  return (
    <div className="delay-tgs">
      <select aria-label="Talkgroups" value={mode} onChange={(e) => choose(e.target.value as TalkgroupMode)}>
        <option value="all">Every talkgroup</option>
        <option value="only">Only</option>
        <option value="allBut">All but</option>
      </select>
      {mode === "only" && (
        <DraftInput className="mono" aria-label="Only these talkgroups" placeholder="1001, 1000-1099" codec={talkgroupList} value={r.talkgroups ?? []} onChange={(v) => edit((x) => void (x.talkgroups = v))} />
      )}
      {mode !== "all" && (
        <DraftInput
          className="mono"
          aria-label="Except these talkgroups"
          placeholder={mode === "only" ? "except: none" : "1001, 507*"}
          codec={talkgroupList}
          value={r.exceptTalkgroups ?? []}
          onChange={(v) => edit((x) => void (x.exceptTalkgroups = v))}
        />
      )}
      <span className="field-hint">
        <TalkgroupHint list={[...(r.talkgroups ?? []), ...(r.exceptTalkgroups ?? [])]} />
      </span>
    </div>
  );
}

/** A list of rules: talkgroups, plugin and delay each. */
function RuleTable(props: { at: Scope; rules: DelayRule[]; plugins: PluginInfo[] }) {
  const { at, rules, plugins } = props;
  const edit = (i: number, fn: (r: DelayRule) => void) =>
    editRules(at, (rs) => {
      const r = { ...rs[i] };
      fn(r);
      if (!r.plugins?.length) delete r.plugins;
      if (!r.talkgroups?.length) delete r.talkgroups;
      if (!r.exceptTalkgroups?.length) delete r.exceptTalkgroups;
      rs[i] = r;
      return rs;
    });
  // Plugins to choose from: those installed, and any a rule names that isn't (a copy, one removed by hand).
  const ids = [...new Set([...plugins.map((p) => p.id), ...rules.flatMap((r) => (r.plugins?.length === 1 ? r.plugins : []))])];
  return (
    <>
      {rules.length > 0 && (
        <TableWrap className="channels-wrap">
          <table className="calls channels delays">
            <thead>
              <tr>
                <th title="Every talkgroup, only some, or all but some: numbers, ranges (1000-1099) and patterns (507*)">Talkgroups</th>
                <th>Plugin</th>
                <th>Delay, min</th>
                <th />
              </tr>
            </thead>
            <tbody>
              {rules.map((r, i) => {
                const several = (r.plugins?.length ?? 0) > 1 ? r.plugins!.join(",") : null;
                return (
                  <tr key={i}>
                    <td>
                      <TalkgroupsCell r={r} edit={(fn) => edit(i, fn)} />
                    </td>
                    <td>
                      <select
                        aria-label="Plugin"
                        value={several ?? r.plugins?.[0] ?? ""}
                        onChange={(e) => edit(i, (x) => void (x.plugins = e.target.value === several ? r.plugins : e.target.value ? [e.target.value] : []))}
                      >
                        <option value="">Every plugin</option>
                        {several && <option value={several}>{r.plugins!.map((p) => nameOf(plugins, p)).join(", ")}</option>}
                        {ids.map((id) => (
                          <option key={id} value={id}>
                            {nameOf(plugins, id)}
                            {id.includes("#") ? ` (copy ${id.split("#")[1]})` : ""}
                          </option>
                        ))}
                      </select>
                    </td>
                    <td>
                      <DraftInput className="mono narrow" inputMode="decimal" aria-label="Delay, min" placeholder="none" codec={minutes} value={r.delayS} onChange={(s) => edit(i, (x) => void (x.delayS = s))} />
                    </td>
                    <td>
                      <button type="button" className="btn ghost small danger" aria-label={`Remove delay ${i + 1}`} onClick={() => editRules(at, (rs) => rs.filter((_, j) => j !== i))}>
                        Remove
                      </button>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </TableWrap>
      )}
      <div className="row">
        <button type="button" className="btn ghost small" onClick={() => editRules(at, (rs) => [...rs, { delayS: 600 }])}>
          + Add a delay
        </button>
      </div>
    </>
  );
}

/** What the rules come to on one system, for each plugin that takes calls. */
function InEffect(props: { c: Config; system: string; plugins: PluginInfo[] }) {
  const { c, system, plugins } = props;
  // Each list of talkgroups a rule for this system (or every system) names, or excepts.
  const lists = [
    ...new Map(
      allRules(c)
        .filter((r) => r.system === null || r.system === system)
        .flatMap((r) => [r.talkgroups, r.except].filter((l) => l.length))
        .map((l) => [l.join(","), l]),
    ).values(),
  ];
  const rows = plugins.map((p) => {
    const rest = inEffect(c, p.id, system, null);
    const own = lists.map((tgs) => ({ tgs, s: inEffect(c, p.id, system, tgs) })).filter((x) => x.s !== rest);
    return { p, rest, own };
  });
  if (rows.every((r) => !r.rest && !r.own.length)) return null;
  return (
    <div className="delay-effect">
      <span className="field-label">In effect on {system}</span>
      <ul>
        {rows.map(({ p, rest, own }) => (
          <li key={p.id}>
            <strong>{p.manifest!.name}</strong>{" "}
            <Figs inline items={[{ k: own.length ? "Other talkgroups" : "Every talkgroup", v: delayText(rest) }, ...own.map((x) => ({ k: x.tgs.join(", "), v: delayText(x.s) }))]} />
          </li>
        ))}
      </ul>
    </div>
  );
}

const WHAT =
  "Hold calls back from plugins for a while, for talkgroups that are sensitive or a service that asks for a delay. A delayed call's live audio isn't streamed.";
const WINS = "A row for some talkgroups, or for one plugin, replaces a broader one; otherwise the longest delay applies.";

/** A system's own delays (its card's Overrides). */
export function SystemDelays(props: { system: SystemRef }) {
  const s = useApp();
  const c = s.config;
  const sys = c && systemAt(c, props.system);
  if (!c || !sys?.shortName) return null;
  const rules = rulesAt(c, props.system);
  const plugins = takers(c, s.plugins?.plugins ?? []);
  const fromEvery = plugins.some((p) => inEffect(c, p.id, sys.shortName, null) > 0);
  return (
    <details className="help override">
      <summary>
        Plugin delays {rules.length ? <Fig v={rules.length} u="here" /> : <span className="muted">{fromEvery ? "from the Plugins tab" : "none"}</span>}
      </summary>
      <p className="field-hint">
        Hold calls back from plugins · no live audio{" "}
        <Info>
          {WHAT} {WINS} These come before the Plugins tab's.
        </Info>
      </p>
      <RuleTable at={props.system} rules={rules} plugins={plugins} />
      <InEffect c={c} system={sys.shortName} plugins={plugins} />
    </details>
  );
}

/** A plugin's delay on every system (its card on Setup's Plugins tab): the rule for it alone. */
export function PluginDelay(props: { p: PluginInfo; c: Config }) {
  const { p, c } = props;
  const rules = c.pluginDelays ?? [];
  const mine = rules.findIndex((r) => r.plugins?.length === 1 && r.plugins[0] === p.id && !r.talkgroups?.length && !r.exceptTalkgroups?.length);
  const s = mine < 0 ? 0 : rules[mine].delayS;
  const set = (v: number) =>
    editRules("every", (rs) => {
      if (mine >= 0 && !v) return rs.filter((_, j) => j !== mine);
      if (mine >= 0) rs[mine] = { ...rs[mine], delayS: v };
      else if (v) rs.push({ plugins: [p.id], delayS: v });
      return rs;
    });
  // Systems where it comes to something else.
  const other = [...c.systems, ...c.conventional]
    .filter((x) => x.shortName && x.enabled)
    .map((x) => ({ name: x.shortName, s: inEffect(c, p.id, x.shortName, null) }))
    .filter((x) => x.s !== s);
  return (
    <details className="help override plugin-delay">
      <summary>
        Delay {s > 0 ? <Fig v={delayText(s)} /> : <span className="muted">none</span>}
      </summary>
      <Field label="Delay on every system, min" hint={<>After each call ends <Info>Calls reach it this long after they end. A system can change it, and delay talkgroups, on its card.</Info></>}>
        <DraftInput className="mono narrow" inputMode="decimal" aria-label="Delay, min" placeholder="none" codec={minutes} value={s} onChange={set} />
      </Field>
      {other.length > 0 && (
        <div className="field-hint row">
          <span title="Systems with their own delays (for other talkgroups)">Own delays:</span>
          <Figs inline items={other.map((x) => ({ k: x.name, v: delayText(x.s) }))} />
        </div>
      )}
    </details>
  );
}

/** Delays for every system (Setup's Plugins tab), each plugin's own included. */
export function EveryDelays() {
  const s = useApp();
  const c = s.config;
  if (!c) return null;
  const rules = rulesAt(c, "every");
  const plugins = takers(c, s.plugins?.plugins ?? []);
  return (
    <details className="help override">
      <summary>
        Plugin delays on every system {rules.length ? <Fig v={rules.length} /> : <span className="muted">none</span>}
      </summary>
      <p className="field-hint">
        Hold calls back from plugins · no live audio{" "}
        <Info>
          {WHAT} {WINS} A system's own, on its card, come first.
        </Info>
      </p>
      <RuleTable at="every" rules={rules} plugins={plugins} />
    </details>
  );
}
