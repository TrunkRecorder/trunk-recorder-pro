// What a choice between alternatives sets aside (#261): a source's kind, a
// conventional channel's mode, an RTL-SDR's link (USB or rtl_tcp). An entry
// keeps only what the alternative it's on uses (the recorder would read the
// rest under it), so picking another drops the others' settings; picking one
// back brings its settings back as they were when it was left.
//
// Kept in this page only, by the entry's card key (cards.ts): gone with the
// entry (an edit that removes or replaces it), when the page is reloaded, and
// when the config changes elsewhere (another browser, or an edit of this
// browser's refused), since its entries may not be the ones they were. The
// controller calls `forgetGone` after each edit and `forgetAll` for those.
import { CARD, cardsIn, chanKey, srcKey } from "./cards.ts";
import { SOURCE_KINDS } from "./config.ts";
import { MODE_OWN, modeCarries, type Mode, type ModeOwn } from "./modes.ts";
import type { Config, Conventional, Source } from "./protocol.ts";

/** The choices an entry can be switched between. */
export type Choice = "kind" | "mode" | "link";

/** By card key: by choice and alternative, what the entry had on it when it left it. */
const aside = new Map<string, Map<string, unknown>>();

/**
 * Entry `card` leaving alternative `from` of `choice` for `to`: `own` (what
 * only `from` uses) set aside, and what `to` had when the entry last left it,
 * else undefined (it hasn't been on `to`, in this page). Staying on `from`
 * sets nothing aside and gives `own` back.
 */
export function choose<T>(card: string, choice: Choice, from: string, own: T, to: string): T | undefined {
  if (from === to) return own;
  const had = aside.get(card) ?? new Map<string, unknown>();
  had.set(`${choice}:${from}`, structuredClone(own));
  aside.set(card, had);
  const back = had.get(`${choice}:${to}`);
  return back === undefined ? undefined : (structuredClone(back) as T);
}

/** After an edit (`c` as edited): what was set aside for entries no longer in it goes with them (one removed, or replaced by an import or the setup guide), as one put in its place may get its card key. */
export function forgetGone(c: Config): void {
  if (!aside.size) return;
  const here = cardsIn(c);
  for (const card of aside.keys()) if (!here.has(card)) aside.delete(card);
}

/** The config changed elsewhere, or this browser's edit was refused: nothing set aside is known to be whose it was. */
export function forgetAll(): void {
  aside.clear();
}

// ── the choices ──────────────────────────────────────────────────────────────

/** Source `i` of `x` made a `kind`, in an updateConfig: as it was as one (in this page), else a new one; at its centre frequency now. */
export function setSourceKind(x: Config, i: number, kind: Source["type"]): void {
  const old = x.sources[i];
  const card = srcKey(old, i, x.sources);
  const was = choose(card, "kind", old.type, old, kind);
  const next = { ...(was ?? SOURCE_KINDS[kind].fresh()), centerHz: old.centerHz } as Source;
  (next as unknown as Record<string, unknown>)[CARD] = card;
  x.sources[i] = next;
}

/** Channel `i` of conventional system `v` (in an updateConfig) put on `mode`: its mode's settings (MODE_OWN) as it had them on that mode (in this page), else what the mode takes of the ones it has. */
export function setChannelMode(v: Conventional, i: number, mode: Mode): void {
  const ch = v.channels[i];
  const own: ModeOwn = Object.fromEntries(MODE_OWN.filter((k) => ch[k] !== undefined).map((k) => [k, ch[k]]));
  const back = choose(chanKey(v, ch, i), "mode", ch.mode, own, mode) ?? modeCarries(own, mode);
  for (const k of MODE_OWN) delete ch[k];
  ch.mode = mode;
  Object.assign(ch, back);
}

/** Source `i` of `x` (an RTL-SDR; in an updateConfig) on USB, or over the network (`rtl_tcp`): there, at the address it had (in this page), if it had one. */
export function setRtlLink(x: Config, i: number, network: boolean): void {
  const src = x.sources[i];
  if (src.type !== "rtlsdr") return;
  const to = network ? "network" : "usb";
  const back = choose(srcKey(src, i, x.sources), "link", src.address?.trim() ? "network" : "usb", { address: src.address }, to);
  if (to === "usb") delete src.address;
  else if (back?.address) src.address = back.address;
}
