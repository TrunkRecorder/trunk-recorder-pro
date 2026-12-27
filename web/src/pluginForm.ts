// What a plugin's settings form needs beyond drawing one field: lists that
// name items of another list (`x-ref`, kept in step when an item is renamed),
// and the items a plugin's buttons elsewhere add (`contribute`).

import { fieldsOf } from "./pluginSettings.ts";
import type { PluginSchema, PluginValues, SignalDef, TalkgroupMode, TalkgroupPick } from "./protocol.ts";
import { signalText } from "./rules.ts";

/** How other settings name an item of a list: its `id`, else its `name`. */
export function refKey(item: unknown): string {
  if (!item || typeof item !== "object") return "";
  const o = item as PluginValues;
  return typeof o.id === "string" && o.id ? o.id : typeof o.name === "string" ? o.name : "";
}

/** The items of top-level list `list` in `root`, as choices: their key, and what to call them. */
export function refOptions(root: PluginValues | undefined, list: string): { value: string; label: string }[] {
  const items = Array.isArray(root?.[list]) ? (root![list] as unknown[]) : [];
  return items
    .map((x) => {
      const value = refKey(x);
      const name = (x as PluginValues | null)?.name;
      return { value, label: typeof name === "string" && name && name !== value ? `${name} (${value})` : value };
    })
    .filter((o) => o.value);
}

/** Each `x-ref` to `list` under `schema` in `v` that names `from` names `to` instead (changes `v`). */
function renameIn(schema: PluginSchema | undefined, v: unknown, list: string, from: string, to: string): void {
  if (!v || typeof v !== "object" || Array.isArray(v)) return;
  const obj = v as PluginValues;
  for (const [k, f] of fieldsOf(schema)) {
    const x = obj[k];
    if (f["x-ref"] === list) {
      if (x === from) obj[k] = to;
      else if (Array.isArray(x)) obj[k] = x.map((e) => (e === from ? to : e));
    } else if (f.type === "object") renameIn(f, x, list, from, to);
    else if (f.type === "array" && f.items?.type === "object" && Array.isArray(x)) for (const item of x) renameIn(f.items, item, list, from, to);
  }
}

/** Whether any field under `schema` names items of `list`. */
function refersTo(schema: PluginSchema | undefined, list: string): boolean {
  return fieldsOf(schema).some(([, f]) => f["x-ref"] === list || refersTo(f, list) || (f.type === "array" && refersTo(f.items, list)));
}

/** Each referenced list's items' last keys that weren't empty, by place: a name cleared to be typed again is still what it was. */
export type KeyMemory = Record<string, string[]>;

/**
 * The settings `next`, edited from `prev`, with what names a renamed item of a referenced list following it: an item
 * keeping its place in the list whose key changed (`Station` → `Station pager`), by way of an empty one too (`memory`,
 * kept between edits).
 */
export function followRenames(schema: PluginSchema | undefined, prev: PluginValues | undefined, next: PluginValues, memory: KeyMemory = {}): PluginValues {
  let out = next;
  for (const [k, f] of fieldsOf(schema)) {
    if (f.type !== "array" || f.items?.type !== "object" || !refersTo(schema, k)) continue;
    const a = Array.isArray(prev?.[k]) ? (prev![k] as unknown[]) : [];
    const b = Array.isArray(next[k]) ? (next[k] as unknown[]) : [];
    // Added or removed: places moved, so start again from the keys as they are.
    if (a.length !== b.length || memory[k]?.length !== a.length) memory[k] = a.map(refKey);
    if (a.length !== b.length) {
      memory[k] = b.map(refKey);
      continue;
    }
    b.forEach((x, i) => {
      const [from, to] = [refKey(a[i]) || memory[k][i], refKey(x)];
      if (from && to && from !== to) {
        if (out === next) out = structuredClone(next);
        renameIn(schema, out, k, from, to);
      }
      memory[k][i] = to || from;
    });
  }
  return out;
}

/**
 * A contribution's `item` with its `{placeholders}` filled in from `vars`: a string that is only a placeholder becomes
 * its value as it is (in a list, `["{signal}"]`), others have the values written in.
 */
export function fillTemplate(item: unknown, vars: Record<string, string>): unknown {
  if (typeof item === "string") {
    const only = /^\{(\w+)\}$/.exec(item);
    if (only && only[1] in vars) return vars[only[1]];
    return item.replace(/\{(\w+)\}/g, (m, k: string) => (k in vars ? vars[k] : m));
  }
  if (Array.isArray(item)) return item.map((x) => fillTemplate(x, vars));
  if (item && typeof item === "object") return Object.fromEntries(Object.entries(item).map(([k, x]) => [k, fillTemplate(x, vars)]));
  return item;
}

/** Whether `v` (settings, or part of them) has the string `s` anywhere in it: an item that names it. */
export function mentions(v: unknown, s: string): boolean {
  if (v === s) return true;
  if (Array.isArray(v)) return v.some((x) => mentions(x, s));
  return !!v && typeof v === "object" && Object.values(v).some((x) => mentions(x, s));
}

/** The plugin SDK's `Talkgroups` (Rust `trunk_recorder_plugin::filter::Talkgroups`), flattened among a form's fields: drawn as one picker. */
export const PICK_KEYS = ["talkgroupMode", "talkgroupAllow", "talkgroupDeny"] as const;

/** Whether a form's fields include the SDK's `Talkgroups`. */
export const picksTalkgroups = (schema: PluginSchema | undefined) => PICK_KEYS.every((k) => !!schema?.properties?.[k]);

/** The pick a form's values hold, if they hold any of it (lists' numbers as text: the SDK takes both). */
export function pickOf(values: PluginValues | undefined): TalkgroupPick | undefined {
  if (!values || PICK_KEYS.every((k) => values[k] === undefined)) return undefined;
  const list = (v: unknown) => (Array.isArray(v) ? v.map(String) : v === undefined || v === null ? undefined : [String(v)]);
  return { talkgroupMode: values.talkgroupMode as TalkgroupMode | undefined, talkgroupAllow: list(values.talkgroupAllow), talkgroupDeny: list(values.talkgroupDeny) };
}

/** `values` with `pick` in place of whatever pick they held. */
export function withPick(values: PluginValues, pick: TalkgroupPick | undefined): PluginValues {
  const next = { ...values };
  for (const k of PICK_KEYS) {
    if (pick?.[k] === undefined) delete next[k];
    else next[k] = pick[k];
  }
  return next;
}

/**
 * Whether a field's value `v` is what a condition wants: the value itself, one
 * of a list, `{"pattern": "<regular expression>"}` (its text matches, letters
 * of either case) or `{"not": <any of these>}`.
 */
function meets(v: unknown, want: unknown): boolean {
  if (Array.isArray(want)) return want.includes(v);
  if (want && typeof want === "object") {
    const w = want as { pattern?: unknown; not?: unknown };
    if ("not" in w) return !meets(v, w.not);
    if (typeof w.pattern === "string") {
      try {
        return new RegExp(w.pattern, "i").test(v === undefined || v === null ? "" : String(v));
      } catch {
        // Not a pattern this browser reads: the condition isn't met.
        return false;
      }
    }
  }
  return v === want;
}

/** Whether the object's `values` are as `when` says ({field: condition}, each as [`meets`] reads it; a field not set counts as its default). */
function holds(schema: PluginSchema | undefined, values: PluginValues, when: Record<string, unknown> | undefined): boolean {
  const siblings = schema?.properties ?? {};
  return Object.entries(when ?? {}).every(([k, want]) => meets(values[k] ?? siblings[k]?.default ?? siblings[k]?.enum?.[0], want));
}

/** Whether field `f` applies (is shown), given its object's `values` (`x-when`; `schema`: the object's). */
export function applies(schema: PluginSchema | undefined, values: PluginValues, f: PluginSchema): boolean {
  return holds(schema, values, f["x-when"]);
}

/** Whether field `f` can be set, given its object's `values` (`x-enabled-when`): when not, it's shown off and greyed, its value kept. */
export function settable(schema: PluginSchema | undefined, values: PluginValues, f: PluginSchema): boolean {
  return holds(schema, values, f["x-enabled-when"]);
}

/** Whether a button (`x-actions`) can be pressed, given its object's `values` (its own `x-enabled-when`): when not, it's shown greyed. */
export function pressable(schema: PluginSchema | undefined, values: PluginValues, action: { "x-enabled-when"?: Record<string, unknown> }): boolean {
  return holds(schema, values, action["x-enabled-when"]);
}

/** Whether there's anything to edit in an object with these `values`: a field that applies and isn't read-only. */
export const editable = (schema: PluginSchema | undefined, values: PluginValues) => fieldsOf(schema).some(([, f]) => !f.readOnly && applies(schema, values, f));

/** A secret's value as it's shown anywhere it isn't typed (`x-secret`): dots, never its text. */
export const SECRET_SHOWN = "••••••••";

/** `schema` with every field in it read-only, an object's and a list's within too: the fields of an item of a list the plugin fills in, shown as it has them. */
export function shownOnly(schema: PluginSchema | undefined): PluginSchema | undefined {
  if (!schema) return schema;
  const props = schema.properties && Object.fromEntries(Object.entries(schema.properties).map(([k, f]) => [k, { ...shownOnly(f), readOnly: true }]));
  return { ...schema, ...(props && { properties: props }), ...(schema.items && { items: shownOnly(schema.items) }) };
}

/** Whether `v` is a value a setting has (not empty). */
const isSet = (v: unknown) => v !== undefined && v !== null && v !== "";

/** How a value reads in a summary: a choice by its label, a list joined (the first few), a switch on by its title,
 * a secret as dots. "": nothing set. */
export function summaryValue(f: PluginSchema, v: unknown): string {
  if (f["x-secret"]) return isSet(v) ? SECRET_SHOWN : "";
  const label = (s: PluginSchema | undefined, x: unknown) => {
    const i = s?.enum?.indexOf(x as string | number) ?? -1;
    return i >= 0 ? (s?.["x-enum-labels"]?.[i] ?? String(x)) : String(x);
  };
  if (f.type === "boolean") return v === true ? (f.title ?? "") : "";
  if (f["x-tones"] && Array.isArray(v))
    return v
      .filter((t: Partial<SignalDef>) => t.tonesHz?.some((f) => f > 0) || t.digits)
      .map((t: Partial<SignalDef>) => signalText({ pattern: "two_tone", ...t, tonesHz: t.tonesHz?.filter((f) => f > 0) }))
      .join(", ");
  if (Array.isArray(v)) {
    const items = v.filter((x) => x !== "" && x !== null && x !== undefined).map((x) => label(f.items, x));
    return items.length > 3 ? `${items.slice(0, 3).join(", ")} +${items.length - 3}` : items.join(", ");
  }
  if (v === undefined || v === null || v === "") return f.enum && f.default !== undefined ? label(f, f.default) : "";
  return label(f, v);
}

/**
 * An item's line (`x-summary`: segments such as "{event}", "{systems|any system}", "→ {to}"): each `{field}` read as
 * [`summaryValue`] has it, else its fallback after `|`; a segment with a field empty and no fallback, or that doesn't
 * apply (`x-when`), is left out. The rest joined with " · ".
 */
export function summarize(schema: PluginSchema | undefined, item: PluginValues): string {
  const props = schema?.properties ?? {};
  return (schema?.["x-summary"] ?? [])
    .map((seg) => {
      let keep = true;
      const text = seg.replace(/\{(\w+)(?:\|([^}]*))?\}/g, (_, k: string, fallback?: string) => {
        const f = props[k];
        if (!f || !applies(schema, item, f)) {
          keep = false;
          return "";
        }
        const v = summaryValue(f, item[k]);
        if (!v && fallback === undefined) keep = false;
        return v || fallback || "";
      });
      return keep ? text : "";
    })
    .filter(Boolean)
    .join(" · ");
}
