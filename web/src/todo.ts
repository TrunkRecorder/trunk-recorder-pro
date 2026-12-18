// What's waiting on you: what a Trunk Recorder import left to finish (which items
// are still open, as the config, the dongles and the drivers say, each closing by
// itself once its field is filled in), plugin changes held until Apply, and
// changes that wait for a restart. Each says what it asks and where it is.

import { formatMhz, radioInUse, radiosOf, receiverOf, siteNameOf, SOURCE_KINDS, sourceTitle, type ImportTodo } from "./config.ts";
import { isRecording, pluginOn, systemAt, type AppState, type HeldForm } from "./controller.ts";
import { copiesOf, copySystems, hasSystemSection, systemNeeds, systemReady, systemValues } from "./pluginSettings.ts";
import { problemsOf } from "./dash/data.ts";

export interface OpenTodo {
  item: ImportTodo;
  /** The setup field it belongs to: its element is `need-<target>` (a site's: `<kind>-<system>-<site index>`); "plugins", "plugin-<id>" and
   * a copy's places under it ([`copyTarget`], [`systemTarget`]) are on Setup's Plugins tab. */
  target: string;
  title: string;
  text: string;
}


export function openTodos(s: AppState): OpenTodo[] {
  const c = s.config;
  if (!c) return [];
  const out: OpenTodo[] = [];
  for (const item of s.todo) {
    switch (item.kind) {
      case "talkgroups": {
        const sys = c.systems.find((x) => x.shortName === item.system);
        if (sys && !s.talkgroups[sys.shortName])
          out.push({ item, target: `tg-${item.system}`, title: `Talkgroups for ${item.system}`, text: `“${item.file}” wasn't found. Load it to name the talkgroups.` });
        break;
      }
      case "units": {
        const sys = c.systems.find((x) => x.shortName === item.system);
        const conv = c.conventional.find((x) => x.shortName === item.system);
        if ((sys || conv) && !s.unitNames[item.system])
          out.push({
            item,
            target: sys || !conv ? `units-${item.system}` : `convunits-${item.system}`,
            title: `Unit names for ${item.system}`,
            text: `“${item.file}” (unitTagsFile) wasn't found. Load it to name the radios.`,
          });
        break;
      }
      case "channels": {
        const v = c.conventional.find((x) => x.shortName === item.system);
        if (v && !v.channelFile && v.channels.length <= item.had)
          out.push({ item, target: `channels-${item.system}`, title: `Channels for ${item.system}`, text: `“${item.file}” wasn't found. Link it here, or bring it in with Import CSV.` });
        break;
      }
      case "siteLock": {
        const sys = c.systems.find((x) => x.shortName === item.system);
        const k = item.site ?? 0;
        const site = sys?.sites[k];
        if (sys && site && site.expect.site == null)
          out.push({
            item,
            target: `site-${item.system}-${k}`,
            title: `Site lock for ${sys.sites.length > 1 ? `${siteNameOf(sys, site)} of ${item.system}` : item.system}`,
            text: `Trunk Recorder followed only site ${item.siteId}. Fill in the site number — a first run shows the one the control channel announces.`,
          });
        break;
      }
      case "source": {
        const src = c.sources[item.index];
        if (!src || src.type !== "rtlsdr" || src.serial !== item.serial) break;
        const dev = radiosOf(s.radios, "rtlsdr").find((d) => d.id === item.serial);
        if (dev && !dev.taken) break;
        out.push({
          item,
          target: `src-${item.index}`,
          title: sourceTitle(c, item.index),
          text: dev ? `Dongle ${item.serial} was ${radioInUse(c, dev)}.` : `Dongle ${item.serial} isn't plugged in. Plug it in, or choose another dongle.`,
        });
        break;
      }
      case "driver": {
        const src = c.sources[item.index];
        const d = s.drivers?.[item.driver];
        if (!src || src.type !== item.driver || !s.drivers || d?.available) break;
        out.push({ item, target: `src-${item.index}`, title: sourceTitle(c, item.index), text: `Needs ${SOURCE_KINDS[item.driver].driver?.name} installed on this computer, then a restart.` });
        break;
      }
      case "squelch":
        if (c.conventional.find((x) => x.shortName === item.system)?.channels.length)
          out.push({ item, target: `squelch-${item.system}`, title: `Squelch for ${item.system}`, text: "Here it's how far above the noise a channel must rise (default 8 dB), not Trunk Recorder's level. Check it once recording." });
        break;
      case "plugins":
        out.push({ item, target: "plugins", title: "Other plugins", text: `Trunk Recorder used ${item.names.join(", ")}, which has nothing like it here yet.` });
        break;
      case "plugin": {
        const p = s.plugins?.plugins.find((x) => x.id === item.id);
        // The web build has no plugins; the list arrives a moment after connecting.
        if (!s.plugins) break;
        if (!p || p.problem || !pluginOn(c, item.id)) {
          out.push({
            item,
            target: `plugin-${item.id}`,
            title: item.name,
            text: p && !p.problem ? "Its settings came over. Turn it on to start uploading." : `Its settings came over. Install ${item.name} on the Plugins page, then turn it on here.`,
          });
          break;
        }
        // On: a system some copy of it still needs something for (its section on the plugin's card).
        const m = p.manifest;
        const unset =
          m &&
          copiesOf(c, item.id)
            .flatMap((k) => copySystems(c, item.id, k.id).map((x) => ({ k, x })))
            .find(({ k, x }) => hasSystemSection(m, x) && !systemReady(c, m, item.id, k.id, x));
        if (m && unset) {
          const needs = systemNeeds(m, systemValues(unset.x, item.id, unset.k.id), unset.k.settings);
          out.push({ item, target: systemTarget(item.id, unset.k.id, unset.x.name), title: `${item.name} for ${unset.x.name}`, text: needs.length ? `Needs ${needs.join(", ")}` : "Not set up yet" });
        }
        break;
      }
      case "coverage": {
        const sys = c.systems.find((x) => x.shortName === item.system);
        const sites = sys?.enabled ? sys.sites.filter((x) => x.enabled && x.controlChannelsHz.length) : [];
        if (!sys || !sites.length) break;
        if (sites.some((x) => x.controlChannelsHz.some((f) => receiverOf(c, sys.shortName, f) >= 0))) break;
        const ccs = sites.flatMap((x) => x.controlChannelsHz);
        out.push({
          item,
          target: `cc-${item.system}-${sys.sites.indexOf(sites[0])}`,
          title: `Control channel of ${item.system}`,
          text: `No radio hears ${ccs.map((f) => formatMhz(f, 4)).join(" or ")} MHz. Move a radio's center frequency there, or add a radio.`,
        });
        break;
      }
    }
  }
  return out;
}

/** A system's speech codec field in Setup (`need-<target>`): where its `noCodec` problem is fixed. */
export const codecTarget = (system: string) => `codec-${system}`;

/** One thing waiting on you ([`waiting`]): an import's to-do, a plugin change held until Apply, or a restart. */
export interface Waiting {
  title: string;
  text: string;
  /** Where it is: a setup field (`need-<target>`), or a plugin's own page (`page`, its id). Neither: the list itself. */
  target?: string;
  page?: string;
  /** What it is: the import's item, the form held, or changes that take effect on the next Start. */
  todo?: ImportTodo;
  held?: HeldForm;
  restart?: true;
}

/** A copy's block on its plugin's card (Setup → Plugins): `need-<target>`. */
export const copyTarget = (plugin: string, copy: number) => `plugin-${plugin}-${copy}`;

/** A system's section under a copy on its plugin's card: `need-<target>`. */
export const systemTarget = (plugin: string, copy: number, system: string) => `${copyTarget(plugin, copy)}-sys-${system}`;

/** Where form `form`'s Apply bar is: a setup field id (`need-<target>`), or its plugin's own page. */
export function heldPlace(s: AppState, form: HeldForm): { target?: string; page?: string } {
  if (form.kind === "settings") {
    const own = s.plugins?.plugins.find((p) => p.id === form.plugin)?.manifest?.page;
    return own ? { page: form.plugin } : { target: `${copyTarget(form.plugin, form.copy)}-held` };
  }
  const sys = s.config && systemAt(s.config, form.system);
  return { target: `${systemTarget(form.plugin, form.copy, sys?.shortName ?? "")}-${form.kind === "site" ? `site${form.site}` : form.kind}-held` };
}

/** Everything waiting on you, in one list: the import's to-dos, a system's speech codec to set up (the recorder's `noCodec` problem), held plugin changes, then a restart. */
export function waiting(s: AppState): Waiting[] {
  const recording = isRecording(s.phase);
  const codecs = (s.config?.systems ?? []).filter((x) => problemsOf(s, "system", x.id).some((p) => p.what.kind === "noCodec"));
  return [
    ...openTodos(s).map((t) => ({ title: t.title, text: t.text, target: t.target, todo: t.item })),
    ...codecs.map((x) => ({ title: `Speech codec for ${x.shortName}`, text: "Its calls are followed, not recorded, until ETSI's tables are put in place", target: codecTarget(x.shortName) })),
    ...s.held.map((h) => ({ title: `${h.name}: not applied`, text: `Apply restarts ${h.name}${recording ? "" : " when recording starts"}`, held: h.form, ...heldPlace(s, h.form) })),
    ...(recording && s.restartNeeded ? [{ title: "Restart to apply", text: "Some changes take effect on the next Start", restart: true as const }] : []),
  ];
}
