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
  addPluginCopy,
  dropIgnoredOverrides,
  installFromGitHub,
  installFromStore,
  pluginAction,
  pluginOn,
  removePlugin,
  removePluginCopy,
  renamePluginCopy,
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
import { copyTarget, heldPlace, openTodos, systemTarget } from "./todo.ts";
import { blankValue, copyLabel, copyOwn, copyPerSite } from "./protocol.ts";
import {
  copiesOf,
  copyNameProblem,
  copySystems,
  copyTitle,
  fieldsOf,
  hasFields,
  hasSystemSection,
  hostOf,
  ignoredOf,
  labelOf,
  missing,
  newPluginSetup,
  offFor,
  offForSite,
  overridable,
  overridableSchema,
  overrideOf,
  requiredOf,
  serverKey,
  siteOverridable,
  siteSchema,
  spell,
  systemNeeds,
  systemReady,
  systemsOf,
  systemValues,
  type PluginSystem,
} from "./pluginSettings.ts";
import { applies, editable, fillTemplate, PICK_KEYS, pickOf, picksTalkgroups, withPick, followRenames, mentions, refOptions, shownOnly, summarize, summaryValue, type KeyMemory } from "./pluginForm.ts";
import { signalChoices, signalRef } from "./Signals.tsx";
import { TalkgroupPicker } from "./TalkgroupPick.tsx";
import type { Config, System, Talkgroup, InstallProgress, M4aEncoder, PluginContribution, PluginCopy, PluginInfo, PluginListing, PluginManifest, PluginRuntime, PluginSchema, PluginValues, PluginsList, SignalDef } from "./protocol.ts";
import { Author, InstallStage, newer, STAGES, StoreCard, StorePanel, TierChip, webUrl, type StoreWords } from "./StoreParts.tsx";
import { confirmed } from "./asking.ts";

const emptyValue = blankValue;

/** The systems that set again settings of copy `copy` of plugin `id` it doesn't let them (ignored by the recorder), by short name. */
function ignoringSystems(m: PluginManifest, c: Config, id: string, copy: number): string[] {
  return systemsOf(c)
    .filter((x) => ignoredOf(m, systemValues(x, id, copy)).length > 0)
    .map((x) => x.name);
}

/** Some system that records names encryption keys (only then can a call be decrypted). */
function hasKeys(c: Config): boolean {
  return activeSystems(c).some((s) => !!s.keys?.trim()) || c.conventional.some((x) => x.enabled && !!x.keys?.trim());
}

/** A plugin's copies to show: the config's, or (not set up yet) the one it starts with. */
const shownCopies = (c: Config | null, id: string): PluginCopy[] => {
  const all = copiesOf(c, id);
  return all.length ? all : newPluginSetup().copies;
};

/** What copy `copy` of a plugin says of itself while it runs (`runtime.copies`). */
const copyRuntime = (p: PluginInfo, copy: number) => p.runtime.copies?.find((x) => x.copy === copy);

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

/** A system's settings for a copy, at a glance: those it sets ("System ID 12"), what it changes of the copy's, its sites' own. */
function systemSummary(m: PluginManifest, v: PluginValues | undefined): string {
  const own = copyOwn(v);
  const set = fieldsOf(m.system_config)
    .filter(([k]) => !emptyValue(own[k]))
    .map(([k, f]) => [labelOf(m.system_config, k), summaryValue(f, own[k])].filter(Boolean).join(" "));
  const over = Object.keys(overrideOf(m, v)).length;
  const sites = Object.keys(copyPerSite(v)).length;
  const parts = [...set.slice(0, 3), ...(set.length > 3 ? [`+${set.length - 3}`] : []), ...(over ? [`${over} changed`] : []), ...(sites ? [`${sites} ${sites === 1 ? "site" : "sites"} own`] : [])];
  return parts.length ? parts.join(" · ") : "as every system";
}

/** A system's section under a copy of a plugin (Setup → Plugins): its settings for the copy, what it changes of the copy's,
 * and each site's own. Folded to its name and how it stands; open by itself while it needs something. */
function SystemSection(props: { p: PluginInfo; m: PluginManifest; c: Config; copy: PluginCopy; x: PluginSystem; title: string }) {
  const { p, m, c, copy, x, title } = props;
  const talkgroups = useApp().talkgroups[x.name];
  const values = systemValues(x, p.id, copy.id);
  const every = copy.settings;
  const ready = systemReady(c, m, p.id, copy.id, x);
  const needs = systemNeeds(m, values, every);
  const [open, setOpen] = useState(!ready);
  const idOf = `sp-${p.id}-${copy.id}-${x.name}`;
  const sites = siteOverridable(m).length ? x.sites.filter((site) => site.id !== undefined && !offForSite(c, p.id, copy.id, site.id)) : [];
  return (
    <details className="plugin-override plugin-system" id={`need-${systemTarget(p.id, copy.id, x.name)}`} open={open} onToggle={(e) => setOpen((e.target as HTMLDetailsElement).open)}>
      <summary>
        {x.name}
        {ready ? <span className="muted"> · {systemSummary(m, values)}</span> : <span className="warn-text"> · {needs.length ? `Needs ${needs.join(", ")}` : "Not set up"}</span>}
      </summary>
      {hasFields(m.system_config) && (
        <Held form={{ kind: "copy", plugin: p.id, system: x.at, copy: copy.id }} name={title} saved={copyOwn(values)} restarts>
          {(own, change) => <SchemaFields schema={m.system_config} values={own} inherited={every} onChange={change} id={idOf} talkgroups={talkgroups} />}
        </Held>
      )}
      {overridable(m).length > 0 && (
        <Held form={{ kind: "override", plugin: p.id, system: x.at, copy: copy.id }} name={title} saved={overrideOf(m, values)} restarts>
          {(o, change) => <PluginOverride m={m} over={o} every={every} id={`${idOf}-ov`} onChange={change} />}
        </Held>
      )}
      {sites.map((site) => {
        const own = copyPerSite(values)[String(site.id)] ?? {};
        const name = siteNameOf(x.sys as System, site);
        const set = fieldsOf(siteSchema(m)).filter(([k]) => !emptyValue(own[k]));
        return (
          <details className="plugin-override" key={site.id} open={set.length > 0}>
            <summary>
              {name}
              <span className="muted"> · {set.length ? set.map(([k]) => labelOf(m.system_config, k)).join(", ") : `as ${x.name}`}</span>
            </summary>
            <Held form={{ kind: "site", plugin: p.id, system: x.at, copy: copy.id, site: site.id! }} name={title} saved={own} restarts>
              {(o, change) => <SchemaFields schema={siteSchema(m)} values={o} inherited={copyOwn(values)} onChange={change} id={`${idOf}-site${site.id}`} talkgroups={talkgroups} />}
            </Held>
          </details>
        );
      })}
    </details>
  );
}

/** Those of a copy's settings the plugin lets a system set again (`system_overrides`), to change for this system alone.
 * Those left empty are the copy's (shown as the placeholder). */
function PluginOverride(props: { m: PluginManifest; over: PluginValues; every: PluginValues | undefined; id: string; onChange: (v: PluginValues) => void }) {
  const { m, over, every } = props;
  const schema = overridableSchema(m);
  const changed = fieldsOf(schema).filter(([k]) => !emptyValue(over[k]) || typeof over[k] === "boolean");
  return (
    <div className="plugin-override stack">
      <span className="field-label">
        Changed here <span className="muted">· {changed.length ? changed.map(([k]) => labelOf(m.config, k)).join(", ") : "as every system"}</span>
      </span>
      <SchemaFields schema={schema} values={over} inherited={every} onChange={props.onChange} id={props.id} />
      {changed.length > 0 && (
        <button type="button" className="btn ghost small" onClick={() => props.onChange({})}>
          Reset to every system's
        </button>
      )}
    </div>
  );
}

/** On a system's card in Setup: the plugins on for it, a chip per copy ("Rdio Scanner · Home"), each to where it's set up
 * for this system on the Plugins tab; marked when this system needs something there. */
export function SystemPluginLine(props: { system: SystemRef }) {
  const s = useApp();
  const c = s.config;
  if (!c || !s.plugins) return null;
  const sys = systemAt(c, props.system);
  const x = sys?.shortName ? systemsOf(c).find((y) => y.name === sys.shortName) : undefined;
  if (!x) return null;
  const chips = s.plugins.plugins.flatMap((p) => {
    const m = p.manifest;
    if (!m) return [];
    return copiesOf(c, p.id)
      .filter((k) => k.enabled && !offFor(c, p.id, k.id, x.id))
      .map((k) => {
        const section = hasSystemSection(m, x);
        const ok = !section || systemReady(c, m, p.id, k.id, x);
        const title = copyTitle(c, p.id, m.name, k.id);
        return (
          <button
            type="button"
            key={`${p.id}-${k.id}`}
            className={`chip${ok ? "" : " warn"}`}
            title={ok ? `${title}: on the Plugins tab` : `${title}: not set up for ${x.name}`}
            onClick={() => showTodo(section ? systemTarget(p.id, k.id, x.name) : copyTarget(p.id, k.id))}
          >
            {ok ? "" : "! "}
            {title}
          </button>
        );
      });
  });
  return (
    <div className="plugin-systems small" role="group" aria-label={`Plugins on for ${x.name}`}>
      <span className="muted">Plugins</span> {chips.length ? chips : <span className="muted">none</span>}
    </div>
  );
}

/** Setup's Plugins tab: each installed plugin, its copies, and each copy's settings for each system. */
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
      hint="Each server its own copy"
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
  const imported = openTodos(s).find((t) => t.target === `plugin-${p.id}`);
  const copies = shownCopies(c, p.id);
  const several = copies.length > 1;
  const takesCalls = !!m && (m.subscribe.includes("audio") || m.subscribe.includes("call.concluded"));
  return (
    <SetupCard
      cardKey={plugKey(p)}
      n={props.n}
      id={`need-plugin-${p.id}`}
      className={`plugin-card${on ? "" : " off"}${imported ? " needs" : ""}`}
      head={<PluginHead p={p} tone={st.tone} state={state} titleId={`ps-${p.id}`} />}
      actions={<PluginSwitch p={p} c={c} />}
      note={imported && <div className="field-needs set-card-needs">{imported.text}</div>}
    >
      <div className="plugin-card-body stack">
        {m?.description && <p className="plugin-desc">{m.description}</p>}
        {p.problem && <p className="small bad-text">{p.problem}</p>}
        {m?.page && (
          <div className="row">
            <button className="btn" onClick={() => setView("plugin", p.id)}>
              Open {m.page.title || m.name}
            </button>
            <span className="muted small">Settings on its own page</span>
          </div>
        )}
        {m && copies.map((k) => <CopyBlock key={k.id} p={p} m={m} c={c} copy={k} several={several} needs={needs} />)}
        {m && <AddCopy p={p} m={m} c={c} />}
        {on && takesCalls && <PluginDelay p={p} c={c} />}
        {recording && on && <ChangesNote m={m} />}
      </div>
    </SetupCard>
  );
}

/** One copy of a plugin on its card: (with several, folded to its name, state, server and queue; open by itself while
 * it needs something) its switch and menu; its settings; whether it shares decrypted calls; the systems and sites it's
 * on for; each system's section. */
function CopyBlock(props: { p: PluginInfo; m: PluginManifest; c: Config; copy: PluginCopy; several: boolean; needs: string[] }) {
  const { p, m, c, copy, several } = props;
  const recording = useSelect((x) => isRecording(x.phase));
  const title = copyTitle(c, p.id, m.name, copy.id);
  const systems = systemsOf(c).filter((x) => x.name);
  const sections = copySystems(c, p.id, copy.id).filter((x) => hasSystemSection(m, x));
  const multiSite = copySystems(c, p.id, copy.id).filter((x) => x.sites.length > 0);
  const ignoring = ignoringSystems(m, c, p.id, copy.id);
  const takesCalls = m.subscribe.includes("audio") || m.subscribe.includes("call.concluded");
  const own = copyRuntime(p, copy.id);
  const st = stateOf(p, copy.enabled, recording, own ?? p.runtime);
  const wanting = copy.enabled && (missing(m.config, copy.settings).length > 0 || sections.some((x) => !systemReady(c, m, p.id, copy.id, x)));
  const [open, setOpen] = useState(wanting);
  const server = hostOf(copy.settings?.[serverKey(m) ?? ""]);
  const queued = own?.metrics?.queued ?? 0;
  const body = (
    <>
      {several && (
        <div className="plugin-copy-head">
          <span className="spacer" />
          <Switch label={copy.enabled ? "On" : "Off"} checked={copy.enabled} disabled={!!p.problem && !copy.enabled} onChange={(v) => setPluginEnabled(p.id, copy.id, v)} />
          <CopyMenu p={p} c={c} copy={copy} title={title} />
        </div>
      )}
      {!m.page && hasFields(m.config) && (
        <div className="plugin-settings stack">
          <PluginSettingsForm p={p} m={m} copy={copy.id} title={title} settings={copy.settings} needs={props.needs} />
        </div>
      )}
      {copy.enabled && hasKeys(c) && takesCalls && (
        <Toggle
          label="Share decrypted calls"
          hint="Once sent, they can't be taken back"
          info="Calls decrypted with your keys go to it too. Once sent they can't be taken back, and may become public."
          checked={!!copy.shareDecrypted}
          onChange={(v) => setPluginShareDecrypted(p.id, copy.id, v)}
        />
      )}
      {systems.length > 0 && (copy.enabled || several) && (
        <div className="plugin-systems small" role="group" aria-label={`Systems ${title} is on for`}>
          <span className="muted">Systems</span>{" "}
          {systems.map((x) => {
            const off = offFor(c, p.id, copy.id, x.id);
            return (
              <button
                type="button"
                key={x.name}
                className={`chip tick${off ? "" : " on"}`}
                aria-pressed={!off}
                disabled={x.id === undefined}
                title={x.id === undefined ? "Saved first" : off ? `Off for ${x.name}: nothing of it is sent` : `On for ${x.name}`}
                onClick={() => setPluginSystemOn(p.id, copy.id, x.id!, off)}
              >
                {x.name}
              </button>
            );
          })}
        </div>
      )}
      {multiSite.map((x) => (
        <div key={x.name} className="plugin-systems small" role="group" aria-label={`Sites of ${x.name} ${title} is on for`}>
          <span className="muted">{x.name} sites</span>{" "}
          {x.sites.map((site) => {
            const off = offForSite(c, p.id, copy.id, site.id);
            const name = siteNameOf(x.sys as System, site);
            return (
              <button
                type="button"
                key={name}
                className={`chip tick${off ? "" : " on"}`}
                aria-pressed={!off}
                disabled={site.id === undefined}
                title={site.id === undefined ? "Saved first" : off ? `Off for ${name}: its radio activity, status and log lines aren't sent` : `On for ${name}`}
                onClick={() => setPluginSiteOn(p.id, copy.id, site.id!, off)}
              >
                {name}
              </button>
            );
          })}
        </div>
      ))}
      {ignoring.length > 0 && (
        <div className="plugin-systems small" role="status">
          <span className="warn-text">Ignored overrides</span> <span className="muted">{ignoring.join(", ")}</span>{" "}
          <button type="button" className="btn ghost small" onClick={() => dropIgnoredOverrides(p.id, m.system_overrides ?? [], m.site_overrides ?? [])} title={`Settings these systems set again that ${m.name} doesn't let them`}>
            Remove
          </button>
        </div>
      )}
      {sections.length > 0 && (
        <div className="stack plugin-system-list" role="group" aria-label={`${title} for each system`}>
          {sections.map((x) => (
            <SystemSection key={x.name} p={p} m={m} c={c} copy={copy} x={x} title={title} />
          ))}
        </div>
      )}
    </>
  );
  const id = `need-${copyTarget(p.id, copy.id)}`;
  return several ? (
    <details className={`plugin-group plugin-copy${copy.enabled ? "" : " off"}`} id={id} open={open} onToggle={(e) => setOpen((e.target as HTMLDetailsElement).open)}>
      <summary className="plugin-copy-summary">
        <b>{copy.name?.trim() || `Copy ${copy.id}`}</b>
        <span className={`plugin-state tone-${wanting ? "warn" : st.tone}`}>{wanting ? "Needs setup" : st.text}</span>
        {server && <span className="muted mono">{server}</span>}
        {queued > 0 && <span className="muted">{queued.toLocaleString()} waiting</span>}
      </summary>
      {body}
    </details>
  ) : (
    <div className="plugin-copy stack" id={id}>
      {body}
    </div>
  );
}

/** A copy's menu: Rename, Remove copy (asked first; never the last). */
function CopyMenu(props: { p: PluginInfo; c: Config; copy: PluginCopy; title: string }) {
  const { p, c, copy } = props;
  const [renaming, setRenaming] = useState(false);
  const [name, setName] = useState(copy.name ?? "");
  const problem = copyNameProblem(c, p.id, name, copy.id);
  const remove = async () => {
    if (await confirmed({ title: `Remove ${props.title}?`, question: "Its settings, and its settings for each system, go.", action: "Remove copy" })) removePluginCopy(p.id, copy.id);
  };
  if (renaming)
    return (
      <form
        className="row plugin-copy-rename"
        onSubmit={(e) => {
          e.preventDefault();
          if (problem) return;
          renamePluginCopy(p.id, copy.id, name);
          setRenaming(false);
        }}
      >
        <input aria-label="Copy name" autoFocus value={name} onChange={(e) => setName(e.target.value)} />
        {problem && <span className="field-hint warn-text">{problem}</span>}
        <button type="submit" className="btn small" disabled={!!problem}>
          Rename
        </button>
        <button type="button" className="btn ghost small" onClick={() => setRenaming(false)}>
          Cancel
        </button>
      </form>
    );
  return (
    <details className="copy-menu">
      <summary className="btn ghost small" aria-label={`${props.title}: more`}>
        ⋯
      </summary>
      <div className="copy-menu-items">
        <button
          type="button"
          className="btn ghost small"
          onClick={(e) => {
            (e.currentTarget.closest("details") as HTMLDetailsElement | null)?.removeAttribute("open");
            setName(copy.name ?? "");
            setRenaming(true);
          }}
        >
          Rename
        </button>
        <button type="button" className="btn ghost small danger" disabled={copiesOf(c, p.id).length <= 1} onClick={() => void remove()}>
          Remove copy
        </button>
      </div>
    </details>
  );
}

/** "+ Add copy": another copy of a plugin, named (the first named too, when it has no name yet), off. A plugin with a server
 * gets it empty, for no system yet: a copy is a server of its own, and the systems for it are picked. */
function AddCopy(props: { p: PluginInfo; m: PluginManifest; c: Config }) {
  const { p, m, c } = props;
  const [open, setOpen] = useState(false);
  const [first, setFirst] = useState("");
  const [name, setName] = useState("");
  const copies = shownCopies(c, p.id);
  const unnamed = copies.length === 1 && !copies[0].name?.trim();
  const server = serverKey(m);
  const start = () => {
    setFirst(hostOf(copies[0].settings?.[server ?? ""]) || "Main");
    setName("");
    setOpen(true);
  };
  if (!open)
    return (
      <div className="row">
        <button type="button" className="btn ghost small" onClick={start} title="Another copy of it, with settings of its own: another server, say">
          + Add copy
        </button>
      </div>
    );
  const firstProblem = unnamed ? copyNameProblem(c, p.id, first, copies[0].id) : null;
  const problem = copyNameProblem(c, p.id, name, undefined, unnamed ? [first] : []);
  const add = () => {
    if (firstProblem || problem) return;
    const off = server ? systemsOf(c).flatMap((x) => (x.id === undefined ? [] : [x.id])) : [];
    addPluginCopy(p.id, name, { firstName: unnamed ? first : undefined, systemsOff: off });
    setOpen(false);
  };
  return (
    <form
      className="plugin-add-copy stack"
      onSubmit={(e) => {
        e.preventDefault();
        add();
      }}
    >
      <div className="row">
        {unnamed && (
          <div className="field">
            <label className="field-label" htmlFor={`addcopy-${p.id}-first`}>
              First copy
            </label>
            <input id={`addcopy-${p.id}-first`} value={first} onChange={(e) => setFirst(e.target.value)} />
            {firstProblem && <span className="field-hint warn-text">{firstProblem}</span>}
          </div>
        )}
        <div className="field">
          <label className="field-label" htmlFor={`addcopy-${p.id}`}>
            New copy
          </label>
          <input id={`addcopy-${p.id}`} autoFocus value={name} placeholder="County" onChange={(e) => setName(e.target.value)} />
          {name && problem ? <span className="field-hint warn-text">{problem}</span> : <span className="field-hint">{server ? "Starts off · no systems yet" : "Starts off"}</span>}
        </div>
      </div>
      <div className="row">
        <button type="submit" className="btn small primary" disabled={!!firstProblem || !!problem}>
          Add copy
        </button>
        <button type="button" className="btn ghost small" onClick={() => setOpen(false)}>
          Cancel
        </button>
      </div>
    </form>
  );
}

/**
 * A plugin's own settings (`config`), its buttons, and lists that name others' items kept in step. `page`: on its own
 * page, each list of items is a card of its own and the rest a card of settings.
 */
function PluginSettingsForm(props: { p: PluginInfo; m: PluginManifest; copy: number; title: string; settings: PluginValues | undefined; needs: string[]; page?: boolean }) {
  const { p, m } = props;
  return (
    <Held form={{ kind: "settings", plugin: p.id, copy: props.copy }} name={props.title} saved={props.settings ?? {}} restarts={!m.live_settings}>
      {(values, set) => <PluginSettingsFields {...props} values={values} set={set} />}
    </Held>
  );
}

/** [`PluginSettingsForm`]'s fields, showing `values` (held or saved), changed with `set`. */
function PluginSettingsFields(props: { p: PluginInfo; m: PluginManifest; copy: number; values: PluginValues; set: (v: PluginValues) => void; needs: string[]; page?: boolean }) {
  const { p, m, values } = props;
  // Its buttons go to this copy (the recorder finds the running one by its label).
  const plugin = copyLabel(p.id, props.copy);
  const ids = props.copy === 1 ? `pg-${p.id}` : `pg-${p.id}-${props.copy}`;
  const keys = useRef<KeyMemory>({});
  const change = (v: PluginValues) => props.set(followRenames(m.config, values, v, keys.current));
  if (!props.page)
    return (
      <FormRoot.Provider value={{ plugin, values }}>
        <SchemaFields schema={m.config} values={values} onChange={change} id={ids} required={props.needs} />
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
    <FormRoot.Provider value={{ plugin, values }}>
      {fields
        .filter(([, f]) => isList(f))
        .map(([k, f]) => (
          <ObjectList key={k} panel f={f} label={f.title ?? spell(k)} hint={f.description} value={values[k]} onChange={(v) => setField(k, v)} id={`${ids}-${k}`} />
        ))}
      {(rest.length > 0 || m.config?.["x-actions"]?.length) && (
        <Card title="Settings">
          <SchemaFields schema={restSchema} values={values} onChange={change} id={ids} required={props.needs.filter((k) => rest.some(([r]) => r === k))} grid />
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
  const copies = shownCopies(c, p.id);
  return (
    <div className="plugin-page stack">
      <section className="panel" aria-labelledby={`pp-${p.id}`}>
        <PluginHead p={p} tone={st.tone} state={state} titleId={`pp-${p.id}`} actions={<PluginSwitch p={p} c={c} />} />
        {m.description && <p className="plugin-desc">{m.description}</p>}
        {message && <p className={`small ${st.tone === "bad" ? "bad-text" : st.tone === "warn" ? "warn-text" : "muted"}`}>{message}</p>}
        {on && <PluginNotices p={p} shown={message} />}
        {recording && on && <ChangesNote m={m} />}
      </section>
      {hasFields(m.config) &&
        copies.map((k) => (
          <div key={k.id} className="stack" id={`need-${copyTarget(p.id, k.id)}`}>
            {copies.length > 1 && <h2 className="section-title">{k.name?.trim() || `Copy ${k.id}`}</h2>}
            <PluginSettingsForm p={p} m={m} copy={k.id} title={copyTitle(c, p.id, m.name, k.id)} settings={k.settings} needs={needs} page />
          </div>
        ))}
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

/** A plugin's On/Off switch: its one copy's. With several, each copy has its own (in its block), and this says how many are on. */
function PluginSwitch(props: { p: PluginInfo; c: Config | null }) {
  const { p } = props;
  const copies = shownCopies(props.c, p.id);
  if (copies.length > 1) {
    const on = copies.filter((k) => k.enabled).length;
    return <span className={`chip${on ? " ok" : ""}`}>{on}/{copies.length} on</span>;
  }
  const k = copies[0];
  return <Switch label={k.enabled ? "On" : "Off"} title={p.problem ? "It can't run: see below" : ""} checked={k.enabled} disabled={!!p.problem && !k.enabled} onChange={(v) => setPluginEnabled(p.id, k.id, v)} />;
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

/** How a plugin (or one copy of it: `r`, its runtime) is doing, in a word or two, and its tone. */
function stateOf(p: PluginInfo, on: boolean, recording: boolean, r: Pick<PluginRuntime, "state" | "message"> = p.runtime): { tone: "ok" | "warn" | "bad" | "off"; text: string } {
  if (p.problem) return { tone: "bad", text: "Can't run" };
  if (!on) return { tone: "off", text: "Off" };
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
  const copies = shownCopies(s.config, p.id);
  const several = copies.length > 1;
  // With several copies, each says its own (below); the plugin's message is theirs folded.
  const message = p.problem ?? (on && !several && r.message && r.message !== "running" ? r.message : "");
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
        actions={<PluginSwitch p={p} c={s.config} />}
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
      {several && !p.problem && (
        <ul className="plugin-copies small" aria-label={`${m?.name ?? p.id} copies`}>
          {copies.map((k) => {
            const kr = copyRuntime(p, k.id);
            const ks = stateOf(p, k.enabled, recording, kr ?? { state: "off", message: "" });
            return (
              <li key={k.id}>
                <b>{k.name?.trim() || `Copy ${k.id}`}</b> <span className={`plugin-state tone-${ks.tone}`}>{ks.text}</span>
                {k.enabled && kr?.message && kr.message !== "running" && <span className={ks.tone === "bad" ? "bad-text" : ks.tone === "warn" ? "warn-text" : "muted"}> {kr.message}</span>}
                {kr && kr.ok + kr.failed > 0 && <span className="muted"> · {kr.ok.toLocaleString()} sent</span>}
                {!!kr?.failed && <span className="warn-text" title={kr.lastFailure || undefined}> · {kr.failed.toLocaleString()} failed</span>}
                {!!kr?.metrics?.queued && <span className="muted"> · {kr.metrics.queued.toLocaleString()} waiting</span>}
              </li>
            );
          })}
        </ul>
      )}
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
  // Added to its first copy that's on.
  const target = (p: PluginInfo) => copiesOf(s.config, p.id).find((k) => k.enabled);
  const add = (p: PluginInfo, k: PluginContribution) => {
    const to = target(p);
    if (!to) return;
    const settings: PluginValues = to.settings ?? {};
    const list = Array.isArray(settings[k.append]) ? (settings[k.append] as unknown[]) : [];
    const item = fillTemplate(k.item, { system, signal, id: d.id, name: d.name || d.id });
    setPluginSettings(p.id, to.id, { ...settings, [k.append]: [...list, item] });
    show(p);
  };
  return (
    <>
      {all.flatMap((p) =>
        (p.manifest!.contribute ?? [])
          .filter((k) => k.on === "signal" && d.id)
          .map((k) => {
            // Already named in what it would add to: say so, and go there.
            const named = copiesOf(s.config, p.id).some((x) => mentions(x.settings?.[k.append], signal));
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
