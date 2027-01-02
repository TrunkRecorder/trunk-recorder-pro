// What the page (and the browser build's worker) asks of trunkrecorder.pro itself: the directory's
// systems, places and names, and in the browser build license lookups and shares. One way to ask,
// and one wording for why there's no answer: the recorder's own (crates/trunk-pro/src/http.rs).

/**
 * The JSON at `url` (`post`: what's sent, as JSON; absent: a GET); null: a GET of something that
 * isn't there. Throws why it wasn't given, for the user, after `failed` ("The directory lookup failed").
 */
export async function askTrp<T>(url: string, failed: string, { post, get = fetch }: { post?: string; get?: typeof fetch } = {}): Promise<T | null> {
  let r: Response;
  try {
    r = await get(url, post === undefined ? undefined : { method: "POST", headers: { "content-type": "application/json" }, body: post });
  } catch (e) {
    throw new Error(`Couldn't reach ${new URL(url).origin} (${e instanceof Error ? e.message : String(e)}).`);
  }
  if (r.status === 404 && post === undefined) return null;
  const v = (await r.json().catch(() => null)) as (T & { error?: string }) | null;
  if (r.ok && v !== null) return v;
  const why = r.status === 429 ? "too many requests from this address for now. Try again later." : r.ok ? "the answer couldn't be read" : typeof v?.error === "string" ? v.error : `HTTP ${r.status}`;
  throw new Error(`${failed}: ${why}`);
}

/** [`askTrp`] of the directory at `base` (trpBase), under its API. */
export const askDirectoryApi = <T>(base: string, path: string, get?: typeof fetch): Promise<T | null> => askTrp<T>(`${base}/directory/api/v1${path}`, "The directory lookup failed", { get });

/** A place the directory's place search found: a city, or a ZIP code's. */
export type Place = { name: string; state: string; lat: number; lon: number };

/** Places by name ("Arlington, VA") or ZIP code: the place search of the directory at `base`. Throws when it can't be asked. */
export async function findPlaces(base: string, q: string, get?: typeof fetch): Promise<Place[]> {
  const r = await askDirectoryApi<{ places?: { kind: string; name: string; state: string; lat: number | null; lon: number | null }[] }>(base, `/search?q=${encodeURIComponent(q)}`, get);
  return (r?.places ?? []).filter((x): x is typeof x & Place => x.kind !== "state" && x.lat != null && x.lon != null).map(({ name, state, lat, lon }) => ({ name, state, lat, lon }));
}
