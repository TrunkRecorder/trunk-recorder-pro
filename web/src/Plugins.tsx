// Plugins (desktop app). The Plugins page manages them: the installed ones,
// how each is doing while recording, its log, updates and uninstalling, and
// the plugin store (the registry's plugins, to install). They're set up in
// Setup, like the rest of the recorder: on or off and their settings for the
// whole recorder on its Plugins tab, their settings for each system on that
// system's card. All of it is in the config, saved as it's typed; while
// recording, plugins restart when their settings change.
//
// The settings forms are drawn from the schemas plugins describe themselves
// with (trunk-recorder-plugin's schema.rs lists the subset).

import { createContext, useContext, useEffect, useRef, useState, type ReactNode } from "react";
import {
  addPlugin,
  addSystemPluginCopy,
  dropIgnoredOverrides,
  installFromGitHub,
  installFromStore,
  pluginAction,
  pluginOn,
  removePlugin,
  removeSystemPluginCopy,
  setM4a,
  setPluginEnabled,
  setPluginSettings,
  setPluginShareDecrypted,
  setPluginSiteOn,
  setPluginSystemOn,
  settingsOpened,
  setView,
  systemAt,
  useApp,
  useSelect,
  type AppState,
  type PluginActionResult,
  type SystemRef,
  isRecording,
  applyHeld,
  dropHeld,
  heldAt,
  holdChange,
  savePluginForm,
  type HeldForm,
} from "./controller.ts";
import { activeSystems, siteNameOf } from "./config.ts";
import { range, within } from "./limits.ts";
import { EveryDelays, PluginDelay } from "./Delays.tsx";
import { IconPuzzle, IconUpload, IconWave } from "./Onboarding.tsx";
import { showTodo } from "./Setup.tsx";
import { CopyButton, DraftInput, NumberInput, ReleaseSlider, TextArea, TextInput, Toggle } from "./inputs.tsx";
import { numberList, talkgroupList, talkgroupProblem, textList } from "./fieldText.ts";
import { Card as SetupCard, ExpandAll, Group, Section, Switch } from "./SetupLayout.tsx";
import { Card, Fig } from "./charts.tsx";
import { clockAt } from "./fmt.ts";
import { ToneList } from "./ToneList.tsx";
import { heldPlace, openTodos } from "./todo.ts";
import { copyOwn, copyPerSite, pluginCopies } from "./protocol.ts";
import { fieldsOf, ignoredOf, offFor, offForSite, overridable, overridableSchema, overrideOf, siteOverridable, siteSchema } from "./pluginSettings.ts";
import { applies, editable, fillTemplate, PICK_KEYS, pickOf, picksTalkgroups, withPick, followRenames, mentions, refOptions, shownOnly, summarize, summaryValue, type KeyMemory } from "./pluginForm.ts";
import { signalChoices, signalRef } from "./Signals.tsx";
import { TalkgroupPicker } from "./TalkgroupPick.tsx";
import type { Config, System, Talkgroup, InstallProgress, M4aEncoder, PluginContribution, PluginInfo, PluginListing, PluginManifest, PluginSchema, PluginValues, PluginsList, SignalDef } from "./protocol.ts";
import { Author, InstallStage, newer, STAGES, StoreCard, StorePanel, TierChip, webUrl, type StoreWords } from "./StoreParts.tsx";
import { confirmed } from "./asking.ts";

/** "apiKey" → "Api key": a label for a field the plugin didn't title. */
function spell(key: string): string {
  const words = key
    .replace(/([a-z0-9])([A-Z])/g, "$1 $2")
    .replace(/[_-]+/g, " ")
    .trim()
    .toLowerCase();
  return words.charAt(0).toUpperCase() + words.slice(1);
}

const hasFields = (schema: PluginSchema | undefined) => fieldsOf(schema).length > 0;

const emptyValue = (v: unknown) => v === undefined || v === null || v === "" || (Array.isArray(v) && v.length === 0);

/** The fields an object's schema says have to be filled in. */
function requiredOf(schema: PluginSchema | undefined): string[] {
  const marked = fieldsOf(schema)
    .filter(([, f]) => f["x-required"])
    .map(([k]) => k);
  return [...new Set([...(schema?.required ?? []), ...marked])];
}

/** The labels of required fields left empty (a value for every system counts). */
function missing(schema: PluginSchema | undefined, values: PluginValues | undefined, inherited?: PluginValues): string[] {
  return requiredOf(schema)
    .filter((k) => emptyValue(values?.[k]) && emptyValue(inherited?.[k]))
    .map((k) => schema?.properties?.[k]?.title ?? spell(k));
}

/** Is a system set up for a plugin? Its required fields are filled in; when
 * the plugin marks none, it has a setting of its own (or one for every system). */
function systemSetUp(m: PluginManifest, values: PluginValues | undefined, inherited: PluginValues | undefined): boolean {
  if (requiredOf(m.system_config).length) return missing(m.system_config, values, inherited).length === 0;
  return fieldsOf(m.system_config).some(([k]) => !emptyValue(values?.[k]) || !emptyValue(inherited?.[k]));
}

/** …and one copy of it: its own settings, and the plugin's with what it sets again of them. */
function copySetUp(m: PluginManifest, copy: PluginValues | undefined, every: PluginValues | undefined): boolean {
  return systemSetUp(m, copyOwn(copy), every) && missing(m.config, overrideOf(m, copy), every).length === 0;
}

/** …and every copy of it, when it has several. */
function copiesSetUp(m: PluginManifest, copies: PluginValues[], every: PluginValues | undefined): boolean {
  return copies.length ? copies.every((v) => copySetUp(m, v, every)) : copySetUp(m, undefined, every);
}

/** The systems that set again settings of plugin `id` it doesn't let them (ignored by the recorder), by short name. */
function ignoringSystems(m: PluginManifest, c: Config, id: string): string[] {
  return systemsOf(c)
    .filter((x) => x.copies(id).some((v) => ignoredOf(m, v).length > 0))
    .map((x) => x.name);
}

const labelOf = (schema: PluginSchema | undefined, k: string) => schema?.properties?.[k]?.title ?? spell(k);

/** Where a copy sends things, when it overrides that: the host of the first web address it overrides. */
function destinationOf(m: PluginManifest, over: PluginValues): string | null {
  for (const [k, f] of fieldsOf(m.config)) {
    const v = over[k];
    if (f.format === "uri" && typeof v === "string" && isUrl(v)) return new URL(v).host;
  }
  return null;
}

/** The systems plugins can be set up for: where each is, its short name (conventional ones with channels), and its copies of each plugin. */
/** Some system that records names encryption keys (only then can a call be decrypted). */
function hasKeys(c: Config): boolean {
  return activeSystems(c).some((s) => !!s.keys?.trim()) || c.conventional.some((x) => x.enabled && !!x.keys?.trim());
}

export function systemsOf(c: Config): { at: SystemRef; id: number | undefined; name: string; copies: (id: string) => PluginValues[] }[] {
  const out: { at: SystemRef; id: number | undefined; name: string; copies: (id: string) => PluginValues[] }[] = c.systems.map((x, i) => ({
    at: i,
    id: x.id,
    name: x.shortName,
    copies: (id: string) => pluginCopies(x.plugins?.[id]),
  }));
  c.conventional.forEach((v, k) => {
    if (v.channels.length) out.push({ at: { conv: k }, id: v.id, name: v.shortName, copies: (id) => pluginCopies(v.plugins?.[id]) });
  });
  return out;
}

function isUrl(s: string): boolean {
  try {
    const u = new URL(s);
    return u.protocol === "http:" || u.protocol === "https:";
  } catch {
    return false;
  }
}

/** The settings a form shows, whole (the lists `x-ref` names are in them), and whose they are (for its buttons). */
const FormRoot = createContext<{ plugin: string; values: PluginValues }>({ plugin: "", values: {} });

/** Choices to tick, as chips; ticked ones no longer offered stay, marked. */
function Ticks(props: { id: string; options: { value: string; label: string }[]; value: string[]; onChange: (v: string[]) => void; none: string }) {
  const { options, value } = props;
  const gone = value.filter((v) => !options.some((o) => o.value === v)).map((v) => ({ value: v, label: `${v} (gone)` }));
  const all = [...options, ...gone];
  if (!all.length) return <span className="muted small">{props.none}</span>;
  return (
    <div className="ticks" id={props.id} role="group">
      {all.map((o) => {
        const on = value.includes(o.value);
        return (
          <button
            type="button"
            key={o.value}
            className={`chip tick${on ? " on" : ""}`}
            aria-pressed={on}
            onClick={() => props.onChange(on ? value.filter((v) => v !== o.value) : [...value, o.value])}
          >
            {o.label}
          </button>
        );
      })}
    </div>
  );
}

/** A read-only web address: shown in full, a button to open it in a new tab (labelled `x-open`), and one to copy it. */
function ReadOnlyLink(props: { url: string; open?: string }) {
  return (
    <span className="readonly-link">
      <a className="btn small primary" href={props.url} target="_blank" rel="noopener noreferrer">
        {props.open || "Open"} ↗
      </a>
      <code>{props.url}</code>
      <CopyButton text={props.url} />
    </span>
  );
}

/** An object's buttons (`x-actions`): each sends the plugin the object as it is now, and shows how it went (the plugin's answer, to this browser). */
function ActionButtons(props: { schema: PluginSchema | undefined; value: unknown }) {
  const root = useContext(FormRoot);
  const [said, setSaid] = useState<Record<string, { pending: boolean; ok: boolean; message: string }>>({});
  const defs = props.schema?.["x-actions"] ?? [];
  if (!defs.length || !root.plugin) return null;
  const press = async (id: string) => {
    setSaid((x) => ({ ...x, [id]: { pending: true, ok: false, message: "" } }));
    // (Not answered at all: `ask` gives up with no `ok`.)
    const r: Partial<PluginActionResult> = await pluginAction(root.plugin, id, props.value ?? {});
    setSaid((x) => ({ ...x, [id]: { pending: false, ok: r.ok === true, message: r.message ?? "" } }));
  };
  return (
    <div className="row plugin-buttons">
      {defs.map((d) => {
        const st = said[d.id];
        return (
          <span key={d.id} className="row">
            <button type="button" className="btn small" disabled={st?.pending} title={d.hint} onClick={() => void press(d.id)}>
              {d.label}
            </button>
            {st && (
              <span className={`small ${st.pending ? "muted" : st.ok ? "tone-ok" : "bad-text"}`} role="status">
                {st.pending ? "Sending…" : `${st.ok ? "✓" : "✗"} ${st.message || (st.ok ? "Done" : "Failed")}`}
              </span>
            )}
          </span>
        );
      })}
    </div>
  );
}

/**
 * A list's items, each its own group: titled by a field (`x-title`) with a line saying what it is (`x-summary`), an
 * on/off switch (an `enabled` field) and opened to edit one at a time; or numbered and always open. `panel`: the list is
 * a card of its own (a plugin's page), its fields laid out in a grid. `readOnly` (one the plugin fills in itself, such
 * as channels it looked up from a service): counted, each opened to view its fields as the plugin has them, its
 * buttons (`x-actions`) still there; nothing to add, remove, switch or type over, and it scrolls within its own height.
 * `x-fixed` (the plugin says which items there are, the user sets each one up): the same, but its items are edited,
 * except the fields that are `readOnly` themselves.
 */
function ObjectList(props: { f: PluginSchema; label: string; hint?: string; value: unknown; onChange: (v: unknown) => void; id: string; panel?: boolean }) {
  const { f, id } = props;
  const items = (Array.isArray(props.value) ? props.value : []) as PluginValues[];
  const itemLabel = f.items?.title ?? "Item";
  const titled = f.items?.["x-title"];
  const ro = !!f.readOnly;
  const fixed = ro || !!f["x-fixed"];
  const switched = !ro && f.items?.properties?.enabled?.type === "boolean";
  const fields = ro ? shownOnly(f.items) : f.items;
  const [open, setOpen] = useState<number | null>(null);
  const set = (next: PluginValues[]) => props.onChange(next.length ? next : undefined);
  const setItem = (i: number, v: PluginValues) => set(items.map((x, j) => (j === i ? v : x)));
  const remove = (i: number) => {
    set(items.filter((_, j) => j !== i));
    setOpen(null);
  };
  const add = () => {
    set([...items, {}]);
    setOpen(items.length);
  };
  const addButton = fixed ? (
    <span className="chip" aria-label={`${items.length} ${props.label.toLowerCase()}`}>
      {items.length}
    </span>
  ) : (
    <button type="button" className={`btn small${props.panel ? " primary" : ""}`} onClick={add}>
      Add {itemLabel.toLowerCase()}
    </button>
  );
  const list = items.map((item, i) => {
    const body = (
      <>
        <SchemaFields schema={fields} values={item ?? {}} onChange={(v) => setItem(i, v)} id={`${id}-${i}`} grid={props.panel} omit={titled && switched ? ["enabled"] : []} />
        <div className="row">
          <ActionButtons schema={f.items} value={item} />
          <span className="spacer" />
          {!fixed && (
            <button type="button" className="btn ghost small" onClick={() => remove(i)}>
              Remove {itemLabel.toLowerCase()}
            </button>
          )}
        </div>
      </>
    );
    if (!titled)
      return (
        <fieldset className="plugin-group" key={i}>
          <legend>
            {itemLabel} {i + 1}
          </legend>
          {body}
        </fieldset>
      );
    const name = typeof item?.[titled] === "string" && item[titled] ? String(item[titled]) : fixed ? `${itemLabel} ${i + 1}` : `New ${itemLabel.toLowerCase()}`;
    const on = item?.enabled !== false;
    const line = summarize(f.items, item ?? {});
    const edits = !fixed || editable(fields, item ?? {});
    return (
      <div className={`plugin-item${open === i ? " open" : ""}${on ? "" : " off"}`} key={i}>
        <div className="plugin-item-head">
          <button type="button" className="plugin-item-title" aria-expanded={open === i} onClick={() => setOpen(open === i ? null : i)}>
            <span className="plugin-item-name">{name}</span>
            {line && <span className="plugin-item-line">{line}</span>}
          </button>
          {switched && <Switch label={on ? "On" : "Off"} checked={on} onChange={(v) => setItem(i, { ...item, enabled: v })} />}
          <button type="button" className="btn ghost small" aria-expanded={open === i} onClick={() => setOpen(open === i ? null : i)}>
            {open === i ? "Close" : edits ? "Edit" : "View"}
          </button>
        </div>
        {open === i && <div className="plugin-item-body">{body}</div>}
      </div>
    );
  });
  const stack = `stack${fixed ? " plugin-list-fixed" : ""}`;
  if (props.panel)
    return (
      <Card title={props.label} actions={addButton}>
        {props.hint && <p className="muted small plugin-panel-hint">{props.hint}</p>}
        <div className={stack}>
          {list}
          {items.length === 0 && <p className="empty">None yet.</p>}
        </div>
      </Card>
    );
  return (
    <fieldset className="plugin-group">
      <legend>
        {props.label} {fixed && addButton}
      </legend>
      {props.hint && <p className="field-hint">{props.hint}</p>}
      <div className={stack}>
        {list}
        {fixed ? items.length === 0 && <p className="empty">None yet.</p> : <div>{addButton}</div>}
      </div>
    </fieldset>
  );
}

/** An object in a list (a group of fields each): drawn as [`ObjectList`]. */
const isList = (f: PluginSchema) => f.type === "array" && f.items?.type === "object";

/** Its value is picked from choices ([`choicesOf`]): ticked (a list) or from a menu. */
const choosesFrom = (f: PluginSchema) => !!(f.items?.enum || f["x-systems"] || f["x-signals"] || f["x-ref"] || f["x-system"]);

/**
 * The choices field `f` is picked from: its items' `enum`, the systems (`x-system`, `x-systems`), the signals
 * (`x-signals`), another list's items (`x-ref`, in `root`). `none`: said when there are none to pick.
 */
function choicesOf(f: PluginSchema, c: Config | null, root: PluginValues): { options: { value: string; label: string }[]; none: string } {
  if (f.items?.enum) return { options: f.items.enum.map((x, i) => ({ value: String(x), label: f.items?.["x-enum-labels"]?.[i] ?? String(x) })), none: "" };
  if (f["x-signals"]) return { options: c ? signalChoices(c) : [], none: "No signals yet: add them on a system's Signals or Tones card" };
  if (f["x-ref"]) return { options: refOptions(root, f["x-ref"]), none: `None yet: add them under ${spell(f["x-ref"])}` };
  return { options: (c ? systemsOf(c) : []).map((x) => ({ value: x.name, label: x.name })), none: "No systems yet" };
}

/** A menu of choices, `blank` first (not set); one picked that's no longer offered stays, marked. */
function Menu(props: { id: string; options: { value: string; label: string }[]; value: string; blank: string; onChange: (v: string | undefined) => void }) {
  const { options, value } = props;
  return (
    <select id={props.id} value={value} onChange={(e) => props.onChange(e.target.value === "" ? undefined : e.target.value)}>
      <option value="">{props.blank}</option>
      {options.map((o) => (
        <option key={o.value} value={o.value}>
          {o.label}
        </option>
      ))}
      {value && !options.some((o) => o.value === value) && <option value={value}>{value} (gone)</option>}
    </select>
  );
}

/** One setting. Empty text means "not set": the value for every system
 * (`inherited`), else the plugin's default, applies — shown as the placeholder. */
const textByComma = textList(/,/);
const numbersByComma = numberList(/,/);

function SchemaField(props: { name: string; schema: PluginSchema; value: unknown; onChange: (v: unknown) => void; id: string; inherited?: unknown; required?: boolean; panel?: boolean }) {
  const { schema: f, value, onChange, id, inherited } = props;
  const label = f.title ?? spell(props.name);
  const hint = f.description;
  const [shown, setShown] = useState(false);
  const c = useApp().config;
  const root = useContext(FormRoot);
  const fallback = emptyValue(inherited) ? f.default : inherited;
  const needed = !!props.required && emptyValue(value) && emptyValue(inherited);

  // What the plugin fills in itself (a name it looked up): said, not edited. A web address: opened, or copied.
  if (f.readOnly && f.type !== "object" && !isList(f)) {
    const shown = Array.isArray(value) ? value.join(", ") : value;
    const known = shown === undefined || shown === null || shown === "" ? undefined : String(shown);
    return (
      <div className="field">
        <span className="field-label">{label}</span>
        {known && f.format === "uri" && isUrl(known) ? <ReadOnlyLink url={known} open={f["x-open"]} /> : <span className={known ? "" : "muted"}>{known ?? "Not known yet"}</span>}
        {hint && <span className="field-hint">{hint}</span>}
      </div>
    );
  }

  if (f.type === "object") {
    const obj = (value && typeof value === "object" ? value : {}) as PluginValues;
    return (
      <fieldset className="plugin-group">
        <legend>{label}</legend>
        {hint && <p className="field-hint">{hint}</p>}
        <SchemaFields schema={f} values={obj} onChange={(v) => onChange(v)} id={id} />
      </fieldset>
    );
  }
  if (f.type === "array" && f["x-tones"])
    return (
      <div className="field">
        <span className="field-label">{label}</span>
        {hint && <span className="field-hint">{hint}</span>}
        <ToneList value={value} onChange={onChange} id={id} />
      </div>
    );
  if (isList(f)) return <ObjectList f={f} label={label} hint={hint} value={value} onChange={onChange} id={id} panel={props.panel} />;
  if (f.type === "boolean") {
    const on = typeof value === "boolean" ? value : fallback === true;
    return (
      <Toggle id={id} label={label} hint={hint} checked={on} onChange={onChange} />
    );
  }

  let control: React.ReactNode;
  let problem: string | null = null;
  if (choosesFrom(f)) {
    const { options, none } = choicesOf(f, c, root.values);
    if (f.type === "array") {
      const list = (Array.isArray(value) ? value : []).map(String);
      control = <Ticks id={id} options={options} value={list} onChange={(v) => onChange(v.length ? v : undefined)} none={none} />;
    } else {
      // A menu (with one no longer there, if it names one).
      const cur = typeof value === "string" ? value : "";
      const blank = !f["x-system"] ? "None" : typeof fallback === "string" && fallback ? `As for every system (${fallback})` : props.required ? "Choose a system" : "Every system";
      control = <Menu id={id} options={options} value={cur} blank={blank} onChange={onChange} />;
      if (cur && !options.some((o) => o.value === cur)) problem = f["x-system"] ? "No system has this name any more" : "No longer there";
    }
  } else if (f.enum) {
    const labels = f["x-enum-labels"];
    const cur = value ?? fallback ?? f.enum[0];
    control = (
      <select id={id} value={String(cur)} onChange={(e) => onChange(f.enum!.find((x) => String(x) === e.target.value))}>
        {f.enum.map((x, i) => (
          <option key={String(x)} value={String(x)}>
            {labels?.[i] ?? String(x)}
          </option>
        ))}
      </select>
    );
  } else if ((f.type === "integer" || f.type === "number") && f["x-slider"] && f.minimum !== undefined && f.maximum !== undefined) {
    // A slider (`x-slider`), in steps of `multipleOf`, with its value beside it: saved once let go.
    const cur = typeof value === "number" ? value : typeof fallback === "number" ? fallback : f.minimum;
    const step = f.multipleOf ?? (f.type === "integer" ? 1 : (f.maximum - f.minimum) / 100);
    const digits = String(step).split(".")[1]?.length ?? 0;
    const signed = f.minimum < 0;
    const text = (v: number) => `${signed && v > 0 ? "+" : ""}${v.toFixed(digits)}`;
    control = <ReleaseSlider id={id} className="plugin-slider" min={f.minimum} max={f.maximum} step={step} value={cur} label={label} text={text} onChange={onChange} />;
  } else if (f.type === "integer" || f.type === "number") {
    control = (
      <NumberInput
        id={id}
        label={label}
        inputMode={f.type === "integer" ? "numeric" : "decimal"}
        value={typeof value === "number" ? value : undefined}
        placeholder={fallback !== undefined && fallback !== null ? String(fallback) : ""}
        onChange={onChange}
      />
    );
    if (typeof value === "number") {
      if (f.type === "integer" && !Number.isInteger(value)) problem = "A whole number";
      else if (f.minimum !== undefined && value < f.minimum) problem = `At least ${f.minimum}`;
      else if (f.maximum !== undefined && value > f.maximum) problem = `At most ${f.maximum}`;
    }
  } else if (f.type === "array") {
    const items = Array.isArray(value) ? value : [];
    const numeric = f.items?.type === "integer" || f.items?.type === "number";
    const tgs = !!f["x-talkgroups"];
    control = (
      <DraftInput
        id={id}
        className={numeric || tgs ? "mono" : ""}
        codec={numeric ? numbersByComma : tgs ? talkgroupList : textByComma}
        value={tgs ? items.map(String) : items}
        placeholder={Array.isArray(fallback) && fallback.length ? fallback.join(", ") : tgs ? "1001, 1000-1099, 507*" : "Separate with commas"}
        onChange={(vals) => onChange(vals.length ? vals : undefined)}
      />
    );
    if (numeric && items.some((x) => typeof x === "number" && Number.isNaN(x))) problem = "Numbers, separated with commas";
    if (tgs) problem = talkgroupProblem(items);
  } else {
    const text = typeof value === "string" ? value : "";
    const placeholder = typeof fallback === "string" ? fallback : "";
    const set = (v: string) => onChange(v === "" ? undefined : v);
    if (f["x-multiline"]) {
      control = <TextArea id={id} rows={4} value={text} placeholder={placeholder} onChange={set} />;
    } else if (f["x-secret"]) {
      // A placeholder is never masked, even in a password box: one set above is shown as a secret is (summaryValue)
      // until Show.
      const secretHint = !emptyValue(inherited) && !shown ? `${summaryValue(f, inherited)} (set above)` : placeholder;
      control = (
        <span className="secret">
          <TextInput id={id} className="mono" type={shown ? "text" : "password"} autoComplete="off" value={text} placeholder={secretHint} onChange={set} />
          <button type="button" className="btn ghost small" onClick={() => setShown(!shown)} aria-label={shown ? `Hide ${label}` : `Show ${label}`}>
            {shown ? "Hide" : "Show"}
          </button>
        </span>
      );
    } else {
      control = <TextInput id={id} type={f.format === "uri" ? "url" : "text"} value={text} placeholder={placeholder} onChange={set} />;
    }
    if (f.format === "uri" && text && !isUrl(text)) problem = "A web address, like https://example.com";
  }

  return (
    <div className="field">
      <label className="field-label" htmlFor={id}>
        {label}
      </label>
      {control}
      {problem ? (
        <span className="field-hint bad-text">{problem}</span>
      ) : (
        <>
          {hint && <span className="field-hint">{hint}</span>}
          {needed && <span className="field-hint warn-text">Needed</span>}
        </>
      )}
    </div>
  );
}

/** A field that wants a whole row of a grid: a group, a list of groups, tones, choices to tick, a text area. */
function wide(f: PluginSchema): boolean {
  return f.type === "object" || isList(f) || (f.type === "array" && (!!f["x-tones"] || choosesFrom(f))) || !!f["x-multiline"];
}

export function SchemaFields(props: {
  schema: PluginSchema | undefined;
  values: PluginValues;
  onChange: (v: PluginValues) => void;
  id: string;
  inherited?: PluginValues;
  /** The fields to mark as needed (by default, those the schema requires). */
  required?: string[];
  /** Laid out in a grid (a plugin's page), rather than one under another. */
  grid?: boolean;
  /** Fields drawn elsewhere (an item's switch). */
  omit?: string[];
  /** The system's talkgroups (a system's settings): named in a talkgroup picker. */
  talkgroups?: Talkgroup[];
}) {
  const required = props.required ?? requiredOf(props.schema);
  // The SDK's Talkgroups: one picker where its menu is, its lists in it ([`PICK_KEYS`]).
  const picks = picksTalkgroups(props.schema);
  const picker = (k: string) => picks && k === "talkgroupMode";
  const fields = fieldsOf(props.schema).filter(([k, f]) => !props.omit?.includes(k) && (picker(k) || (picks && PICK_KEYS.some((x) => x === k)) ? picker(k) : applies(props.schema, props.values, f)));
  return (
    <div className={props.grid ? "plugin-grid" : "stack plugin-fields"}>
      {fields.map(([k, f]) => {
        const field = picker(k) ? (
          <div key={k} className="field">
            <span className="field-label">{f.title ?? spell(k)}</span>
            <TalkgroupPicker label={f.title ?? spell(k)} value={pickOf(props.values) ?? pickOf(props.inherited)} names={props.talkgroups ?? []} onChange={(v) => props.onChange(withPick(props.values, v))} />
          </div>
        ) : (
          <SchemaField
            key={k}
            name={k}
            schema={f}
            id={`${props.id}-${k}`}
            value={props.values[k]}
            inherited={props.inherited?.[k]}
            required={required.includes(k)}
            onChange={(v) => {
              const next = { ...props.values };
              if (v === undefined) delete next[k];
              else next[k] = v;
              props.onChange(next);
            }}
          />
        );
        return props.grid ? (
          <div key={k} className={wide(f) || picker(k) ? "wide" : ""}>
            {field}
          </div>
        ) : (
          field
        );
      })}
    </div>
  );
}

/** On a system's card in Setup: its settings for each plugin that's on and
 * takes some (an upload service's key for this system, say), and any of the
 * plugin's own settings it changes for this system (another server, say). A
 * plugin can be added again, for a second copy of it for this system (to
 * upload to two places, say): it runs again, with those settings, for this
 * system alone. */
export function SystemPluginSettings(props: { system: SystemRef }) {
  const s = useApp();
  const [adding, setAdding] = useState(false);
  const c = s.config;
  if (!c || !s.plugins) return null;
  const sys = systemAt(c, props.system);
  // A trunked system's sites, when it has several: each can be set up on its own.
  const sites = sys && "sites" in sys && sys.sites.length > 1 ? sys.sites : [];
  // (Off for this system, or with nothing for one system to set: not here.)
  const plugins = s.plugins.plugins.filter(
    (p) => pluginOn(c, p.id) && p.manifest && !offFor(c, p.id, sys?.id) && (hasFields(p.manifest.system_config) || overridable(p.manifest).length > 0 || sites.length > 0),
  );
  // A copy of its own makes sense for a plugin that's told which systems are its.
  const copyable = plugins.filter((p) => hasFields(p.manifest!.system_config));
  if (!sys || !sys.shortName || plugins.length === 0) return null;
  const add = (id: string) => {
    addSystemPluginCopy(props.system, id);
    setAdding(false);
  };
  return (
    <div className="system-plugins stack" id={typeof props.system === "number" ? `need-sysplug-${sys.shortName}` : `need-convplug-${sys.shortName}`}>
      {plugins.flatMap((p) => {
        const m = p.manifest!;
        const every = c.plugins?.[p.id]?.settings;
        const copies = pluginCopies(sys.plugins?.[p.id]);
        const idOf = (i: number) => `sp-${p.id}-${sys.shortName}${i ? `-${i + 1}` : ""}`;
        return (copies.length ? copies : [undefined]).map((values, i) => {
          const over = overrideOf(m, values);
          const to = destinationOf(m, over);
          return (
            <fieldset className="plugin-group" key={`${p.id}-${i}`}>
              <legend>
                {m.name}
                {copies.length > 1 && <span className="muted"> · copy {i + 1}</span>}
                {to && <span className="muted"> · to {to}</span>}
              </legend>
              {copies.length > 1 && (
                <div className="plugin-copy-head">
                  <span className="field-hint muted">{i === 0 ? "The first" : `Another, for ${sys.shortName} alone`}</span>
                  <button type="button" className="btn ghost small danger" onClick={() => removeSystemPluginCopy(props.system, p.id, i)} aria-label={`Remove ${m.name} copy ${i + 1}`}>
                    Remove
                  </button>
                </div>
              )}
              {hasFields(m.system_config) && (
                <>
                  {!copySetUp(m, values, every) && <p className="field-hint warn-text">Not set up for {sys.shortName} yet.</p>}
                  <Held form={{ kind: "copy", plugin: p.id, system: props.system, copy: i }} name={m.name} saved={copyOwn(values)} restarts>
                    {(own, change) => <SchemaFields schema={m.system_config} values={own} inherited={every} onChange={change} id={idOf(i)} talkgroups={s.talkgroups[sys.shortName]} />}
                  </Held>
                </>
              )}
              {i === 0 && sites.length > 0 && (
                <div className="plugin-systems small" role="group" aria-label={`Sites ${m.name} is on for`}>
                  <span className="muted">Sites</span>{" "}
                  {sites.map((site) => {
                    const off = offForSite(c, p.id, site.id);
                    const name = siteNameOf(sys as System, site);
                    return (
                      <button
                        type="button"
                        key={name}
                        className={`chip tick${off ? "" : " on"}`}
                        aria-pressed={!off}
                        disabled={site.id === undefined}
                        title={site.id === undefined ? "Saved first" : off ? `Off for ${name}: its radio activity, status and log lines aren't sent` : `On for ${name}`}
                        onClick={() => setPluginSiteOn(p.id, site.id!, off)}
                      >
                        {name}
                      </button>
                    );
                  })}
                </div>
              )}
              {siteOverridable(m).length > 0 &&
                sites
                  .filter((site) => site.id !== undefined && !offForSite(c, p.id, site.id))
                  .map((site) => {
                    const own = copyPerSite(values)[String(site.id)] ?? {};
                    const name = siteNameOf(sys as System, site);
                    const set = fieldsOf(siteSchema(m)).filter(([k]) => !emptyValue(own[k]));
                    return (
                      <details className="plugin-override" key={site.id} open={set.length > 0}>
                        <summary>
                          {name}
                          <span className="muted"> · {set.length ? set.map(([k]) => labelOf(m.system_config, k)).join(", ") : `as ${sys.shortName}`}</span>
                        </summary>
                        <Held form={{ kind: "site", plugin: p.id, system: props.system, copy: i, site: site.id! }} name={m.name} saved={own} restarts>
                          {(o, change) => <SchemaFields schema={siteSchema(m)} values={o} inherited={copyOwn(values)} onChange={change} id={`${idOf(i)}-site${site.id}`} talkgroups={s.talkgroups[sys.shortName]} />}
                        </Held>
                      </details>
                    );
                  })}
              {overridable(m).length > 0 && (
                <Held form={{ kind: "override", plugin: p.id, system: props.system, copy: i }} name={m.name} saved={over} restarts>
                  {(o, change) => <PluginOverride m={m} over={o} every={every} system={sys.shortName} id={`${idOf(i)}-ov`} onChange={change} />}
                </Held>
              )}
            </fieldset>
          );
        });
      })}
      {copyable.length > 0 && (
        <div className="plugin-add-copy">
          {!adding ? (
            <button type="button" className="btn ghost small" onClick={() => setAdding(true)} title={`Run a plugin again for ${sys.shortName}, with settings of its own`}>
              + Add plugin
            </button>
          ) : (
            <div className="plugin-add-pick" role="group" aria-label={`Add a plugin to ${sys.shortName}`}>
              <span className="small muted">Another copy for {sys.shortName}:</span>
              {copyable.map((p) => (
                <button type="button" key={p.id} className="btn small" onClick={() => add(p.id)}>
                  {p.manifest!.name}
                </button>
              ))}
              <button type="button" className="btn ghost small" onClick={() => setAdding(false)}>
                Cancel
              </button>
            </div>
          )}
        </div>
      )}
    </div>
  );
}

/** A system's copy of a plugin: those of the plugin's own settings it lets
 * a system set again (`system_overrides`), to change for this system alone.
 * Those left empty are as for every system (shown as the placeholder). */
function PluginOverride(props: { m: PluginManifest; over: PluginValues; every: PluginValues | undefined; system: string; id: string; onChange: (v: PluginValues) => void }) {
  const { m, over, every } = props;
  const schema = overridableSchema(m);
  const changed = fieldsOf(schema).filter(([k]) => !emptyValue(over[k]) || typeof over[k] === "boolean");
  const [open, setOpen] = useState(changed.length > 0 || missing(schema, over, every).length > 0);
  return (
    <details className="plugin-override" open={open} onToggle={(e) => setOpen((e.target as HTMLDetailsElement).open)}>
      <summary>
        {m.name} shared settings
        <span className="muted">
          {" "}
          · {changed.length === 0 ? "default" : `${changed.map(([k]) => labelOf(m.config, k)).join(", ")} changed for ${props.system}`}
        </span>
      </summary>
      <p className="field-hint">Empty: default</p>
      <SchemaFields schema={schema} values={over} inherited={every} onChange={props.onChange} id={props.id} />
      {changed.length > 0 && (
        <button type="button" className="btn ghost small" onClick={() => props.onChange({})}>
          Reset to default
        </button>
      )}
    </details>
  );
}

/** Setup's Plugins tab: each installed plugin, to turn on and set up. */
export function PluginSetupPanel() {
  const s = useApp();
  const list = s.plugins;
  const c = s.config;
  if (!c) return null;
  const plugins = [...(list?.plugins ?? [])].sort((a, b) => (a.manifest?.name ?? a.id).localeCompare(b.manifest?.name ?? b.id));
  return (
    <Section
      id="need-plugins"
      title="Plugins"
      hint="Per-system settings: on each system's card"
      actions={
        <>
          <ExpandAll keys={plugins.map(plugKey)} />
          <button className="btn" onClick={() => setView("plugins")}>
            Find and install plugins…
          </button>
        </>
      }
    >
      {!list ? (
        <p className="muted">Loading…</p>
      ) : (
        <div className="stack">
          {plugins.map((p) => (
            <PluginSetupCard key={p.id} p={p} c={c} n={plugins.length} />
          ))}
          {plugins.some((p) => pluginOn(c, p.id)) && <EveryDelays />}
          {plugins.length === 0 && (
            <p className="empty">
              No plugins installed yet.{" "}
              <button className="btn ghost small" onClick={() => setView("plugins")}>
                Find plugins
              </button>
            </p>
          )}
        </div>
      )}
    </Section>
  );
}

/** A plugin's card key on Setup's Plugins tab, for its open/closed memory. */
const plugKey = (p: PluginInfo) => `plug:${p.id}`;

function PluginSetupCard(props: { p: PluginInfo; c: Config; n: number }) {
  const { p, c } = props;
  const s = useApp();
  const m = p.manifest;
  const { on, recording, st, needs, state } = usePluginStatus(p, c);
  const settings = c.plugins?.[p.id]?.settings;
  const imported = openTodos(s).find((t) => t.target === `plugin-${p.id}`);
  const systems = systemsOf(c);
  const ownSettings = !!m && hasFields(m.system_config);
  const ignoring = m ? ignoringSystems(m, c, p.id) : [];
  return (
    <SetupCard
      cardKey={plugKey(p)}
      n={props.n}
      id={`need-plugin-${p.id}`}
      className={`plugin-card${on ? "" : " off"}${imported ? " needs" : ""}`}
      head={
        <PluginHead
          p={p}
          tone={st.tone}
          state={state}
          titleId={`ps-${p.id}`}
        />
      }
      actions={<PluginSwitch p={p} on={on} />}
      note={imported && <div className="field-needs set-card-needs">{imported.text}</div>}
    >
      <div className="plugin-card-body stack">
        {m?.description && <p className="plugin-desc">{m.description}</p>}
        {p.problem && <p className="small bad-text">{p.problem}</p>}
        {m?.page ? (
          <div className="row">
            <button className="btn" onClick={() => setView("plugin", p.id)}>
              Open {m.page.title || m.name}
            </button>
            <span className="muted small">Settings on its own page</span>
          </div>
        ) : (
          m && hasFields(m.config) && (
            <div className="plugin-settings stack">
              <PluginSettingsForm p={p} m={m} settings={settings} needs={needs} />
            </div>
          )
        )}
        {m && on && systems.length > 0 && (
          <div className="plugin-systems small" role="group" aria-label={`Systems ${m.name} is on for`}>
            <span className="muted">Systems</span>{" "}
            {systems.map((x) => {
              const off = offFor(c, p.id, x.id);
              return (
                <button
                  type="button"
                  key={x.name}
                  className={`chip tick${off ? "" : " on"}`}
                  aria-pressed={!off}
                  disabled={x.id === undefined}
                  title={x.id === undefined ? "Saved first" : off ? `Off for ${x.name}: nothing of it is sent` : `On for ${x.name}`}
                  onClick={() => setPluginSystemOn(p.id, x.id!, off)}
                >
                  {x.name}
                </button>
              );
            })}
          </div>
        )}
        {m && ignoring.length > 0 && (
          <div className="plugin-systems small" role="status">
            <span className="warn-text">Ignored overrides</span> <span className="muted">{ignoring.join(", ")}</span>{" "}
            <button type="button" className="btn ghost small" onClick={() => dropIgnoredOverrides(p.id, m.system_overrides ?? [], m.site_overrides ?? [])} title={`Settings these systems set again that ${m.name} doesn't let them`}>
              Remove
            </button>
          </div>
        )}
        {m && ownSettings && (
          <div className="plugin-systems small">
            <span className="muted">For each system:</span>{" "}
            {systems.length === 0 ? (
              <span className="muted">no systems yet.</span>
            ) : !on ? (
              <span className="muted">turn it on first.</span>
            ) : (
              systems.filter((x) => !offFor(c, p.id, x.id)).map((x) => {
                const ok = copiesSetUp(m, x.copies(p.id), settings);
                return (
                  <button
                    key={x.name}
                    className={`chip ${ok ? "ok" : "warn"}`}
                    title={ok ? `Set up for ${x.name}` : `Not set up for ${x.name} yet`}
                    onClick={() => showTodo(typeof x.at === "number" ? `sysplug-${x.name}` : `convplug-${x.name}`)}
                  >
                    {ok ? "✓" : "!"} {x.name}
                  </button>
                );
              })
            )}
          </div>
        )}
        {on && hasKeys(c) && (m?.subscribe.includes("audio") || m?.subscribe.includes("call.concluded")) && (
          <Toggle
            label="Share decrypted calls"
            hint="Once sent, they can't be taken back"
            info="Calls decrypted with your keys go to it too. Once sent they can't be taken back, and may become public."
            checked={!!c.plugins?.[p.id]?.shareDecrypted}
            onChange={(v) => setPluginShareDecrypted(p.id, v)}
          />
        )}
        {on && (m?.subscribe.includes("audio") || m?.subscribe.includes("call.concluded")) && <PluginDelay p={p} c={c} />}
        {recording && on && <ChangesNote m={m} />}
      </div>
    </SetupCard>
  );
}

/**
 * A plugin's own settings (`config`), its buttons, and lists that name others' items kept in step. `page`: on its own
 * page, each list of items is a card of its own and the rest a card of settings.
 */
function PluginSettingsForm(props: { p: PluginInfo; m: PluginManifest; settings: PluginValues | undefined; needs: string[]; page?: boolean }) {
  const { p, m } = props;
  return (
    <Held form={{ kind: "settings", plugin: p.id }} name={m.name} saved={props.settings ?? {}} restarts={!m.live_settings}>
      {(values, set) => <PluginSettingsFields {...props} values={values} set={set} />}
    </Held>
  );
}

/** [`PluginSettingsForm`]'s fields, showing `values` (held or saved), changed with `set`. */
function PluginSettingsFields(props: { p: PluginInfo; m: PluginManifest; values: PluginValues; set: (v: PluginValues) => void; needs: string[]; page?: boolean }) {
  const { p, m, values } = props;
  const keys = useRef<KeyMemory>({});
  const change = (v: PluginValues) => props.set(followRenames(m.config, values, v, keys.current));
  if (!props.page)
    return (
      <FormRoot.Provider value={{ plugin: p.id, values }}>
        <SchemaFields schema={m.config} values={values} onChange={change} id={`pg-${p.id}`} required={props.needs} />
        <ActionButtons schema={m.config} value={values} />
      </FormRoot.Provider>
    );
  const fields = fieldsOf(m.config);
  const rest = fields.filter(([, f]) => !isList(f));
  const restSchema: PluginSchema = { ...m.config, properties: Object.fromEntries(rest), "x-order": rest.map(([k]) => k) };
  const setField = (k: string, v: unknown) => {
    const next = { ...values };
    if (v === undefined) delete next[k];
    else next[k] = v;
    change(next);
  };
  return (
    <FormRoot.Provider value={{ plugin: p.id, values }}>
      {fields
        .filter(([, f]) => isList(f))
        .map(([k, f]) => (
          <ObjectList key={k} panel f={f} label={f.title ?? spell(k)} hint={f.description} value={values[k]} onChange={(v) => setField(k, v)} id={`pg-${p.id}-${k}`} />
        ))}
      {(rest.length > 0 || m.config?.["x-actions"]?.length) && (
        <Card title="Settings">
          <SchemaFields schema={restSchema} values={values} onChange={change} id={`pg-${p.id}`} required={props.needs.filter((k) => rest.some(([r]) => r === k))} grid />
          <ActionButtons schema={m.config} value={values} />
        </Card>
      )}
    </FormRoot.Provider>
  );
}

/**
 * Plugin settings changed while recording that would restart the plugin
 * (`restarts`: its own settings when it doesn't take them as it runs; a
 * system's copy of it, always): held until Apply, so a restart is one the
 * user chose, not one per field. Discard drops them. They're the controller's
 * (`holdChange`), so they last while the page changes and are listed with
 * what else is waiting (todo.ts `waiting`); when not recording, a change is
 * saved at once.
 */
function Held(props: { form: HeldForm; name: string; saved: PluginValues; restarts: boolean; children: (values: PluginValues, change: (v: PluginValues) => void) => ReactNode }) {
  const { form } = props;
  const recording = useSelect((x) => isRecording(x.phase));
  const draft = useSelect((x) => heldAt(x, form)?.values);
  // Where Show (the list of what's waiting) brings you: this bar.
  const target = useSelect((x) => heldPlace(x, form).target);
  const change = (v: PluginValues) => {
    if (draft !== undefined || (recording && props.restarts)) holdChange({ form, name: props.name, values: v });
    else savePluginForm(form, v);
  };
  return (
    <>
      {props.children(draft ?? props.saved, change)}
      {draft !== undefined && (
        <div className="held-bar" role="status" id={target && `need-${target}`}>
          <span className="small">Not applied · Apply restarts {props.name}{recording ? "" : " when recording starts"}</span>
          <button type="button" className="btn primary small" onClick={() => applyHeld([form])}>
            Apply
          </button>
          <button type="button" className="btn ghost small" onClick={() => dropHeld(form)}>
            Discard
          </button>
        </div>
      )}
    </>
  );
}

/** The plugins (installed, on) that have a page of their own, for the navigation. */
function pluginPages(s: AppState): { id: string; title: string }[] {
  return (s.plugins?.plugins ?? [])
    .filter((p) => p.manifest?.page && pluginOn(s.config, p.id))
    .map((p) => ({ id: p.id, title: p.manifest!.page!.title || p.manifest!.name }))
    .sort((a, b) => a.title.localeCompare(b.title));
}

/** [`pluginPages`], drawn again only when they change. */
export function usePluginPages(): { id: string; title: string }[] {
  return useSelect(pluginPages, (a, b) => a.length === b.length && a.every((p, i) => p.id === b[i].id && p.title === b[i].title));
}

/** A plugin as its card in Setup and its own page show it: on, recording, what it needs set, its state in words. */
function usePluginStatus(p: PluginInfo, c: Config) {
  const s = useApp();
  const on = pluginOn(c, p.id);
  const recording = isRecording(s.phase);
  const st = stateOf(p, on, recording);
  const needs = p.runtime.needs;
  return { on, recording, st, needs, state: needs.length && on ? "Needs setting up" : st.text };
}

/** What changing its settings does while it runs. */
function ChangesNote(props: { m: PluginManifest | null | undefined }) {
  return <p className="small muted">{props.m?.live_settings ? "Changes apply live" : <span title="Delays apply live">Changes wait for Apply, which restarts it</span>}</p>;
}

/** A plugin's log, newest last (`newestFirst`: first). */
function LogLines(props: { p: PluginInfo; newestFirst?: boolean }) {
  const lines = props.newestFirst ? [...props.p.runtime.log].reverse() : props.p.runtime.log;
  return (
    <pre className="log-lines plugin-log">
      {lines.map((l, i) => (
        <div key={i} className={l.level === "info" ? "" : "bad-text"}>
          {clockAt(l.time, true)} {l.text}
        </div>
      ))}
    </pre>
  );
}

/** A plugin's own page: all its settings, room to work in, its log. */
export function PluginPage(props: { id: string }) {
  const s = useApp();
  const c = s.config;
  const p = s.plugins?.plugins.find((x) => x.id === props.id);
  if (!c || !s.plugins) return <p className="muted">Loading…</p>;
  if (!p?.manifest) return <p className="empty">No plugin {props.id} is installed.</p>;
  return <PluginPageOf p={p} m={p.manifest} c={c} />;
}

function PluginPageOf(props: { p: PluginInfo; m: PluginManifest; c: Config }) {
  const { p, m, c } = props;
  const { on, recording, st, needs, state } = usePluginStatus(p, c);
  const message = p.problem ?? (on && p.runtime.message && p.runtime.message !== "running" ? p.runtime.message : "");
  return (
    <div className="plugin-page stack">
      <section className="panel" aria-labelledby={`pp-${p.id}`}>
        <PluginHead p={p} tone={st.tone} state={state} titleId={`pp-${p.id}`} actions={<PluginSwitch p={p} on={on} />} />
        {m.description && <p className="plugin-desc">{m.description}</p>}
        {message && <p className={`small ${st.tone === "bad" ? "bad-text" : st.tone === "warn" ? "warn-text" : "muted"}`}>{message}</p>}
        {on && <PluginNotices p={p} shown={message} />}
        {recording && on && <ChangesNote m={m} />}
      </section>
      {hasFields(m.config) && <PluginSettingsForm p={p} m={m} settings={c.plugins?.[p.id]?.settings} needs={needs} page />}
      <Card title="Log">
        {p.runtime.log.length ? (
          <LogLines p={p} newestFirst />
        ) : (
          <p className="empty">Nothing yet{recording ? "" : ": it runs while the recorder records"}.</p>
        )}
      </Card>
    </div>
  );
}

/** A plugin's name, version, where it came from and state; `actions` beside them (its On/Off switch). */
function PluginHead(props: { p: PluginInfo; tone: string; state: string; titleId: string; extra?: React.ReactNode; actions?: React.ReactNode }) {
  const { p } = props;
  const m = p.manifest;
  return (
    <div className="plugin-head">
      <span className={`plugin-icon tone-${props.tone}`} aria-hidden="true">
        {/* What it does: streams live audio, uploads calls, or something else. */}
        {m?.subscribe.includes("audio") ? <IconWave /> : m?.subscribe.includes("call.concluded") ? <IconUpload /> : <IconPuzzle />}
      </span>
      <div className="plugin-title">
        <div className="row">
          <strong id={props.titleId}>{m?.name ?? p.id}</strong>
          {m && <span className="chip">v{m.version}</span>}
          {p.custom && (
            <span className="chip" title={p.path}>
              your build
            </span>
          )}
          {p.unlistedFrom && <TierChip tier="unreviewed" title={`From ${p.unlistedFrom}; unreviewed`} />}
          {props.extra}
        </div>
        <span className={`plugin-state tone-${props.tone}`}>{props.state}</span>
      </div>
      {props.actions}
    </div>
  );
}

/** A plugin's On/Off switch. */
function PluginSwitch(props: { p: PluginInfo; on: boolean }) {
  const { p, on } = props;
  return <Switch label={on ? "On" : "Off"} title={p.problem ? "It can't run: see below" : ""} checked={on} disabled={!!p.problem && !on} onChange={(v) => setPluginEnabled(p.id, v)} />;
}

/** M4A for the plugins that upload it (Setup's Recording tab). */
/** The plugins on that take an .m4a of each call (made for them whether or not it's kept). */
export function useM4aPlugins(): PluginInfo[] {
  const s = useApp();
  return (s.plugins?.plugins ?? []).filter((p) => pluginOn(s.config, p.id) && p.manifest?.audio_formats.includes("m4a"));
}

export function M4aSettings() {
  const s = useApp();
  const c = s.config;
  const a = c?.recording.m4a ?? { encoder: "auto", bitrateKbps: 32 };
  const found = s.plugins?.encoderFound ?? null;
  const wanted = useM4aPlugins();
  const [kbps, setKbps] = useState(String(a.bitrateKbps));
  useEffect(() => setKbps(String(a.bitrateKbps)), [a.bitrateKbps]);
  return (
    <section className="set-card" aria-labelledby="m4a-title">
      <header className="set-card-head">
        <div className="set-card-title">
          <h3 id="m4a-title">M4A audio</h3>
          <span className="set-card-sub">⅒ the size of WAV</span>
        </div>
        <span className="spacer" />
        {found ? <span className="chip ok">{found}</span> : <span className={`chip ${wanted.length ? "bad" : ""}`}>{a.encoder === "none" ? "off" : "no encoder found"}</span>}
      </header>
      <Group
        title="Encoding"
        hint={
          <>
            For M4A uploads and <b>Keep .m4a</b>{" "}
            {wanted.length > 0 && !found && (
              <span className="bad-text">
                {wanted.map((p) => p.manifest!.name).join(", ")} {wanted.length > 1 ? "need" : "needs"} it: install ffmpeg.
              </span>
            )}
          </>
        }
      >
        <div className="field">
          <label className="field-label" htmlFor="m4a-encoder">
            Encoder
          </label>
          <select id="m4a-encoder" value={a.encoder} onChange={(e) => setM4a({ encoder: e.target.value as M4aEncoder })}>
            <option value="auto">Automatic (ffmpeg, then afconvert, then fdkaac)</option>
            <option value="ffmpeg">ffmpeg</option>
            <option value="afconvert">afconvert (macOS)</option>
            <option value="fdkaac">fdkaac</option>
            <option value="none">None: WAV only</option>
          </select>
        </div>
        <div className="field">
          <label className="field-label" htmlFor="m4a-kbps">
            Bitrate, kbps
          </label>
          <input
            id="m4a-kbps"
            className="mono"
            type="number"
            min={range("Recording.m4a.bitrateKbps")[0]}
            max={range("Recording.m4a.bitrateKbps")[1]}
            value={kbps}
            onChange={(e) => setKbps(e.target.value)}
            onBlur={() => {
              const k = Math.round(Number(kbps));
              if (within("Recording.m4a.bitrateKbps", k) === k && k !== a.bitrateKbps) setM4a({ bitrateKbps: k });
              else setKbps(String(a.bitrateKbps));
            }}
          />
          <span className="field-hint">Trunk Recorder: 32</span>
        </div>
      </Group>
    </section>
  );
}

/** What a plugin says stays true (a setting to fix), under its status: all but the one `shown` already. */
function PluginNotices(props: { p: PluginInfo; shown: string }) {
  const notices = (props.p.runtime.notices ?? []).filter((n) => n.message && n.message !== props.shown);
  if (!notices.length) return null;
  return (
    <>
      {notices.map((n) => (
        <p key={n.message} className={`small plugin-notice ${n.state === "error" ? "bad-text" : n.state === "warning" ? "warn-text" : "muted"}`}>
          {n.message}
        </p>
      ))}
    </>
  );
}

/** How a plugin is doing, in a word or two, and its tone. */
function stateOf(p: PluginInfo, on: boolean, recording: boolean): { tone: "ok" | "warn" | "bad" | "off"; text: string } {
  if (p.problem) return { tone: "bad", text: "Can't run" };
  if (!on) return { tone: "off", text: "Off" };
  const r = p.runtime;
  if (!recording) return r.state === "error" && r.message ? { tone: "bad", text: "Stopped with a problem" } : { tone: "off", text: "Runs while recording" };
  switch (r.state) {
    case "ok":
      return { tone: "ok", text: "Running" };
    case "warning":
      return { tone: "warn", text: "Needs attention" };
    case "error":
      return { tone: "bad", text: "Not running" };
    case "starting":
      return { tone: "warn", text: "Starting…" };
    default:
      return { tone: "off", text: "Not running" };
  }
}

/** An installed plugin on the Plugins page: how it's doing, its log, updates; "Set up" goes to Setup. */
function PluginCard(props: { p: PluginInfo; recording: boolean; listing?: PluginListing; install?: InstallProgress }) {
  const { p, recording, listing, install } = props;
  const m = p.manifest;
  const s = useApp();
  const on = pluginOn(s.config, p.id);
  const st = stateOf(p, on, recording);
  const r = p.runtime;
  const message = p.problem ?? (on && r.message && r.message !== "running" ? r.message : "");
  const counted = r.ok + r.skipped + r.declined + r.failed + (r.unreported ?? 0) > 0;
  const needsM4a = m?.audio_formats.includes("m4a");
  const needs = on ? p.runtime.needs : [];
  // A newer version in the registry (not for a build of the user's own, or a plugin from elsewhere).
  const update = listing && m && !p.custom && !p.unlistedFrom && !listing.unavailable && newer(listing.version, m.version) ? listing : null;
  // Taken again from where it came (the newer version, if there is one): the user's file, the
  // GitHub repository's latest release, or the registry. Its settings stay.
  const again = p.custom
    ? () => addPlugin(p.path)
    : p.unlistedFrom
      ? () => installFromGitHub("plugin", p.unlistedFrom!)
      : listing && !listing.unavailable
        ? () => installFromStore("plugin", p.id)
        : null;

  // Just installed from this browser: on to setting it up.
  useEffect(() => {
    if (s.pluginJustInstalled !== p.id) return;
    settingsOpened();
    showTodo(`plugin-${p.id}`);
  }, [s.pluginJustInstalled, p.id]);

  return (
    <article className={`plugin-card${on ? "" : " off"}`} aria-labelledby={`pn-${p.id}`}>
      <PluginHead
        p={p}
        tone={st.tone}
        state={needs.length ? "Needs setting up" : st.text}
        titleId={`pn-${p.id}`}
        actions={<PluginSwitch p={p} on={on} />}
        extra={
          <>
            {listing && !p.custom && !p.unlistedFrom && <TierChip tier={listing.tier} />}
            {update && <span className="chip warn">v{update.version} available</span>}
            <Author repository={m?.repository || p.unlistedFrom} />
          </>
        }
      />
      {m?.description && <p className="plugin-desc">{m.description}</p>}
      {message && <p className={`small ${st.tone === "bad" ? "bad-text" : st.tone === "warn" ? "warn-text" : "muted"}`}>{message}</p>}
      {on && <PluginNotices p={p} shown={message} />}
      {counted && (
        <p className="small muted plugin-counts" title={r.lastFailure || undefined}>
          <span>{recording ? "This recording" : "Last recording"}</span>
          <Fig v={r.ok.toLocaleString()} u="done" />
          {r.skipped > 0 && <Fig v={r.skipped} u="skipped" />}
          {r.declined > 0 && <Fig v={r.declined} u="declined" />}
          {r.failed > 0 && <Fig v={r.failed} u="failed" level="bad" />}
          {(r.unreported ?? 0) > 0 && <Fig v={r.unreported!} u="unreported" level="warn" />}
          {r.failed > 0 && r.lastFailure && <span className="plugin-last-failure bad-text">{r.lastFailure}</span>}
        </p>
      )}
      {(r.held ?? 0) > 0 && (
        <p className="small muted" title="Its delays hold these back; they go when their time is up, after a restart too">
          <Fig v={r.held} u={r.held === 1 ? "call" : "calls"} /> held by a delay
        </p>
      )}
      {m && (
        <p className="small muted plugin-meta">
          {needsM4a && "Uploads M4A audio · "}
          {m.subscribe.length ? `Hears ${m.subscribe.map((t) => TOPIC_NAMES[t] ?? t).join(", ")}` : "Hears nothing"}
          {webUrl(m.homepage || m.repository) && (
            <>
              {" · "}
              <a href={webUrl(m.homepage || m.repository)} target="_blank" rel="noreferrer">
                {m.homepage ? "Website" : "Source"}
              </a>
            </>
          )}
        </p>
      )}
      <div className="row plugin-actions">
        {m && (
          <button className="btn" onClick={() => showTodo(`plugin-${p.id}`)}>
            Set up
          </button>
        )}
        {r.log.length > 0 && <PluginLog p={p} />}
        {install ? (
          <span className="small muted install-stage" role="status">
            {STAGES[install.stage]}
          </span>
        ) : (
          again && (
            <button className={`btn${update ? " primary" : ""}`} onClick={again} title={recording && on ? "It restarts with it." : undefined}>
              {update ? `Update to v${update.version}` : "Reinstall"}
            </button>
          )
        )}
        <span className="spacer" />
        <button
          className="btn ghost small danger"
          disabled={!!install}
          onClick={async () => {
            const question = p.custom ? `Your file ${p.path} stays.` : undefined;
            if (await confirmed({ title: `Uninstall ${m?.name ?? p.id} and delete its settings?`, question, action: "Uninstall" })) removePlugin(p.id);
          }}
        >
          Uninstall
        </button>
      </div>
    </article>
  );
}

const TOPIC_NAMES: Record<string, string> = {
  "call.concluded": "recorded calls",
  "call.start": "calls starting",
  "call.update": "calls changing (who's talking)",
  "call.end": "calls ending",
  unit: "radio activity",
  audio: "live audio",
  status: "system status",
  tone_pattern: "tone patterns heard",
  log: "TRP's log",
};

function PluginLog(props: { p: PluginInfo }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button className="btn ghost" aria-expanded={open} onClick={() => setOpen(!open)}>
        {open ? "Hide log" : `Log (${props.p.runtime.log.length})`}
      </button>
      {open && <LogLines p={props.p} />}
    </>
  );
}

function AddPlugin() {
  const [open, setOpen] = useState(false);
  const [path, setPath] = useState("");
  if (!open)
    return (
      <button className="btn ghost" onClick={() => setOpen(true)}>
        Add from a file…
      </button>
    );
  return (
    <form
      className="add-plugin"
      onSubmit={(e) => {
        e.preventDefault();
        if (path.trim()) addPlugin(path.trim());
        setPath("");
        setOpen(false);
      }}
    >
      <div className="field wide">
        <label className="field-label" htmlFor="add-plugin-path">
          Plugin executable
        </label>
        <input id="add-plugin-path" className="mono" autoFocus value={path} placeholder="/path/to/my-plugin" onChange={(e) => setPath(e.target.value)} />
      </div>
      <div className="row">
        <button className="btn primary" type="submit" disabled={!path.trim()}>
          Add
        </button>
        <button className="btn ghost" type="button" onClick={() => setOpen(false)}>
          Cancel
        </button>
      </div>
    </form>
  );
}

/** What the plugin registry says on this page. */
const PLUGIN_STORE: StoreWords = {
  title: "Find plugins",
  searchHint: "OpenMHz, upload, stream…",
  empty: "The registry has no plugins yet.",
  warning: "Unreviewed. Plugins get full access to this computer.",
  repoExample: "https://github.com/someone/trunk-plugin-pager",
  template: "Must use the plugin template's release workflow.",
};

/** One of the registry's plugins: Install / Update / Installed. */
function StoreListingCard(props: { l: PluginListing; installed?: PluginInfo; install?: InstallProgress }) {
  const { l, installed, install } = props;
  const have = installed?.manifest?.version;
  let action: React.ReactNode;
  if (install) action = <InstallStage install={install} />;
  else if (installed?.custom) action = <span className="small muted">Your build is installed</span>;
  else if (l.unavailable) action = <span className="small muted">{l.unavailable}</span>;
  else if (installed && have && !installed.unlistedFrom && !newer(l.version, have)) action = <span className="chip ok">Installed{have !== l.version ? ` v${have}` : ""}</span>;
  else
    action = (
      <button className="btn primary" onClick={() => installFromStore("plugin", l.id)}>
        {installed && have ? (installed.unlistedFrom ? `Install the registry's v${l.version}` : `Update to v${l.version}`) : "Install"}
      </button>
    );
  return <StoreCard l={l} icon={<IconPuzzle />} action={action} />;
}

function PluginStorePanel(props: { list: PluginsList }) {
  const installs = useApp().installs.plugin;
  return <StorePanel kind="plugin" words={PLUGIN_STORE} card={(l) => <StoreListingCard key={l.id} l={l} installed={props.list.plugins.find((p) => p.id === l.id)} install={installs[l.id]} />} />;
}

export function PluginsPage() {
  const s: AppState = useApp();
  const list = s.plugins;
  const recording = isRecording(s.phase);
  if (!list) return <p className="muted">Loading…</p>;
  const on = (p: PluginInfo) => Number(pluginOn(s.config, p.id));
  const plugins = [...list.plugins].sort((a, b) => on(b) - on(a) || (a.manifest?.name ?? a.id).localeCompare(b.manifest?.name ?? b.id));

  return (
    <div className="plugins-page">
      <section className="panel" aria-labelledby="plugins-title">
        <header className="panel-head">
          <h2 id="plugins-title">Plugins</h2>
          <AddPlugin />
        </header>
        <p className="muted small plugins-intro">Upload calls, stream audio or send alerts. Set them up in Setup.</p>
        <div className="stack">
          {plugins.map((p) => (
            <PluginCard
              key={p.id}
              p={p}
              recording={recording}
              listing={s.stores.plugin?.listings.find((l) => l.id === p.id)}
              install={s.installs.plugin[p.id] ?? (p.unlistedFrom ? s.installs.plugin[p.unlistedFrom] : undefined)}
            />
          ))}
          {plugins.length === 0 && <p className="empty">No plugins yet.</p>}
        </div>
      </section>
      <PluginStorePanel list={list} />
    </div>
  );
}

/** Plugins' buttons for a signal (`contribute` on `signal`): each adds an item to its settings, then shows them. */
export function SignalButtons({ system, d }: { system: string; d: SignalDef }) {
  const s = useApp();
  const signal = signalRef(system, d.id);
  const all = (s.plugins?.plugins ?? []).filter((p) => p.manifest && pluginOn(s.config, p.id));
  const show = (p: PluginInfo) => (p.manifest!.page ? setView("plugin", p.id) : showTodo(`plugin-${p.id}`));
  const add = (p: PluginInfo, k: PluginContribution) => {
    const settings: PluginValues = s.config?.plugins?.[p.id]?.settings ?? {};
    const list = Array.isArray(settings[k.append]) ? (settings[k.append] as unknown[]) : [];
    const item = fillTemplate(k.item, { system, signal, id: d.id, name: d.name || d.id });
    setPluginSettings(p.id, { ...settings, [k.append]: [...list, item] });
    show(p);
  };
  return (
    <>
      {all.flatMap((p) =>
        (p.manifest!.contribute ?? [])
          .filter((k) => k.on === "signal" && d.id)
          .map((k) => {
            // Already named in what it would add to: say so, and go there.
            const named = mentions(s.config?.plugins?.[p.id]?.settings?.[k.append], signal);
            return named ? (
              <button key={`${p.id}-${k.label}`} className="btn ghost small" title={`${p.manifest!.name} has it already`} onClick={() => show(p)}>
                ✓ {k.label}
              </button>
            ) : (
              <button key={`${p.id}-${k.label}`} className="btn ghost small" title={k.hint || `${k.label} (${p.manifest!.name})`} onClick={() => add(p, k)}>
                {k.label}
              </button>
            );
          }),
      )}
    </>
  );
}
