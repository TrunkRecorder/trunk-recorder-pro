// Setup's source editors as rendered (react-dom/server): a HackRF's stages and a
// USRP's wire format. `npm test`.
import "./testEnv.ts";
import assert from "node:assert/strict";
import { test } from "node:test";
import { gainLine } from "./dash/Rf.tsx";
import { renderToString } from "react-dom/server";
import { defaultConfig, kindNeedsDriver, SOURCE_KINDS } from "./config.ts";
import { transport } from "./controller.ts";
import type { Config, EngineStatus, FoundRadio, FromRecorder } from "./protocol.ts";
import { SourceCard } from "./Setup.tsx";
import { dongle, driver, radio, radiosMessage } from "./testRadios.ts";

const text = (html: string) => html.replace(/<!-- -->/g, "").replace(/<[^>]+>/g, " ").replace(/&#x27;/g, "'").replace(/\s+/g, " ");

function setup(c: Config): void {
  const greeting: FromRecorder[] = [
    { type: "config", config: c, version: 1 },
    { type: "hello", version: "test", platform: "test", api: 1, access: "control", surveyBands: [], capabilities: ["service", "drivers"] },
    radiosMessage([radio("hackrf", "0000a1", { label: "HackRF One · SN 0000a1" })]),
  ];
  for (const m of greeting) transport.onMessage(m);
}

test("Setup: a HackRF's editor has its stages and bias-T, and needs no driver", () => {
  const c = defaultConfig();
  c.sources = [SOURCE_KINDS.hackrf.fresh()];
  setup(c);
  const html = renderToString(<SourceCard c={c} i={0} />);
  const page = text(html);
  assert.match(page, /LNA \(IF\) gain/);
  assert.match(page, /VGA \(baseband\) gain/);
  assert.match(page, /Amp .*\+14 dB; overloads near strong signals/);
  assert.match(page, /Bias-T/);
  assert.match(page, /HackRF One · SN 0000a1/, "the radio its driver found");
  assert.doesNotMatch(page, /brew install|apt install/, "nothing to install");
  // The LNA offers 0 to 40 in 8 dB steps, the VGA 0 to 62 in 2.
  const lna = html.match(/<select[^>]*aria-label="LNA \(IF\) gain"[^>]*>(.*?)<\/select>/)?.[1] ?? "";
  assert.deepEqual([...lna.matchAll(/value="(\d+)"/g)].map((m) => m[1]), ["0", "8", "16", "24", "32", "40"]);
  const vga = html.match(/<select[^>]*aria-label="VGA \(baseband\) gain"[^>]*>(.*?)<\/select>/)?.[1] ?? "";
  assert.equal([...vga.matchAll(/value="(\d+)"/g)].length, 32);
});

test("Setup: a driver that won't load says why in full, with the steps for the computer it runs on (#219)", () => {
  const c = defaultConfig();
  c.sources = [SOURCE_KINDS.bladerf.fresh()];
  setup(c);
  const why = "libbladeRF found but couldn't be loaded: LoadLibraryExW failed (os error 126) — a DLL it needs is missing";
  const radios = (platform: string) => {
    transport.onMessage({ type: "hello", version: "test", platform, api: 1, access: "control", surveyBands: [], capabilities: ["service", "drivers"] });
    transport.onMessage(radiosMessage([], { bladerf: driver({ available: false, detail: why }) }));
    return text(renderToString(<SourceCard c={c} i={0} />));
  };
  const win = radios("windows");
  assert.ok(win.includes(`bladeRF needs ${why}`), "the recorder's reason, shown outright");
  assert.match(win, /Windows Nuand's bladeRF installer Then Restart the app/);
  assert.doesNotMatch(win, /brew|sudo/, "not another computer's steps");
  // A computer it can't place: every way to install it.
  assert.match(radios("test"), /brew install libbladerf .* sudo apt install libbladerf2 .* Nuand's bladeRF installer/);
});

test("Setup: an Airspy's driver is built in — nothing to install, its radios listed (#225)", () => {
  const c = defaultConfig();
  c.sources = [SOURCE_KINDS.airspy.fresh()];
  setup(c);
  transport.onMessage(radiosMessage([radio("airspy", "735863DC2F650AE3", { label: "Airspy R2 735863DC2F650AE3" })]));
  const page = text(renderToString(<SourceCard c={c} i={0} />));
  assert.equal(SOURCE_KINDS.airspy.driver, undefined, "nothing to install");
  assert.ok(kindNeedsDriver("airspy"), "the desktop app's all the same");
  assert.match(page, /Airspy R2 735863DC2F650AE3/, "the radio its driver found");
  assert.doesNotMatch(page, /needs|brew install|apt install|airspy\.dll/, "nothing to install");
});

test("Setup: the browser build offers only the radios it opens (no driver, no HackRF)", () => {
  const c = defaultConfig();
  setup(c);
  const kinds = (html: string) => [...(html.match(/role="radiogroup"[^>]*kind"[^>]*>(.*?)<\/div>/)?.[1] ?? "").matchAll(/role="radio"[^>]*>([^<]+)</g)].map((m) => m[1]);
  assert.ok(kinds(renderToString(<SourceCard c={c} i={0} />)).includes("HackRF"), "the desktop app");
  transport.onMessage({ type: "hello", version: "test", platform: "test", api: 1, access: "control", surveyBands: [], capabilities: [] });
  assert.deepEqual(kinds(renderToString(<SourceCard c={c} i={0} />)), ["RTL-SDR", "Capture file"]);
});

test("Setup: a radio's coverage is drawn under its guard band, by the guard band shown", () => {
  const c = defaultConfig();
  c.sources = [{ ...SOURCE_KINDS.rtlsdr.fresh(), centerHz: 851_000_000, rateHz: 2_400_000, guardHz: 100_000 }];
  setup(c);
  const covers = (html: string) => html.match(/aria-label="(Covers [^"]*)"/)?.[1];
  const html = renderToString(<SourceCard c={c} i={0} />);
  assert.equal(covers(html), "Covers 849.900 to 852.100 MHz");
  assert.ok(html.indexOf('aria-label="Guard band at each edge, kHz"') < html.indexOf('aria-label="Covers'), "under the guard band field");
  c.sources[0].guardHz = 200_000;
  assert.equal(covers(renderToString(<SourceCard c={c} i={0} />)), "Covers 850.000 to 852.000 MHz");
});

test("Setup: a USRP's editor offers the wire format", () => {
  const c = defaultConfig();
  c.sources = [SOURCE_KINDS.usrp.fresh()];
  setup(c);
  const html = renderToString(<SourceCard c={c} i={0} />);
  const sel = html.match(/<select[^>]*aria-label="Wire format"[^>]*>(.*?)<\/select>/)?.[1] ?? "";
  assert.deepEqual([...sel.matchAll(/value="([^"]*)"/g)].map((m) => m[1]), ["", "sc16", "sc12", "sc8"]);
  assert.match(text(sel), /Auto — sc16, or sc12 for a B2xx on USB 2\.0 above 8 MSPS sc16 sc12 \(B2xx\) sc8/);
});

test("Setup: a bladeRF's editor offers oversampling and the wire format, each on its own", () => {
  const c = defaultConfig();
  c.sources = [SOURCE_KINDS.bladerf.fresh()];
  setup(c);
  const wire = (html: string) => {
    const sel = html.match(/<select[^>]*aria-label="Wire format"[^>]*>(.*?)<\/select>/)?.[1] ?? "";
    return [...sel.matchAll(/value="([^"]*)"/g)].map((m) => m[1]);
  };
  const plain = renderToString(<SourceCard c={c} i={0} />);
  assert.match(text(plain), /Oversample 6\.25–122\.88 MSPS, sc8 or sc12 samples \(bladeRF 2\.0\)/);
  assert.deepEqual(wire(plain), ["", "sc16", "sc12", "sc8"]);
  assert.doesNotMatch(plain, /aria-label="Filter bandwidth, MHz"[^>]*disabled/);
  c.sources[0] = { ...c.sources[0], oversample: true } as Config["sources"][number];
  const over = renderToString(<SourceCard c={c} i={0} />);
  assert.deepEqual(wire(over), ["", "sc12", "sc8"], "oversampling: no sc16");
  assert.match(text(over), /Auto — sc8/);
  assert.match(over, /<input[^>]*disabled[^>]*aria-label="Filter bandwidth, MHz"|aria-label="Filter bandwidth, MHz"[^>]*disabled/, "the bandwidth is oversampling's");
});

test("Setup's AutoTune: the ppm to set is measured against the radio's as running, so setting it twice doesn't move it twice", () => {
  const rtl = (serial: string, ppm: number) => ({ ...SOURCE_KINDS.rtlsdr.fresh(), id: serial === "200" ? 1 : 2, serial, ppm, autoTune: true }) as Config["sources"][number];
  const c = defaultConfig();
  c.sources = [rtl("200", 2), rtl("91", 0)];
  setup(c);
  // Recording: SN 200 measures +3.6 ppm against its 2, so −2 removes it; SN 91 nothing yet.
  const status = (settings: Config["sources"]) =>
    transport.onMessage({
      type: "status",
      status: { systems: [], recording: 0 } as unknown as EngineStatus,
      sources: settings.map((s, index) => ({ index, id: index + 1, label: `RTL-SDR SN ${"serial" in s ? s.serial : ""}`, centerHz: 851e6, rateHz: 2.4e6, rateMeasured: 2.4e6, dropped: 0, errors: 0, lastError: null, ended: false, settings: s, ...(index === 0 ? { errorPpm: 3.6, ppmApply: -2, tunePpm: 3.6 } : {}) })),
      load: 0,
      calls: [],
    });
  transport.onMessage({ type: "state", phase: "running", error: null, ended: false, restartNeeded: false });
  status(c.sources);
  assert.match(text(renderToString(<SourceCard c={c} i={0} />)), /Measured \+3\.60 ppm Corrected \+3\.60 ppm Set correction to -2 ppm/);
  // Set: the radio still runs at 2 and measures the same, and nothing more is offered — it applies at the next Start.
  const set = { ...c, sources: [rtl("200", -2), rtl("91", 0)] };
  let page = text(renderToString(<SourceCard c={set} i={0} />));
  assert.match(page, /Correction -2 ppm from next Start/);
  assert.doesNotMatch(page, /Set correction to/);
  // Sources moved in Setup since Start: each card shows its own radio's measurement, not the one at its place.
  const moved = { ...c, sources: [rtl("91", 0), rtl("200", 2)] };
  assert.doesNotMatch(text(renderToString(<SourceCard c={moved} i={0} />)), /Measured \+/);
  page = text(renderToString(<SourceCard c={moved} i={1} />));
  assert.match(page, /Set correction to -2 ppm/);
});

test("A radio's gain says what it's set to when that isn't what Setup asks", () => {
  const rtl = { type: "rtlsdr" as const, serial: "", centerHz: 851_000_000, rateHz: 2_400_000, gainDb: 34, agc: false, biasTee: false, ppm: 0, bufLen: 0, buffers: 0 };
  assert.equal(gainLine(rtl, "33.8 dB"), "34 dB · set to 33.8 dB");
  assert.equal(gainLine(rtl, null), "34 dB", "the same: said once");
});

test("Setup: a SpyServer's sample rates are the ones the server said, not a fixed list", () => {
  const c = defaultConfig();
  c.sources = [{ ...SOURCE_KINDS.spyserver.fresh(), address: "pi:5555", rateHz: 1_250_000 } as Config["sources"][number]];
  setup(c);
  assert.match(renderToString(<SourceCard c={c} i={0} />), /<option value="other">Other…<\/option>/, "until it has said, any rate can be typed");
  const radios = (more: { label: string } & Partial<FoundRadio>) => radiosMessage([{ kind: "spyserver", by: "address", id: "pi:5555", ...more }]);
  transport.onMessage(radios({ label: "Airspy R2 / Mini at pi:5555", caps: { model: "Airspy R2 / Mini", rates: [2_500_000, 1_250_000, 625_000], gains: [0, 1] } }));
  const html = renderToString(<SourceCard c={c} i={0} />);
  const opts = [...html.matchAll(/<option[^>]*value="(\d+)"[^>]*>[\d.]+(?:<!-- -->)? MSPS/g)].map((m) => Number(m[1]));
  assert.ok(opts.includes(625_000) && !opts.includes(10_000_000), `the server's rates: ${opts}`);
  assert.match(text(html), /2\.5 MSPS 1\.25 MSPS 0\.625 MSPS/, "three decimals, the zeros that mean nothing left off");
  assert.match(text(html), /This SpyServer Airspy R2 \/ Mini: 2\.5 or 1\.25 or 0\.625/);
  // One that can't be reached says so under its address.
  transport.onMessage(radios({ label: "pi:5555", error: "SpyServer pi:5555: can't connect" }));
  assert.match(text(renderToString(<SourceCard c={c} i={0} />)), /Not answering/);
});

test("Setup: an RTL-SDR on USB or through rtl_tcp: the dongle list for one, the server's address for the other", () => {
  const c = defaultConfig();
  c.sources = [SOURCE_KINDS.rtlsdr.fresh(), { ...SOURCE_KINDS.rtlsdr.fresh(), address: "pi.local" } as Config["sources"][number]];
  setup(c);
  const usb = text(renderToString(<SourceCard c={c} i={0} />));
  assert.match(usb, /Connection .* USB rtl_tcp Dongle/);
  assert.match(usb, /Dongle/);
  assert.doesNotMatch(usb, /Server address/);
  const net = renderToString(<SourceCard c={c} i={1} />);
  assert.match(text(net), /Server address/);
  assert.doesNotMatch(text(net), /Dongle|USB transfers/, "nothing of USB");
  assert.match(net, /value="pi.local"/);
  assert.match(text(net), /Bias-T/, "its bias-T, as on USB");
});

test("Setup: sources on First available each take a dongle of their own, and the hint says which (Config::takes: two don't both open the first)", () => {
  const c = defaultConfig();
  c.sources = [SOURCE_KINDS.rtlsdr.fresh(), SOURCE_KINDS.rtlsdr.fresh(), { ...SOURCE_KINDS.rtlsdr.fresh(), serial: "00000001" } as Config["sources"][number]];
  setup(c);
  transport.onMessage(radiosMessage([dongle("00000001"), dongle("00000002"), dongle("00000003")]));
  // Dongle 0 is Source 3's: Source 1 takes the next, 1, and Source 2 the one after, 2.
  assert.match(text(renderToString(<SourceCard c={c} i={0} />)), /Source 2 on First available takes Index 2: the first no other source names\./);
  assert.match(text(renderToString(<SourceCard c={c} i={2} />)), /Source 1 on First available takes Index 1; Source 2 on First available takes Index 2/);
  assert.doesNotMatch(text(renderToString(<SourceCard c={c} i={2} />)), /may be any of these/);
});

test("Setup: a dongle with no serial, or another's serial, is picked by its index; the list says why and what to run (forum: second dongle snaps back to First available)", () => {
  const c = defaultConfig();
  c.sources = [{ ...SOURCE_KINDS.rtlsdr.fresh(), serial: "00000001" } as Config["sources"][number], SOURCE_KINDS.rtlsdr.fresh()];
  setup(c);
  transport.onMessage(radiosMessage([dongle("00000001"), dongle("")]));
  const html = renderToString(<SourceCard c={c} i={1} />).replace(/<!-- -->/g, "");
  assert.match(html, /<option value="1">Index 1 · RTL2838UHIDIR \(by index\)<\/option>/);
  assert.match(text(html), /A dongle can only be picked by index: .* rtl_eeprom -d 0 -s 00000002 /);
  // Picked so, it stays picked (the forum's snap back).
  const byIndex = defaultConfig();
  byIndex.sources = [c.sources[0], { ...SOURCE_KINDS.rtlsdr.fresh(), deviceIndex: 1 } as Config["sources"][number]];
  assert.match(renderToString(<SourceCard c={byIndex} i={1} />).replace(/<!-- -->/g, ""), /<option value="1" selected="">Index 1 · RTL2838UHIDIR \(by index\)<\/option>/);
  transport.onMessage(radiosMessage([dongle("00000001"), dongle("00000001")]));
  const same = renderToString(<SourceCard c={c} i={1} />).replace(/<!-- -->/g, "");
  assert.equal(text(same).match(/SN 00000001 \(Source 1's\)/g)?.length, 2, "both, each its own option: Source 1, by that serial, may open either");
  // Source 1 itself, by the serial both share: kept, selected, as saved; not shown as First available.
  const shared = renderToString(<SourceCard c={c} i={0} />).replace(/<!-- -->/g, "");
  assert.match(shared, /<option value="kept" selected="">SN 00000001 \(2 dongles have it\)<\/option>/);
  assert.doesNotMatch(shared, /<option value="" selected="">/);
  assert.match(text(same), /2 dongles can only be picked by index/);
  transport.onMessage(radiosMessage([dongle("00000001"), dongle("00000002")]));
  const fine = text(renderToString(<SourceCard c={c} i={1} />));
  assert.doesNotMatch(fine, /can't be picked|rtl_eeprom/);
  assert.match(fine, /SN 00000001 \(Source 1's\)/, "the first source's, by its title");
  assert.match(fine, /Index 0 · RTL2838UHIDIR · SN 00000001 .*Index 1 · RTL2838UHIDIR · SN 00000002/, "each found dongle says its index, picked by serial or not");
  // A source by index (rtl=1 imported) whose dongle has a serial of its own: shown picked by its index, not blank.
  const fineByIndex = renderToString(<SourceCard c={byIndex} i={1} />).replace(/<!-- -->/g, "");
  assert.match(fineByIndex, /<option value="1" selected="">Index 1 · RTL2838UHIDIR · SN 00000002 \(by index\)<\/option>/);
  assert.doesNotMatch(fineByIndex, /not connected/);
  // A lone dongle with no serial: picked by its index, not "" (First available's value), so picking it stays picked.
  transport.onMessage(radiosMessage([dongle("")]));
  const lone = defaultConfig();
  lone.sources = [SOURCE_KINDS.rtlsdr.fresh()];
  assert.match(renderToString(<SourceCard c={lone} i={0} />).replace(/<!-- -->/g, ""), /<option value="0">Index 0 · RTL2838UHIDIR \(by index\)<\/option>/);

  // Every kind named by serial alike: two Airspys with one serial (clones), and Source 1 on the first found takes the first.
  const a = defaultConfig();
  a.sources = [{ ...SOURCE_KINDS.airspy.fresh(), serial: "" } as Config["sources"][number], { ...SOURCE_KINDS.airspy.fresh(), serial: "" } as Config["sources"][number]];
  setup(a);
  const airspy = radio("airspy", "735863dc2f650ae3", { label: "Airspy R2 · SN 735863DC2F650AE3" });
  transport.onMessage(radiosMessage([airspy, airspy]));
  const clones = text(renderToString(<SourceCard c={a} i={1} />));
  assert.equal(clones.match(/\(same serial as another\)/g)?.length, 2);
  assert.match(clones, /2 Airspys can't be picked: they report the same serial \(clones can\).* Source 1 on First available takes #1 listed: the first no other source names\./);
});

test("Setup: SoapyRemote servers announced on the network — their radios in the Device list without a search", () => {
  const c = defaultConfig();
  c.sources = [SOURCE_KINDS.soapy.fresh()];
  setup(c);
  const args = "driver=remote,remote=tcp://192.168.1.20:55132,remote:driver=airspy,remote:serial=a7,remote:prot=tcp";
  const soapy = {
    ...driver({ detail: "SoapySDR 0.8.1" }),
    modules: [{ name: "remote", path: "/opt/homebrew/lib/SoapySDR/modules0.8/libremoteSupport.so", version: "0.5.2", drivers: ["remote"], error: "" }],
    searchPaths: [],
    servers: [
      { host: "radiopi.local", server: "192.168.1.20:55132", radios: 1 },
      { host: "shack.local", server: "192.168.1.21:55132", error: "SoapyRemote's client module isn't installed here" },
      { host: "roof.local", server: "192.168.1.22:55132" },
    ],
  };
  transport.onMessage(radiosMessage([{ kind: "soapy", by: "args", id: args, label: "AirSpy One [a7] on 192.168.1.20:55132", driver: "remote" }], { soapy }));
  const html = renderToString(<SourceCard c={c} i={0} />);
  assert.ok(html.includes(`value="${args}"`), "offered with the arguments that open it");
  assert.match(text(html), /AirSpy One \[a7\] on 192\.168\.1\.20:55132/);
  assert.match(text(html), /SoapyRemote .*radiopi\.local 1 radio .*shack\.local not listed .*client module isn't installed here .*roof\.local in use/);
});

test("Setup: a radio in use says so in its picker, as a fact with its age, not a lock: taken by another program, or open in a source here; a dongle isn't busy for being listed", () => {
  const now = Date.now() / 1000;
  const c = defaultConfig();
  c.sources = [{ ...SOURCE_KINDS.airspy.fresh(), id: 1 } as Config["sources"][number], { ...SOURCE_KINDS.rtlsdr.fresh(), id: 2 } as Config["sources"][number]];
  setup(c);
  transport.onMessage(
    radiosMessage([
      radio("airspy", "A1", { label: "Airspy R2 · SN A1", taken: { at: now - 300, why: "Airspy A1 is busy" } }),
      radio("airspy", "A2", { label: "Airspy Mini · SN A2", openBy: 1 }),
      dongle("00000001"),
    ]),
  );
  const html = renderToString(<SourceCard c={c} i={0} />).replace(/<!-- -->/g, "");
  assert.match(text(html), /Airspy R2 · SN A1 · in use by another program, as of 5 m ago/, "taken: said, with how long ago it was learned");
  assert.match(html, /<option value="A1">Airspy R2 · SN A1/, "and still pickable: the program may have let go since");
  assert.match(text(html), /Airspy Mini · SN A2 · open in Source 1/, "open in a source of this recorder's");
  const rtl = text(renderToString(<SourceCard c={c} i={1} />));
  assert.match(rtl, /Index 0 · RTL2838UHIDIR · SN 00000001/);
  assert.doesNotMatch(rtl, /in use|busy|open in/, "a dongle listed is not busy for being listed");
});
