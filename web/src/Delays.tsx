// Plugin delays (the config's `pluginDelays`, and each system's): how long
// plugins wait for calls. They're set in one place, Setup → Plugins → Delays:
// one table of rules, each for every system or one, some talkgroups or all,
// one plugin or all. A system's card says what they come to there, and links
// to the table. Which rule wins is decided by the recorder
// (crates/trunk-pro/src/plugins/delay.rs); `inEffect` here follows the same
// rules, to show what they come to.

import { Fig, Figs, Info } from "./charts.tsx";
import { editList, pluginOn, systemAt, updateConfig, useApp, type SystemRef } from "./controller.ts";
import { copiesOf, copyLabels, copyTitle, offFor } from "./pluginSettings.ts";
import { copyLabel, parseLabel } from "./protocol.ts";
import { TalkgroupPicker } from "./TalkgroupPick.tsx";
import { SliderNumber } from "./inputs.tsx";
import { Section } from "./SetupLayout.tsx";
import { showTodo } from "./Setup.tsx";
import type { Config, DelayRule, PluginInfo, TalkgroupPick } from "./protocol.ts";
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

// ── the rules, in one table ──────────────────────────────────────────────────

/** A rule where it is kept: every system's list or one system's, and its place in it. */
interface Row {
  at: Scope;
  i: number;
  r: DelayRule;
}

/** A scope as a menu value ("": every system). */
const scopeKey = (at: Scope) => (at === "every" ? "" : typeof at === "number" ? `t${at}` : `c${at.conv}`);

/** The systems a rule can be for, as the menu offers them. */
function scopes(c: Config): { key: string; at: SystemRef; name: string }[] {
  return [
    ...c.systems.map((x, i) => ({ key: scopeKey(i), at: i as SystemRef, name: x.shortName })),
    ...c.conventional.map((x, k) => ({ key: scopeKey({ conv: k }), at: { conv: k } as SystemRef, name: x.shortName })),
  ].filter((x) => x.name);
}

/** Every rule: every system's first, then each system's. */
function allRows(c: Config): Row[] {
  const of = (at: Scope) => rulesAt(c, at).map((r, i) => ({ at, i, r }));
  return [...of("every"), ...scopes(c).flatMap((x) => of(x.at))];
}

/** A rule moved to another scope (its talkgroups, plugin and delay as they are). */
function moveRule(row: Row, to: Scope): void {
  updateConfig((x) => {
    const owner = (at: Scope) => (at === "every" ? x : systemAt(x, at)) as { pluginDelays?: DelayRule[] } | undefined;
    const [from, dest] = [owner(row.at), owner(to)];
    if (!from?.pluginDelays?.[row.i] || !dest) return;
    const [rule] = from.pluginDelays.splice(row.i, 1);
    if (!from.pluginDelays.length) delete from.pluginDelays;
    (dest.pluginDelays ??= []).push(rule);
  });
}

/** The table of rules: system, talkgroups (picked as everywhere else: `TalkgroupPicker`, named from the system's
 * talkgroup file when the rule is one system's), plugin and delay each. */
export function RuleTable(props: { rows: Row[]; plugins: PluginInfo[] }) {
  const { rows, plugins } = props;
  const s = useApp();
  const c = s.config;
  if (!c) return null;
  const edit = (row: Row, fn: (r: DelayRule) => void) =>
    editRules(row.at, (rs) => {
      const r = { ...rs[row.i] };
      fn(r);
      if (!r.plugins?.length) delete r.plugins;
      if (!r.talkgroups) delete r.talkgroups;
      rs[row.i] = r;
      return rs;
    });
  const systems = scopes(c);
  // Plugins to choose from: each one's copies by label (the plugin's id: every copy), and any a rule names that isn't
  // (one removed by hand).
  const offered = plugins.flatMap((p) => copyLabels(c, p.id, p.manifest?.name ?? p.id));
  const named = rows.flatMap(({ r }) => (r.plugins?.length === 1 ? r.plugins : [])).filter((l) => !offered.some((o) => o.label === l));
  const choices = [...offered, ...[...new Set(named)].map((l) => ({ label: l, title: nameOf(c, plugins, l) }))];
  return (
    <>
      {rows.length > 0 && (
        <TableWrap className="channels-wrap">
          <table className="calls channels delays">
            <thead>
              <tr>
                <th>System</th>
                <th title="Every talkgroup, only some, or all but some: numbers, ranges (1000-1099) and patterns (507*)">Talkgroups</th>
                <th>Plugin</th>
                <th>Delay</th>
                <th />
              </tr>
            </thead>
            <tbody>
              {rows.map((row, n) => {
                const { r } = row;
                const several = (r.plugins?.length ?? 0) > 1 ? r.plugins!.join(",") : null;
                const sys = row.at === "every" ? undefined : systemAt(c, row.at);
                return (
                  <tr key={`${scopeKey(row.at)}-${row.i}`}>
                    <td data-label="System">
                      <select aria-label="System" value={scopeKey(row.at)} onChange={(e) => moveRule(row, systems.find((x) => x.key === e.target.value)?.at ?? "every")}>
                        <option value="">Every system</option>
                        {systems.map((x) => (
                          <option key={x.key} value={x.key}>
                            {x.name}
                          </option>
                        ))}
                      </select>
                    </td>
                    <td data-label="Talkgroups">
                      <TalkgroupPicker label={`Delay ${n + 1}'s talkgroups`} value={r.talkgroups} names={sys ? (s.talkgroups[sys.shortName] ?? []) : []} onChange={(v) => edit(row, (x) => void (x.talkgroups = v))} />
                    </td>
                    <td data-label="Plugin">
                      <select
                        aria-label="Plugin"
                        value={several ?? r.plugins?.[0] ?? ""}
                        onChange={(e) => edit(row, (x) => void (x.plugins = e.target.value === several ? r.plugins : e.target.value ? [e.target.value] : []))}
                      >
                        <option value="">Every plugin</option>
                        {several && <option value={several}>{r.plugins!.map((p) => nameOf(c, plugins, p)).join(", ")}</option>}
                        {choices.map((o) => (
                          <option key={o.label} value={o.label}>
                            {o.title}
                          </option>
                        ))}
                      </select>
                    </td>
                    <td data-label="Delay">
                      <SliderNumber min={0} max={60} label="Delay, min" placeholder="none" value={r.delayS ? r.delayS / 60 : undefined} onChange={(v) => edit(row, (x) => void (x.delayS = Math.max(0, Math.round((v ?? 0) * 60))))} />
                    </td>
                    <td className="delay-remove">
                      <button type="button" className="btn ghost small danger" aria-label={`Remove delay ${n + 1}`} onClick={() => editRules(row.at, (rs) => rs.filter((_, j) => j !== row.i))}>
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
      <div className="list-add">
        <button type="button" className="btn" onClick={() => editRules("every", (rs) => [...rs, { delayS: 600 }])}>
          Add a delay
        </button>
      </div>
    </>
  );
}

/** What the rules come to on one system, for each copy that takes calls: null when nothing is delayed there. */
export function effectOn(c: Config, system: string, plugins: PluginInfo[]) {
  // (A copy turned off for this system gets none of its calls: nothing to delay.)
  const id = [...c.systems, ...c.conventional].find((x) => x.shortName === system)?.id;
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
      .filter((k) => k.enabled && !offFor(c, p.id, k.id, id))
      .map((k) => {
        const label = copyLabel(p.id, k.id);
        const rest = inEffect(c, label, system, null);
        const own = named.map((tgs) => ({ tgs, s: inEffect(c, label, system, tgs) })).filter((x) => x.s !== rest);
        return { label, title: copyTitle(c, p.id, p.manifest!.name, k.id), rest, own };
      }),
  );
  return rows.every((r) => !r.rest && !r.own.length) ? null : rows;
}

/** What the rules come to, system by system. */
function InEffect(props: { c: Config; plugins: PluginInfo[] }) {
  const { c, plugins } = props;
  const systems = scopes(c).flatMap((x) => {
    const rows = effectOn(c, x.name, plugins);
    return rows ? [{ name: x.name, rows }] : [];
  });
  if (!systems.length) return null;
  return (
    <div className="delay-effect">
      <span className="field-label">In effect</span>
      {systems.map(({ name, rows }) => (
        <div key={name} className="delay-effect-system">
          <b>{name}</b>
          <ul>
            {rows.map(({ label, title, rest, own }) => (
              <li key={label}>
                <span className="muted">{title}</span>{" "}
                <Figs inline items={[{ k: own.length ? "Other talkgroups" : "Every talkgroup", v: delayText(rest) }, ...own.map((x) => ({ k: x.tgs.join(", "), v: delayText(x.s) }))]} />
              </li>
            ))}
          </ul>
        </div>
      ))}
    </div>
  );
}

const WHAT =
  "Hold calls back from plugins for a while, for talkgroups that are sensitive or a service that asks for a delay. A delayed call's live audio isn't streamed.";
const WINS = "A row for one system, some talkgroups or one plugin replaces a broader one; otherwise the longest delay applies.";

/** Where delays are set (Setup → Plugins): every rule in one table, and what they come to. */
export function DelaysSection() {
  const s = useApp();
  const c = s.config;
  if (!c) return null;
  const plugins = takers(c, s.plugins?.plugins ?? []);
  return (
    <Section
      id="need-plugin-delays"
      title="Delays"
      hint={
        <>
          Hold calls back from plugins · no live audio{" "}
          <Info>
            {WHAT} {WINS}
          </Info>
        </>
      }
    >
      <section className="set-card delays-card">
        <RuleTable rows={allRows(c)} plugins={plugins} />
        <InEffect c={c} plugins={plugins} />
      </section>
    </Section>
  );
}

