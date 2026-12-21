// What the sites a system announces are called (its config's `siteNames`):
// neighbours it isn't recorded from. The user names them, or the directory
// at trunkrecorder.pro does (asked only when someone presses Look up), which
// also says which city or county a site's licensed tower is in. For the
// interface alone: nothing records by them, and they're never shared. A
// recorded site's name is its own (siteNameOf).
import { networkFields, siteNameOf } from "./config.ts";
import type { Config, SiteIdentity, SiteName, System } from "./protocol.ts";
import type { SystemKind } from "./systemKinds.gen.ts";

/** What the directory keeps of a name, and the longest one taken. */
export const SITE_NAME_MAX = 64;

/** Whether row `r` is the site `id`: each address field both state agrees, its network the announcing site's (`own`) where the row leaves it out. */
function isRow(r: SiteName, id: SiteIdentity, type: SystemKind, own: SiteIdentity = {}): boolean {
  if (r.site.site == null || r.site.site !== id.site) return false;
  if (r.site.rfss != null && id.rfss != null && r.site.rfss !== id.rfss) return false;
  return networkFields(type).every((f) => {
    const said = r.site[f] ?? own[f];
    // (Said nowhere: a row typed with a site number alone, on a kind that has no more.)
    return said == null || id[f] == null || said === id[f];
  });
}

/** The system announcing a site, and what its own control channel says of itself. */
export interface Announcing {
  shortName: string;
  identity: SiteIdentity;
}

/** The row naming site `id`, of `sys`'s. */
export const siteNameRow = (sys: System, id: SiteIdentity, own?: SiteIdentity): SiteName | undefined => sys.siteNames?.find((r) => isRow(r, id, sys.type, own));

/**
 * What is known of the site `id` of a system of `type`: its name, and where
 * it is. The announcing system's rows first; then any other's of its kind
 * that states the site's whole network.
 */
export function siteNamed(c: Config | null | undefined, type: SystemKind, id: SiteIdentity, by?: Announcing): SiteName | undefined {
  const first = c?.systems.find((x) => x.type === type && x.shortName === by?.shortName);
  const own = first && siteNameRow(first, id, by?.identity);
  if (own) return own;
  const whole = (r: SiteName) => networkFields(type).length > 0 && networkFields(type).every((f) => r.site[f] != null && r.site[f] === id[f]);
  for (const x of c?.systems ?? []) {
    const r = x !== first && x.type === type ? x.siteNames?.find((r) => whole(r) && isRow(r, id, type)) : undefined;
    if (r) return r;
  }
  return undefined;
}

/** Keep `rows` on `sys`, by address; the key goes when there are none. */
function keep(sys: System, rows: SiteName[]): void {
  const said = rows.filter((r) => r.name || r.near);
  if (said.length) sys.siteNames = said;
  else delete sys.siteNames;
}

/** The user names site `id` of `sys` (empty: no longer; where it is stays known). Changes `sys`. */
export function setSiteName(sys: System, id: SiteIdentity, name: string, own?: SiteIdentity): void {
  const rows = [...(sys.siteNames ?? [])];
  const at = rows.findIndex((r) => isRow(r, id, sys.type, own));
  const near = at >= 0 ? rows[at].near : undefined;
  const row: SiteName = { site: at >= 0 ? rows[at].site : id, ...(name.trim() ? { name: name.trim().slice(0, SITE_NAME_MAX) } : {}), ...(near ? { near } : {}) };
  if (at >= 0) rows[at] = row;
  else rows.push(row);
  keep(sys, rows);
}

/** Forget all that's known of site `id` of `sys`. Changes `sys`. */
export function forgetSiteName(sys: System, id: SiteIdentity, own?: SiteIdentity): void {
  keep(sys, (sys.siteNames ?? []).filter((r) => !isRow(r, id, sys.type, own)));
}

/** What the directory says of some sites, into `sys`: never over a name the user gave. Changes `sys`. */
export function takeDirectoryNames(sys: System, found: SiteName[], own?: SiteIdentity): void {
  const rows = [...(sys.siteNames ?? [])];
  for (const f of found) {
    const at = rows.findIndex((r) => isRow(r, f.site, sys.type, own));
    const was = at >= 0 ? rows[at] : undefined;
    const theirs = !was?.name || was.from === "directory";
    const name = theirs ? f.name || was?.name : was.name;
    const near = f.near || was?.near;
    const row: SiteName = { site: was?.site ?? f.site, ...(name ? { name } : {}), ...(near ? { near } : {}), ...(theirs ? { from: "directory" as const } : {}) };
    if (at >= 0) rows[at] = row;
    else rows.push(row);
  }
  keep(sys, rows);
}

/** The rows of a system that becomes part of `sys` ("Make them one system"): `sys`'s own stay as they are. Changes `sys`. */
export function takeSiteNames(sys: System, rows: SiteName[]): void {
  keep(sys, [...(sys.siteNames ?? []), ...rows.filter((r) => !siteNameRow(sys, r.site))]);
}

/** `want` as a name for a new site of `sys` that Start takes: no other site's of it, nor another system's short name. */
export function freeSiteName(c: Config, sys: System, want: string): string {
  const taken = new Set([...sys.sites.map((x) => siteNameOf(sys, x)), ...[...c.systems, ...c.conventional].map((x) => x.shortName)]);
  if (!taken.has(want)) return want;
  for (let n = 2; ; n++) if (!taken.has(`${want} ${n}`)) return `${want} ${n}`;
}

// ── the directory ──────────────────────────────────────────────────────────────

/** WACN BEE00 is a common default: a System ID under it is several systems', across the country. */
const DEFAULT_WACN = 0xbee00;
/** At most this many of the directory's systems are read for one System ID. */
const MAX_CANDIDATES = 6;

type DirectorySystem = { id: string; wacn: number | null; sysId: number | null; sites: { id: string; name: string; rfss: number | null; site: number | null; controlChannelsHz: number[] }[] };
type DirectoryWhere = { transmitters: { site: string; state: string; county: string; place: string; countyName: string; placeName: string }[] };

/** The one city its transmitters are in, else the one county ("Huntington, WV"); undefined: in several, or not known. The Census's "city", "town (balance)" left off. */
export function placeOf(tx: DirectoryWhere["transmitters"]): string | undefined {
  const one = (name: (t: DirectoryWhere["transmitters"][number]) => string) => {
    const all = new Set(tx.map((t) => (name(t) ? `${name(t)}, ${t.state}` : "")));
    const [x] = all;
    return all.size === 1 && x ? x : undefined;
  };
  return one((t) => t.placeName.replace(/ \(balance\)$/, "").replace(/ (city|town|village|borough|municipality|CDP)$/, "")) ?? one((t) => t.countyName);
}

/** Sites the directory can be asked of: P25's, which state a system that's known across the country. */
export const canLookUp = (type: SystemKind, id: SiteIdentity): boolean => type === "p25" && id.wacn != null && id.sysId != null && id.rfss != null && id.site != null;

/**
 * What the directory at `base` has of these sites (P25): their names, and
 * where their towers are. It is asked by WACN and System ID alone. `linked`:
 * the directory's ID of the announcing system, when it has one. Under a WACN
 * many systems use, a site counts only on the frequency it's announced on.
 * Throws when the directory can't be asked.
 */
export async function askDirectory(base: string, sites: { identity: SiteIdentity; freqHz?: number }[], linked?: string, get: typeof fetch = fetch): Promise<SiteName[]> {
  const json = async <T,>(path: string): Promise<T | null> => {
    const r = await get(`${base}/directory/api/v1${path}`);
    if (r.status === 404) return null;
    if (!r.ok) throw new Error(r.status === 429 ? "Too many lookups for now: try again in a minute." : `The directory answered HTTP ${r.status}.`);
    return (await r.json()) as T;
  };
  const bySystem = new Map<string, typeof sites>();
  for (const x of sites.filter((y) => canLookUp("p25", y.identity))) {
    const key = `${x.identity.wacn!.toString(16)}.${x.identity.sysId!.toString(16)}`;
    bySystem.set(key, [...(bySystem.get(key) ?? []), x]);
  }
  const out: SiteName[] = [];
  for (const [key, wanted] of bySystem) {
    const m = await json<{ matches?: { kind: string; id: string }[] }>(`/identify?claim=${encodeURIComponent(`p25:${key}`)}`);
    const ids = [...new Set([...(linked ? [linked] : []), ...(m?.matches ?? []).filter((x) => x.kind === "system").map((x) => x.id)])].slice(0, MAX_CANDIDATES);
    let left = wanted;
    for (const id of ids) {
      if (!left.length) break;
      const s = await json<DirectorySystem>(`/systems/${encodeURIComponent(id)}`);
      if (!s) continue;
      const { wacn, sysId } = left[0].identity;
      if (s.wacn !== wacn || s.sysId !== sysId) continue;
      const sure = id === linked || wacn !== DEFAULT_WACN;
      const hits = left.flatMap((w) => {
        const x = s.sites.find((y) => y.rfss === w.identity.rfss && y.site === w.identity.site && (sure || (w.freqHz != null && y.controlChannelsHz.some((f) => Math.abs(f - w.freqHz!) < 6_000))));
        return x ? [{ w, x }] : [];
      });
      if (!hits.length) continue;
      const tx = (await json<DirectoryWhere>(`/systems/${encodeURIComponent(id)}/where`))?.transmitters ?? [];
      for (const { w, x } of hits) {
        const near = placeOf(tx.filter((t) => t.site === x.id));
        const name = typeof x.name === "string" ? x.name.trim().slice(0, SITE_NAME_MAX) : "";
        if (name || near) out.push({ site: w.identity, ...(name ? { name } : {}), ...(near ? { near } : {}), from: "directory" });
      }
      left = left.filter((w) => !hits.some((h) => h.w === w));
    }
  }
  return out;
}
