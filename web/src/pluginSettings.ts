// Plugin settings as plugins' JSON Schemas lay them out, apart from the
// pages that show them (so the setup guide and Setup can share these
// without importing each other).

import { blank, blankValue, copyLabel, copyOf, copyOverride, copyOwn, copyPerSite, copySettings } from "./protocol.ts";
import type { Config, Conventional, PluginCopy, PluginInfo, PluginManifest, PluginSchema, PluginSetup, PluginValues, System, SystemPluginValues } from "./protocol.ts";
import type { SystemRef } from "./controller.ts";

/** A schema's fields, in its `x-order`. */
export function fieldsOf(schema: PluginSchema | undefined): [string, PluginSchema][] {
  const props = schema?.properties ?? {};
  const order = schema?.["x-order"] ?? Object.keys(props);
  return order.filter((k) => props[k]).map((k) => [k, props[k]]);
}

/** The fields of `schema` that `names` names, in its order. */
function offered(schema: PluginSchema | undefined, names: string[] | undefined): [string, PluginSchema][] {
  const named = new Set(names ?? []);
  return fieldsOf(schema).filter(([k]) => named.has(k));
}

/** `schema` cut down to the fields `names` names. */
function cutDown(schema: PluginSchema | undefined, names: string[] | undefined): PluginSchema {
  const fields = offered(schema, names);
  const keys = new Set(fields.map(([k]) => k));
  return { ...schema, properties: Object.fromEntries(fields), "x-order": fields.map(([k]) => k), required: (schema?.required ?? []).filter((k) => keys.has(k)) };
}

/** The plugin's settings a system may set again for itself (`system_overrides`, each one of its settings): none unless it names them. */
export const overridable = (m: PluginManifest) => offered(m.config, m.system_overrides);

/** The plugin's settings schema, cut down to those a system may set again. */
export const overridableSchema = (m: PluginManifest) => cutDown(m.config, m.system_overrides);

/** The plugin's settings for each system a site may set again for itself (`site_overrides`): none unless it names them. */
export const siteOverridable = (m: PluginManifest) => offered(m.system_config, m.site_overrides);

/** Its settings-for-each-system schema, cut down to those a site may set again. */
export const siteSchema = (m: PluginManifest) => cutDown(m.system_config, m.site_overrides);

/** What a system's copy of a plugin sets again of those it may (the rest are ignored: [`ignoredOf`]). */
export function overrideOf(m: PluginManifest, copy: PluginValues | undefined): PluginValues {
  const keys = new Set(overridable(m).map(([k]) => k));
  return Object.fromEntries(Object.entries(copyOverride(copy)).filter(([k]) => keys.has(k)));
}

/** What a system's copy of a plugin, or one of its sites, sets again that it may not: the recorder ignores them. */
export function ignoredOf(m: PluginManifest, copy: PluginValues | undefined): string[] {
  const not = (values: PluginValues, ok: [string, PluginSchema][]) => {
    const keys = new Set(ok.map(([k]) => k));
    return Object.entries(values).filter(([k, v]) => !keys.has(k) && v !== null && v !== undefined).map(([k]) => k);
  };
  const sites = Object.values(copyPerSite(copy)).flatMap((v) => not(v, siteOverridable(m)));
  return [...new Set([...not(copyOverride(copy), overridable(m)), ...sites])];
}

/** Plugin `id`'s copies, as the config has them (none: not set up yet). */
export function copiesOf(c: Config | null | undefined, id: string): PluginCopy[] {
  return c?.plugins?.[id]?.copies ?? [];
}

/** Copy number `copy` of plugin `id`. */
export function copyAt(c: Config | null | undefined, id: string, copy: number): PluginCopy | undefined {
  return copiesOf(c, id).find((x) => x.id === copy);
}

/** A plugin as the config starts it: one copy, off. */
export const newPluginSetup = (): PluginSetup => ({ nextCopyId: 2, copies: [{ id: 1, enabled: false }] });

/** A copy's own name where its plugin has several ("Home", or "copy 2"); "" for a plugin's only copy. */
export function copyName(c: Config | null | undefined, id: string, copy: number): string {
  const all = copiesOf(c, id);
  return all.length > 1 ? all.find((x) => x.id === copy)?.name?.trim() || `copy ${copy}` : "";
}

/** What a copy is called where several are listed: the plugin's name, then the copy's when it has several ("Rdio Scanner · Home"). */
export function copyTitle(c: Config | null | undefined, id: string, name: string, copy: number): string {
  const own = copyName(c, id, copy);
  return own ? `${name} · ${own}` : name;
}

/** Each delay-rule label a plugin's copies go by, with what to call it (copyLabel: the first's is the plugin's id, which names every copy). */
export function copyLabels(c: Config | null | undefined, id: string, name: string): { label: string; title: string }[] {
  const all = copiesOf(c, id);
  if (all.length <= 1) return [{ label: id, title: name }];
  return [{ label: id, title: `${name} · every copy` }, ...all.filter((x) => x.id !== 1).map((x) => ({ label: copyLabel(id, x.id), title: copyTitle(c, id, name, x.id) }))];
}

/** "apiKey" → "Api key": a label for a field the plugin didn't title. */
export function spell(key: string): string {
  const words = key
    .replace(/([a-z0-9])([A-Z])/g, "$1 $2")
    .replace(/[_-]+/g, " ")
    .trim()
    .toLowerCase();
  return words.charAt(0).toUpperCase() + words.slice(1);
}

/** A field's label: its title, else its key spelled out. */
export const labelOf = (schema: PluginSchema | undefined, k: string) => schema?.properties?.[k]?.title ?? spell(k);

/** The schema has fields. */
export const hasFields = (schema: PluginSchema | undefined) => fieldsOf(schema).length > 0;

/** The fields an object's schema says have to be filled in. */
export function requiredOf(schema: PluginSchema | undefined): string[] {
  const marked = fieldsOf(schema)
    .filter(([, f]) => f["x-required"])
    .map(([k]) => k);
  return [...new Set([...(schema?.required ?? []), ...marked])];
}

/** The labels of required fields left empty (a value inherited counts). */
export function missing(schema: PluginSchema | undefined, values: PluginValues | undefined, inherited?: PluginValues): string[] {
  return requiredOf(schema)
    .filter((k) => blankValue(values?.[k]) && blankValue(inherited?.[k]))
    .map((k) => labelOf(schema, k));
}

/** Is a system set up for a plugin? Its required fields are filled in; when
 * the plugin marks none, it has a setting of its own (or one from the copy's). */
export function systemSetUp(m: PluginManifest, values: PluginValues | undefined, inherited: PluginValues | undefined): boolean {
  if (requiredOf(m.system_config).length) return missing(m.system_config, values, inherited).length === 0;
  return fieldsOf(m.system_config).some(([k]) => !blankValue(values?.[k]) || !blankValue(inherited?.[k]));
}

/** What a system's settings for a copy (`v`: own, override, sites') still need, by label, the copy's settings (`every`)
 * counting: its own required fields, and the copy's it sets again. */
export function systemNeeds(m: PluginManifest, v: PluginValues | undefined, every: PluginValues | undefined): string[] {
  return [...missing(m.system_config, copyOwn(v), every), ...missing(m.config, overrideOf(m, v), every)];
}

/** …and whether it's set up: nothing it needs, and (systemSetUp) something set. */
export function copySetUp(m: PluginManifest, v: PluginValues | undefined, every: PluginValues | undefined): boolean {
  return systemSetUp(m, copyOwn(v), every) && missing(m.config, overrideOf(m, v), every).length === 0;
}

/** A system plugins can be set up for: where it is, its id and short name, and the system itself. */
export interface PluginSystem {
  at: SystemRef;
  id: number | undefined;
  name: string;
  sys: System | Conventional;
  /** Its sites, when it has several (each can be set up on its own). */
  sites: System["sites"];
}

/** The systems plugins can be set up for (conventional ones with channels). */
export function systemsOf(c: Config): PluginSystem[] {
  const out: PluginSystem[] = c.systems.map((x, i) => ({ at: i, id: x.id, name: x.shortName, sys: x, sites: x.sites.length > 1 ? x.sites : [] }));
  c.conventional.forEach((v, k) => {
    if (v.channels.length) out.push({ at: { conv: k }, id: v.id, name: v.shortName, sys: v, sites: [] });
  });
  return out;
}

/** Whether a system gets a section of its own under a copy: the plugin has settings for each system, lets a system set
 * some of the copy's again, or (a system with sites) lets a site set some again. */
export function hasSystemSection(m: PluginManifest, x: PluginSystem): boolean {
  return hasFields(m.system_config) || overridable(m).length > 0 || (x.sites.length > 0 && siteOverridable(m).length > 0);
}

/** Copy `copy` of plugin `id`'s settings for system `x` (`plugins[id][copy]`). */
export const systemValues = (x: PluginSystem, id: string, copy: number) => copySettings(x.sys.plugins?.[id], copy);

/** Whether system `x` is set up for copy `copy` of plugin `p` (only asked when it has settings for each system; else it is). */
export function systemReady(c: Config, m: PluginManifest, id: string, copy: number, x: PluginSystem): boolean {
  return !hasFields(m.system_config) || copySetUp(m, systemValues(x, id, copy), copyAt(c, id, copy)?.settings);
}

/** The systems copy `copy` of plugin `id` is on for (none while the copy is off). */
export function copySystems(c: Config, id: string, copy: number): PluginSystem[] {
  return copyAt(c, id, copy)?.enabled ? systemsOf(c).filter((x) => x.name && !offFor(c, id, copy, x.id)) : [];
}

/** Copy `copy` of plugin `id` is turned off for the system with id `system` (`systemsOff`). */
export function offFor(c: Config | null | undefined, id: string, copy: number, system: number | undefined): boolean {
  return system !== undefined && !!copyAt(c, id, copy)?.systemsOff?.includes(system);
}

/** Copy `copy` of plugin `id` is turned off for the site with id `site` (`sitesOff`). */
export function offForSite(c: Config | null | undefined, id: string, copy: number, site: number | undefined): boolean {
  return site !== undefined && !!copyAt(c, id, copy)?.sitesOff?.includes(site);
}

/** Each copy's settings in a system's `plugins[id]`, by copy number. */
export function systemCopies(v: SystemPluginValues | undefined): [number, PluginValues][] {
  return Object.entries(v ?? {})
    .map(([k, x]) => [Number(k), x] as [number, PluginValues])
    .filter(([n, x]) => Number.isInteger(n) && n > 0 && x && typeof x === "object")
    .sort((a, b) => a[0] - b[0]);
}

/** A system's `plugins[id]` from its copies' settings: those with nothing in them left out; none: undefined. */
export function systemPluginValues(copies: [number, PluginValues][]): SystemPluginValues | undefined {
  const kept = copies.filter(([, v]) => v && Object.keys(v).length > 0);
  return kept.length ? Object.fromEntries(kept.map(([n, v]) => [String(n), v])) : undefined;
}

/** The web address a copy sends to, when the plugin has one (a `server` or `url` setting). */
export function serverKey(m: PluginManifest | null | undefined): string | undefined {
  return ["server", "url"].find((k) => m?.config?.properties?.[k]);
}

/** The host of a web address, or "". */
export function hostOf(url: unknown): string {
  try {
    return typeof url === "string" && url ? new URL(url).host : "";
  } catch {
    return "";
  }
}

/** A system was renamed: plugin settings that name it (`x-system` fields, `x-systems` lists) follow. Changes `x`. */
export function renameSystemRefs(x: Config, from: string, to: string, plugins: PluginInfo[]): void {
  if (!from || from === to) return;
  const walk = (schema: PluginSchema | undefined, v: unknown) => {
    if (!v || typeof v !== "object") return;
    const obj = v as PluginValues;
    for (const [k, f] of fieldsOf(schema)) {
      if (f["x-system"] && obj[k] === from) obj[k] = to;
      else if (f["x-systems"] && Array.isArray(obj[k])) obj[k] = (obj[k] as unknown[]).map((n) => (n === from ? to : n));
      else if (f.type === "object") walk(f, obj[k]);
      else if (f.type === "array" && f.items?.type === "object" && Array.isArray(obj[k])) for (const item of obj[k] as unknown[]) walk(f.items, item);
    }
  };
  for (const p of plugins) {
    if (!p.manifest) continue;
    for (const copy of copiesOf(x, p.id)) walk(p.manifest.config, copy.settings);
    for (const sys of [...x.systems, ...x.conventional])
      for (const [, v] of systemCopies(sys.plugins?.[p.id])) {
        walk(p.manifest.system_config, v);
        walk(p.manifest.config, copyOverride(v));
        for (const site of Object.values(copyPerSite(v))) walk(p.manifest.system_config, site);
      }
  }
}


/** `from`'s sites join `to` ("Make them one system"; `from` goes). For each plugin: what `from` sets that a site may set
 * again (`site_overrides`: an uploader's system ID, say) and `to` sets otherwise becomes each of those sites' own (beside
 * what they set already), and a plugin off for `from` is off for its sites. Changes `x`. Returns the plugins (by name) some
 * of whose settings for `from` can't come along, and are dropped: `to`'s are kept. */
export function joinPluginSettings(x: Config, from: System, to: System, plugins: PluginInfo[]): string[] {
  const same = (a: unknown, b: unknown) => JSON.stringify(a ?? null) === JSON.stringify(b ?? null);
  const moved = from.sites.map((s) => s.id).filter((id): id is number => id !== undefined);
  const dropped: string[] = [];
  for (const id of new Set([...Object.keys(from.plugins ?? {}), ...Object.keys(x.plugins ?? {})])) {
    const m = plugins.find((p) => p.id === id)?.manifest;
    const offered = new Set(m ? siteOverridable(m).map(([k]) => k) : []);
    const [mine, theirs] = [new Map(systemCopies(to.plugins?.[id])), new Map(systemCopies(from.plugins?.[id]))];
    let lost = false;
    // Copy by copy, by number.
    const copies = [...new Set([...mine.keys(), ...theirs.keys()])].sort((a, b) => a - b).map((n): [number, PluginValues] => {
      const [t, f] = [mine.get(n), theirs.get(n)];
      if (!f) return [n, t ?? {}];
      const [tOwn, fOwn] = [copyOwn(t), copyOwn(f)];
      const differ = Object.entries(fOwn).filter(([k, v]) => !blankValue(v) && !same(v, tOwn[k]));
      if (differ.some(([k]) => !offered.has(k)) || (!blank(copyOverride(f)) && !same(copyOverride(f), copyOverride(t)))) lost = true;
      const carried = Object.fromEntries(differ.filter(([k]) => offered.has(k)));
      const sites = { ...copyPerSite(t) };
      for (const s of moved) sites[String(s)] = { ...carried, ...copyPerSite(f)[String(s)] };
      return [n, copyOf(tOwn, copyOverride(t), sites)];
    });
    if (lost) dropped.push(m?.name ?? id);
    const joined = systemPluginValues(copies);
    if (joined) (to.plugins ??= {})[id] = joined;
    // A copy off for `from`: off for its sites (unless off for `to`, and so for them anyway).
    for (const p of x.plugins?.[id]?.copies ?? []) {
      if (from.id === undefined || !p.systemsOff?.includes(from.id)) continue;
      if (to.id === undefined || !p.systemsOff.includes(to.id)) p.sitesOff = [...new Set([...(p.sitesOff ?? []), ...moved])].sort((a, b) => a - b);
      p.systemsOff = p.systemsOff.filter((y) => y !== from.id);
      if (!p.systemsOff.length) delete p.systemsOff;
    }
  }
  return dropped;
}

/** What's wrong with `name` for a copy of plugin `id` (`except`: the copy being renamed; `others`: names being given beside it): none,
 * or another copy's (names are compared without case, as the recorder does). */
export function copyNameProblem(c: Config | null | undefined, id: string, name: string, except?: number, others: string[] = []): string | null {
  const n = name.trim().toLowerCase();
  if (!n) return "Needs a name";
  const taken = [...copiesOf(c, id).filter((x) => x.id !== except).map((x) => x.name ?? ""), ...others].map((x) => x.trim().toLowerCase());
  return taken.includes(n) ? "Another copy's name" : null;
}
