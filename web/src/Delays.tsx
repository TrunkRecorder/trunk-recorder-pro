// Plugin delays (the config's `pluginDelays`, and each system's): how long
// plugins wait for calls. Few people set any, so each place they're set is a
// disclosure: a system's card (its own rules), a plugin's card (its delay on
// every system) and the Plugins tab (every system's rules). Which rule wins
// is decided by the recorder (crates/trunk-pro/src/plugins/delay.rs);
// `inEffect` here follows the same rules, to show what they come to.

import { Fig, Figs, Info } from "./charts.tsx";
import { editList, pluginOn, systemAt, useApp, type SystemRef } from "./controller.ts";
import { copiesOf, copyLabels, copyTitle } from "./pluginSettings.ts";
import { copyLabel, parseLabel } from "./protocol.ts";
import { minutes } from "./fieldText.ts";
import { TalkgroupPicker } from "./TalkgroupPick.tsx";
import { DraftInput, Field } from "./inputs.tsx";
import type { Config, DelayRule, PluginInfo, Talkgroup, TalkgroupPick } from "./protocol.ts";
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
/** The lists a pick goes by, as the SDK's `Talkgroups::filter` takes them: a list its mode doesn't use is left out. */
const lists = (p: TalkgroupPick | undefined) => {
  const mode = p?.talkgroupMode ?? "all";
  return { talkgroups: clean(mode === "only" ? p?.talkgroupAllow : []), except: clean(mode === "all" ? [] : p?.talkgroupDeny) };
};
const rule = (system: string | null, r: DelayRule): Rule => ({ system, plugins: clean(r.plugins), ...lists(r.talkgroups), delayS: r.delayS > 0 ? r.delayS : 0 });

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
  return list.filter((p) => pluginOn(c, p.id) && p.manifest && (p.manifest.subscribe.includes("call.concluded") || p.manifest.subscribe.includes("audio")));
}

/** What a rule's plugin (an id, or a copy's label) is called: the plugin's name, and the copy's when it names one. */
function nameOf(c: Config, list: PluginInfo[], label: string): string {
  const { id, copy } = parseLabel(label);
  const name = list.find((p) => p.id === id)?.manifest?.name ?? id;
  return copy === 1 ? name : copyTitle(c, id, name, copy);
}

// ── inputs ───────────────────────────────────────────────────────────────────

/** A list of rules: talkgroups (picked as everywhere else: `TalkgroupPicker`), plugin and delay each. `names`: the
 * system's talkgroup file, for the picker's names and counts (none for every system's rules). */
export function RuleTable(props: { at: Scope; rules: DelayRule[]; plugins: PluginInfo[]; names: Talkgroup[] }) {
  const { at, rules, plugins } = props;
  const c = useApp().config;
  const edit = (i: number, fn: (r: DelayRule) => void) =>
    editRules(at, (rs) => {
      const r = { ...rs[i] };
      fn(r);
      if (!r.plugins?.length) delete r.plugins;
      if (!r.talkgroups) delete r.talkgroups;
      rs[i] = r;
      return rs;
    });
  // Plugins to choose from: each one's copies by label (the plugin's id: every copy), and any a rule names that isn't
  // (one removed by hand).
  const offered = plugins.flatMap((p) => copyLabels(c, p.id, p.manifest?.name ?? p.id));
  const named = rules.flatMap((r) => (r.plugins?.length === 1 ? r.plugins : [])).filter((l) => !offered.some((o) => o.label === l));
  const choices = [...offered, ...[...new Set(named)].map((l) => ({ label: l, title: c ? nameOf(c, plugins, l) : l }))];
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
                      <TalkgroupPicker label={`Delay ${i + 1}'s talkgroups`} value={r.talkgroups} names={props.names} onChange={(v) => edit(i, (x) => void (x.talkgroups = v))} />
                    </td>
                    <td>
                      <select
                        aria-label="Plugin"
                        value={several ?? r.plugins?.[0] ?? ""}
                        onChange={(e) => edit(i, (x) => void (x.plugins = e.target.value === several ? r.plugins : e.target.value ? [e.target.value] : []))}
                      >
                        <option value="">Every plugin</option>
                        {several && <option value={several}>{r.plugins!.map((p) => (c ? nameOf(c, plugins, p) : p)).join(", ")}</option>}
                        {choices.map((o) => (
                          <option key={o.label} value={o.label}>
                            {o.title}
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
  const named = [
    ...new Map(
      allRules(c)
        .filter((r) => r.system === null || r.system === system)
        .flatMap((r) => [r.talkgroups, r.except].filter((l) => l.length))
        .map((l) => [l.join(","), l]),
    ).values(),
  ];
  // Each copy on, by its label.
  const rows = plugins.flatMap((p) =>
    copiesOf(c, p.id)
      .filter((k) => k.enabled)
      .map((k) => {
        const label = copyLabel(p.id, k.id);
        const rest = inEffect(c, label, system, null);
        const own = named.map((tgs) => ({ tgs, s: inEffect(c, label, system, tgs) })).filter((x) => x.s !== rest);
        return { label, title: copyTitle(c, p.id, p.manifest!.name, k.id), rest, own };
      }),
  );
  if (rows.every((r) => !r.rest && !r.own.length)) return null;
  return (
    <div className="delay-effect">
      <span className="field-label">In effect on {system}</span>
      <ul>
        {rows.map(({ label, title, rest, own }) => (
          <li key={label}>
            <strong>{title}</strong>{" "}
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
  const fromEvery = plugins.some((p) => copiesOf(c, p.id).some((k) => inEffect(c, copyLabel(p.id, k.id), sys.shortName, null) > 0));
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
      <RuleTable at={props.system} rules={rules} plugins={plugins} names={s.talkgroups[sys.shortName] ?? []} />
      <InEffect c={c} system={sys.shortName} plugins={plugins} />
    </details>
  );
}

/** A plugin's delay on every system (its card on Setup's Plugins tab): the rule for it alone (its id: every copy of it). */
export function PluginDelay(props: { p: PluginInfo; c: Config }) {
  const { p, c } = props;
  const rules = c.pluginDelays ?? [];
  const mine = rules.findIndex((r) => r.plugins?.length === 1 && r.plugins[0] === p.id && (r.talkgroups?.talkgroupMode ?? "all") === "all");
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
      <RuleTable at="every" rules={rules} plugins={plugins} names={[]} />
    </details>
  );
}
