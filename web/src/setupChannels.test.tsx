// Setup's conventional channel table as rendered (react-dom/server): what
// each row records, as chips, and what it files under. `npm test`.
import "./testEnv.ts";
import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { test } from "node:test";
import { renderToString } from "react-dom/server";
import { defaultConfig, newConventional, newSoapy, newStream, normalizeSystem } from "./config.ts";
import { transport } from "./controller.ts";
import type { Channel, Config } from "./protocol.ts";
import { ConventionalPanel, DenoiseField, SystemCard } from "./Setup.tsx";
import { shorten } from "./charts.tsx";

const text = (html: string) => html.replace(/<!-- -->/g, "").replace(/<[^>]+>/g, " ").replace(/&#x27;/g, "'").replace(/\s+/g, " ");
const row = (freqHz: number, mode: Channel["mode"], more: Partial<Channel> = {}): Channel => ({ freqHz, mode, name: "", enabled: true, ...more });

test("Setup's channels: each row's code, slot and talkgroup as chips, and what it files under", () => {
  const c = defaultConfig();
  c.conventional.push(
    newConventional(c, {
      shortName: "town",
      channels: [
        row(154_325_000, "fm", { code: "D223N", name: "County A Fire" }),
        row(154_325_000, "fm", { name: "154.325 (other)" }),
        row(460_125_000, "p25", { talkgroup: 46012, name: "Townville PD", tag: "Law Dispatch", group: "Police" }),
        row(453_500_000, "p25", { code: "293", matchTalkgroup: 1, talkgroup: 45351, name: "Townville PW" }),
        row(453_500_000, "p25", { code: "293", name: "Townville (other)" }),
        row(451_500_000, "dmr", { code: "1", slot: 1, matchTalkgroup: 1, talkgroup: 9001, name: "Dispatch" }),
        row(462_550_000, "dmr", { code: "CC 99", name: "Yard" }),
      ],
    }),
  );
  for (const m of [{ type: "config", config: c, version: 1 }, { type: "hello", version: "test", platform: "test", api: 1, access: "control", surveyBands: [], capabilities: ["service"] }] as const) {
    transport.onMessage(m as never);
  }
  const html = renderToString(<ConventionalPanel c={c} k={0} />);
  if (process.env.SETUP_HTML) writeFileSync(process.env.SETUP_HTML, html);
  const chips = [...html.matchAll(/class="match-line[^"]*"[^>]*>(.*?)<\/button>/g)].map((m) => text(m[1]).trim());
  assert.deepEqual(chips, [
    "D223N",
    "everything else",
    "everything",
    "NAC 293 TG 1",
    "NAC 293",
    "CC 1 slot 1 TG 1",
    "CC 99",
  ]);
  // A code that doesn't read: marked, and its editor open to fix it.
  assert.ok(html.includes('class="match-chip k-code bad"') && html.includes('class="rule-edit"'));
  assert.equal(html.match(/class="rule-edit"/g)?.length, 1, "the others' editors stay shut");
  assert.ok(html.includes('class="match-chip k-tg"') && html.includes('class="match-chip k-slot"') && html.includes('class="match-chip k-code"'));
  assert.match(text(html), /Records tone \/ DCS NAC \/ colour code slot talkgroup everything else/);
  assert.match(text(html), /CSV format .* Match TG p25, dmr, nxdn: only transmissions naming this talkgroup/);
  // Names beside the alpha tag: shown under it, edited in the row's editor, the system's own offered.
  const meta = [...html.matchAll(/class="row-meta small"[^>]*>(.*?)<\/button>/g)].map((m) => text(m[1]).trim());
  assert.deepEqual(meta, ["Law Dispatch · Police"]);
  assert.equal(html.match(/title="Its codes, and its description, tag and category; an analog channel&#x27;s noise reduction"/g)?.length, 7, "every row has an Edit");
  const editor = html.slice(html.indexOf('class="rule-edit"'));
  assert.match(text(editor), /Records .* Names .*Description Tag Category/);
  const tagList = editor.match(/list="([^"]+-tag)"/)?.[1];
  assert.ok(tagList && html.includes(`<datalist id="${tagList}"><option value="Law Dispatch"></option></datalist>`), "the system's tags offered");
});

test("Setup's channels: a tone on an FRS/GMRS channel shows its privacy code, Motorola's for DCS; elsewhere none", () => {
  const c = defaultConfig();
  c.conventional.push(
    newConventional(c, {
      shortName: "gmrs",
      channels: [row(462_562_500, "fm", { code: "151.4", name: "GMRS 1" }), row(462_587_500, "fm", { code: "023 DPL", name: "GMRS 2" }), row(154_325_000, "fm", { code: "151.4", name: "County" })],
    }),
  );
  transport.onMessage({ type: "config", config: c, version: 1 } as never);
  const html = renderToString(<ConventionalPanel c={c} k={0} />);
  const chips = [...html.matchAll(/class="match-line[^"]*"[^>]*>(.*?)<\/button>/g)].map((m) => text(m[1]).trim());
  assert.deepEqual(chips, ["151.4 Hz #24", "D023N Moto #39", "151.4 Hz"]);
  assert.match(html, /title="Motorola&#x27;s FRS\/GMRS privacy code 39/, "says whose number it is");
});

test("Setup's channels: a digital row can correct its source's AutoTune; an analog row can't", () => {
  const c = defaultConfig();
  c.conventional.push(
    newConventional(c, {
      shortName: "town",
      channels: [
        // (A code that doesn't read opens the row's editor.)
        row(453_375_000, "p25", { code: "NAC?", name: "Town PD", autoTune: true }),
        row(453_225_000, "fm", { code: "999.9", name: "Town PW", autoTune: true }),
      ],
    }),
  );
  transport.onMessage({ type: "config", config: c, version: 1 } as never);
  const html = renderToString(<ConventionalPanel c={c} k={0} />);
  const labels = [...html.matchAll(/class="row-meta small muted"[^>]*>(.*?)<\/span>/g)].map((m) => text(m[1]).trim());
  assert.deepEqual(labels, ["AutoTune"], "the P25 row's, not the FM row's");
  const editors = html.split('class="rule-edit"').slice(1);
  assert.equal(editors.length, 2);
  assert.match(text(editors[0]), /AutoTune .*Tune the source/);
  assert.match(editors[0], /type="checkbox" checked=""/);
  assert.doesNotMatch(text(editors[1]), /Tune the source/);
  assert.match(text(html), /AutoTune p25, dmr, nxdn: true lets its calls correct/);
});

test("Setup's signals: a disclosure on the system's card, a row each with its kind and what's wrong with it, as the recorder says", () => {
  const c = defaultConfig();
  c.conventional.push(
    newConventional(c, {
      shortName: "town",
      channels: [row(154_325_000, "fm", { name: "County A Fire" })],
      signals: [
        { id: "COUNTY_A", name: "County A page", pattern: "two_tone", tonesHz: [788.5, 879], talkgroups: ["1001"] },
        { id: "ALERT", pattern: "beep", tonesHz: [1000] },
        { id: "PW_KNOX", pattern: "digits", knox: true },
      ],
    }),
  );
  transport.onMessage({ type: "config", config: c, version: 1 } as never);
  const html = renderToString(<ConventionalPanel c={c} k={0} />);
  const signals = html.slice(html.indexOf(">", html.indexOf('id="need-convsignals-town"')) + 1);
  assert.match(text(signals), /^ ?Signals 3/);
  const lines = [...signals.matchAll(/<tr>(.*?)<\/tr>/g)].slice(1, 4).map((m) => text(m[1]).trim());
  assert.match(lines[0], /^COUNTY_A County A page Two-tone page 788\.5 → 879 Hz 1001 ▶ Edit Remove$/);
  assert.match(lines[1], /^ALERT Beep 1000 Hz any/, "a beep isn't a long tone");
  assert.match(lines[2], /^PW_KNOX Signal PW_KNOX: which digits does it send\? KNOX digits/, "the recorder's problem");
  assert.match(text(signals), /\+ Add a signal/);
});

test("a system with several sites: Conversations suggested off, in its own Recording rules; not for one site or conventional channels", () => {
  const c = defaultConfig();
  const site = (name: string, hz: number) => ({ name, controlChannelsHz: [hz] });
  c.systems = [normalizeSystem({ shortName: "dc", type: "p25", sites: [site("east", 851_012_500), site("west", 851_212_500)] } as never), normalizeSystem({ shortName: "md", type: "p25", controlChannelsHz: [852_000_000] })];
  c.conventional.push(newConventional(c, { shortName: "town", channels: [row(154_325_000, "fm", { name: "Town" })] }));
  transport.onMessage({ type: "config", config: c, version: 1 } as never);
  const two = text(renderToString(<SystemCard c={c} i={0} />));
  assert.match(two, /Recording as Recording 1 suggested/);
  assert.match(two, /Suggested: Off, for a system with several sites/);
  assert.doesNotMatch(text(renderToString(<SystemCard c={c} i={1} />)), /suggested|Suggested/, "one site");
  // Turned off for it: nothing more to suggest.
  c.systems[0].recording = { conversationMode: false };
  transport.onMessage({ type: "config", config: c, version: 2 } as never);
  assert.doesNotMatch(text(renderToString(<SystemCard c={c} i={0} />)), /suggested/);
  assert.doesNotMatch(text(renderToString(<ConventionalPanel c={c} k={0} />)), /Conversations/, "conventional channels: not theirs");
});

test("a system kept on a source: Setup offers the radios by name, and says the one it's received on — the recorder's choice, pins and all", () => {
  const c = defaultConfig();
  const rtl = (serial: string) => ({ id: Number(serial), type: "rtlsdr", serial, gainDb: 25, agc: false, centerHz: 851_000_000, rateHz: 2_400_000, ppm: 0 }) as Config["sources"][number];
  c.sources = [rtl("1"), { ...rtl("2"), name: "Whip" }];
  c.systems = [{ ...normalizeSystem({ shortName: "dc", type: "p25", controlChannelsHz: [851_012_500] } as never), receiveOn: [2] }];
  transport.onMessage({ type: "config", config: c, version: 1 } as never);
  const card = renderToString(<SystemCard c={c} i={0} />);
  // Both radios reach it; it's kept on SN 2 (named Whip: still pinned by its id), so that's the one.
  assert.match(text(card), /CC → 2/);
  assert.match(text(card), /Receive on Source 1 · RTL-SDR SN 1 Source 2 \(Whip\) · RTL-SDR SN 2 Only those ticked/);
  assert.match(card, /<input type="checkbox" checked=""\/><span class="clip small" title="Source 2 \(Whip\) · RTL-SDR SN 2">Source 2 \(Whip\) · RTL-SDR SN 2/);
  // SN 2 taken out: still named (to untick), and not received anywhere else.
  const gone = { ...c, sources: [rtl("1")] };
  transport.onMessage({ type: "config", config: gone, version: 2 } as never);
  const page = text(renderToString(<SystemCard c={gone} i={0} />));
  assert.match(page, /Source 2 \(not a source now\)/);
  assert.doesNotMatch(page, /CC → \d/);
});

test("#210: a SoapyRemote source's long label is cut off where it doesn't fit, the whole of it on hover; a channel's list shortens it in the middle", () => {
  const c = defaultConfig();
  const args = "driver=remote,remote=tcp://10.0.0.5:55132,remote:driver=rtlsdr,serial=00000102,remote:prot=tcp";
  const soapy = (serial: string) => ({ ...newSoapy(), id: Number(serial) - 100, args: args.replace("00000102", serial), centerHz: 851_000_000, rateHz: 2_400_000 }) as Config["sources"][number];
  c.sources = [soapy("00000101"), soapy("00000102")];
  c.systems = [normalizeSystem({ shortName: "dmr", type: "dmr", controlChannelsHz: [851_012_500] } as never)];
  c.conventional.push(newConventional(c, { shortName: "town", channels: [row(851_325_000, "fm", { name: "Town", receiveOn: [2] })] }));
  transport.onMessage({ type: "config", config: c, version: 1 } as never);
  const label = `Source 2 · SoapySDR ${args}`;
  assert.ok(renderToString(<SystemCard c={c} i={0} />).includes(`<span class="clip small" title="${label}">${label}</span>`));
  const list = renderToString(<ConventionalPanel c={c} k={0} />);
  const short = shorten(label);
  assert.ok(short.length === 56 && short.startsWith("Source 2 · SoapySDR driver=remote") && short.endsWith("remote:prot=tcp"), short);
  assert.ok(list.includes(`title="${label}"`) && list.includes(`>${short}</option>`), "the option: shortened, the whole on hover");
  assert.equal(shorten("Source 1 · RTL-SDR SN 1"), "Source 1 · RTL-SDR SN 1", "a short one as it is");
});

test("Setup's channels: an analog row's noise reduction, in its editor and under its name; not a digital one's, nor in the browser", () => {
  // (A code that doesn't read opens a row's editor.)
  const page = (mode: Channel["mode"], more: Partial<Channel>, capabilities: string[], channelFile?: string) => {
    const c = defaultConfig();
    c.conventional.push(newConventional(c, { shortName: "town", channelFile, channels: [row(154_325_000, mode, { code: "??", ...more })] }));
    transport.onMessage({ type: "config", config: c, version: 1 } as never);
    transport.onMessage({ type: "hello", version: "test", platform: "test", api: 1, access: "control", surveyBands: [], capabilities } as never);
    const html = renderToString(<ConventionalPanel c={c} k={0} />);
    return { row: text(html.slice(html.indexOf("<tbody>"), html.indexOf('class="rule-edit"'))), editor: html.slice(html.indexOf('class="rule-edit"')) };
  };
  for (const mode of ["fm", "am", "auto"] as const) {
    const off = page(mode, {}, ["service"]);
    assert.ok(off.editor.includes("Reduce noise") && !off.editor.includes('aria-label="Denoise, dB"') && !off.row.includes("Denoise"), `${mode}, off`);
    const on = page(mode, { denoiseDb: 9 }, ["service"]);
    assert.match(on.row, /Denoise 9 dB/);
    assert.match(on.editor, /<input[^>]*aria-label="Denoise, dB"[^>]*value="9"|<input[^>]*value="9"[^>]*aria-label="Denoise, dB"/);
    assert.match(on.editor, /<input type="range" min="3" max="30" step="1" aria-label="Denoise: slider"[^>]*value="9"/);
  }
  assert.match(text(page("fm", {}, ["service"]).editor), /including those plugins upload\. The \.wav and Listen live stay as received/);
  for (const other of [page("p25", { denoiseDb: 9 }, ["service"]), page("fm", { denoiseDb: 9 }, [])]) {
    assert.ok(!other.editor.includes("Reduce noise") && !other.row.includes("Denoise"));
  }
  assert.match(page("fm", { denoiseDb: 9 }, ["service"], "town.csv").editor, /<input[^>]*type="checkbox"[^>]*disabled=""[^>]*>\s*<span class="toggle-text"><span>Reduce noise/, "a linked file's: read here, set there");
  assert.match(page("fm", { denoiseDb: 9 }, ["service"], "town.csv").editor, /<input type="range"[^>]*disabled=""[^>]*aria-label="Denoise: slider"/, "its slider too");
});

test("Setup's channels: noise reduction starts at 12 dB, is held to whole numbers in its range, and is left out when off", () => {
  const said: (number | undefined)[] = [];
  const inputs = (denoiseDb?: number) => {
    const found: { props: any }[] = [];
    const walk = (n: any): void => (Array.isArray(n) ? n.forEach(walk) : n?.props && ("onChange" in n.props && found.push(n), walk(n.props.children)));
    walk((DenoiseField({ ch: row(154_325_000, "fm", { denoiseDb }), disabled: false, onChange: (db) => void said.push(db) }) as any).props.children);
    return found;
  };
  inputs()[0].props.onChange(true);
  const [box, db] = inputs(9);
  db.props.onChange(18);
  db.props.onChange(12.6);
  db.props.onChange(99);
  db.props.onChange(undefined);
  box.props.onChange(false);
  assert.deepEqual(said, [12, 18, 13, 30, 12, undefined]);
});

test("Setup's channels: where the system's calls get no .m4a, noise reduction says why and can't be switched on, but can be switched off", () => {
  const editor = (change: (c: Config) => void, encoderFound: string | null = "ffmpeg", taker = false) => {
    const c = defaultConfig();
    c.recording.archiveM4a = true;
    c.conventional.push({ ...newConventional(c, { shortName: "town", channels: [row(154_325_000, "fm", { code: "??", denoiseDb: 9 })] }), id: 7 });
    if (taker) c.plugins = { up: { copies: [{ id: 1, enabled: true, settings: {} }] } } as never;
    change(c);
    transport.onMessage({ type: "config", config: c, version: 1 } as never);
    transport.onMessage({ type: "hello", version: "test", platform: "test", api: 1, access: "control", surveyBands: [], capabilities: ["service"] } as never);
    transport.onMessage({ type: "plugins", encoderFound, plugins: [{ id: "up", path: "", custom: false, problem: null, manifest: { id: "up", name: "Up", version: "1.0.0", description: "", api: 1, subscribe: [], audio_formats: ["m4a"] } }] } as never);
    const html = renderToString(<ConventionalPanel c={c} k={0} />);
    const denoise = html.slice(html.indexOf('<fieldset class="denoise">')).split("</fieldset>")[0];
    return { why: /No \.m4a is made: [^<]*/.exec(denoise)?.[0], off: (denoise.match(/<input[^>]*disabled=""/g) ?? []).length };
  };
  const wavOnly = (c: Config) => void (c.recording.archiveM4a = false);
  assert.deepEqual(editor(() => {}), { why: undefined, off: 0 });
  assert.deepEqual(editor(wavOnly, "ffmpeg", true), { why: undefined, off: 0 }, "a plugin takes it");
  assert.deepEqual(editor(wavOnly), { why: "No .m4a is made: Keep .m4a is off, and no plugin takes one", off: 0 }, "on: it can be switched off");
  const without = (c: Config) => (wavOnly(c), void delete c.conventional[0].channels[0].denoiseDb);
  assert.deepEqual(editor(without), { why: "No .m4a is made: Keep .m4a is off, and no plugin takes one", off: 1 }, "off: it can't be switched on");
  const offHere = (c: Config) => (wavOnly(c), void ((c.plugins as any).up.copies[0].systemsOff = [7]));
  assert.match(editor(offHere, "ffmpeg", true).why ?? "", /no plugin takes one/, "that plugin is off for this system");
  assert.match(editor(() => {}, null).why ?? "", /no encoder found/);
  assert.match(editor((c) => void (c.recording.m4a = { encoder: "none", bitrateKbps: 32 }), null).why ?? "", /encoding is off/);
  assert.match(editor((c) => void (c.conventional[0].recording = { dataOnly: true })).why ?? "", /Data only/);
});

test("Setup's channels: a stream's row shows its stream, a stereo choice and only analog modes; Add a stream on the desktop", () => {
  const c = defaultConfig();
  c.sources.push({ ...newStream("https://user:pw@feeds.example.com/live/123?key=x"), id: 2 });
  c.conventional.push(
    newConventional(c, {
      shortName: "feed",
      channels: [row(0, "fm", { talkgroup: 7, name: "Fire", stereo: "left", receiveOn: [2] }), row(154_430_000, "fm", { name: "Dispatch" })],
    }),
  );
  for (const m of [{ type: "config", config: c, version: 1 }, { type: "hello", version: "test", platform: "test", api: 1, access: "control", surveyBands: [], capabilities: ["service", "drivers"] }] as const) {
    transport.onMessage(m as never);
  }
  const html = renderToString(<ConventionalPanel c={c} k={0} />);
  const t = text(html);
  assert.match(t, /stream feeds\.example\.com\/live\/123/, "the stream where a frequency goes");
  assert.ok(!t.includes("pw") && !t.includes("key=x"), "never its login or query");
  assert.match(html, /aria-label="Stereo"[^>]*>.*<option value="left" selected="">Left<\/option>/s);
  const modes = html.slice(html.indexOf('aria-label="Mode"'), html.indexOf("</select>", html.indexOf('aria-label="Mode"')));
  assert.ok(modes.includes('value="fm"') && modes.includes('value="am"') && !modes.includes('value="p25"'), "a stream's row: FM or AM");
  assert.equal(html.match(/aria-label="Frequency, MHz"/g)?.length, 1, "the other row has its frequency");
  assert.match(t, /Add a stream/);
});
