import { RadioReferenceAdd, RadioReferenceConventional, RadioReferenceTrunked } from "./RadioReference.tsx";
import { Fragment, useEffect, useId, useMemo, useRef, useState } from "react";
import { INDEX_USES } from "./storeIndexes.ts";
import { range, rangeText, within, type Limited } from "./limits.ts";
import { NeighbourNames } from "./SiteNames.tsx";
import { takeSiteNames } from "./siteNames.ts";
import { Clip, Fig, Figs, Info, shorten, SystemDot, SystemTag } from "./charts.tsx";
import {
  activeSites,
  activeSystems,
  BANDWIDTH_PRESETS,
  defaultBandwidthKhz,
  channelsToCsv,
  defaultTalkgroups,
  defaultLog,
  enabledChannels,
  formatFromPath,
  formatMhz,
  mhzCell,
  newConventional,
  newDongle,
  nextTalkgroup,
  parseChannelCsv,
  parseFreqList,
  newSiteName,
  newSystem,
  reaches,
  resolvedCenters,
  autoTuneOn,
  sameOnTheAir,
  siteActive,
  siteNameOf,
  receiverOf,
  sourceNames,
  newStream,
  numberSource,
  systemColor,
  usableHalfWidth,
  siteLockFields,
  siteAddress,
  SYSTEM_KINDS,
  systemType,
  pickable,
  needsDriver,
  kindDesktopOnly,
  hasBiasT,
  airspyGains,
  radioInUse,
  radiosOf,
  sourceCaps,
  pickedBySerial,
  type RadioPick,
  type SerialKind,
  sourceInputs,
  foundRadio,
  highestRate,
  radioName,
  rateFor,
  rateOk,
  sourceRates,
  ratesText,
  SOURCE_KINDS,
  sourceTitle,
  type Advice,
  type Heard,
  deviceId,
  nameDongle,
} from "./config.ts";
import {
  can,
  currentView,
  dismissTodo,
  applyHeld,
  dropHeld,
  mayEdit,
  start,
  downloadText,
  findRadios,
  forgetNames,
  moveNames,
  renameSystem,
  newSiteOf,
  openGuide,
  listRadios,
  setChannelFile,
  setNotice,
  setSetupTab,
  setView,
  unlockKeys,
  updateConfig,
  useApp,
  useSelect,
  web,
  type SetupTab,
  isRecording,
} from "./controller.ts";
import { chanKey, convKey, takeOut, heldIn, placeOf, siteKey, srcKey, sysKey } from "./cards.ts";
import { setChannelMode, setRtlLink, setSourceKind } from "./setAside.ts";
import { M4aSettings, PluginSetupPanel, SystemCallPath, useM4aPlugins } from "./Plugins.tsx";
import { joinPluginSettings, renameSystemRefs } from "./pluginSettings.ts";
import { TalkgroupPicker } from "./TalkgroupPick.tsx";
import { IconWindow, InterfaceSetupPanel } from "./Interfaces.tsx";
import { SignalTaps } from "./Taps.tsx";
import { SystemSignals } from "./Signals.tsx";
import { IconDongle, IconDatabase, IconFolder, IconLock, IconPuzzle, IconTower } from "./Onboarding.tsx";
import type { AirspyGainMode, Channel, CodecName, Config, Conventional, Demod, FccLicenses, FoundRadio, HeardCode, LockableKeys, LogSettings, Recording, RecordingOverride, RecordingRules, SampleFormat, Site, SiteIdentity, SoapyServer, SoapyState, Source, Stereo, StorageSettings, StoreSetting, System, VocoderName, WireFormat } from "./protocol.ts";
import { DEFAULT_FORMAT, FilenameEditor } from "./FilenameEditor.tsx";
import { GuardBand } from "./Rolloff.tsx";
import { FoundPanel } from "./Found.tsx";
import { MoveChannels } from "./ChannelsTo.tsx";
import { SurveyPanel } from "./Survey.tsx";
import { SetupSearch } from "./SetupSearch.tsx";
import { FccTable, IdentifyFcc } from "./Identify.tsx";
import { ShareSystem } from "./ShareSystem.tsx";
import { findOnAir, newFound, siteFrequencies, snapshot, type SystemRef } from "./controller.ts";
import { lookForSystem } from "./lookFor.ts";
import { addCard, Card, ExpandAll, Fold, Group, MenuButton, Section, setCardOpen, Switch } from "./SetupLayout.tsx";
import { TalkgroupsField, UnitNamesField } from "./TalkgroupsField.tsx";
import { NameFields, ranked, Suggestions, TALKGROUP_NAME_FIELDS, type NameFieldDef } from "./NameFields.tsx";
import { ManageData, RemoveSystem } from "./DataTools.tsx";
import { confirmed } from "./asking.ts";
import { FolderCheck } from "./FolderCheck.tsx";
import { AccessSection } from "./Access.tsx";
import { BiasT, CopyButton, DraftInput, Field, FileInput, NumberInput, ReleaseSlider, SliderNumber, TextInput, Toggle } from "./inputs.tsx";
import { asTyped, cleanShortName, lcnTable, mhz, mhzList, msps } from "./fieldText.ts";
import { SourceSuggestion, SourcesAdvice, useHeard, useSourceAdvice } from "./sourceAdvice.tsx";
import { ScrollRow, scrollBehavior, TableWrap } from "./scrollRow.tsx";
import { codecTarget, openTodos, waiting, type Waiting } from "./todo.ts";
import { problemsOf } from "./dash/data.ts";
import { allModes, modeInfo } from "./modes.ts";
import { editedNow, nameSite } from "./origins.ts";
import { folderProblem, parseAccess, sameAccess, sameChannel, systemLacks, toneLabel, type AccessParts, type ToneLabel } from "./rules.ts";
import { PrivacyCode, ToneName } from "./ToneName.tsx";
import { dateAt } from "./fmt.ts";

/** A slider's step for a range: tenths for a short one, whole numbers, half minutes for a long one. */
const stepFor = (min: number, max: number) => (max - min <= 10 ? 0.1 : max - min <= 300 ? 1 : max - min <= 1200 ? 10 : 30);

/** A ranged setting (limits.ts `at`): a slider across its range and its box ([`SliderNumber`]). */
function LimitSlider(props: { at: Limited; label: string; value: number | undefined; fallback?: number; placeholder?: string; disabled?: boolean; onChange: (v: number | undefined) => void }) {
  const [min, max] = range(props.at);
  return <SliderNumber min={min} max={max} step={stepFor(min, max)} label={props.label} value={props.value} fallback={props.fallback} placeholder={props.placeholder} disabled={props.disabled} onChange={props.onChange} />;
}

/** The ends of a kind of radio's gain in dB, as the recorder's table has them (SOURCE_KINDS), for its slider; and in words. */
function gainEnds(kind: "rtlsdr" | "usrp" | "bladerf"): { min: number; max: number } {
  const [min, max] = SOURCE_KINDS[kind].gainDb!;
  return { min, max };
}
function gainText(kind: "rtlsdr" | "usrp" | "bladerf"): string {
  const { min, max } = gainEnds(kind);
  return min < 0 ? `−${-min} to ${max}` : `${min}–${max}`;
}

/** What an import left to do at a setup field (see todo.ts), or undefined. */
function useNeed(): (target: string) => string | undefined {
  const todos = openTodos(useApp());
  return (target) => todos.find((t) => t.target === target)?.text;
}

/** How many of an import's to-dos are at these fields (`<kind>-<name>`). */
function useTodosAt(kinds: string[], name: string): number {
  return openTodos(useApp()).filter((t) => kinds.some((k) => t.target === `${k}-${name}`)).length;
}

/** The setup tab a to-do's field is on. */
function tabOf(target: string): SetupTab {
  if (target.startsWith("plugin")) return "plugins";
  if (target.startsWith("src-")) return "radios";
  if (target.startsWith("access-")) return "access";
  return "systems";
}

/** Show a setup field (`need-<target>`): switch to its page and tab, scroll to it and flash it
 * (and with `focus`, ready to type in: it, or the first field in it). */
export function showTodo(target: string, tries = 0, focus = false): void {
  // (Its tab isn't being drawn: left alone, rather than gone back to for good.)
  if (tries > 40) return;
  if (currentView() !== "setup") {
    setView("setup");
    return void setTimeout(() => showTodo(target, tries + 1, focus), 60);
  }
  if (currentTab() !== tabOf(target) || (tabOf(target) === "plugins" && currentHalf() !== "settings")) {
    setSetupTab(tabOf(target), "settings");
    return void setTimeout(() => showTodo(target, tries + 1, focus), 60);
  }
  const el = document.getElementById(`need-${target}`);
  // Not drawn yet (a plugin just installed, say): a moment more.
  if (!el && tries < 30) return void setTimeout(() => showTodo(target, tries + 1, focus), 100);
  // In a folded card (a site's, in its system's): open them, then look again.
  const folded: HTMLElement[] = [];
  for (let card = el?.closest<HTMLElement>("[data-card]"); card; card = card.parentElement?.closest<HTMLElement>("[data-card]")) if (card.dataset.collapsed) folded.push(card);
  if (folded.length) {
    for (const card of folded) setCardOpen(card.dataset.card!, true);
    return void setTimeout(() => showTodo(target, tries + 1, focus), 60);
  }
  if (el instanceof HTMLDetailsElement) el.open = true;
  // (Or in a folded section of one: a site's plugin settings, say.)
  for (let d = el?.parentElement?.closest("details"); d; d = d.parentElement?.closest("details")) d.open = true;
  if (focus) (el?.matches("input, select, textarea") ? el : el?.querySelector<HTMLElement>("input, select, textarea"))?.focus({ preventScroll: true });
  // (A card from its top: it may be taller than the page.)
  el?.scrollIntoView({ behavior: scrollBehavior(), block: el.dataset.card ? "start" : "center" });
  el?.classList.remove("flash");
  void el?.offsetWidth;
  el?.classList.add("flash");
}

/** Go to where `w` is: its setup field, its plugin's page, or (nowhere of its own) the list. */
export function showWaiting(w: Waiting): void {
  if (w.page) return setView("plugin", w.page);
  if (w.target) return showTodo(w.target);
  if (currentView() !== "setup") {
    setView("setup");
    return void setTimeout(() => showWaiting(w), 60);
  }
  document.getElementById("waiting")?.scrollIntoView({ behavior: scrollBehavior(), block: "start" });
}

/** What's waiting on you (todo.ts `waiting`): each with where it is, and what to do about it here. */
function WaitingPanel() {
  const all = waiting(useApp());
  if (!all.length) return null;
  const held = all.filter((w) => w.held);
  return (
    <section className="panel todo-panel" id="waiting">
      <header className="panel-head">
        <h2>To do</h2>
        <Fig v={all.length} u="left" level="warn" />
        {held.length > 1 && (
          <button className="btn primary small" onClick={() => applyHeld()} title="One save: each plugin restarts once">
            Apply all
          </button>
        )}
      </header>
      <ul className="todo-list">
        {all.map((w, k) => (
          <li key={k}>
            <span className="todo-mark" aria-hidden="true" />
            <div className="todo-text">
              <b>{w.title}</b>
              <span className="muted small">{w.text}</span>
            </div>
            <div className="row">
              {(w.target || w.page) && (
                <button className="btn small" onClick={() => showWaiting(w)}>
                  {w.page ? "Open page" : w.target!.startsWith("plugin") ? "Open Plugins" : "Show"}
                </button>
              )}
              {w.held && (
                <>
                  <button className="btn primary small" onClick={() => applyHeld([w.held!])}>
                    Apply
                  </button>
                  <button className="btn ghost small" onClick={() => dropHeld(w.held!)}>
                    Discard
                  </button>
                </>
              )}
              {w.restart && (
                <button className="btn primary small" onClick={start} title="Stop and start again, with the settings as they are now">
                  Restart
                </button>
              )}
              {w.todo && (
                <button className="btn ghost small" onClick={() => dismissTodo(w.todo!)}>
                  Dismiss
                </button>
              )}
            </div>
          </li>
        ))}
      </ul>
    </section>
  );
}

/**
 * Floating over every page while anything is waiting (`waiting`): how many, Show (each in
 * turn: its tab, its card opened, scrolled to), and Apply all for held plugin changes.
 */
export function WaitingPill() {
  const all = waiting(useApp());
  const next = useRef(0);
  if (!all.length || !mayEdit()) return null;
  const held = all.filter((w) => w.held).length;
  const show = () => {
    showWaiting(all[next.current % all.length]);
    next.current++;
  };
  return (
    <div className="waiting-pill" role="status" aria-live="polite">
      <span>
        <b>{all.length}</b> to do
      </span>
      <button type="button" className="btn ghost small" onClick={show} title={all.length > 1 ? "Each in turn" : undefined}>
        Show
      </button>
      {held > 0 && (
        <button type="button" className="btn primary small" onClick={() => applyHeld()} title="One save: each plugin restarts once">
          {held === 1 ? "Apply" : "Apply all"}
        </button>
      )}
    </div>
  );
}

/** A key container waiting for its password, or unlocked. */
function KeyContainer(props: { k: LockableKeys }) {
  const { k } = props;
  const [password, setPassword] = useState("");
  const state = <span className={`chip ${k.unlocked ? "ok" : "warn"}`}>{k.unlocked ? "Unlocked" : "Locked"}</span>;
  return (
    <section className="set-card">
      <Group title={k.name} hint={`For ${k.systems.join(", ")}`} actions={state} cols={1}>
        {k.unlocked ? (
          <div className="row">
            <span className="muted small">Until locked or the app quits</span>
            <button className="btn" onClick={() => unlockKeys(k.name, null)}>
              Lock
            </button>
          </div>
        ) : (
          <form
            className="row"
            onSubmit={(e) => {
              e.preventDefault();
              if (!password) return;
              unlockKeys(k.name, password);
              setPassword("");
            }}
          >
            <Field label="Password">
              <input type="password" autoComplete="off" value={password} onChange={(e) => setPassword(e.target.value)} />
            </Field>
            <button className="btn primary" type="submit" disabled={!password}>
              Unlock
            </button>
          </form>
        )}
      </Group>
    </section>
  );
}

/** A conventional channel's modes, as the mode menus list them. */
/** The modes a row may have; a stream's: the analog ones (its audio is demodulated already). */
const modeOptions = (stream = false) =>
  allModes().filter((m) => !stream || m.analog).map((m) => (
    <option key={m.mode} value={m.mode}>
      {m.label}
    </option>
  ));

/** A row's access fields set to `p` (absent when empty). */
function setAccess(x: Channel, p: AccessParts) {
  if (p.code) x.code = p.code;
  else delete x.code;
  if (p.slot !== undefined) x.slot = p.slot;
  else delete x.slot;
  if (p.matchTalkgroup !== undefined) x.matchTalkgroup = p.matchTalkgroup;
  else delete x.matchTalkgroup;
}

/**
 * What a row records: its code (CTCSS / DCS, NAC, colour code, RAN; kept as
 * typed, tidied when left — a pasted `CC1 TS2 TG201` fills the slot and
 * talkgroup too), DMR's slot, and a digital mode's talkgroup.
 */
function AccessInput(props: { ch: Channel; disabled?: boolean; onChange: (p: AccessParts) => void }) {
  const { ch } = props;
  const code = ch.code ?? "";
  const parsed = parseAccess(ch.mode, code);
  const error = "error" in parsed ? parsed.error : null;
  const now: AccessParts = { code, slot: ch.slot, matchTalkgroup: ch.matchTalkgroup };
  const tidy = () => {
    if ("error" in parsed) return;
    const p = { code: parsed.code, slot: parsed.slot ?? ch.slot, matchTalkgroup: parsed.matchTalkgroup ?? ch.matchTalkgroup };
    if (p.code !== code || p.slot !== ch.slot || p.matchTalkgroup !== ch.matchTalkgroup) props.onChange(p);
  };
  return (
    <span className="access-input">
      <DraftInput
        className={`mono narrow${error ? " invalid" : ""}`}
        disabled={props.disabled}
        value={code}
        codec={asTyped}
        placeholder={modeInfo(ch.mode).code.placeholder}
        readOnly={!modeInfo(ch.mode).takesCode && !code}
        aria-label="Code"
        aria-invalid={!!error}
        title={error ?? modeInfo(ch.mode).code.title}
        onChange={(c) => props.onChange({ ...now, code: c })}
        onBlur={tidy}
      />
      {modeInfo(ch.mode).slotted && (
        <select
          value={ch.slot ?? ""}
          disabled={props.disabled}
          aria-label="Slot"
          title="The slot it records"
          onChange={(e) => props.onChange({ ...now, slot: e.target.value ? Number(e.target.value) : undefined })}
        >
          <option value="">either slot</option>
          <option value="1">slot 1</option>
          <option value="2">slot 2</option>
        </select>
      )}
      {modeInfo(ch.mode).matchesTalkgroup && (
        <NumberInput
          narrow
          disabled={props.disabled}
          value={ch.matchTalkgroup}
          placeholder="any TG"
          label="Match TG: only transmissions naming this talkgroup"
          onChange={(v) => props.onChange({ ...now, matchTalkgroup: v === undefined || v <= 0 ? undefined : Math.round(v) })}
        />
      )}
    </span>
  );
}

/** The CSV help's example: the cases a channel list meets. */
const CSV_EXAMPLE = `TG Number,Frequency,Code,Slot,Match TG,Mode,Alpha Tag,Category
1001,154.4300,,,,fm,County Fire Dispatch,Fire
,154.3250,D223N,,,fm,County A Fire,Fire
,154.3250,151.4,,,fm,County B Fire,Fire
46012,460.1250,,,,p25,Townville PD,Police
45351,453.5000,293,,1,p25,Townville PW,Public Works
,453.5000,293,,,p25,Townville (other),Public Works
9001,451.5000,1,1,1,dmr,Dispatch,Business
,119.1000,,,,am,Tower,Airport`;

/** Column, what it holds, what empty means. */
const CSV_COLUMNS: [string, React.ReactNode, string][] = [
  ["Frequency", <>MHz with a decimal point (<code>154.4300</code>), else Hz. Required.</>, "row skipped"],
  ["Mode", <><code>fm</code>, <code>am</code>, <code>p25</code>, <code>dmr</code>, <code>nxdn48</code>, <code>nxdn96</code></>, "fm, or what Code says (a NAC p25, CC dmr, RAN nxdn48)"],
  ["Code", <>The code it records: a tone <code>151.4</code> or DCS <code>D023N</code> (fm), a NAC <code>293</code> (p25), a colour code <code>1</code> (dmr), a RAN <code>5</code> (nxdn)</>, "any"],
  ["Slot", <>dmr: <code>1</code> or <code>2</code></>, "either"],
  ["Match TG", <>p25, dmr, nxdn: only transmissions naming this talkgroup</>, "any"],
  ["TG Number", <>The number its calls are filed under (the archive folder, OpenMHz, the Listen page)</>, "p25 / dmr / nxdn: the air's; else the frequency in kHz (more rows on it: 1543251, 1543252 …)"],
  ["Alpha Tag", "Its name", "the talkgroup file's, by TG"],
  ["Description, Tag, Category", "As in a talkgroup file", "—"],
  ["Squelch dB", `Open threshold, dB above the noise floor, ${rangeText("Channel.squelchDb")}`, "the system's"],
  ["Bandwidth kHz", `fm and am: the channel filter's width, ${rangeText("Channel.bandwidthKhz")}`, "the mode's"],
  ["Enable", <><code>false</code>, <code>no</code>, <code>0</code> or <code>off</code> keeps the row without recording it</>, "on"],
  ["AutoTune", <>p25, dmr, nxdn: <code>true</code> lets its calls correct the source's frequency error (a repeater output to trust)</>, "off"],
  ["Denoise dB", `fm, am and auto: how far steady noise is reduced in the .m4a files, a whole number ${rangeText("Channel.denoiseDb")}; 0 = off`, "the system's"],
];

type MatchKind = "tone" | "code" | "slot" | "tg" | "any";
const KIND_TITLE: Record<MatchKind, string> = {
  tone: "CTCSS tone or DCS code (FM)",
  code: "NAC (P25), colour code (DMR) or RAN (NXDN)",
  slot: "DMR slot",
  tg: "Talkgroup the air names (P25, DMR, NXDN)",
  any: "No code: what no other row on the frequency takes",
};

/** What a row records, as chips: each code it gives, coloured by kind; none: everything (else). */
function matchChips(ch: Channel, shared: boolean): { kind: MatchKind; text: string; bad?: string; privacy?: ToneLabel["privacy"] }[] {
  const code = ch.code ?? "";
  const parsed = parseAccess(ch.mode, code);
  const bad = "error" in parsed ? parsed.error : undefined;
  const out: { kind: MatchKind; text: string; bad?: string; privacy?: ToneLabel["privacy"] }[] = [];
  if (code) {
    const named = modeInfo(ch.mode).chip(code);
    // (What doesn't read is shown as typed.) A tone on FRS/GMRS: its privacy code too.
    const privacy = ch.mode === "fm" && !bad ? toneLabel(code, ch.freqHz).privacy : null;
    out.push({ kind: ch.mode === "fm" ? "tone" : "code", text: bad ? code : named, bad, privacy });
  }
  if (ch.slot !== undefined) out.push({ kind: "slot", text: `slot ${ch.slot}` });
  if (ch.matchTalkgroup !== undefined) out.push({ kind: "tg", text: `TG ${ch.matchTalkgroup}` });
  if (!out.length) out.push({ kind: "any", text: shared ? "everything else" : "everything" });
  return out;
}

/** A row at a glance: the chips of what it records. Clicking opens the row's editor. */
function MatchLine(props: { ch: Channel; shared: boolean; open: boolean; onToggle: () => void }) {
  const { ch } = props;
  const chips = matchChips(ch, props.shared);
  return (
    <button
      type="button"
      className={`match-line${props.open ? " open" : ""}`}
      aria-expanded={props.open}
      title={!modeInfo(ch.mode).takesCode ? `${modeInfo(ch.mode).name} has no codes: every transmission. Click to edit the row` : "What this row records — click to edit the row"}
      onClick={props.onToggle}
    >
      {chips.map((c, k) => (
        <span key={k} className={`match-chip k-${c.kind}${c.bad ? " bad" : ""}`} title={c.bad ?? KIND_TITLE[c.kind]}>
          {c.text}
          {c.privacy && <PrivacyCode p={c.privacy} />}
        </span>
      ))}
    </button>
  );
}

/** The kinds of chip a system's rows can have, for the legend. */
function MatchLegend(props: { modes: Set<Channel["mode"]> }) {
  const m = props.modes;
  const dig = [...m].some((x) => modeInfo(x).matchesTalkgroup);
  const kinds: [MatchKind, string][] = [
    ...(m.has("fm") ? [["tone", "tone / DCS"] as [MatchKind, string]] : []),
    ...(dig ? [["code", [m.has("p25") && "NAC", m.has("dmr") && "colour code", (m.has("nxdn48") || m.has("nxdn96")) && "RAN"].filter(Boolean).join(" / ")] as [MatchKind, string]] : []),
    ...(m.has("dmr") ? [["slot", "slot"] as [MatchKind, string]] : []),
    ...(dig ? [["tg", "talkgroup"] as [MatchKind, string]] : []),
    ["any", "everything else"],
  ];
  return (
    <div className="match-legend small">
      <span className="muted">Records</span>
      {kinds.map(([k, label]) => (
        <span key={k} className={`match-chip k-${k}`} title={KIND_TITLE[k]}>
          {label}
        </span>
      ))}
      <Info>
        The most specific row that fits takes a transmission. Calls are filed under the row's TG Number{dig ? " (empty: the talkgroup the air names, kept in the call's JSON as talkgroup_ota either way)" : ""}.{" "}
        <b>Edit</b> opens a row's codes and its description, tag and category.
      </Info>
    </div>
  );
}

/** A row's names beside its alpha tag (the table's Name), as a talkgroup file has them. */
type NameField = "description" | "tag" | "group";
/** A row's names beside its name: a talkgroup's (its Category is the row's `group`). */
const NAME_FIELDS: NameFieldDef<NameField>[] = TALKGROUP_NAME_FIELDS.filter((f) => f.key !== "alphaTag").map((f) => ({ ...f, key: f.key === "category" ? "group" : (f.key as NameField) }));

/** The Tag and Category values a conventional system uses already (its rows', its talkgroups'), most used first: offered as each row's are typed. */
function useNameSuggestions(conv: Conventional): { tag: string[]; group: string[] } {
  const file = useApp().talkgroups[conv.shortName];
  return useMemo(() => {
    return {
      tag: ranked([...conv.channels.map((c) => c.tag ?? ""), ...(file ?? []).map((t) => t.tag)]),
      group: ranked([...conv.channels.map((c) => c.group ?? ""), ...(file ?? []).map((t) => t.category)]),
    };
  }, [conv.channels, file]);
}

/** Whether a row's calls may be denoised: analog ones, where .m4a files are made (not in the browser). */
const denoises = (ch: Channel) => can("service") && modeInfo(ch.mode).analogReceiver;

/** "12 dB", or "off". */
const denoiseText = (db: number) => (db ? `${db} dB` : "off");

/** A row's own noise reduction (0: none), over its system's (`systemDb`, Recording's denoiseDb): left empty, it's the system's. */
export function DenoiseField(props: { ch: Channel; systemDb: number; disabled: boolean; onChange: (db: number | undefined) => void }) {
  const own = props.ch.denoiseDb;
  return (
    <fieldset className="denoise">
      <legend>
        Denoise
        <Info>
          Takes steady hiss out of this channel's .m4a files, including those plugins upload. The .wav and Listen live stay as received. dB: the most it's reduced by, {rangeText("Channel.denoiseDb")}; 0 = off on this channel. Empty: as the system's Recording.
        </Info>
      </legend>
      <LimitSlider
        at="Channel.denoiseDb"
        label="Denoise, dB"
        disabled={props.disabled}
        value={own}
        fallback={props.systemDb}
        placeholder={String(props.systemDb)}
        onChange={(v) => props.onChange(v === undefined ? undefined : within("Channel.denoiseDb", Math.round(v)))}
      />
      <span className="field-hint">{own === undefined ? `As Recording: ${denoiseText(props.systemDb)}` : `Recording: ${denoiseText(props.systemDb)}`}</span>
    </fieldset>
  );
}

/**
 * Under a row: what the table has no room for, each labelled. What it
 * records (its code, DMR's slot, a digital mode's talkgroup) and the names
 * its calls carry beside the alpha tag: description, tag and category, as
 * in a talkgroup file (the call JSON's talkgroup_description,
 * talkgroup_group_tag and talkgroup_group; uploads send them on).
 */
function RowEditor(props: {
  ch: Channel;
  disabled: boolean;
  /** The datalists offering the system's tags and categories. */
  lists: Record<"tag" | "group", string>;
  onAccess: (p: AccessParts) => void;
  onName: (field: NameField, value: string) => void;
  onAutoTune: (on: boolean) => void;
  onDenoise: (db: number | undefined) => void;
  /** The system's noise reduction (Recording's denoiseDb), dB; 0: none. */
  denoiseDb: number;
  onMove: () => void;
  onDone: () => void;
  /** Columns the table has beside the first. */
  span: number;
}) {
  const { ch } = props;
  return (
    <tr className="rule-edit">
      <td />
      <td colSpan={props.span}>
        <div className="row-editor">
          <fieldset>
            <legend>
              Records
              <Info>
                {modeInfo(ch.mode).code.title}
                {modeInfo(ch.mode).slotted && " Slot: either, or one."}
                {modeInfo(ch.mode).matchesTalkgroup && " Match TG: only transmissions naming this talkgroup (empty: any). Give the row a TG Number to file them under another; the air's stays in the call's JSON as talkgroup_ota."}
              </Info>
            </legend>
            {!modeInfo(ch.mode).takesCode ? <span className="muted small">Everything ({modeInfo(ch.mode).name} has no codes)</span> : <AccessInput ch={ch} disabled={props.disabled} onChange={props.onAccess} />}
          </fieldset>
          <fieldset>
            <legend>
              Names
              <Info>Go with every call the row takes, as a talkgroup file's do. Empty: the talkgroup file's for its TG Number, if the row has no names at all.</Info>
            </legend>
            <NameFields fields={NAME_FIELDS} value={(f) => ch[f] ?? ""} lists={props.lists} disabled={props.disabled} onChange={props.onName} />
          </fieldset>
          {modeInfo(ch.mode).matchesTalkgroup && (
            <fieldset>
              <legend>
                AutoTune
                <Info>
                  Its calls' carrier offsets correct the source's frequency error, when the source has AutoTune on and no control channel. For a repeater output, whose
                  base station holds its frequency; leave it off for simplex or talkaround, where each radio is off by its own amount.
                </Info>
              </legend>
              <label className="toggle">
                <input type="checkbox" checked={!!ch.autoTune} disabled={props.disabled} onChange={(e) => props.onAutoTune(e.target.checked)} />
                <span className="small">Tune the source</span>
              </label>
            </fieldset>
          )}
          {denoises(ch) && <DenoiseField ch={ch} systemDb={props.denoiseDb} disabled={props.disabled} onChange={props.onDenoise} />}
          {!props.disabled && (
            <button className="btn ghost small" title="To another conventional system, or a new one" onClick={props.onMove}>
              Move…
            </button>
          )}
          <button className="btn small" onClick={props.onDone}>
            Done
          </button>
        </div>
      </td>
    </tr>
  );
}

const SHOWN_CODES = 8;

/**
 * Under a frequency's rows: the codes it has carried (tones, NACs, colour
 * codes), most heard first, each with an Add that makes a row for it — the
 * way to find a frequency's codes without knowing them.
 */
function HeardRow(props: { rows: Channel[]; heard: HeardCode[]; linked: boolean; onAdd: (p: AccessParts) => void; span: number }) {
  const mode = props.rows[0].mode;
  // Only what this mode's Tone can say (NXDN's RAN 0 is any: "RAN 0 TG 201" is "TG 201").
  const nxdn = mode === "nxdn48" || mode === "nxdn96";
  const codes = props.heard.flatMap((h) => {
    const p = parseAccess(mode, h.code);
    return "error" in p || (nxdn && /^RAN 0\b/.test(h.code) && !p.matchTalkgroup) ? [] : [{ ...h, parts: p }];
  });
  if (!codes.length) return null;
  // Already recorded by a row of its own (not just by the catch-all).
  const listed = (p: AccessParts) => props.rows.some((r) => sameAccess(mode, { code: r.code ?? "", slot: r.slot, matchTalkgroup: r.matchTalkgroup }, p));
  const label = (code: string) => (!code ? modeInfo(mode).none : mode === "fm" ? modeInfo(mode).chip(code) : code);
  const shown = codes.slice(0, SHOWN_CODES);
  return (
    <tr className="heard-row">
      <td />
      <td colSpan={props.span}>
        <span className="muted small">Heard:</span>
        {shown.map((h) => (
          <span key={h.code} className="heard-code" title={`Last heard ${dateAt(h.lastMs / 1000, true, true)}`}>
            <span className="mono">{mode === "fm" && h.code ? <ToneName code={h.code} freqHz={props.rows[0].freqHz} /> : label(h.code)}</span>
            {h.calls > 0 && <Fig v={h.calls} u={h.calls === 1 ? "call" : "calls"} />}
            {h.skipped > 0 && <Fig v={h.skipped} u="not recorded" level="warn" />}
            {listed(h.parts) ? (
              <span className="muted small" title="Already listed">
                {" "}
                ✓
              </span>
            ) : (
              !props.linked && (
                <button className="btn ghost small" title={`Add a row for ${label(h.code)}`} onClick={() => props.onAdd(h.parts)}>
                  Add
                </button>
              )
            )}
          </span>
        ))}
        {codes.length > SHOWN_CODES && <span className="muted small">+{codes.length - SHOWN_CODES} more</span>}
      </td>
    </tr>
  );
}

async function connectDongle(): Promise<void> {
  try {
    await web?.requestUsb();
  } catch (e) {
    setNotice(e instanceof Error ? e.message : String(e));
  }
}

/** A sample rate in MSPS: pick a common one or type another. */
function RateInput(props: { hz: number; options: number[]; onChange: (hz: number) => void; free?: boolean }) {
  const [other, setOther] = useState(false);
  if (!props.free) {
    return (
      <select value={props.hz} onChange={(e) => props.onChange(Number(e.target.value))}>
        {(props.options.includes(props.hz) ? props.options : [props.hz, ...props.options]).map((r) => (
          <option key={r} value={r}>
            {Math.round(r / 1e3) / 1e3} MSPS
          </option>
        ))}
      </select>
    );
  }
  // Any rate can be typed: the usual ones are a menu all the same, and Other… opens the box.
  const listed = props.options.includes(props.hz);
  const typing = other || !listed;
  return (
    <div className="row rate-pick">
      {props.options.length > 0 && (
        <select
          aria-label="Sample rate"
          value={typing ? "other" : props.hz}
          onChange={(e) => {
            setOther(e.target.value === "other");
            if (e.target.value !== "other") props.onChange(Number(e.target.value));
          }}
        >
          {props.options.map((r) => (
            <option key={r} value={r}>
              {Math.round(r / 1e3) / 1e3} MSPS
            </option>
          ))}
          <option value="other">Other…</option>
        </select>
      )}
      {(typing || !props.options.length) && (
        <>
          <DraftInput className="mono rate-typed" aria-label="Sample rate, MSPS" codec={msps} value={props.hz} onChange={(hz) => hz > 0 && props.onChange(hz)} />
          <span className="muted">MSPS</span>
        </>
      )}
    </div>
  );
}

/**
 * Why an optional driver can't be used, and how to install it: the recorder's own reason in full
 * (not found, or there but refused and why: #219), and the steps for the computer it runs on (all
 * three when that's unknown).
 */
function DriverMissing(props: { kind: Source["type"]; detail: string; platform: string }) {
  const k = SOURCE_KINDS[props.kind];
  const d = k.driver;
  if (!d) return null;
  const on = (os: string) => !(props.platform in OS_LABEL) || props.platform === os;
  return (
    <div className="banner bad small wide driver-missing">
      <span>
        <b>{k.label}</b> needs {props.detail || d.name}
      </span>
      <Figs
        items={[
          on("macos") && { k: OS_LABEL.macos, v: <code>{d.macos}</code> },
          on("linux") && { k: OS_LABEL.linux, v: <code>{d.linux}</code> },
          on("windows") && { k: OS_LABEL.windows, v: d.windows },
          { k: "Then", v: d.then ? `${d.then}, restart` : "Restart the app" },
        ]}
      />
    </div>
  );
}
const OS_LABEL: Record<string, string> = { macos: "macOS", linux: "Debian / Ubuntu", windows: "Windows" };

/**
 * A found radio's note in a picker's list ("", none): why it can't be picked, or that it's picked by its index; and
 * whether it's in use (radioInUse: open in a source, or another program had it, as of when), said, not refused.
 */
const pickNote = (c: Config, f: FoundRadio, p: RadioPick | undefined) => {
  const u = p?.unpickable;
  const why = u ? (u.why === "source" ? ` (${u.title}'s)` : u.why === "noSerial" ? " (no serial)" : " (same serial as another)") : p?.at != null ? " (by index)" : "";
  const use = radioInUse(c, f);
  return `${why}${use ? ` · ${use}` : ""}`;
};

/** A found radio that can't be told apart from another of its family by its serial (an RTL-SDR's is picked by its index instead). */
const twin = (p: RadioPick) => p.at != null || p.unpickable?.why === "noSerial" || p.unpickable?.why === "sameSerial";
/** Whether a kind's found radios have anything to say about picking one (PickHint). */
const pickSays = (picks: RadioPick[]) => picks.some((p) => twin(p) || p.first);

/**
 * What a kind's found radios say about picking one (Config::radio_picks): those that can't be
 * told apart, and how to fix it (an RTL-SDR's is picked by its index meanwhile, and its serial
 * is set with rtl_eeprom; another kind's is its maker's, the same on clones); another source on
 * "the first found": which one it takes (a kind named by serial: the first no other source
 * names), or that it may take any (one named by device arguments, which its driver picks).
 */
function PickHint(props: { kind: Source["type"]; picks: RadioPick[]; freeSerial?: string }) {
  const web = !can("drivers");
  const label = SOURCE_KINDS[props.kind].label;
  if (!pickSays(props.picks)) return null;
  const twins = props.picks.filter(twin).length;
  const first = props.picks.find((p) => p.first)?.first;
  const them = twins === 1 ? `A ${props.kind === "rtlsdr" ? "dongle" : label}` : `${twins} ${props.kind === "rtlsdr" ? "dongles" : `${label}s`}`;
  return (
    <span className="warn-text">
      {twins > 0 &&
        (props.kind === "rtlsdr" ? (
          <>
            {them} can only be picked by index: a dongle with no serial, or the same serial as another, can&apos;t be told apart by it, and its index (its place in USB&apos;s order) can change when a dongle is unplugged, the computer restarts or a hub changes. Give each its own serial: with only that dongle plugged in, run{" "}
            <code>rtl_eeprom -d 0 -s {props.freeSerial}</code> on this computer, unplug it and plug it back in, then {web ? "Connect… it again" : "Refresh"}.
          </>
        ) : (
          <>{them} can&apos;t be picked: they report the same serial (clones can), so a source naming it opens whichever is found first. First available uses one of them.</>
        ))}
      {twins > 0 && first && " "}
      {first &&
        (SOURCE_KINDS[props.kind].device === "serial" ? (
          <>{props.picks.flatMap((p, n) => (p.first ? [`${p.first.title} on First available takes ${SOURCE_KINDS[props.kind].byPlace ? `Index ${n}` : `#${n + 1} listed`}`] : [])).join("; ")}: the first no other source names.</>
        ) : (
          <>
            {first.title} opens the first {label} found, which may be any of these: give it its own too.
          </>
        ))}
    </span>
  );
}

/**
 * A USB RTL-SDR source's dongle, from those found (`picks`: Config::radio_picks, in their order): each by its index
 * and serial, named as its pick says (nameDongle). What the source names stays listed when no found dongle is offered
 * so: one not plugged in, or a serial several share (each of those is offered by its index), so the list never shows
 * another pick than what's saved.
 */
function DongleSelect(props: { c: Config; src: Source; devices: FoundRadio[]; picks: RadioPick[]; onPick: (d?: FoundRadio, pick?: RadioPick) => void }) {
  const { src, devices, picks } = props;
  const mine = deviceId(src);
  // The one an option would name it, as the source is saved.
  const as = devices.findIndex((d, n) => {
    const x = { ...src };
    nameDongle(x, d, picks[n]);
    return deviceId(x) === mine;
  });
  const sharing = src.type === "rtlsdr" && src.deviceIndex == null && src.serial ? devices.filter((d) => d.id === src.serial).length : 0;
  const kept = !!mine && as < 0;
  return (
    <select value={!mine ? "" : kept ? "kept" : String(as)} onChange={(e) => e.target.value !== "kept" && props.onPick(devices[Number(e.target.value)], picks[Number(e.target.value)])}>
      <option value="">First available</option>
      {kept && src.type === "rtlsdr" && (
        <option value="kept">
          {src.deviceIndex != null ? `Index ${src.deviceIndex}` : `SN ${src.serial}`}
          {sharing > 1 ? ` (${sharing} dongles have it)` : " (not connected)"}
        </option>
      )}
      {devices.map((d, n) => (
        <option key={n} value={String(n)} disabled={!!picks[n]?.unpickable}>
          Index {n} · {d.label}
          {pickNote(props.c, d, picks[n])}
        </option>
      ))}
    </select>
  );
}

/** A radio picked by serial from those its driver found (Airspy, HydraSDR, bladeRF, HackRF), as this source may pick them (`picks`, in its driver's order). */
function SerialPicker(props: { c: Config; kind: SerialKind; serial: string; picks: RadioPick[]; freeSerial?: string; onChange: (serial: string) => void }) {
  const s = useApp();
  const { kind, serial } = props;
  const k = SOURCE_KINDS[kind];
  const state = s.drivers?.[kind];
  const devices = radiosOf(s.radios, kind);
  const hint = !devices.length ? <span className="warn-text">None found</span> : pickSays(props.picks) ? <PickHint kind={kind} picks={props.picks} freeSerial={props.freeSerial} /> : state?.detail;
  return (
    <Field label={k.label} hint={hint} info={devices.length ? undefined : `${state?.detail ?? k.driver?.name}. Plug one in, then Refresh.`}>
      <div className="row">
        <select value={serial} onChange={(e) => props.onChange(e.target.value)}>
          <option value="">First available</option>
          {serial && !devices.some((d) => d.id === serial) && <option value={serial}>SN {serial} (not connected)</option>}
          {devices.map((d, n) => (
            <option key={n} value={d.id} disabled={!!props.picks[n]?.unpickable}>
              {d.label}
              {pickNote(props.c, d, props.picks[n])}
            </option>
          ))}
        </select>
        <button className="btn ghost small" disabled={s.findingRadios} onClick={findRadios}>
          Refresh
        </button>
      </div>
    </Field>
  );
}

/**
 * SoapySDR's installed modules (one per device family): what each can open, or
 * why it didn't load. A module installed since start shows up on Find.
 */
/** SoapyRemote servers found on the local network: their radios are in the Device list. */
function SoapyServers(props: { servers: SoapyServer[] }) {
  return (
    <div className="field wide">
      <span className="field-label">
        SoapyRemote
        <Info>Servers on this network (SoapySDRServer announces itself), each asked for its radios when found. Their radios are in the Device list; Find asks them again.</Info>
      </span>
      <div className="row">
        {props.servers.map((s) => (
          <span key={s.server} className={`chip ${s.error ? "warn" : "ok"}`} title={s.error ?? s.server}>
            {s.host} <span className="muted">{s.error ? "not listed" : s.radios === undefined ? "in use" : `${s.radios} radio${s.radios === 1 ? "" : "s"}`}</span>
            {s.error && <Info>{s.error}</Info>}
          </span>
        ))}
      </div>
    </div>
  );
}

function SoapyModules(props: { soapy: SoapyState }) {
  const { modules, searchPaths } = props.soapy;
  if (modules === undefined) return null;
  const failed = (modules ?? []).filter((m) => m.error);
  return (
    <div className="field wide">
      <span className="field-label">
        SoapySDR modules
        <Info>
          One per radio family. macOS: <code>brew install soapyhackrf</code>; Debian/Ubuntu: <code>sudo apt install soapysdr0.8-module-all</code>.
        </Info>
      </span>
      {modules === null ? (
        <span className="muted small">
          Not listed by SoapySDR 0.7 <Info>See SoapySDRUtil --info.</Info>
        </span>
      ) : modules.length === 0 ? (
        <span className="warn small">
          None installed
          <Info>SoapySDR can&apos;t open any radio without one.{searchPaths?.length ? ` Looked in ${searchPaths.join(", ")}.` : ""}</Info>
        </span>
      ) : (
        <div className="row">
          {modules.map((m) => (
            <span key={m.path} className={`chip ${m.error ? "bad" : "ok"}`} title={m.error || m.path}>
              {m.error ? "✕" : "✓"} {m.name}
              {m.version && <span className="muted">{m.version}</span>}
              {!m.error && m.drivers.some((d) => d !== m.name) && <span className="muted">· driver={m.drivers.join(", ")}</span>}
            </span>
          ))}
        </div>
      )}
      {failed.map((m) => (
        <span key={m.path} className="warn small">
          {m.name} didn&apos;t load: {m.error}
        </span>
      ))}
    </div>
  );
}

type EditSource = (fn: (x: Source) => void) => void;

function PpmField(props: { src: Exclude<Source, { type: "file" }>; edit: EditSource }) {
  const { src, edit } = props;
  return (
    <Field label="Correction, ppm" info={SOURCE_KINDS[src.type].wholePpm ? "Whole numbers only: an RTL-SDR's driver takes no fractions." : undefined}>
      <NumberInput
        label="Frequency correction, ppm"
        value={src.ppm}
        onChange={(v) =>
          edit((x) => {
            if (x.type !== "file") x.ppm = SOURCE_KINDS[x.type].wholePpm ? Math.round(v ?? 0) : v ?? 0;
          })
        }
      />
    </Field>
  );
}

/** USB transfer sizes offered (Trunk Recorder's buflen), bytes; 0 = the driver's 16 KiB. */
const BUF_LENS = [0, 262_144, 131_072, 65_536, 32_768];

/**
 * An RTL-SDR's USB transfer size. The driver's default (16 KiB, 128 in flight) needs no
 * tuning for several dongles on one bus; a larger one is Trunk Recorder's buflen.
 */
function UsbTransfers(props: { src: Extract<Source, { type: "rtlsdr" }>; edit: EditSource }) {
  const { src, edit } = props;
  const len = src.bufLen ?? 0;
  const info = "The default (16 KiB, 128 in flight, about 2 MiB) is right for one dongle or several; larger matches Trunk Recorder's buflen.";
  const kib = (n: number) => `${n / 1024} KiB`;
  return (
    <Field label="USB transfer size" info={info}>
      <select value={len} onChange={(e) => edit((x) => x.type === "rtlsdr" && void (x.bufLen = Number(e.target.value)))}>
        {BUF_LENS.map((n) => (
          <option key={n} value={n}>
            {n === 0 ? "16 KiB (default)" : kib(n)}
          </option>
        ))}
        {!BUF_LENS.includes(len) && <option value={len}>{len % 1024 ? `${len} bytes` : kib(len)}</option>}
      </select>
    </Field>
  );
}

/**
 * AutoTune (Trunk Recorder's): correct the source's channels for the error its
 * control channels show. While recording, what was measured on its radio, and
 * the ppm that would remove it — the recorder's, against the ppm the radio
 * runs with, so setting it twice doesn't move it twice.
 */
function AutoTune(props: { c: Config; src: Source; i: number; edit: EditSource }) {
  const { c, src, i, edit } = props;
  const s = useApp();
  const st = s.sources.find((x) => x.id === src.id);
  const err = st?.errorPpm ?? null;
  const apply = src.type !== "file" && err !== null && Math.abs(err) >= 0.3 ? st?.ppmApply ?? null : null;
  return (
    <div className="field wide">
      <Toggle
        label="AutoTune"
        hint="Follows crystal drift"
        info="Measured on its control channels and digital calls."
        checked={!!src.autoTune}
        onChange={(v) =>
          edit((x) => {
            if (v) x.autoTune = true;
            else delete x.autoTune;
          })
        }
      />
      {st && err !== null && (
        <div className="row autotune-figs">
          <Figs
            items={[
              { k: "Measured", v: signedPpm(err), u: "ppm", title: "The frequency error its radio shows" },
              autoTuneOn(st.settings) && st.tunePpm !== undefined && { k: "Corrected", v: signedPpm(st.tunePpm), u: "ppm" },
            ]}
          />
          {apply !== null && src.type !== "file" && apply !== st.settings.ppm &&
            (src.ppm === apply ? (
              <span className="muted small">
                Correction <Fig v={apply} u="ppm" /> from next Start
              </span>
            ) : (
              <button className="btn ghost small" onClick={() => edit((x) => x.type !== "file" && void (x.ppm = apply))}>
                Set correction to {apply} ppm
              </button>
            ))}
        </div>
      )}
    </div>
  );
}

const signedPpm = (x: number) => `${x >= 0 ? "+" : ""}${x.toFixed(2)}`;

const AIRSPY_MODES: { mode: AirspyGainMode; label: string; hint: string }[] = [
  { mode: "linearity", label: "Linearity", hint: "Best near transmitters" },
  { mode: "sensitivity", label: "Sensitivity", hint: "Best for weak signals" },
  { mode: "manual", label: "Each stage", hint: "LNA, mixer and VGA set separately" },
];

/** An Airspy's gain (a HydraSDR's too: the same stages and tables). */
function AirspyGainFields(props: { src: Extract<Source, { type: "airspy" | "hydrasdr" }>; edit: EditSource }) {
  const { src, edit } = props;
  const set = (k: "gainStep" | "lnaStep" | "mixerStep" | "vgaStep", v: number) => edit((x) => airspyGains(x) && void (x[k] = v));
  const slider = (k: "gainStep" | "lnaStep" | "mixerStep" | "vgaStep", label: string, max: number, disabled = false) => (
    <Field label={label}>
      <ReleaseSlider max={max} value={src[k]} disabled={disabled} label={label} text={(v) => (disabled ? "auto" : String(v))} onChange={(v) => set(k, v)} />
    </Field>
  );
  return (
    <>
      <Field label="Gain" hint={AIRSPY_MODES.find((m) => m.mode === src.gainMode)?.hint}>
        <select value={src.gainMode} onChange={(e) => edit((x) => airspyGains(x) && void (x.gainMode = e.target.value as AirspyGainMode))}>
          {AIRSPY_MODES.map((m) => (
            <option key={m.mode} value={m.mode}>
              {m.label}
            </option>
          ))}
        </select>
      </Field>
      {src.gainMode !== "manual" ? (
        slider("gainStep", `${src.gainMode === "linearity" ? "Linearity" : "Sensitivity"} step`, 21)
      ) : (
        <>
          <Toggle label="AGC" hint="LNA and mixer only" checked={src.agc} onChange={(v) => edit((x) => airspyGains(x) && void (x.agc = v))} />
          {slider("lnaStep", "LNA", 14, src.agc)}
          {slider("mixerStep", "Mixer", 15, src.agc)}
          {slider("vgaStep", "VGA (IF)", 15)}
        </>
      )}
    </>
  );
}

/** Samples on a radio's link (a USRP's or bladeRF's `wireFormat`): none chooses, as `auto` says. */
function WireFormatField(props: { value: WireFormat | undefined; info: string; auto: string; options: [WireFormat, string][]; onChange: (v: WireFormat | undefined) => void }) {
  return (
    <Field label="Wire format" info={props.info}>
      <select value={props.value ?? ""} aria-label="Wire format" onChange={(e) => props.onChange((e.target.value || undefined) as WireFormat | undefined)}>
        <option value="">{props.auto}</option>
        {props.options.map(([v, label]) => (
          <option key={v} value={v}>
            {label}
          </option>
        ))}
      </select>
    </Field>
  );
}

/** A HackRF's gain stages: the IF LNA (8 dB steps), the baseband VGA (2 dB steps) and the +14 dB RF amp. */
function HackrfGainFields(props: { src: Extract<Source, { type: "hackrf" }>; edit: EditSource }) {
  const { src, edit } = props;
  const range = (max: number, step: number) => Array.from({ length: max / step + 1 }, (_, n) => n * step);
  const pick = (k: "lnaDb" | "vgaDb", label: string, hint: string | undefined, max: number, step: number) => (
    <Field label={label} hint={hint}>
      <select value={src[k]} aria-label={label} onChange={(e) => edit((x) => x.type === "hackrf" && void (x[k] = Number(e.target.value)))}>
        {!range(max, step).includes(src[k]) && <option value={src[k]}>{src[k]} dB</option>}
        {range(max, step).map((n) => (
          <option key={n} value={n}>
            {n} dB
          </option>
        ))}
      </select>
    </Field>
  );
  return (
    <>
      {pick("lnaDb", "LNA (IF) gain", "Matters most", 40, 8)}
      {pick("vgaDb", "VGA (baseband) gain", undefined, 62, 2)}
      <Toggle label="Amp" hint="+14 dB; overloads near strong signals" checked={src.amp} onChange={(v) => edit((x) => x.type === "hackrf" && void (x.amp = v))} />
    </>
  );
}

/** Stage names SoapySDR modules commonly have. */
const SOAPY_STAGES = ["LNA", "VGA", "AMP", "MIX", "IF", "BB", "TIA", "PGA", "IFGR", "RFGR", "VGA1", "VGA2", "LNAGR"];

/** A SoapySDR device's gain stages (HackRF LNA / VGA / AMP, SDRplay IFGR / RFGR, LimeSDR LNA / TIA / PGA …), each in dB. */
function GainStages(props: { i: number; gains: Record<string, number>; disabled: boolean; edit: EditSource }) {
  const { i, gains, disabled, edit } = props;
  const list = `stages-${i}`;
  const [name, setName] = useState("");
  const set = (fn: (g: Record<string, number>) => void) =>
    edit((x) => {
      if (x.type !== "soapy") return;
      x.gains = { ...x.gains };
      fn(x.gains);
    });
  const add = () => {
    const n = name.trim().toUpperCase();
    if (!n || n in gains) return;
    set((g) => void (g[n] = 0));
    setName("");
  };
  return (
    <Field label="Gain stages, dB" hint={disabled ? "Not used with AGC on" : "HackRF: LNA 0–40, VGA 0–62, AMP 0 / 14"} wide>
      <div className="row wrap">
        {Object.entries(gains).map(([k, v]) => (
          <span key={k} className="stage">
            <span className="mono small">{k}</span>
            <NumberInput narrow label={`${k} gain, dB`} value={v} disabled={disabled} onChange={(n) => set((g) => void (g[k] = n ?? 0))} />
            <button className="btn ghost small danger" aria-label={`Remove the ${k} stage`} title="Remove" onClick={() => set((g) => void delete g[k])}>
              ×
            </button>
          </span>
        ))}
        <input className="mono narrow" list={list} value={name} placeholder="stage" aria-label="Stage name" onChange={(e) => setName(e.target.value)} onKeyDown={(e) => e.key === "Enter" && add()} />
        <datalist id={list}>
          {SOAPY_STAGES.filter((n) => !(n in gains)).map((n) => (
            <option key={n} value={n} />
          ))}
        </datalist>
        <button className="btn ghost small" disabled={!name.trim()} onClick={add}>
          Add stage
        </button>
      </div>
    </Field>
  );
}


/** `fresh`: just added (measuring its roll-off is offered). */
/**
 * The sources a system or channel may be received on, as Setup offers them:
 * each source by its id (what receiveOn names it by, wherever it is in the
 * list), then any it names that isn't a source now, to take off.
 */
function receiveChoices(c: Config, on: number[] | undefined): { id: number; name: string; gone: boolean }[] {
  const named = sourceNames(c);
  const here = c.sources.map((x, i) => ({ id: x.id!, name: `${named[i].title} · ${named[i].label}`, gone: false }));
  return [...here, ...(on ?? []).filter((id) => !c.sources.some((x) => x.id === id)).map((id) => ({ id, name: `Source ${id} (not a source now)`, gone: true }))];
}

/** A system's sources: none ticked, any that reaches its channels. Shown with two or more sources. */
function ReceiveOn(props: { c: Config; on: number[] | undefined; onChange: (on: number[] | undefined) => void }) {
  const on = props.on ?? [];
  if (props.c.sources.length < 2 && !on.length) return null;
  return (
    <div className="field wide">
      <span className="field-label">Receive on</span>
      <div className="row">
        {receiveChoices(props.c, on).map((x) => (
          <label key={x.id} className={`toggle${x.gone ? " bad" : ""}`}>
            <input
              type="checkbox"
              checked={on.includes(x.id)}
              onChange={(e) => {
                const next = e.target.checked ? [...on, x.id] : on.filter((id) => id !== x.id);
                props.onChange(next.length ? next : undefined);
              }}
            />
            <Clip className="small" text={x.name} />
          </label>
        ))}
      </div>
      <span className="field-hint">{on.length ? "Only those ticked" : "Any source that reaches it"}</span>
    </div>
  );
}

/** A conventional channel's source: any that reaches it, or the one picked (a longer list from a hand-edited config is kept and shown). */
function ReceiveOnSelect(props: { c: Config; ch: Channel; disabled?: boolean; onChange: (on: number[] | undefined) => void }) {
  const on = props.ch.receiveOn ?? [];
  const value = JSON.stringify(on);
  const choices = receiveChoices(props.c, on);
  const longer = on.map((id) => choices.find((x) => x.id === id)?.name ?? `Source ${id}`).join(", ");
  return (
    <select className="clip-options" value={on.length ? value : ""} disabled={props.disabled} aria-label="Source" onChange={(e) => props.onChange(e.target.value ? (JSON.parse(e.target.value) as number[]) : undefined)}>
      <option value="">Any</option>
      {choices.map((x) => (
        <option key={x.id} value={JSON.stringify([x.id])} title={x.name}>
          {shorten(x.name)}
        </option>
      ))}
      {on.length > 1 && (
        <option value={value} title={longer}>
          {shorten(longer)}
        </option>
      )}
    </select>
  );
}

export function SourceCard(props: { c: Config; i: number; advice?: Advice | null; heard?: Heard; fresh?: boolean; onFreshDone?: () => void }) {
  const s = useApp();
  const { c, i } = props;
  const src = c.sources[i];
  const center = resolvedCenters(c)[i];
  const auto = src.centerHz ? null : center;
  // The radio picked, as its driver found it: an Airspy R2 runs at 10 / 2.5 MSPS, a Mini at 6 / 3.
  const found = sourceCaps(s.radios, src);
  const foundRates = ratesText(found);
  // A radio on the network, as it last answered: the recorder asks it when its address is saved.
  const netError = foundRadio(s.radios, src)?.error;
  const edit = (fn: (x: Source) => void) => updateConfig((x) => fn(x.sources[i]));
  // The first time a SpyServer answers for an address entered here, the rate starts at its highest (not for one
  // already in the config when Setup opened: that rate was chosen).
  const spyAt = src.type === "spyserver" ? src.address.trim() : "";
  const seen = useRef(spyAt);
  const top = highestRate(found);
  useEffect(() => {
    if (!spyAt || top === undefined || seen.current === spyAt) return;
    seen.current = spyAt;
    edit((x) => x.type === "spyserver" && void (x.rateHz = top));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [spyAt, top]);
  // An RTL-SDR on USB or behind `rtl_tcp` (shown as chosen until an address is typed; one without is on USB).
  const [rtlNet, setRtlNet] = useState(src.type === "rtlsdr" && !!src.address?.trim());
  const viaNetwork = src.type === "rtlsdr" && can("drivers") && (rtlNet || !!src.address?.trim());
  const setKind = (kind: Source["type"]) => updateConfig((x) => setSourceKind(x, i, kind));
  const fileRef = useRef<HTMLInputElement>(null);
  // The radios found, as this source may pick them: none another source names, none that can't be told apart.
  const picks = pickable(c, i, s.radios);
  const drivers = s.drivers;
  // Its driver isn't installed (desktop app).
  const driverState = needsDriver(src) ? drivers?.[src.type] : undefined;
  const missing = !!driverState && !driverState.available;
  const needs = useNeed()(`src-${i}`);

  const kindLabel = SOURCE_KINDS[src.type].label;
  const tuned = src.centerHz || auto;
  // A stream: audio, no band, gain or crystal to set.
  const audio = !!SOURCE_KINDS[src.type].audio;

  return (
    <Card
      cardKey={srcKey(src, i, c.sources)}
      n={c.sources.length}
      className={`source-card${needs ? " needs" : ""}`}
      id={`need-src-${i}`}
      head={
        <>
          <div className="set-card-title">
            <h3>{sourceTitle(c, i)}</h3>
            <span className="set-card-sub">
              {kindLabel}
              {audio ? "" : `${tuned ? ` · ${formatMhz(tuned, 3)} MHz` : ""} · ${(src.rateHz / 1e6).toFixed(src.rateHz % 1e5 ? 3 : 1)} MSPS`}
            </span>
          </div>
          {needs && <span className="chip warn">to finish</span>}
        </>
      }
      actions={
        c.sources.length > 1 && (
          <button
            className="btn ghost small"
            onClick={async () => {
              const card = srcKey(src, i, c.sources);
              if (!(await confirmed({ title: `Remove ${sourceTitle(c, i)}?`, question: "Its settings go with it.", action: "Remove" }))) return;
              const at = placeOf(snapshot().config?.sources ?? [], card);
              if (at < 0) return;
              web?.removeFile(at);
              updateConfig((x) => void takeOut(x.sources, card));
            }}
          >
            Remove
          </button>
        )
      }
      note={needs && <div className="field-needs set-card-needs">{needs}</div>}
    >
      <Group title="Device" hint={src.type === "file" ? "A capture, replayed" : undefined}>
        <Field label="Name">
          <TextInput value={src.name ?? ""} placeholder="e.g. the antenna it is on" onChange={(v) => edit((x) => void (x.name = v || undefined))} />
        </Field>
        <div className="field wide">
          <span className="field-label">Kind</span>
          <div className="seg small" role="radiogroup" aria-label={`${sourceTitle(c, i)} kind`}>
            {(Object.keys(SOURCE_KINDS) as Source["type"][])
              .filter((k) => !kindDesktopOnly(k) || can("drivers"))
              .map((k) => (
                <button key={k} role="radio" aria-checked={src.type === k} className={src.type === k ? "on" : ""} onClick={() => setKind(k)}>
                  {SOURCE_KINDS[k].label}
                </button>
              ))}
          </div>
        </div>
        {src.type === "rtlsdr" && can("drivers") && (
          <Field label="Connection" info="An RTL-SDR on this computer's USB, or on another machine through its rtl_tcp server (rtl_tcp -a 0.0.0.0 there): nothing to install either way.">
            <div className="seg small" role="radiogroup" aria-label={`${sourceTitle(c, i)} connection`}>
              <button role="radio" aria-checked={!viaNetwork} className={viaNetwork ? "" : "on"} onClick={() => {
                setRtlNet(false);
                updateConfig((x) => setRtlLink(x, i, false));
              }}>
                USB
              </button>
              <button role="radio" aria-checked={viaNetwork} className={viaNetwork ? "on" : ""} onClick={() => {
                setRtlNet(true);
                updateConfig((x) => setRtlLink(x, i, true));
              }}>
                rtl_tcp
              </button>
            </div>
          </Field>
        )}
        {src.type === "rtlsdr" && !viaNetwork && (
          <Field
            label="Dongle"
            hint={
              !radiosOf(s.radios, "rtlsdr").length ? (
                <span className="warn-text">{web ? "None connected" : "None found"}</span>
              ) : (
                <PickHint kind="rtlsdr" picks={picks.of("rtlsdr")} freeSerial={picks.freeSerial} />
              )
            }
          >
            <div className="row">
              <DongleSelect c={c} src={src} devices={radiosOf(s.radios, "rtlsdr")} picks={picks.of("rtlsdr")} onPick={(d, pick) => edit((x) => nameDongle(x, d, pick))} />
              {web ? (
                <button className="btn ghost small" onClick={() => void connectDongle()}>
                  Connect…
                </button>
              ) : (
                <button className="btn ghost small" onClick={listRadios}>
                  Refresh
                </button>
              )}
            </div>
          </Field>
        )}
        {src.type === "rtlsdr" && can("drivers") && !viaNetwork && <UsbTransfers src={src} edit={edit} />}
        {(viaNetwork || src.type === "spyserver") && (
          <Field
            label="Server address"
            hint={netError ? <span className="warn-text" title={netError}>Not answering</span> : `host or host:port (${SOURCE_KINDS[src.type].port} if left off)`}
            info={src.type === "spyserver" ? "Where spyserver is running. Any number can listen, but only the first to connect can tune the receiver." : `Where rtl_tcp is running. The port is ${SOURCE_KINDS.rtlsdr.port} unless the address gives one, as pi.local:4321. One client at a time.`}
            wide
          >
            <TextInput
              className="mono"
              value={src.type === "spyserver" ? src.address : src.type === "rtlsdr" ? src.address ?? "" : ""}
              placeholder={src.type === "spyserver" ? "e.g. 192.168.1.20:5555" : "e.g. raspberrypi.local"}
              onChange={(v) => edit((x) => (x.type === "spyserver" || x.type === "rtlsdr") && void (x.address = v))}
            />
          </Field>
        )}
        {src.type === "spyserver" && (
          <Field label="I/Q format" hint={`${Math.round((src.rateHz * { cu8: 2, cs16: 4, cf32: 8 }[src.iqFormat] * 8) / 1e6)} Mbit/s over the link`} info="8-bit takes the least of the link; 16-bit and float keep more of a weak signal beside a strong one (an Airspy's ADC is 12-bit).">
            <select value={src.iqFormat} onChange={(e) => edit((x) => x.type === "spyserver" && void (x.iqFormat = e.target.value as SampleFormat))}>
              <option value="cu8">8-bit</option>
              <option value="cs16">16-bit</option>
              <option value="cf32">32-bit float</option>
            </select>
          </Field>
        )}
        {missing && <DriverMissing kind={src.type} detail={driverState.detail} platform={s.platform} />}
        {src.type === "usrp" && !missing && (
            <Field
              label="USRP"
              hint={
                !drivers?.usrp.searched
                  ? drivers?.usrp.detail ?? "UHD"
                  : radiosOf(s.radios, "usrp").length
                    ? drivers.usrp.detail
                    : <span className="warn-text">None found</span>
              }
            >
              <div className="row">
                <TextInput
                  className="mono grow"
                  list={`usrp-${i}`}
                  value={src.args}
                  placeholder="first found, or addr=192.168.10.2"
                  onChange={(v) => edit((x) => x.type === "usrp" && void (x.args = v))}
                />
                <datalist id={`usrp-${i}`}>
                  {radiosOf(s.radios, "usrp").map((d, n) => (
                    <option key={n} value={d.id} disabled={!!picks.of("usrp")[n]?.unpickable}>
                      {d.label}
                      {pickNote(c, d, picks.of("usrp")[n])}
                    </option>
                  ))}
                </datalist>
                <button className="btn ghost small" disabled={s.findingRadios} onClick={findRadios}>
                  {s.findingRadios ? "Searching…" : "Find"}
                </button>
              </div>
            </Field>
        )}
        {src.type === "usrp" && (
          <Field label="Antenna">
            <TextInput className="mono" value={src.antenna} placeholder="default, e.g. RX2" onChange={(v) => edit((x) => x.type === "usrp" && void (x.antenna = v))} />
          </Field>
        )}
        {src.type === "usrp" && (
          <WireFormatField
            value={src.wireFormat}
            info="Samples on the USB or network link: sc12 and sc8 take less of it, at some cost in range."
            auto="Auto — sc16, or sc12 for a B2xx on USB 2.0 above 8 MSPS"
            options={[["sc16", "sc16"], ["sc12", "sc12 (B2xx)"], ["sc8", "sc8"]]}
            onChange={(v) => edit((x) => x.type === "usrp" && void (x.wireFormat = v))}
          />
        )}
        {src.type === "bladerf" && (
          <Toggle
            label="Oversample"
            hint="6.25–122.88 MSPS, sc8 or sc12 samples (bladeRF 2.0)"
            checked={!!src.oversample}
            onChange={(v) =>
              edit((x) => {
                if (x.type !== "bladerf") return;
                x.oversample = v || undefined;
                if (v) x.bandwidthHz = 0;
                if (v && x.wireFormat === "sc16") x.wireFormat = undefined;
              })
            }
          />
        )}
        {src.type === "bladerf" && (
          <WireFormatField
            value={src.wireFormat}
            info="Samples on the USB: sc12 packs sc16's 12 bits into three quarters of the bytes but has no timestamps, so dropped samples aren't counted; sc8 takes half, at some cost in range. Both need a bladeRF 2.0."
            auto={src.oversample ? "Auto — sc8" : "Auto — sc16"}
            options={[...(src.oversample ? [] : [["sc16", "sc16"] as [WireFormat, string]]), ["sc12", "sc12 (packed)"], ["sc8", "sc8"]]}
            onChange={(v) => edit((x) => x.type === "bladerf" && void (x.wireFormat = v))}
          />
        )}
        {pickedBySerial(src) && !missing && (
          <SerialPicker
            c={c}
            kind={src.type}
            serial={src.serial}
            picks={picks.of(src.type)}
            freeSerial={picks.freeSerial}
            onChange={(v) =>
              edit((x) => {
                if (!pickedBySerial(x)) return;
                x.serial = v;
                // Radios of one kind can run at different rates (an Airspy R2 and a Mini): start at one the picked radio does.
                x.rateHz = rateFor(x.rateHz, sourceCaps(s.radios, x));
              })
            }
          />
        )}
        {src.type === "hydrasdr" && (
          <Field label="Input" hint="Bias-T is on the first">
            <select value={src.rfPort} aria-label="Input" onChange={(e) => edit((x) => x.type === "hydrasdr" && void (x.rfPort = Number(e.target.value)))}>
              {sourceInputs(src.type).map((p, n) => (
                <option key={p} value={n}>
                  {p}
                </option>
              ))}
            </select>
          </Field>
        )}
        {hasBiasT(src) && <BiasT src={src} checked={src.biasTee} onChange={(v) => edit((x) => hasBiasT(x) && void (x.biasTee = v))} />}
        {airspyGains(src) && (
          <Toggle
            label="Pack samples"
            hint="¼ less USB; off only for old firmware"
            info="12-bit samples on the USB: an Airspy at 10 MSPS nearly fills a USB 2.0 bus without it."
            checked={src.packing ?? true}
            onChange={(v) => edit((x) => airspyGains(x) && void (x.packing = v))}
          />
        )}
        {src.type === "soapy" &&
          (missing ? null : (
            <>
              <Field
                label="Device"
                hint={
                  !drivers?.soapy.searched && !radiosOf(s.radios, "soapy").length
                    ? drivers?.soapy.detail ?? "SoapySDR"
                    : radiosOf(s.radios, "soapy").length
                      ? drivers?.soapy.detail
                      : <span className="warn-text">None found</span>
                }
              >
                <div className="row">
                  <TextInput
                    className="mono grow"
                    list={`soapy-${i}`}
                    value={src.args}
                    placeholder="first found, or driver=hackrf"
                    onChange={(v) => edit((x) => x.type === "soapy" && void (x.args = v))}
                  />
                  <datalist id={`soapy-${i}`}>
                    {radiosOf(s.radios, "soapy").map((d, n) => (
                      <option key={n} value={d.id} disabled={!!picks.of("soapy")[n]?.unpickable}>
                        {d.label}
                        {pickNote(c, d, picks.of("soapy")[n])}
                      </option>
                    ))}
                  </datalist>
                  <button className="btn ghost small" disabled={s.findingRadios} onClick={findRadios}>
                    {s.findingRadios ? "Searching…" : "Find"}
                  </button>
                </div>
              </Field>
              <Field label="Antenna">
                <TextInput className="mono" value={src.antenna} placeholder="default" onChange={(v) => edit((x) => x.type === "soapy" && void (x.antenna = v))} />
              </Field>
              <Field label="Device settings" info="key=value pairs; SoapySDRUtil --probe lists them." wide>
                <TextInput className="mono" value={src.settings} placeholder="e.g. biastee=true" onChange={(v) => edit((x) => x.type === "soapy" && void (x.settings = v))} />
              </Field>
              {!!drivers?.soapy.servers.length && <SoapyServers servers={drivers.soapy.servers} />}
              {drivers?.soapy.available && <SoapyModules soapy={drivers.soapy} />}
            </>
          ))}
        {src.type === "file" &&
          (web ? (
            <Field label="Capture file" hint="rtl_sdr 8-bit IQ; forgotten on reload" wide>
              <div className="row">
                <button className="btn ghost small" onClick={() => fileRef.current?.click()}>
                  Choose file…
                </button>
                <span className="mono">{web.file(i)?.name ?? (src.path ? `${src.path} (choose again)` : "none")}</span>
              </div>
              <FileInput
                inputRef={fileRef}
                onFile={(f) => {
                  web?.setFile(i, f ?? null);
                  edit((x) => x.type === "file" && void (x.path = f?.name ?? ""));
                }}
              />
            </Field>
          ) : (
            <Field label="Capture file" wide>
              <TextInput
                className="mono"
                value={src.path}
                placeholder="/path/to/capture.cu8"
                onChange={(v) =>
                  edit((x) => {
                    if (x.type !== "file") return;
                    x.path = v;
                    x.format = formatFromPath(x.path);
                  })
                }
              />
            </Field>
          ))}
        {src.type === "file" && can("service") && (
          <Field label="Sample format">
            <select value={src.format ?? "cu8"} onChange={(e) => edit((x) => x.type === "file" && void (x.format = e.target.value as "cu8" | "cs16" | "cf32"))}>
              <option value="cu8">cu8 — rtl_sdr (unsigned 8-bit)</option>
              <option value="cs16">cs16 — signed 16-bit</option>
              <option value="cf32">cf32 — float (GNU Radio, UHD)</option>
            </select>
          </Field>
        )}
        {src.type === "file" && <Toggle label="Real-time pace" hint="Off: as fast as it decodes" checked={src.realtime} onChange={(v) => edit((x) => x.type === "file" && void (x.realtime = v))} />}
        {src.type === "stream" && (
          <Field label="Address" hint="MP3 or WAV, http:// or https://" info="A scanner feed's address (Broadcastify's and the like). A login may go in it (https://user:password@host/feed): it is sent, never shown. Its conventional rows are the ones with no frequency; each records the stream's left channel, its right, or both mixed." wide>
            <TextInput className="mono" value={src.url} placeholder="https://…" onChange={(v) => edit((x) => x.type === "stream" && void (x.url = v.trim()))} />
          </Field>
        )}
      </Group>
      {!audio && (
      <Group title="Tuning" hint="What falls in the band is recorded">
        <Field
          label="Center frequency, MHz"
          hint={src.centerHz ? undefined : auto ? <>Auto <Fig v={formatMhz(auto, 4)} u="MHz" /></> : "Auto: nothing left to cover"}
        >
          <DraftInput className="mono" codec={mhz} value={src.centerHz} placeholder={auto ? formatMhz(auto, 4) : "MHz"} onChange={(hz) => edit((x) => void (x.centerHz = hz))} />
        </Field>
        <Field
          label="Sample rate"
          info="How wide a slice of the band the radio takes in: wide enough to hold every channel marked below, and no wider (more costs CPU and USB)."
          hint={
            foundRates && !rateOk(src.rateHz, found) ? (
              <span className="warn-text" title={`This ${radioName(src.type, found)} runs at ${foundRates} MSPS, not ${src.rateHz / 1e6}`}>
                Won&apos;t start · {radioName(src.type, found)}: {foundRates}
              </span>
            ) : src.rateHz > (SOURCE_KINDS[src.type].steadyMax ?? Infinity) ? (
              <span className="warn-text" title="Past 2.4 MSPS an RTL-SDR loses samples without saying so, most of all beside another dongle: fine for a waterfall, not for decoding">
                May drop samples · 2.4 is dependable
              </span>
            ) : foundRates ? (
              `This ${radioName(src.type, found)}: ${foundRates}`
            ) : netError ? (
              <span className="warn-text" title={netError}>
                Can&apos;t ask the server what it runs at
              </span>
            ) : (
              SOURCE_KINDS[src.type].rateHint
            )
          }
        >
          <RateInput
            key={src.type}
            hz={src.rateHz}
            // (A SpyServer that has said what it runs at refuses any other rate: only its own are offered.)
            free={(!!SOURCE_KINDS[src.type].freeRate && !(src.type === "spyserver" && found)) || (src.type === "file" && can("service"))}
            options={sourceRates(src.type, found)}
            onChange={(hz) => edit((x) => void (x.rateHz = hz))}
          />
        </Field>
        {src.type === "bladerf" && (
          <Field label="Filter bandwidth, MHz" info="The analog low-pass filter. Blank: the sample rate. Oversampling sets it itself.">
            <DraftInput className="mono" codec={mhz} value={src.bandwidthHz} placeholder={src.oversample ? "set by oversampling" : formatMhz(src.rateHz, 2)} disabled={!!src.oversample} aria-label="Filter bandwidth, MHz" onChange={(hz) => edit((x) => x.type === "bladerf" && void (x.bandwidthHz = hz))} />
          </Field>
        )}
        <div className="wide">
          <SourceSuggestion c={c} i={i} advice={props.advice ?? null} />
        </div>
        <GuardBand
          c={c}
          i={i}
          fresh={props.fresh}
          onFreshDone={props.onFreshDone}
          shows={(guardHz) =>
            center ? (
              <div className="wide">
                <CoverageBar c={c} center={center} rateHz={src.rateHz} guardHz={guardHz} heard={props.heard} />
              </div>
            ) : null
          }
        />
      </Group>
      )}
      {src.type !== "file" && !audio && (
        <Group
          title="Gain"
          hint={
            <>
              {SOURCE_KINDS[src.type].liveAgc ? "Live, also while recording" : "dB live; AGC from next Start"}
              <Info>
                {airspyGains(src) ? "A preset, or each stage set by hand. " : ""}Too little loses weak signals; too much overloads near strong ones.
                {SOURCE_KINDS[src.type].liveAgc ? "" : " The gain in dB applies at once, also while recording; AGC on or off when recording starts."}
              </Info>
            </>
          }
        >
          {src.type === "rtlsdr" && (
            <Field label="Gain, dB" hint={src.agc ? "Fixed usually works better" : gainText("rtlsdr")} info="Most dongles: 0–49.6 in steps (0.9, 1.4, 2.7 … 49.6); the nearest is used.">
              <div className="row">
                <SliderNumber gain {...gainEnds("rtlsdr")} step={0.1} label="Gain, dB" value={src.gainDb} disabled={src.agc} onChange={(v) => v !== undefined && edit((x) => x.type === "rtlsdr" && void (x.gainDb = v))} />
                <Toggle label="AGC" checked={src.agc} onChange={(v) => edit((x) => x.type === "rtlsdr" && void (x.agc = v))} />
              </div>
            </Field>
          )}
          {src.type === "spyserver" && (
            <>
              <Field label="Gain step" hint="The server's own steps" info="A step of the receiver's gain table, not dB: an Airspy R2 has 0–21, an HF+ 0–8, an RTL-SDR 0–28. It is held to what the server has. Where another client has the receiver, theirs stands.">
                <NumberInput label="Gain step" value={src.gain} onChange={(v) => v !== undefined && edit((x) => x.type === "spyserver" && void (x.gain = Math.max(0, Math.round(v))))} />
              </Field>
              <Field label="Digital gain, dB" hint={src.digitalGainDb === undefined ? "Automatic" : undefined} info="What the server multiplies the stream by before it is quantised for the link, divided out again here so levels don't change. Blank: its usual rule (3 dB a decimation stage, and an Airspy R2's steps below its top). Raise it on an 8-bit stream if weak signals look coarse; too much clips strong ones.">
                <NumberInput label="Digital gain, dB" value={src.digitalGainDb} placeholder="auto" onChange={(v) => edit((x) => x.type === "spyserver" && void (x.digitalGainDb = v === undefined ? undefined : Math.min(60, Math.max(0, Math.round(v)))))} />
              </Field>
            </>
          )}
          {src.type === "usrp" && (
            <Field label="Gain, dB" hint={src.agc ? "AGC: B2xx and E3xx only" : `B200/B210: ${gainText("usrp")}`}>
              <div className="row">
                <SliderNumber gain {...gainEnds("usrp")} step={0.5} label="Gain, dB" value={src.gainDb} disabled={src.agc} onChange={(v) => edit((x) => x.type === "usrp" && void (x.gainDb = v || 0))} />
                <Toggle label="AGC" checked={src.agc} onChange={(v) => edit((x) => x.type === "usrp" && void (x.agc = v))} />
              </div>
            </Field>
          )}
          {src.type === "bladerf" && (
            <Field label="Gain, dB" hint={src.agc ? "Fixed usually works better" : `bladeRF 2.0: about ${gainText("bladerf")}`}>
              <div className="row">
                <SliderNumber gain {...gainEnds("bladerf")} label="Gain, dB" value={src.gainDb} disabled={src.agc} onChange={(v) => edit((x) => x.type === "bladerf" && void (x.gainDb = v ?? 0))} />
                <Toggle label="AGC" checked={src.agc} onChange={(v) => edit((x) => x.type === "bladerf" && void (x.agc = v))} />
              </div>
            </Field>
          )}
          {airspyGains(src) && <AirspyGainFields src={src} edit={edit} />}
          {src.type === "hackrf" && <HackrfGainFields src={src} edit={edit} />}
          {src.type === "soapy" && (
            <>
              <Field label="Gain, dB">
                <div className="row">
                  <NumberInput gain label="Gain, dB" value={src.gainDb ?? undefined} placeholder={src.agc ? "AGC" : "as is"} disabled={src.agc} onChange={(v) => edit((x) => x.type === "soapy" && void (x.gainDb = v ?? null))} />
                  <Toggle label="AGC" checked={src.agc} onChange={(v) => edit((x) => x.type === "soapy" && void (x.agc = v))} />
                </div>
              </Field>
              <GainStages i={i} gains={src.gains} disabled={src.agc} edit={edit} />
            </>
          )}
        </Group>
      )}
      {src.type !== "spyserver" && !audio && (
        <Group title="Frequency correction" hint={<>Crystal error<Info>Its crystal&apos;s error, corrected so channels land where they should.</Info></>}>
          {src.type !== "file" && <PpmField src={src} edit={edit} />}
          <AutoTune c={c} src={src} i={i} edit={edit} />
        </Group>
      )}
    </Card>
  );
}

/** A source's band, with every system's control (tall) and known voice channels (short) inside it. */
function CoverageBar(props: { c: Config; center: number; rateHz: number; guardHz?: number; heard?: Heard }) {
  const { c, center, rateHz } = props;
  const half = usableHalfWidth(rateHz, props.guardHz);
  const lo = center - rateHz / 2;
  const pos = (hz: number) => ((hz - lo) / rateHz) * 100;
  const inside = (hz: number) => reaches({ rateHz, guardHz: props.guardHz }, center, hz);
  const systems = activeSystems(c);
  const ticks: { hz: number; kind: "cc" | "voice"; color: string; label: string; faint?: number }[] = [];
  activeSites(c).forEach(({ sys: x, site }) => {
    const name = siteNameOf(x, site);
    for (const f of site.controlChannelsHz) if (inside(f)) ticks.push({ hz: f, kind: "cc", color: systemColor(c, x.shortName), label: `${name} control channel ${formatMhz(f)} MHz` });
    for (const f of site.voiceChannelsHz) if (inside(f)) ticks.push({ hz: f, kind: "voice", color: systemColor(c, x.shortName), label: `${name} voice ${formatMhz(f)} MHz` });
  });
  // The voice channels a system was heard on (a P25 or SmartNet system's aren't in the config: it
  // grants them on the air): what a rate has to take in. Each system's, in this band and in all.
  const voice = systems.flatMap((x) => {
    const set = new Set(x.sites.filter(siteActive).flatMap((y) => [...y.controlChannelsHz, ...y.voiceChannelsHz]));
    const rows = (props.heard?.[x.shortName] ?? []).filter((h) => !set.has(h.hz));
    if (!rows.length) return [];
    const most = Math.max(...rows.map((h) => h.weight));
    for (const h of rows) if (inside(h.hz)) ticks.push({ hz: h.hz, kind: "voice", color: systemColor(c, x.shortName), faint: 0.35 + 0.65 * (h.weight / most), label: `${x.shortName} voice ${formatMhz(h.hz)} MHz · ${h.weight} calls, 7 days` });
    return [{ name: x.shortName, here: rows.filter((h) => inside(h.hz)).length, all: rows.length }];
  });
  const conv = enabledChannels(c).filter((ch) => inside(ch.freqHz));
  for (const ch of conv) ticks.push({ hz: ch.freqHz, kind: "voice", color: "var(--text)", label: `conventional ${ch.name || formatMhz(ch.freqHz)}` });
  const here = systems.filter((x) => x.sites.filter(siteActive).some((y) => y.controlChannelsHz.some(inside) || y.voiceChannelsHz.some(inside)) || voice.some((v) => v.name === x.shortName && v.here > 0));
  return (
    <div className="stack" style={{ gap: 4 }}>
      <div className="coverage" role="img" aria-label={`Covers ${formatMhz(center - half, 3)} to ${formatMhz(center + half, 3)} MHz`}>
        <div className="usable" style={{ left: `${pos(center - half)}%`, width: `${(2 * half * 100) / rateHz}%` }} />
        {ticks.map((t, k) => (
          <span key={k} className={`tick ${t.kind}`} style={{ left: `${pos(t.hz)}%`, background: t.color, opacity: t.faint }} title={t.label} />
        ))}
      </div>
      <div className="legend">
        <span className="mono">
          {formatMhz(center - half, 3)} – {formatMhz(center + half, 3)} MHz
        </span>
        {here.map((x) => {
          const v = voice.find((y) => y.name === x.shortName);
          return (
            <span key={x.shortName} className="coverage-sys">
              <SystemTag config={c} name={x.shortName} />
              {v && <Fig v={`${v.here}/${v.all}`} u="voice channels" level={v.here < v.all ? "warn" : undefined} title="Of the voice channels it was heard on in the last 7 days, those in this source's band (another source may take the rest)" />}
            </span>
          );
        })}
        {conv.length > 0 && <Fig v={conv.length} u="conventional" />}
        {!here.length && !conv.length && <span>nothing in range</span>}
        {ticks.length > 0 && (
          <span className="coverage-key">
            <i className="cc" /> control <i className="voice" /> voice
          </span>
        )}
      </div>
    </div>
  );
}

/**
 * The Conventional tab: each conventional system — its own short name,
 * channels (or channel file), squelch, names, uploads and recording rules.
 */
/** How many systems there are, of both kinds: their cards are one list (open at first only when it has just one). */
const systemCount = (c: Config) => c.systems.length + c.conventional.length;
/** Every system's card key, as listed: trunked, then conventional. */
const systemKeys = (c: Config) => [...c.systems.map(sysKey), ...c.conventional.map(convKey)];

/** The Systems tab: every system, trunked or conventional, one card each; then what's on the air. */
function SystemsTab(props: { c: Config }) {
  const { c } = props;
  const [fromRr, setFromRr] = useState(false);
  const rrKnown = useSelect((s) => s.radioReference !== null);
  const addTrunked = () =>
    updateConfig((x) => {
      const n = newSystem(x);
      x.systems.push(n);
      addCard(systemKeys(c), sysKey(n, x.systems.length - 1, x.systems));
      // Its site open too, for its control channel.
      setCardOpen(siteKey(n, n.sites[0]), true);
    });
  const addConventional = () =>
    updateConfig((x) => {
      const n = newConventional(x);
      x.conventional.push(n);
      addCard(systemKeys(c), convKey(n, x.conventional.length - 1, x.conventional));
    });
  const fresh = newFound(c, useSelect((s) => s.found));
  const plural = (n: number, what: string) => (n > 0 ? [`${n} ${what}${n === 1 ? "" : "s"}`] : []);
  /** A site just added from the discovered list: its card open, and its system's; the others as they were. */
  const showAdded = (at: { system: number; site: number }, own: boolean) => {
    const { systems } = snapshot().config!;
    const sys = systems[at.system];
    addCard(systemKeys(c), sysKey(sys, at.system, systems));
    setCardOpen(siteKey(sys, sys.sites[at.site]), true);
    showTodo(own ? `sys-${sys.shortName}` : `cc-${sys.shortName}-${at.site}`);
  };
  return (
    <>
      <Section
        title="Systems"
        hint="Trunked · conventional channels"
        actions={
          <>
            <ExpandAll keys={systemKeys(c)} />
            <MenuButton
              label="Add a system"
              items={[
                {
                  label: "Discovered",
                  hint: [...plural(fresh.sites.length, "system"), ...plural(fresh.channels, "channel")].join(" · ") || "Nothing new yet: scan for some",
                  onClick: () => document.getElementById("found")?.scrollIntoView({ behavior: scrollBehavior(), block: "start" }),
                },
                { label: "Trunked", hint: "P25, SmartNet, DMR, NXDN, EDACS, LTR, TETRA", onClick: addTrunked },
                { label: "Conventional", hint: "FM, AM, P25, DMR, NXDN channels", onClick: addConventional },
                { label: "Import…", hint: "A Trunk Recorder config · a directory download", onClick: () => openGuide("import") },
                ...(rrKnown ? [{ label: "From RadioReference…", hint: "Its sites and talkgroups, with your premium login", onClick: () => setFromRr(true) }] : []),
              ]}
            />
            {fromRr && <RadioReferenceAdd onClose={() => setFromRr(false)} />}
          </>
        }
      >
        {c.systems.map((x, i) => (
          <SystemCard key={sysKey(x, i, c.systems)} c={c} i={i} />
        ))}
        {c.conventional.map((x, k) => (
          <ConventionalPanel key={convKey(x, k, c.conventional)} c={c} k={k} />
        ))}
        {systemCount(c) === 0 && <p className="set-empty">No systems yet. Add one, import a Trunk Recorder config, or scan for one below.</p>}
      </Section>
      <SurveyPanel c={c} />
      <FoundPanel c={c} onSetUp={showAdded} />
    </>
  );
}

/**
 * One conventional system: a table editor, bulk add, CSV import / export,
 * and (desktop) a linked CSV file to edit in a spreadsheet instead.
 */
export function ConventionalPanel(props: { c: Config; k: number }) {
  const { c, k } = props;
  const need = useNeed();
  const conv = c.conventional[k];
  const chans = conv.channels;
  const denoiseDb = conv.recording?.denoiseDb ?? c.recording.denoiseDb ?? 0;
  const multi = c.sources.length > 1;
  const name = conv.shortName;
  const dupName = c.conventional.some((x, j) => j !== k && x.shortName === name);
  // A row with no frequency on a stream source (its receiveOn's, else any) is the stream's: the source it's on.
  const named = sourceNames(c);
  const streamOf = (ch: Channel): number | undefined => {
    if (ch.freqHz > 0) return undefined;
    const at = c.sources.findIndex((x) => x.type === "stream" && (!ch.receiveOn?.length || ch.receiveOn.includes(x.id!)));
    return at < 0 ? undefined : at;
  };
  // Adding a stream: its address, as it's typed (null: not adding one).
  const [streamUrl, setStreamUrl] = useState<string | null>(null);
  // Each row's card key (cards.ts): its React key and whose editor is open, as rows come and go and the recorder's copy comes back.
  const rowKey = (ch: Channel, i: number) => chanKey(conv, ch, i);
  const csvRef = useRef<HTMLInputElement>(null);
  const [bulk, setBulk] = useState("");
  const [pending, setPending] = useState<{ name: string; channels: Channel[]; notes: string[] } | null>(null);
  // (Asked in a dialog: whether its data in the store goes too.)
  const [removing, setRemoving] = useState(false);
  // Moving channels to another system: from a row (its card key), or the table's button ("some").
  const [moving, setMoving] = useState<string | null>(null);
  const [filePath, setFilePath] = useState(`${conv.shortName || "conv"}-channels.csv`);
  const linked = can("service") && !!conv.channelFile;
  const [bulkMode, setBulkMode] = useState<Channel["mode"]>("fm");
  const edit = (fn: (x: Conventional) => void) =>
    updateConfig((x) => {
      fn(x.conventional[k]);
    });
  const editRow = (i: number, fn: (ch: Channel) => void) => edit((x) => fn(x.channels[i]));
  const remove = (i: number) => edit((x) => void x.channels.splice(i, 1));
  const heard = useApp().heard;
  const suggest = useNameSuggestions(conv);
  const listId = useId();
  const lists = { tag: `${listId}-tag`, group: `${listId}-group` };
  /** The rows (by card key) whose editor is open. */
  const [editing, setEditing] = useState<Set<string>>(() => new Set());
  const toggleEdit = (id: string) =>
    setEditing((e) => {
      const n = new Set(e);
      if (!n.delete(id)) n.add(id);
      return n;
    });
  // One whose code can't be read opens by itself, and stays open once it can: it's being put right.
  const unreadable = chans.flatMap((ch, i) => ("error" in parseAccess(ch.mode, ch.code ?? "") ? [rowKey(ch, i)] : []));
  useEffect(() => {
    if (unreadable.length) setEditing((e) => (unreadable.every((id) => e.has(id)) ? e : new Set([...e, ...unreadable])));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [unreadable.join("\n")]);
  /** The last row on row i's frequency. */
  const lastOfFreq = (i: number) => chans.reduce((at, o, k) => (sameChannel(o, chans[i]) ? Math.max(at, k) : at), i);
  /** Another row on row i's frequency (after the last of them), for another code — `access` when it is known. */
  const addRule = (i: number, access: AccessParts = { code: "" }) => {
    const ch = chans[i];
    const at = lastOfFreq(i);
    const row: Channel = { freqHz: ch.freqHz, mode: ch.mode, name: "", enabled: true };
    setAccess(row, access);
    if (ch.bandwidthKhz !== undefined) row.bandwidthKhz = ch.bandwidthKhz;
    // Analog: the next free number. Digital: the air's, until one is typed.
    if (!modeInfo(ch.mode).airNamesTalkgroup) row.talkgroup = nextTalkgroup(chans, ch.freqHz);
    if (ch.squelchDb !== undefined) row.squelchDb = ch.squelchDb;
    if (ch.denoiseDb !== undefined) row.denoiseDb = ch.denoiseDb;
    const id = chanKey(conv, row, at + 1);
    // A new rule's editor opens, unless it came with its code.
    if (!access.code && access.matchTalkgroup === undefined) setEditing((e) => new Set(e).add(id));
    edit((x) => void x.channels.splice(at + 1, 0, row));
  };
  const talkgroups = defaultTalkgroups(chans);
  const shared = (i: number) => chans.some((o, k) => k !== i && sameChannel(o, chans[i]));
  const add = (list: Channel[]) => edit((x) => void x.channels.push(...list));
  /** A stream at `url`, as a source, and a row recording it (under the next number no row uses: it has no frequency to be filed under). */
  const addStream = (url: string) => {
    updateConfig((x) => {
      const stream = newStream(url);
      x.sources.push(stream);
      numberSource(x, stream);
      const v = x.conventional[k];
      const talkgroup = Math.max(0, ...v.channels.map((ch) => ch.talkgroup ?? 0)) + 1;
      v.channels.push({ freqHz: 0, mode: "fm", name: "", enabled: true, talkgroup, receiveOn: [stream.id!] });
    });
    setStreamUrl(null);
  };
  const replaceAll = (list: Channel[]) => edit((x) => void (x.channels = list));
  const onCsv = async (f: File | undefined) => {
    if (!f) return;
    const { channels, notes, error } = parseChannelCsv(await f.text());
    if (error) return setNotice(`${f.name}: ${error}`);
    if (!chans.length) {
      replaceAll(channels);
      setNotice(`Read ${channels.length} channel(s) from ${f.name}.${notes.length ? " " + notes.join(" ") : ""}`);
    } else setPending({ name: f.name, channels, notes });
  };
  const exportCsv = () => downloadText(`${conv.shortName || "channels"}-channels.csv`, channelsToCsv(chans));
  const enabled = chans.filter((ch) => ch.enabled).length;
  const todo = useTodosAt(["channels", "squelch", "convunits"], name);

  return (
    <Card
      cardKey={convKey(conv, k, c.conventional)}
      n={systemCount(c)}
      className={conv.enabled ? undefined : "off"}
      id={`need-conv-${name}`}
      head={
        <>
          <div className="set-card-title">
            <h3>{conv.name?.trim() || name || "(no name)"}</h3>
            <span className="set-card-sub">
              {conv.name?.trim() && name ? `${name} · ` : ""}
              <Fig v={chans.length} u={chans.length === 1 ? "channel" : "channels"} />
              {chans.length > 0 && (
                <>
                  {" · "}
                  <Fig v={enabled} u="on" />
                </>
              )}
            </span>
          </div>
          <div className="row set-card-chips">
            <span className="chip kind">Conventional</span>
            {todo > 0 && <span className="chip warn">{todo} to finish</span>}
          </div>
        </>
      }
      actions={
        <>
          <Switch label="Record" checked={conv.enabled} onChange={(v) => edit((x) => void (x.enabled = v))} />
          <IdentifyFcc target={{ conv: k }} what={conv.name || conv.shortName} freqs={[...new Set(chans.map((ch) => ch.freqHz).filter((f) => f > 0))]} fcc={conv.fcc} />
          <button className="btn ghost small" onClick={() => setRemoving(true)}>
            Remove
          </button>
          {removing && (
            <RemoveSystem
              name={name || conv.shortName || "this conventional system"}
              id={conv.id}
              question={`Its ${chans.length} channel${chans.length === 1 ? " goes" : "s go"} with it; its recordings stay on disk.`}
              onRemove={() =>
                updateConfig((x) => {
                  x.conventional.splice(k, 1);
                  forgetNames(x, conv.shortName);
                })
              }
              onClose={() => setRemoving(false)}
            />
          )}
          <FileInput inputRef={csvRef} accept=".csv,text/csv" onFile={(f) => void onCsv(f)} />
        </>
      }
    >
      <Group title="Basics" cols={3}>
        <Field label="Short name" hint={dupName ? "Already used — each needs its own folder" : "Its calls' folder"}>
          <TextInput
            value={conv.shortName}
            onChange={(v) => {
              const to = cleanShortName(v);
              updateConfig((x) => renameSystem(x, x.conventional[k], to));
            }}
          />
        </Field>
        <Field label="Name">
          <TextInput value={conv.name ?? ""} placeholder="County Fire" onChange={(v) => edit((x) => void (v ? (x.name = v) : delete x.name))} />
        </Field>
        <Field needs={need(`squelch-${name}`)} anchor={`squelch-${name}`} label="Squelch, dB" hint={<>Channels' default <Info>dB above the noise floor, {rangeText("Conventional.squelchDb")}. A channel's own Squelch wins.</Info></>}>
          <LimitSlider at="Conventional.squelchDb" label="Squelch, dB" value={conv.squelchDb} onChange={(v) => edit((x) => void (x.squelchDb = within("Conventional.squelchDb", v ?? 8)))} />
        </Field>
        <Toggle
          label="Auto squelch"
          hint="Learns each channel's from what opens it"
          info="Over the hiss, whistles and undecodable carriers a channel opens on, under the traffic it hears; Squelch is the lowest it goes. The Decode page shows each channel's."
          checked={conv.autoSquelch ?? true}
          onChange={(v) => edit((x) => void (x.autoSquelch = v))}
        />
      </Group>
      <FccLicensesGroup
        target={{ conv: k }}
        fcc={conv.fcc}
        foldKey={`fcc:${convKey(conv, k, c.conventional)}`}
        hint={<>Who holds each frequency <Info>Who is licensed on each channel's frequency (they can be different licensees'). Identify looks them up; Motorola P25 channels say theirs on the air.</Info></>}
      />
      <RadioReferenceConventional v={conv} k={k} />
      {chans.some((c) => !modeInfo(c.mode).analog) && (
        <Group title="Talkgroup names" hint={<>Digital channels' <Info>For the talkgroups its P25, DMR and NXDN channels name on the air. A row's own name is for calls filed under its TG Number.</Info></>}>
          <TalkgroupsField sys={conv} />
        </Group>
      )}
      <Group
        title="Channels"
        hint={<>Rows can share a frequency <Info>Each row: a frequency, what it records (tone, NAC, colour code, RAN, slot, talkgroup), the TG Number its calls are filed under, and their names.</Info></>}
        full
        cols={1}
        actions={
          <>
            {!linked && (
              <button className="btn ghost small" onClick={() => csvRef.current?.click()}>
                Import CSV…
              </button>
            )}
            <button className="btn ghost small" disabled={!chans.length} onClick={exportCsv}>
              Export CSV
            </button>
            {!linked && can("drivers") && (
              <button className="btn ghost small" title="An internet feed (MP3 or WAV): added as a source, with a row recording it" onClick={() => setStreamUrl("")}>
                Add a stream
              </button>
            )}
            {!linked && (
              <button className="btn small" onClick={() => add([{ freqHz: 0, mode: bulkMode, name: "", enabled: true }])}>
                Add a channel
              </button>
            )}
          </>
        }
      >
        {streamUrl !== null && (
          <div className="banner">
            <Field label="Stream address" hint="MP3 or WAV, http:// or https://; a login may go in it (user:password@)" wide>
              <TextInput className="mono" value={streamUrl} placeholder="https://…" onChange={(v) => setStreamUrl(v.trim())} />
            </Field>
            <div className="row">
              <button className="btn primary" disabled={!/^https?:\/\/./i.test(streamUrl)} onClick={() => addStream(streamUrl)}>
                Add
              </button>
              <button className="btn ghost" onClick={() => setStreamUrl(null)}>
                Cancel
              </button>
            </div>
          </div>
        )}
        {pending && (
          <div className="banner">
            <div>
              <Fig v={pending.channels.length} u={pending.channels.length === 1 ? "channel" : "channels"} /> in <b>{pending.name}</b>
              {pending.notes.length > 0 && <div className="small muted">{pending.notes.join(" ")}</div>}
            </div>
            <div className="row">
              <button
                className="btn primary"
                onClick={() => {
                  replaceAll(pending.channels);
                  setPending(null);
                }}
              >
                Replace {chans.length}
              </button>
              <button
                className="btn"
                onClick={() => {
                  add(pending.channels);
                  setPending(null);
                }}
              >
                Add to them
              </button>
              <button className="btn ghost" onClick={() => setPending(null)}>
                Cancel
              </button>
            </div>
          </div>
        )}
        {linked && (
          <div className="banner">
            <div>
              From <code>{conv.channelFile}</code> <Info>Re-read each time recording starts</Info>
            </div>
            {conv.channelFileStatus && <div className="small mono">{conv.channelFileStatus}</div>}
            <div className="row">
              <button className="btn" onClick={() => setChannelFile(k, conv.channelFile ?? "")}>
                Reload
              </button>
              <button className="btn ghost" onClick={() => setChannelFile(k, "")} title="Stop reading the file; keep the channels here">
                Unlink
              </button>
            </div>
          </div>
        )}
        {!linked && (
          <Field label="Add frequencies, MHz" hint="Commas or spaces between">
            <div className="row">
              <input className="mono grow" value={bulk} placeholder="154.430, 155.100, 460.125" onChange={(e) => setBulk(e.target.value)} />
              <select value={bulkMode} onChange={(e) => setBulkMode(e.target.value as Channel["mode"])} aria-label="Mode for the added channels">
                {modeOptions()}
              </select>
              <button
                className="btn"
                disabled={!parseFreqList(bulk).length}
                onClick={() => {
                  add(parseFreqList(bulk).map((freqHz) => ({ freqHz, mode: bulkMode, name: "", enabled: true })));
                  setBulk("");
                }}
              >
                Add
              </button>
            </div>
          </Field>
        )}
        {chans.length > 0 && (
          <>
            <MatchLegend modes={new Set(chans.map((c) => c.mode))} />
            {(["tag", "group"] as const).map((f) => (
              <Suggestions key={f} id={lists[f]} values={suggest[f]} />
            ))}
            <TableWrap className="channels-wrap">
              <table className="calls channels">
                <thead>
                  <tr>
                    <th title="Record this channel">On</th>
                    <th>Frequency, MHz</th>
                    <th>Mode</th>
                    <th title="Analog: the channel filter's width">Bandwidth</th>
                    <th title="What the row records: a tone, NAC, colour code or RAN; DMR's slot; a digital mode's talkgroup. Click a row's to change it">Records</th>
                    <th>Name</th>
                    <th title="Calls are filed under it. Empty: digital modes the talkgroup the air names, else the frequency in kHz. The air's is kept in the call's JSON as talkgroup_ota">TG Number</th>
                    <th title="dB above the noise floor">Squelch</th>
                    {multi && <th title="Which source receives it: any that covers it, or just the one picked">Source</th>}
                    <th />
                  </tr>
                </thead>
                <tbody>
                  {chans.map((ch, i) => (
                    <Fragment key={rowKey(ch, i)}>
                    <tr className={`${ch.enabled ? "" : "st-monitoring"}${shared(i) ? " shared-freq" : ""}`}>
                      <td>
                        <input type="checkbox" disabled={linked} checked={ch.enabled} aria-label="Record this channel" onChange={(e) => editRow(i, (x) => void (x.enabled = e.target.checked))} />
                      </td>
                      <td>
                        {streamOf(ch) !== undefined ? (
                          <span className="mono" title={`${named[streamOf(ch)!].title}: its audio, demodulated already (no frequency)`}>
                            {shorten(named[streamOf(ch)!].label)}
                          </span>
                        ) : linked ? (
                          <span className="mono">{mhzCell(ch.freqHz)}</span>
                        ) : (
                          <DraftInput className="mono" codec={mhz} value={ch.freqHz} placeholder="MHz" aria-label="Frequency, MHz" onChange={(hz) => editRow(i, (x) => void (x.freqHz = hz))} />
                        )}
                      </td>
                      <td>
                        <select
                          value={ch.mode}
                          disabled={linked}
                          aria-label="Mode"
                          onChange={(e) =>
                            edit((x) => setChannelMode(x, i, e.target.value as Channel["mode"]))
                          }
                        >
                          {modeOptions(streamOf(ch) !== undefined)}
                        </select>
                      </td>
                      <td>
                        {streamOf(ch) !== undefined ? (
                          <StereoSelect
                            value={ch.stereo}
                            disabled={linked}
                            onChange={(v) =>
                              edit((x) => {
                                // (Rows on one side of it are one channel: they move together.)
                                for (const r of x.channels.filter((o) => sameChannel(o, ch))) {
                                  if (v === "mix") delete r.stereo;
                                  else r.stereo = v;
                                }
                              })
                            }
                          />
                        ) : (
                        <BandwidthSelect
                          ch={ch}
                          disabled={linked}
                          onChange={(khz) =>
                            edit((x) => {
                              // Rows sharing the frequency share it.
                              for (const r of x.channels.filter((o) => sameChannel(o, ch))) {
                                if (khz === undefined) delete r.bandwidthKhz;
                                else r.bandwidthKhz = khz;
                              }
                            })
                          }
                        />
                        )}
                      </td>
                      <td>
                        <MatchLine
                          ch={ch}
                          shared={shared(i)}
                          open={editing.has(rowKey(ch, i))}
                          onToggle={() => toggleEdit(rowKey(ch, i))}
                        />
                      </td>
                      <td>
                        <TextInput value={ch.name} disabled={linked} placeholder="Name" aria-label="Name (alpha tag)" onChange={(v) => editRow(i, (x) => void (x.name = v))} />
                        {(ch.tag || ch.group || ch.description) && (
                          <button type="button" className="row-meta small" title={ch.description || "Its description, tag and category — click to edit"} onClick={() => toggleEdit(rowKey(ch, i))}>
                            {[ch.tag, ch.group].filter(Boolean).join(" · ") || ch.description}
                          </button>
                        )}
                        {ch.autoTune && modeInfo(ch.mode).matchesTalkgroup && (
                          <span className="row-meta small muted" title="Its calls correct the source's frequency error">
                            AutoTune
                          </span>
                        )}
                        {ch.denoiseDb !== undefined && denoises(ch) && (
                          <span className="row-meta small muted" title="Its own, over the system's Recording">
                            Denoise {denoiseText(ch.denoiseDb)}
                          </span>
                        )}
                      </td>
                      <td>
                        <NumberInput
                          narrow
                          disabled={linked}
                          value={ch.talkgroup}
                          placeholder={ch.freqHz ? (modeInfo(ch.mode).airNamesTalkgroup ? "air's" : String(talkgroups[i])) : streamOf(ch) !== undefined ? "needed" : "auto"}
                          label={
                            modeInfo(ch.mode).airNamesTalkgroup
                              ? `TG Number: calls are filed under it; empty: the talkgroup the air names (${ch.freqHz ? talkgroups[i] : "the frequency in kHz"} when it names none)`
                              : "TG Number: calls are filed under it"
                          }
                          onChange={(v) =>
                            editRow(i, (x) => {
                              if (v === undefined || v <= 0) delete x.talkgroup;
                              else x.talkgroup = Math.round(v);
                            })
                          }
                        />
                      </td>
                      <td>
                        <NumberInput
                          narrow
                          disabled={linked}
                          value={ch.squelchDb}
                          placeholder={String(conv.squelchDb)}
                          label="Squelch, dB above noise"
                          onChange={(v) =>
                            editRow(i, (x) => {
                              if (v === undefined) delete x.squelchDb;
                              else x.squelchDb = within("Channel.squelchDb", v);
                            })
                          }
                        />
                      </td>
                      {multi && (
                        <td>
                          <ReceiveOnSelect
                            c={c}
                            ch={ch}
                            onChange={(on) =>
                              edit((x) => {
                                // Rows sharing the frequency share them.
                                for (const r of x.channels.filter((o) => sameChannel(o, ch))) {
                                  if (on === undefined) delete r.receiveOn;
                                  else r.receiveOn = on;
                                }
                              })
                            }
                          />
                        </td>
                      )}
                      <td>
                        <span className="row-actions">
                          <button
                            className="btn ghost small"
                            aria-expanded={editing.has(rowKey(ch, i))}
                            title="Its codes, and its description, tag and category; an analog channel's noise reduction"
                            onClick={() => toggleEdit(rowKey(ch, i))}
                          >
                            Edit
                          </button>
                        {!linked && (
                          <>
                            {ch.freqHz > 0 && modeInfo(ch.mode).addButton && (
                              <button
                                className="btn ghost small"
                                title={`Another ${modeInfo(ch.mode).codeName} on this frequency`}
                                aria-label="Add a row on this frequency"
                                onClick={() => addRule(i)}
                              >
                                {modeInfo(ch.mode).addButton}
                              </button>
                            )}
                            <button className="btn ghost small danger" title="Remove" aria-label="Remove channel" onClick={() => remove(i)}>
                              ×
                            </button>
                          </>
                        )}
                        </span>
                        </td>
                      </tr>
                      {(editing.has(rowKey(ch, i)) || unreadable.includes(rowKey(ch, i))) && (
                        <RowEditor
                          key={`e${ch.mode}`}
                          ch={ch}
                          disabled={linked}
                          lists={lists}
                          onAccess={(p) => editRow(i, (x) => setAccess(x, p))}
                          onName={(f, v) => editRow(i, (x) => void (v ? (x[f] = v) : delete x[f]))}
                          onAutoTune={(on) => editRow(i, (x) => void (on ? (x.autoTune = true) : delete x.autoTune))}
                          onDenoise={(db) => editRow(i, (x) => void (db === undefined ? delete x.denoiseDb : (x.denoiseDb = db)))}
                          denoiseDb={denoiseDb}
                          onMove={() => setMoving(rowKey(ch, i))}
                          onDone={() => setEditing((e) => (e.delete(rowKey(ch, i)) ? new Set(e) : e))}
                          span={multi ? 9 : 8}
                        />
                      )}
                      {ch.freqHz > 0 && lastOfFreq(i) === i && heard[String(Math.round(ch.freqHz))] && (
                        <HeardRow
                          rows={chans.filter((o) => sameChannel(o, ch))}
                          heard={heard[String(Math.round(ch.freqHz))]}
                          linked={linked}
                          onAdd={(p) => addRule(i, p)}
                          span={multi ? 9 : 8}
                        />
                      )}
                    </Fragment>
                    ))}
                  </tbody>
                </table>
              </TableWrap>
            {!linked && (
              <div className="row">
                <span className="spacer" />
                <button className="btn ghost small" title="To another conventional system, or a new one" onClick={() => setMoving("some")}>
                  Move channels…
                </button>
                {moving !== null && <MoveChannels c={c} k={k} start={moving === "some" ? undefined : moving} onClose={() => setMoving(null)} />}
                <button
                  className="btn ghost small danger"
                  onClick={async () => {
                    const card = convKey(conv, k, c.conventional);
                    if (!(await confirmed({ title: `Remove all ${chans.length} conventional channels?`, action: "Remove all" }))) return;
                    updateConfig((x) => {
                      const v = heldIn(x.conventional, card);
                      if (v) v.channels = [];
                    });
                  }}
                >
                  Remove all channels
                </button>
              </div>
            )}
          </>
        )}
        {can("service") && !linked && (
          <Field
            needs={need(`channels-${name}`)}
            anchor={`channels-${name}`}
            label="Channel file"
            hint={<>Optional: edit in a spreadsheet <Info>A CSV, re-read at each start; created from this list if new</Info></>}
          >
            <div className="row">
              <input className="mono grow" value={filePath} placeholder="channels.csv" onChange={(e) => setFilePath(e.target.value)} />
              <button className="btn" disabled={!filePath.trim()} onClick={() => setChannelFile(k, filePath.trim())}>
                Use this file
              </button>
            </div>
          </Field>
        )}
        <details className="help csv-help">
          <summary>CSV format</summary>
          <p className="small">
            A row per channel, under a header row (any order, any case; other columns ignored). Start from <b>Export CSV</b>; Trunk Recorder's channel
            files read as they are.
          </p>
          <pre className="mono small csv-example">{CSV_EXAMPLE}</pre>
          <table className="csv-columns small">
            <thead>
              <tr>
                <th>Column</th>
                <th>What it holds</th>
                <th>Empty</th>
              </tr>
            </thead>
            <tbody>
              {CSV_COLUMNS.map(([col, what, empty]) => (
                <tr key={col}>
                  <td>
                    <code>{col}</code>
                  </td>
                  <td>{what}</td>
                  <td className="muted">{empty}</td>
                </tr>
              ))}
            </tbody>
          </table>
          <ul className="small">
            <li>
              Rows with the same <code>Frequency</code> split it: a transmission goes to the most specific row it fits (one row may give no{" "}
              <code>Code</code>, <code>Slot</code> or <code>Match TG</code>: it takes the rest), else it isn't recorded.
            </li>
            <li>
              <code>Code</code> takes RadioReference's spellings — <code>151.4 PL</code>, <code>023 DPL</code>, <code>293 NAC</code>, <code>CC1 TS2 TG201</code>,{" "}
              <code>RAN 5 TG 201</code> — and a slot or talkgroup in it fills <code>Slot</code> and <code>Match TG</code>.
            </li>
            <li>
              A P25, DMR or NXDN call keeps the talkgroup the air named in its JSON (<code>talkgroup_ota</code>), also when <code>TG Number</code> files it
              under another.
            </li>
            <li>
              Commas, semicolons or tabs; quoted fields; decimal commas (<code>154,43</code>) with semicolons, as Excel writes them in some locales. Blank
              rows and <code>#</code> comments are skipped. A value that can't be read is left empty, and the row is named after reading.
            </li>
            <li>
              From Trunk Recorder: its <code>Tone</code> column reads as <code>Code</code>, and its <code>Squelch</code> (an absolute level) isn't used.
            </li>
          </ul>
        </details>
      </Group>
      {chans.some((ch) => modeInfo(ch.mode).analogReceiver) && (
        <DemodGroup
          conv={conv}
          edit={(fn) =>
            edit((x) => {
              x.demod = { ...x.demod };
              fn(x.demod);
              if (!Object.keys(x.demod).length) delete x.demod;
            })
          }
        />
      )}
      {chans.length > 0 && (
        <Group title="Units" cols={1}>
          <UnitNamesField
            system={conv.shortName}
            value={conv.unitNames}
            anchor={`convunits-${name}`}
            needs={need(`convunits-${name}`)}
            onChange={(u) =>
              edit((x) => {
                if (u) x.unitNames = u;
                else delete x.unitNames;
              })
            }
          />
        </Group>
      )}
      {chans.length > 0 && (
        <Group title="Call path" hint="Each step: where it's set" cols={1}>
          <SystemCallPath system={{ conv: k }} />
          <SystemSignals system={{ conv: k }} />
        </Group>
      )}
      {chans.length > 0 && (
        <Group title="Call rules" hint="This system's own" cols={1}>
          <RecordingOverrides
            c={c}
            foldKey={`rec:${convKey(conv, k, c.conventional)}`}
            name={conv.shortName}
            value={conv.recording}
            onChange={(fn) =>
              edit((x) => {
                x.recording = { ...x.recording };
                fn(x.recording);
                if (!Object.keys(x.recording).length) delete x.recording;
              })
            }
          />
        </Group>
      )}
    </Card>
  );
}

/** An analog channel's filter width: the mode's default, or a preset (or what a file set). */
/** A stream's row: which of its audio it records. */
function StereoSelect(props: { value: Stereo | undefined; disabled: boolean; onChange: (v: Stereo) => void }) {
  return (
    <select value={props.value ?? "mix"} disabled={props.disabled} aria-label="Stereo" title="A stereo stream may carry a channel on each side: which this row records" onChange={(e) => props.onChange(e.target.value as Stereo)}>
      <option value="mix">Both, mixed</option>
      <option value="left">Left</option>
      <option value="right">Right</option>
    </select>
  );
}

function BandwidthSelect(props: { ch: Channel; disabled: boolean; onChange: (khz: number | undefined) => void }) {
  const { ch } = props;
  // (Its analog receiver's: an auto channel's is FM's.)
  const analog = ch.mode === "am" ? "am" : modeInfo(ch.mode).hasFm ? "fm" : undefined;
  if (!analog) return <span className="muted">—</span>;
  const presets = BANDWIDTH_PRESETS[analog];
  const value = ch.bandwidthKhz === undefined ? "" : String(ch.bandwidthKhz);
  const custom = ch.bandwidthKhz !== undefined && !presets.some((p) => p.khz === ch.bandwidthKhz);
  return (
    <select
      value={value}
      disabled={props.disabled}
      aria-label="Bandwidth"
      title={
        analog === "fm"
          ? "The channel filter: narrow for 12.5 kHz channels, wide FM for 25 kHz ones (±5 kHz deviation)."
          : "The channel filter: 8.33 kHz or 25 kHz airband channels, or wide for UHF military air and a transmitter that is off frequency."
      }
      onChange={(e) => props.onChange(e.target.value ? Number(e.target.value) : undefined)}
    >
      <option value="">Default ({defaultBandwidthKhz(ch)} kHz)</option>
      {presets.map((p) => (
        <option key={p.khz} value={p.khz}>
          {p.khz} kHz: {p.label}
        </option>
      ))}
      {custom && <option value={value}>{value} kHz</option>}
    </select>
  );
}

/** A conventional system's demodulation settings, for the analog modes it has; each left at Default is left out. */
function DemodGroup(props: { conv: Conventional; edit: (fn: (d: Demod) => void) => void }) {
  const d = props.conv.demod ?? {};
  const fm = props.conv.channels.some((ch) => modeInfo(ch.mode).hasFm);
  const am = props.conv.channels.some((ch) => ch.mode === "am");
  const set = <K extends keyof Demod>(k: K, v: Demod[K] | undefined) =>
    props.edit((x) => {
      if (v === undefined) delete x[k];
      else x[k] = v;
    });
  const clamp = (v: number | undefined, key: Limited) => (v === undefined ? undefined : within(key, Math.round(v)));
  return (
    <Group title="Demodulation" hint={<>Analog audio <Info>How the analog channels become audio. Default suits most channels; each channel's bandwidth is in its row.</Info></>} cols={3}>
      {fm && (
        <Field label="FM de-emphasis" hint={<>Off if audio is muffled <Info>For channels sent without pre-emphasis: they sound muffled with it</Info></>}>
          <select value={d.fmDeemphasis === false ? "off" : ""} onChange={(e) => set("fmDeemphasis", e.target.value === "off" ? false : undefined)}>
            <option value="">Default (750 µs)</option>
            <option value="off">Off</option>
          </select>
        </Field>
      )}
      {am && (
        <Field label="AM level" hint={<>Follows a fading carrier <Info>How fast the volume follows a fading carrier: Fast keeps an aircraft steady, Slow pumps less on a steady signal</Info></>}>
          <select value={d.amLevel ?? ""} onChange={(e) => set("amLevel", e.target.value === "slow" ? "slow" : undefined)}>
            <option value="">Fast, 50 ms (default): aircraft</option>
            <option value="slow">Slow, 0.5 s: steady signals</option>
          </select>
        </Field>
      )}
      {am && (
        <Field label="AM low cut, Hz" hint="Cuts hum and flutter · 0: off">
          <NumberInput label="AM low cut, Hz" value={d.amLowCutHz} placeholder="200" onChange={(v) => set("amLowCutHz", clamp(v, "Demod.amLowCutHz"))} />
        </Field>
      )}
      <Field label="Squelch open delay, ms" hint={<>Ignores splatter <Info>The carrier must hold this long, so a neighbour's splatter doesn't open it</Info></>}>
        <LimitSlider at="Demod.squelchOpenMs" fallback={30} label="Squelch open delay, ms" value={d.squelchOpenMs} placeholder="30" onChange={(v) => set("squelchOpenMs", clamp(v, "Demod.squelchOpenMs"))} />
      </Field>
      <Field label="Squelch hang, ms" hint={<>Bridges fades <Info>Bridges fades on weak signals; the noise after a transmission is still cut. Live audio runs this much later.</Info></>}>
        <LimitSlider at="Demod.squelchHangMs" fallback={2} label="Squelch hang, ms" value={d.squelchHangMs} placeholder="2" onChange={(v) => set("squelchHangMs", clamp(v, "Demod.squelchHangMs"))} />
      </Field>
    </Group>
  );
}

/** The site-lock inputs, in order. */
/** A site's voice channels: where the radios are placed (with its channel table's), recorded when a grant names one. */
function VoiceChannelsField(props: { site: Site; edit: (fn: (x: Site) => void) => void }) {
  const { site, edit } = props;
  return (
    <Field
      label="Voice channels, MHz"
      hint={
        <>
          Optional · places the radios{" "}
          <Info>
            Auto places the radios over the control channels, then these (and a DMR or NXDN site's channel table). Nothing listens to one until a grant names it, so a site that learns its
            channels from the air still records a channel left out, when a radio reaches it.
          </Info>
        </>
      }
      wide
    >
      <DraftInput className="mono" codec={mhzList} value={site.voiceChannelsHz} placeholder="452.5125, 453.3875" onChange={(list) => edit((x) => void (x.voiceChannelsHz = list))} />
    </Field>
  );
}

function DmrFields(props: { site: Site; edit: (fn: (x: Site) => void) => void }) {
  const { site, edit } = props;
  return (
    <>
      <Field
        label="Watched frequencies, MHz"
        hint={
          <>
            Optional · teaches channel numbers{" "}
            <Info>
              Each is listened to all the time, as the site frequencies are: a call on one is found by its own link control, and a grant naming a channel the table doesn't have is learned from it. To
              place the radios over voice channels without watching them, list them under Voice channels.
            </Info>
          </>
        }
        wide
      >
        <DraftInput
          className="mono"
          codec={mhzList}
          value={site.dmrChannelsHz ?? []}
          placeholder="452.275, 452.300"
          onChange={(list) =>
            edit((x) => {
              if (list.length) x.dmrChannelsHz = list;
              else delete x.dmrChannelsHz;
            })
          }
        />
      </Field>
      <Field label="Colour code">
        <NumberInput
          label="Colour code"
          value={site.colorCode}
          placeholder="auto"
          onChange={(v) =>
            edit((x) => {
              if (v !== undefined && Number.isInteger(v) && v >= 0 && v <= 15) x.colorCode = v;
              else delete x.colorCode;
            })
          }
        />
      </Field>
      <LcnTableField site={site} edit={edit} label="Channel table" hint="Optional · channel=MHz: 101=452.275" placeholder="learned from the air" />
    </>
  );
}

function NxdnFields(props: { sys: System; site: Site; edit: (fn: (x: Site) => void) => void }) {
  const { sys, site, edit } = props;
  const typeD = sys.nxdnType === "typeD";
  return (
    <>
      <Field label="Rate" hint={typeD ? "The repeaters'" : "The control channel's"}>
        <select
          value={site.nxdnRate === "nxdn96" ? "nxdn96" : "nxdn48"}
          onChange={(e) =>
            edit((x) => {
              if (e.target.value === "nxdn96") x.nxdnRate = "nxdn96";
              else delete x.nxdnRate;
            })
          }
        >
          <option value="nxdn48">NXDN48 (6.25 kHz)</option>
          <option value="nxdn96">NXDN96 (12.5 kHz)</option>
        </select>
      </Field>
      <Field label="RAN">
        <NumberInput
          label="RAN"
          value={site.ran}
          placeholder="auto"
          onChange={(v) =>
            edit((x) => {
              if (v !== undefined && Number.isInteger(v) && v >= 0 && v <= 63) x.ran = v;
              else delete x.ran;
            })
          }
        />
      </Field>
      <Field label={typeD ? "More repeaters, MHz" : "Voice frequencies, MHz"} hint={typeD ? "Optional: or list all above" : "Teaches channel numbers"} wide>
        <DraftInput
          className="mono"
          codec={mhzList}
          value={site.nxdnChannelsHz ?? []}
          placeholder="451.0125, 451.0375"
          onChange={(list) =>
            edit((x) => {
              if (list.length) x.nxdnChannelsHz = list;
              else delete x.nxdnChannelsHz;
            })
          }
        />
      </Field>
      <LcnTableField
        site={site}
        edit={edit}
        label="Channel table"
        hint={
          typeD ? (
            "Optional · repeater=MHz: 1=451.0125"
          ) : (
            <>
              Optional · channel=MHz: 20=451.0125{" "}
              <Info>
                A Type-C control channel grants channel numbers. Their frequencies come from this table (RadioReference lists it for many systems), from the site if it uses
                Direct Frequency Assignment, or are learned when the voice frequencies are listed.
              </Info>
            </>
          )
        }
        placeholder={typeD ? "none" : "learned from the air"}
      />
    </>
  );
}

/** A site's `lcnTableHz`: channel number = MHz (DMR, NXDN, EDACS, LTR). */
function LcnTableField(props: { site: Site; edit: (fn: (x: Site) => void) => void; label: string; hint: React.ReactNode; placeholder: string }) {
  const { site, edit } = props;
  return (
    <Field label={props.label} hint={props.hint} wide>
      <DraftInput
        className="mono"
        codec={lcnTable}
        value={site.lcnTableHz ?? {}}
        placeholder={props.placeholder}
        onChange={(t) =>
          edit((x) => {
            if (Object.keys(t).length) x.lcnTableHz = t;
            else delete x.lcnTableHz;
          })
        }
      />
    </Field>
  );
}

/** An EDACS site's channel list (LCN → frequency) and how its control channel is sent. */
function EdacsFields(props: { site: Site; edit: (fn: (x: Site) => void) => void }) {
  const { site, edit } = props;
  return (
    <>
      <LcnTableField
        site={site}
        edit={edit}
        label="Channels (LCNs)"
        hint={
          <>
            LCN=MHz: 1=856.1875, 3=857.7125{" "}
            <Info>
              The control channel grants calls a channel number (LCN); this list (RadioReference has it) turns it into a frequency. Every listed frequency is watched, so a
              list with its numbers mixed up is put right from the air. A call on an LCN whose frequency isn't listed is logged and not recorded.
            </Info>
          </>
        }
        placeholder="1=856.1875, 2=…"
      />
      <Toggle
        label="Extended Addressing (EA)"
        hint="16-bit talkgroups; the log says when a site looks like one"
        checked={!!site.extendedAddressing}
        onChange={(v) =>
          edit((x) => {
            if (v) x.extendedAddressing = true;
            else delete x.extendedAddressing;
          })
        }
      />
      <Toggle
        label="ESK 0xA0"
        hint="Scrambled control channel (some Harris)"
        checked={!!site.esk}
        onChange={(v) =>
          edit((x) => {
            if (v) x.esk = true;
            else delete x.esk;
          })
        }
      />
    </>
  );
}

/** A SmartNet site's band plan (Trunk Recorder's settings). */
function SmartnetFields(props: { site: Site; edit: (fn: (x: Site) => void) => void }) {
  const { site, edit } = props;
  const custom = (site.bandplan ?? "").startsWith("400") || site.bandplan?.toLowerCase() === "obt";
  const setNum = (k: "bandplanBaseHz" | "bandplanSpacingHz" | "bandplanOffset" | "bandplanHighHz", v: number | undefined) =>
    edit((x) => {
      if (v === undefined || v < 0) delete x[k];
      else x[k] = v;
    });
  return (
    <>
      <Field label="Band plan" hint={custom ? undefined : "Not said on the air · a scan's Listen finds it"}>
        <select value={custom ? "400_custom" : (site.bandplan ?? "800_standard")} onChange={(e) => edit((x) => void (x.bandplan = e.target.value))}>
          <option value="800_standard">800 MHz standard</option>
          <option value="800_reband">800 MHz rebanded</option>
          <option value="800_splinter">800 MHz splinter</option>
          <option value="900">900 MHz</option>
          <option value="400_custom">VHF / UHF (custom, OBT)</option>
        </select>
      </Field>
      {custom && (
        <div className="id-grid wide">
          <Field label="Base, Hz" hint="The offset channel's">
            <NumberInput label="Band plan base" placeholder="489087500" value={site.bandplanBaseHz} onChange={(v) => setNum("bandplanBaseHz", v)} />
          </Field>
          <Field label="Spacing, Hz">
            <NumberInput label="Band plan spacing" placeholder="25000" value={site.bandplanSpacingHz} onChange={(v) => setNum("bandplanSpacingHz", v)} />
          </Field>
          <Field label="Offset (channel)">
            <NumberInput label="Band plan offset" placeholder="380" value={site.bandplanOffset} onChange={(v) => setNum("bandplanOffset", v)} />
          </Field>
          <Field label="High, Hz" hint="Top outbound channel">
            <NumberInput label="Band plan high" placeholder="496612500" value={site.bandplanHighHz} onChange={(v) => setNum("bandplanHighHz", v)} />
          </Field>
        </div>
      )}
    </>
  );
}


/** A system's own settings, as a confirm names them: making two systems one keeps the first's (plugin settings: see
 * [`joinPluginSettings`]). */
const SYSTEM_OWN: [keyof System, string][] = [
  ["unitNames", "unit names"],
  ["recording", "recording rules"],
  ["recordTalkgroups", "talkgroups recorded"],
  ["pluginDelays", "plugin delays"],
  ["signals", "signals"],
  ["keys", "keys"],
  ["defaultMode", "default mode"],
];

/** Whether a site's control channels and voice channels land inside a source: chips. */
function SiteCoverage(props: { c: Config; sys: System; sites: Site[] }) {
  const { c, sys } = props;
  const sites = sys.enabled ? props.sites.filter((x) => x.enabled) : [];
  const ccs = sites.flatMap((x) => x.controlChannelsHz);
  const voice = sites.flatMap((x) => x.voiceChannelsHz);
  if (!ccs.length && !voice.length) return null;
  const ccOn = [...new Set(ccs.map((f) => receiverOf(c, sys.shortName, f)).filter((k) => k >= 0))];
  const voiceIn = voice.filter((f) => receiverOf(c, sys.shortName, f) >= 0).length;
  return (
    <>
      {ccs.length > 0 &&
        (ccOn.length ? (
          <span className="chip ok" title={`Control channel on source ${ccOn.map((k) => k + 1).join(", ")}`}>
            CC → {ccOn.map((k) => k + 1).join(", ")}
          </span>
        ) : (
          <span className="chip bad" title="No control channel inside a source">
            CC → none
          </span>
        ))}
      {voice.length > 0 && (
        <span className={`chip ${voiceIn === voice.length ? "ok" : "warn"}`} title={`Voice channels found by the survey: ${voiceIn} of ${voice.length} inside a source`}>
          Voice {voiceIn}/{voice.length}
        </span>
      )}
    </>
  );
}

/** One site of system `i`: folded, its name, Record switch, control channels and coverage; open, how it is followed. */
/** A multi-site system's preferred site: the one whose copy of a call is kept for talkgroups whose row names none. */
function PreferredSite(props: { sys: System; edit: (fn: (x: System) => void) => void }) {
  const { sys, edit } = props;
  const names = sys.sites.map((x) => siteNameOf(sys, x));
  const value = names.find((n) => n.toLowerCase() === sys.preferredSite?.toLowerCase()) ?? "";
  return (
    <Field label="Preferred site" hint={<>Its copy is kept <Info>Its copy of a call is kept unless another site's is clearly cleaner. A talkgroup's Preferred Site comes first.</Info></>}>
      <select value={value} onChange={(e) => edit((x) => void (e.target.value ? (x.preferredSite = e.target.value) : delete x.preferredSite))}>
        <option value="">None: cleanest copy</option>
        {/* (Two sites may have one name while they're being named: each its own.) */}
        {names.map((n, k) => (
          <option key={siteKey(sys, sys.sites[k])} value={n}>
            {n}
          </option>
        ))}
      </select>
    </Field>
  );
}

function SiteCard(props: { c: Config; i: number; k: number; onRemoveSystem: () => void }) {
  const { c, i, k } = props;
  const sys = c.systems[i];
  const site = sys.sites[k];
  const need = useNeed();
  const edit = (fn: (x: Site) => void) => updateConfig((x) => fn(x.systems[i].sites[k]));
  const setExpect = (f: keyof SiteIdentity, v: number | undefined) =>
    edit((x) => {
      x.expect = { ...x.expect };
      if (v === undefined) delete x.expect[f];
      else x.expect[f] = v;
    });
  const name = siteNameOf(sys, site);
  const dupName = sys.sites.some((x, j) => j !== k && siteNameOf(sys, x) === name);
  // The lock, on the fields this protocol states (others are ignored).
  const lockFields = siteLockFields(sys);
  const lockInputs = SYSTEM_KINDS[sys.type].siteLock.filter((x) => lockFields.includes(x.key));
  const lockHex = lockInputs.filter((x) => x.hex).map((x) => x.label);
  const lockedTo: SiteIdentity = Object.fromEntries(lockFields.filter((f) => site.expect[f] != null).map((f) => [f, site.expect[f]]));
  const locked = Object.keys(lockedTo).length > 0;
  // Its to-dos' fields: `site-<system>-<k>`, `cc-<system>-<k>`.
  const at = `${sys.shortName}-${k}`;
  const todo = openTodos(useApp()).filter((t) => t.target === `site-${at}` || t.target === `cc-${at}`).length;
  const typeD = sys.type === "nxdn" && sys.nxdnType === "typeD";
  const remove = async () => {
    if (sys.sites.length === 1) return props.onRemoveSystem();
    const [card, its] = [sysKey(sys, i, c.systems), siteKey(sys, site)];
    if (!(await confirmed({ title: `Remove the site ${name} from ${sys.shortName}?`, action: "Remove" }))) return;
    updateConfig((x) => {
      const s = heldIn(x.systems, card);
      const gone = s && heldIn(s.sites, its);
      // (Its only site now, the others removed meanwhile: a system keeps one.)
      if (!gone || s.sites.length === 1) return;
      if (s.preferredSite?.toLowerCase() === siteNameOf(s, gone).toLowerCase()) delete s.preferredSite;
      takeOut(s.sites, its);
    });
  };
  return (
    <Card
      cardKey={siteKey(sys, site)}
      // Sites start folded.
      n={2}
      className={`site-card${site.enabled ? "" : " off"}`}
      head={
        <>
          <div className="set-card-title">
            <h3>{name}</h3>
            <span className="set-card-sub mono">
              {site.controlChannelsHz.length ? `${site.controlChannelsHz.map((f) => formatMhz(f)).join(", ")} MHz` : "no control channel"}
              {locked ? ` · ${siteAddress(lockedTo, sys.type)}` : ""}
            </span>
          </div>
          <div className="row set-card-chips">
            {todo > 0 && <span className="chip warn">{todo} to finish</span>}
            <SiteCoverage c={c} sys={sys} sites={[site]} />
          </div>
        </>
      }
      actions={
        <>
          <Switch label="Record" checked={site.enabled} onChange={(v) => edit((x) => void (x.enabled = v))} />
          <button className="btn ghost small" onClick={remove}>
            Remove
          </button>
        </>
      }
    >
      <div className="set-group-body cols-2 site-body">
        <Field label="Site name" hint={dupName ? "Another site has it — each needs its own" : "Talkgroups' Preferred Site"}>
          <TextInput
            value={site.name ?? ""}
            placeholder={sys.shortName}
            onChange={(v) =>
              updateConfig((c) => {
                const s = c.systems[i];
                const x = s.sites[k];
                const was = siteNameOf(s, x);
                nameSite(x, v, editedNow());
                // The system's preferred site follows its name.
                if (s.preferredSite?.toLowerCase() === was.toLowerCase()) s.preferredSite = siteNameOf(s, x);
              })
            }
          />
        </Field>
        {(sys.type === "p25" || sys.type === "smartnet") && (
          <Field label={sys.type === "smartnet" ? "P25 voice modulation" : "Modulation"}>
            <select value={site.modulation} onChange={(e) => edit((x) => void (x.modulation = e.target.value as Site["modulation"]))}>
              <option value="auto">Detect</option>
              <option value="fsk4">C4FM (fsk4)</option>
              <option value="qpsk">CQPSK / LSM simulcast (qpsk)</option>
            </select>
          </Field>
        )}
        <Field
          needs={need(`cc-${at}`)}
          anchor={`cc-${at}`}
          label={sys.type === "dmr" ? "Site frequencies, MHz" : typeD || sys.type === "ltr" ? "Repeaters, MHz" : "Control channels, MHz"}
          hint={
            sys.type === "dmr"
              ? "Capacity Plus: every repeater; else control channels"
              : typeD || sys.type === "ltr"
                ? "Every repeater of the site"
                : sys.type === "edacs"
                  ? "List more (or all) if it moves"
                  : "Later ones are fallbacks"
          }
          wide
        >
          <DraftInput
            className="mono"
            codec={mhzList}
            value={site.controlChannelsHz}
            placeholder="857.9875, 858.9875"
            onChange={(list) => edit((x) => void (x.controlChannelsHz = list))}
          />
        </Field>
        {sys.type === "smartnet" && <SmartnetFields site={site} edit={edit} />}
        {sys.type !== "edacs" && sys.type !== "ltr" && !typeD && <VoiceChannelsField site={site} edit={edit} />}
        {sys.type === "dmr" && <DmrFields site={site} edit={edit} />}
        {sys.type === "nxdn" && <NxdnFields sys={sys} site={site} edit={edit} />}
        {sys.type === "edacs" && <EdacsFields site={site} edit={edit} />}
        {sys.type === "ltr" && (
          <LcnTableField
            site={site}
            edit={edit}
            label="Channels (LCNs)"
            hint={
              <>
                LCN=MHz: 1=851.0125, 2=851.5125{" "}
                <Info>
                  Each repeater's logical channel number, as RadioReference lists them. A call names the LCN it is on; a repeater left out is learned from its own
                  words (its idle bursts name it). A talkgroup A-HH-GGG is numbered AHHGGG (1-05-123 is 105123); a Passport talkgroup is its number.
                </Info>
              </>
            }
            placeholder="learned from the air"
          />
        )}
        {lockFields.length > 0 && (
          <details className={`help wide${need(`site-${at}`) ? " needs" : ""}`} id={`need-site-${at}`} open={need(`site-${at}`) ? true : undefined}>
            <summary>
              Site lock {locked ? <span className="chip ok">{siteAddress(lockedTo, sys.type)}</span> : <span className="muted">off</span>}
            </summary>
            <p className="muted small">
              {need(`site-${at}`) && (
                <>
                  <span className="field-needs">{need(`site-${at}`)}</span>{" "}
                </>
              )}
              This site only, not a neighbour · empty: any{" "}
              <Info>
                Follow only a control channel announcing this site; a field its control channel never states is ignored.{" "}
                {lockHex.length ? `${lockHex.join(", ")} in hex.` : "As the control channel says it."}
              </Info>
            </p>
            <div className="id-grid">
              {lockInputs.map((x) => (
                <Field key={x.key} label={x.label}>
                  <NumberInput label={x.label} hex={x.hex} value={site.expect[x.key] ?? undefined} onChange={(v) => setExpect(x.key, v)} />
                </Field>
              ))}
            </div>
            {locked && (
              <button className="btn ghost small" onClick={() => edit((x) => void (x.expect = {}))}>
                Clear the lock
              </button>
            )}
          </details>
        )}
      </div>
    </Card>
  );
}

/** A system's or a conventional system's FCC licenses: only once a frequency has one (Identify, the air, or the config fills it). */
/** Licenses open at first up to this many; more fold to a line (a statewide system can have dozens). */
const FCC_OPEN_UP_TO = 6;

function FccLicensesGroup(props: { target: SystemRef; fcc: FccLicenses | undefined; hint: React.ReactNode; foldKey: string }) {
  const rows = Object.values(props.fcc ?? {});
  if (!rows.length) return null;
  // Folded: who holds them, a line for each call sign (its licensee, how many of the frequencies are its).
  const holders = new Map<string, { name: string; n: number }>();
  for (const l of rows) {
    const h = holders.get(l.callSign) ?? { name: "", n: 0 };
    holders.set(l.callSign, { name: h.name || l.name || "", n: h.n + 1 });
  }
  const summary = (
    <ul className="fcc-summary" aria-label="FCC licenses">
      {[...holders].map(([call, h]) => (
        <li key={call}>
          <span className="mono fcc-call">{call || "—"}</span>
          <span className={h.name ? "fcc-name" : "fcc-name muted"}>{h.name || (call ? "Licensee not looked up" : "No call sign")}</span>
          <Fig v={h.n} u={h.n === 1 ? "frequency" : "frequencies"} />
        </li>
      ))}
    </ul>
  );
  return (
    <Group title="FCC licenses" hint={props.hint} cols={1} fold={{ key: props.foldKey, open: rows.length <= FCC_OPEN_UP_TO, summary }}>
      <FccTable target={props.target} fcc={props.fcc} />
    </Group>
  );
}

/** Which of a system's sites can be heard here: Scan for systems, looking for it. */
function checkSites(sys: System): void {
  const why = findOnAir(lookForSystem(sys));
  if (why) setNotice(`${why} Scan for systems, below, is looking for ${sys.shortName}'s sites when you scan.`);
}

/** Where ETSI's EN 300 395-2 archive is published. */
const ETSI_CODEC_URL = "https://www.etsi.org/deliver/etsi_en/300300_300399/30039502/";

/** A TETRA system's speech codec: found, or (while the recorder has its `noCodec` problem) what to do; calls are followed either way. */
function TetraCodec({ sys }: { sys: System }) {
  const codec = useSelect((x) => x.host?.platform.tetraCodec ?? null, (a, b) => a?.found === b?.found && a?.folder === b?.folder && a?.problem === b?.problem);
  const missing = useSelect((x) => problemsOf(x, "system", sys.id).some((p) => p.what.kind === "noCodec"));
  if (!codec || (!codec.found && !missing)) return null;
  return (
    <div className="field wide" id={`need-${codecTarget(sys.shortName)}`}>
      <span className="field-label">Speech codec</span>
      {!missing ? (
        <span className="tone-ok small">Found: ETSI's tables, in {codec.folder}</span>
      ) : (
        <>
          <span className="warn-text small">Needs setup: TETRA calls are followed, but not recorded.</span>
          <span className="field-hint">
            The codec needs two tables from ETSI's EN 300 395-2 archive, which don't come with the app.{" "}
            On{" "}
            <a href={ETSI_CODEC_URL} target="_blank" rel="noreferrer">
              ETSI's page for it
            </a>
            , open <b>V1.3.3</b> and download <code>en_30039502v010303p0.zip</code> (the version tested). Put the .zip, as it
            is, in this folder; it's found within 30 seconds, and calls are recorded from then on:
          </span>
          <span className="row">
            <code>{codec.folder}</code> <CopyButton text={codec.folder} />
          </span>
          {codec.problem && <span className="field-hint muted">{codec.problem}</span>}
        </>
      )}
    </div>
  );
}

export function SystemCard(props: { c: Config; i: number }) {
  const { c, i } = props;
  const sys = c.systems[i];
  const need = useNeed();
  const app = useApp();
  const plugins = app.plugins?.plugins ?? [];
  const edit = (fn: (x: System) => void) => updateConfig((x) => fn(x.systems[i]));
  const color = systemColor(c, sys.shortName);
  const dupName = c.systems.some((x, k) => k !== i && x.shortName === sys.shortName);
  // Its to-dos on this tab, its sites' among them.
  const todo = openTodos(app).filter((t) => "system" in t.item && t.item.system === sys.shortName && tabOf(t.target) === "systems").length;
  // What it can't be recorded without.
  const lacks = systemLacks(sys);
  // Systems set up apart that announce this one on the air.
  const same = sameOnTheAir(c, app.status?.systems ?? []).flatMap(([a, b]) => (a === sys ? [b] : b === sys ? [a] : []));

  // (Asked in a dialog: whether its data in the store goes too. `true`: removing its only site.)
  const [removing, setRemoving] = useState<boolean | null>(null);
  const remove = (lastSite = false) => setRemoving(lastSite);
  const removed = () =>
    updateConfig((x) => {
      x.systems.splice(i, 1);
      forgetNames(x, sys.shortName);
    });
  const addSite = () => {
    edit((x) => {
      const n = newSiteOf(c, x, {});
      x.sites.push(n);
      setCardOpen(siteKey(x, n), true);
    });
  };
  // The other system's sites move here (each named as its system was, unless it has a name); this one's settings stay,
  // but for plugin settings a site can have of its own (an uploader's system ID): those go to the sites that move.
  const join = async (other: System) => {
    const j = c.systems.indexOf(other);
    const dropped = SYSTEM_OWN.filter(([k]) => other[k] !== undefined && other[k] !== "" && JSON.stringify(other[k]) !== JSON.stringify(sys[k])).map(([, w]) => w);
    const trial = structuredClone(c);
    if (j >= 0) dropped.push(...joinPluginSettings(trial, trial.systems[j], trial.systems[i], plugins).map((name) => `${name} settings`));
    // Its talkgroups come along if this one has none.
    const [theirs, mine] = [app.talkgroups[other.shortName], app.talkgroups[sys.shortName]];
    if (theirs && mine && JSON.stringify(theirs) !== JSON.stringify(mine)) dropped.push("talkgroups");
    const n = other.sites.length;
    const question =
      `Its ${n === 1 ? "site moves" : `${n} sites move`} here and ${other.shortName} is removed; its recordings stay on disk.` +
      (dropped.length ? ` Its ${dropped.join(", ")} ${dropped.length === 1 ? "is" : "are"} dropped: ${sys.shortName}'s are kept.` : "");
    if (j < 0) return;
    const [mineCard, theirCard] = [sysKey(sys, i, c.systems), sysKey(other, j, c.systems)];
    if (!(await confirmed({ title: `Make ${other.shortName} a site${n === 1 ? "" : "s"} of ${sys.shortName}?`, question, action: "Make it one system" }))) return;
    let joined = false;
    updateConfig((x) => {
      const [to, from] = [heldIn(x.systems, mineCard), heldIn(x.systems, theirCard)];
      if (!to || !from) return;
      joined = true;
      for (const s of from.sites) {
        const taken = new Set(to.sites.map((y) => siteNameOf(to, y)));
        const want = s.name?.trim() || from.shortName;
        const site = { ...s, enabled: s.enabled && from.enabled };
        nameSite(site, taken.has(want) ? newSiteName(x, to) : want, undefined);
        to.sites.push(site);
      }
      if (from.enabled) to.enabled = true;
      takeSiteNames(to, from.siteNames ?? []);
      joinPluginSettings(x, from, to, plugins);
      // Plugin settings that named it name this one.
      renameSystemRefs(x, from.shortName, to.shortName, plugins);
      if (!mine) moveNames(from.shortName, to.shortName);
      takeOut(x.systems, theirCard);
      forgetNames(x, from.shortName);
    });
    if (joined) setNotice(`${other.shortName} is a part of ${sys.shortName} now.`);
  };

  return (
    <Card
      cardKey={sysKey(sys, i, c.systems)}
      n={systemCount(c)}
      className={`system-card${sys.enabled ? "" : " off"}`}
      style={{ ["--sys-color" as string]: color }}
      id={`need-sys-${sys.shortName}`}
      head={
        <>
          <SystemDot color={color} />
          <div className="set-card-title">
            <h3>{sys.shortName || "(no name)"}</h3>
            <span className="set-card-sub">
              {sys.name?.trim() ? `${sys.name.trim()} · ` : ""}
              {SYSTEM_KINDS[sys.type].choice}
            </span>
          </div>
          <div className="row set-card-chips">
            <span className="chip kind">Trunked</span>
            {todo > 0 && <span className="chip warn">{todo} to finish</span>}
            {sys.sites.length > 1 && <span className="chip">{sys.sites.length} sites</span>}
            <SiteCoverage c={c} sys={sys} sites={sys.sites} />
          </div>
        </>
      }
      actions={
        <>
          <Switch label="Record" checked={sys.enabled} onChange={(v) => edit((x) => void (x.enabled = v))} />
          <IdentifyFcc target={i} what={sys.name || sys.shortName} freqs={siteFrequencies(sys.sites).map((x) => x.freqHz)} fcc={sys.fcc} />
          {lookForSystem(sys).sites.length > 0 && (
            <button className="btn ghost small" onClick={() => checkSites(sys)} title="Which sites are heard here: the survey listens to each one's control channels">
              Check sites
            </button>
          )}
          <button className="btn ghost small" onClick={() => remove()}>
            Remove
          </button>
          {removing !== null && (
            <RemoveSystem name={sys.shortName} id={sys.id} question={`${removing ? `This is ${sys.shortName}'s only site. ` : ""}Its recordings stay on disk.`} onRemove={removed} onClose={() => setRemoving(null)} />
          )}
        </>
      }
      note={
        (same.length > 0 || lacks) && (
          <div className="set-card-needs">
            {lacks && (
              <div className="banner same-system" role="status">
                <span>
                  <b>To finish:</b> {lacks} {sys.enabled ? "Recording can't start until then." : "Then turn on Record."}
                </span>
              </div>
            )}
            {same.map((other) => (
              <div key={other.shortName} className="banner same-system">
                <span>
                  <b>{other.shortName}</b> announces the same system on the air.
                </span>
                <button className="btn small" onClick={() => join(other)}>
                  Make them one system
                </button>
              </div>
            ))}
          </div>
        )
      }
    >
      <Group title="Basics">
        <Field label="Short name" hint={dupName ? "Already used — each needs its own folder" : "Its calls' folder"}>
          <TextInput
            value={sys.shortName}
            onChange={(v) => {
              const to = cleanShortName(v);
              updateConfig((x) => renameSystem(x, x.systems[i], to));
            }}
          />
        </Field>
        <Field label="Name">
          <TextInput value={sys.name ?? ""} placeholder="County Public Safety" onChange={(v) => edit((x) => void (x.name = v))} />
        </Field>
        <ReceiveOn c={props.c} on={sys.receiveOn} onChange={(on) => edit((x) => void (on ? (x.receiveOn = on) : delete x.receiveOn))} />
        <Field label="Type">
          <select
            value={sys.type}
            onChange={(e) =>
              edit((x) => {
                x.type = systemType(e.target.value);
                if (x.type === "smartnet") for (const y of x.sites) y.bandplan ??= "800_standard";
              })
            }
          >
            {Object.entries(SYSTEM_KINDS).map(([k, { choice }]) => (
              <option key={k} value={k}>
                {choice}
              </option>
            ))}
          </select>
        </Field>
        {sys.type === "tetra" && <TetraCodec sys={sys} />}
        {sys.type === "smartnet" && (
          <Field label="Default voice" hint="Unknown talkgroups, until granted">
            <select value={sys.defaultMode ?? "digital"} onChange={(e) => edit((x) => void (e.target.value === "analog" ? (x.defaultMode = "analog") : delete x.defaultMode))}>
              <option value="digital">P25</option>
              <option value="analog">Analog FM</option>
            </select>
          </Field>
        )}
        {sys.type === "nxdn" && (
          <Field label="NXDN type">
            <select
              value={sys.nxdnType === "typeD" ? "typeD" : "typeC"}
              onChange={(e) =>
                edit((x) => {
                  if (e.target.value === "typeD") x.nxdnType = "typeD";
                  else delete x.nxdnType;
                })
              }
            >
              <option value="typeC">Type-C (control channel)</option>
              <option value="typeD">Type-D / IDAS (no control channel)</option>
            </select>
          </Field>
        )}
        <ShareSystem c={c} i={i} />
      </Group>
      <Group
        title="Sites"
        hint={<>Its control channels <Info>Where the recorder finds it: each site's control channel. A call heard on several sites is saved once.</Info></>}
        foot={
          <button className="btn small" onClick={addSite}>
            Add a site
          </button>
        }
        cols={1}
      >
        {sys.sites.length > 1 && <PreferredSite sys={sys} edit={edit} />}
        <div className="sites-list">
          {sys.sites.map((x, k) => (
            <SiteCard key={siteKey(sys, x)} c={c} i={i} k={k} onRemoveSystem={() => remove(true)} />
          ))}
          {!sys.sites.length && <p className="muted small">No sites yet</p>}
        </div>
      </Group>
      <NeighbourNames c={c} i={i} foldKey={`names:${sysKey(sys, i, c.systems)}`} />
      <FccLicensesGroup
        target={i}
        fcc={sys.fcc}
        foldKey={`fcc:${sysKey(sys, i, c.systems)}`}
        hint={<>Who holds each frequency <Info>Who is licensed on each frequency. Motorola P25 sites say their call signs on the air; Identify looks licensees up. Plugins are told them.</Info></>}
      />
      <RadioReferenceTrunked sys={sys} i={i} />
      <Group title="Talkgroups and units">
        <TalkgroupsField sys={sys} needs={need(`tg-${sys.shortName}`)} anchor={`tg-${sys.shortName}`} />
        <UnitNamesField
          system={sys.shortName}
          value={sys.unitNames}
          anchor={`units-${sys.shortName}`}
          needs={need(`units-${sys.shortName}`)}
          onChange={(u) =>
            edit((x) => {
              if (u) x.unitNames = u;
              else delete x.unitNames;
            })
          }
        />
      </Group>
      <Group
        title="Talkgroups recorded"
        hint={
          <>
            Which talkgroups&apos; calls are saved{" "}
            <Info>
              <ul>
                <li>A talkgroup left out isn&apos;t recorded. Its calls still show, marked Not picked.</li>
                <li>Patched to a recorded talkgroup, it&apos;s recorded with it.</li>
                <li>Rows marked Ignore in the talkgroup file are never recorded.</li>
                <li>Talkgroups missing from the file follow this choice too, then Recording → Unlisted talkgroups.</li>
                <li>Changes apply at the next Start.</li>
              </ul>
            </Info>
          </>
        }
        cols={1}
      >
        <TalkgroupPicker
          label="Talkgroups recorded"
          value={sys.recordTalkgroups}
          names={app.talkgroups[sys.shortName] ?? []}
          onChange={(v) => edit((x) => void (v ? (x.recordTalkgroups = v) : delete x.recordTalkgroups))}
        />
      </Group>
      <Group title="Call path" hint="Each step: where it's set" cols={1}>
        <SystemCallPath system={i} />
        <SystemSignals system={i} />
      </Group>
      <Group title="Call rules" hint="This system's own" cols={1}>
        <RecordingOverrides
          c={c}
          foldKey={`rec:${sysKey(sys, i, c.systems)}`}
          name={sys.shortName}
          sites={sys.sites.length}
          codecs={SYSTEM_KINDS[sys.type].codecs}
          value={sys.recording}
          onChange={(fn) =>
            edit((x) => {
              x.recording = { ...x.recording };
              fn(x.recording);
              if (!Object.keys(x.recording).length) delete x.recording;
            })
          }
        />
      </Group>
    </Card>
  );
}

/**
 * Names for a system's radios: Trunk Recorder's unitTagsFile (loaded into the
 * config) and unitTagsMode — which comes first, these or the aliases radios send.
 */
/** The log (desktop app): Trunk Recorder's options, applied at once. */
function LogPanel(props: { c: Config }) {
  const l: LogSettings = props.c.log ?? defaultLog();
  const set = (patch: Partial<LogSettings>) => updateConfig((x) => void (x.log = { ...l, ...patch }));
  return (
    <section className="set-card">
      <header className="set-card-head">
        <div className="set-card-title">
          <h3>Log</h3>
        </div>
      </header>
      <Group title="Where it goes">
        <Toggle label="To the console" hint="stderr" checked={l.console} onChange={(v) => set({ console: v })} />
        <Toggle label="To the system log" checked={l.syslog} onChange={(v) => set({ syslog: v })} />
        <Toggle label="To files" hint="New daily, or at 100 MB" checked={l.file} onChange={(v) => set({ file: v })} />
        {l.file && (
          <>
            <Field label="Folder" hint="Relative to the config file">
              <TextInput className="mono" value={l.dir} placeholder="logs" onChange={(v) => set({ dir: v })} />
            </Field>
            <Toggle
              label="One file, for logrotate"
              hint="trunk-pro.log"
              info="Never rotated here; SIGHUP reopens it."
              checked={l.syslogFriendly}
              onChange={(v) => set({ syslogFriendly: v })}
            />
          </>
        )}
      </Group>
      <Group title="Format">
        <Field label="Level" hint="debug: + unrecorded calls · trace: + all control" info="--log-level on the command line overrides it.">
          <select value={l.level} onChange={(e) => set({ level: e.target.value as LogSettings["level"] })}>
            {["trace", "debug", "info", "warning", "error", "fatal"].map((v) => (
              <option key={v} value={v}>
                {v}
              </option>
            ))}
          </select>
        </Field>
        <Field label="Decode rate warning, msg/s" hint="Below it: an error · −1: always">
          <NumberInput label="Decode rate warning" value={l.controlWarnRatePerS} onChange={(v) => set({ controlWarnRatePerS: v ?? 10 })} />
        </Field>
        <Field label="Frequencies as">
          <select value={l.frequencyFormat} onChange={(e) => set({ frequencyFormat: e.target.value as LogSettings["frequencyFormat"] })}>
            <option value="mhz">857.987500 MHz</option>
            <option value="hz">857987500 Hz</option>
            <option value="exp">8.579875e+08</option>
          </select>
        </Field>
        <Field label="Talkgroups as">
          <select value={l.talkgroupDisplayFormat} onChange={(e) => set({ talkgroupDisplayFormat: e.target.value as LogSettings["talkgroupDisplayFormat"] })}>
            <option value="id">3747</option>
            <option value="id_tag">3747 (DCFD Disp)</option>
            <option value="tag_id">(DCFD Disp) 3747</option>
          </select>
        </Field>
        <Field label="Colour">
          <select value={l.color} onChange={(e) => set({ color: e.target.value })}>
            <option value="">Console, on a terminal</option>
            <option value="console">Console</option>
            <option value="logfile">Log files</option>
            <option value="all">Both</option>
            <option value="none">None</option>
          </select>
        </Field>
        <Toggle label="States as words" hint="“Monitoring”, not a number" checked={l.statusAsString} onChange={(v) => set({ statusAsString: v })} />
      </Group>
    </section>
  );
}

type BoolRule = { [K in keyof RecordingRules]: RecordingRules[K] extends boolean ? K : never }[keyof RecordingRules];
/** Those that are one of a few words. */
type ChoiceKey = { [K in keyof RecordingRules]: RecordingRules[K] extends string ? (string extends RecordingRules[K] ? never : K) : never }[keyof RecordingRules];
type NumRule = { [K in keyof RecordingRules]: RecordingRules[K] extends number ? K : never }[keyof RecordingRules];

/**
 * The call rules every system follows unless it has its own (the recorder's
 * RecordingOverride), named and described after Trunk Recorder's settings
 * (in brackets). `desktop`: about files, which the browser keeps itself.
 */
type Rule =
  | {
      key: BoolRule;
      kind: "bool";
      label: string;
      hint?: string;
      service?: boolean;
      /** Why it does nothing with these settings (greyed out), if it doesn't. */
      inactive?: (r: RecordingRules) => string | undefined;
      /** What the plugins on (those taking an .m4a, by name) make of it, if anything. */
      note?: (m4aPlugins: string[]) => string | undefined;
      /** A change suggested for a system of `sites` sites with these settings, if any. */
      suggest?: (sites: number, r: RecordingRules) => string | undefined;
    }
  | { key: NumRule; kind: "num"; label: string; hint?: string; zero?: string; service?: boolean; codecs?: readonly CodecName[] }
  | { [K in ChoiceKey]: ChoiceRule<K> }[ChoiceKey]
  | { key: "filenameFormat"; kind: "text"; label: string };

type ChoiceRule<K extends keyof RecordingRules> = {
  key: K;
  kind: "choice";
  label: string;
  options: readonly { value: RecordingRules[K]; label: string; hint: string }[];
  codecs?: readonly CodecName[];
  /** As a switch's. */
  inactive?: (r: RecordingRules) => string | undefined;
};

/** The group shown under Advanced on the Recording tab, and on its own in a system's card. */
const DIGITAL_VOICE = "Digital voice";

const VOCODERS: { value: VocoderName; label: string; hint: string }[] = [
  { value: "standard", label: "Standard", hint: "As the P25 standard plays it" },
  { value: "radio", label: "Radio-like", hint: "Shaped after the radios' own" },
  { value: "enhanced", label: "Enhanced", hint: "Trunk Recorder's; brighter" },
  { value: "mbelib", label: "mbelib", hint: "As DSD plays it" },
];

const RULE_GROUPS: { title: string; hint?: string; rules: Rule[] }[] = [
  {
    title: "What is recorded",
    rules: [
      { key: "recordUnknown", kind: "bool", label: "Unlisted talkgroups", hint: "Not in the talkgroup file" },
      { key: "recordUnitToUnit", kind: "bool", label: "Unit-to-unit calls", hint: "Private, radio to radio" },
      { key: "callTimeoutS", kind: "num", label: "Call timeout, s", hint: "Silence that ends a call" },
      {
        key: "conversationMode",
        kind: "bool",
        label: "Conversations",
        hint: "One call until quiet; off: one per transmission",
        suggest: (sites, r) =>
          sites > 1 && r.conversationMode ? "Suggested: Off, for a system with several sites (keeps each transmission's best copy)" : undefined,
      },
    ],
  },
  {
    title: "Which calls are kept",
    rules: [
      { key: "minCallS", kind: "num", label: "Shortest call, s", hint: "Shorter: deleted, not uploaded", zero: "keep all" },
      {
        key: "minTransmissionS",
        kind: "num",
        label: "Shortest transmission, s",
        hint: "Shorter key-ups dropped",
        zero: "keep all",
      },
      { key: "maxCallS", kind: "num", label: "Longest call, s", hint: "Longer: split, nothing lost", zero: "no limit" },
      { key: "keepSilentCalls", kind: "bool", label: "Calls with no audio", hint: "Encrypted or undecoded" },
      { key: "keepNoiseCalls", kind: "bool", label: "Hiss and whistles", hint: "Analog conventional calls with no speech" },
    ],
  },
  {
    title: "Audio",
    rules: [
      { key: "normalizeAudio", kind: "bool", label: "Even out loudness" },
      {
        key: "normalizeBy",
        kind: "choice",
        label: "Level each",
        options: [
          { value: "call", label: "Call", hint: "Quiet and loud talkers in a call stay so" },
          { value: "transmission", label: "Transmission", hint: "Every talker, and every page's tones, as loud" },
        ],
        inactive: (r) => (r.normalizeAudio ? undefined : "Only with Even out loudness on"),
      },
      { key: "digitalLevelDb", kind: "num", label: "Digital level, dB" },
      { key: "analogLevelDb", kind: "num", label: "Analog level, dB" },
      { key: "denoiseDb", kind: "num", label: "Analog noise reduction, dB", hint: "Steady hiss taken out of analog calls' .m4a (uploads too); the .wav stays as received", zero: "off", service: true },
      { key: "toneSteadyDb", kind: "num", label: "Tone steadiness, dB", hint: "Tone levels must not vary by more than this amount to be detected." },
    ],
  },
  {
    // Matters of taste, and of the radios on a system: which is why each system can have its own.
    title: DIGITAL_VOICE,
    hint: "The decoder that plays it",
    rules: [
      { key: "vocoder", kind: "choice", label: "P25 Phase 1, ProVoice", options: VOCODERS, codecs: ["imbe"] },
      { key: "ambeVocoder", kind: "choice", label: "P25 Phase 2, DMR, NXDN", options: VOCODERS, codecs: ["ambe"] },
      { key: "quietDb", kind: "num", label: "Quieter pauses, dB", hint: "Background between words; radios do 12", zero: "as sent", codecs: ["imbe", "ambe"] },
    ],
  },
  {
    title: "Files",
    rules: [{ key: "filenameFormat", kind: "text", label: "Folders and file names" }],
  },
  {
    // What stays in the recordings folder once the plugins are done with a call (docs/guides/recordings.md).
    title: "Archive",
    hint: "Kept once the plugins are done",
    rules: [
      { key: "archiveWav", kind: "bool", label: "Keep .wav", service: true },
      {
        key: "archiveM4a",
        kind: "bool",
        label: "Keep .m4a",
        hint: "⅒ the WAV's size; needs ffmpeg or afconvert",
        service: true,
        // (An .m4a is made for a plugin that takes one either way: this is only whether it stays.)
        note: (m) => (m.length ? `${m.join(", ")} ${m.length > 1 ? "get" : "gets"} one either way` : undefined),
      },
      { key: "callLog", kind: "bool", label: "Keep call JSON", service: true },
      {
        key: "archiveFilesOnFailure",
        kind: "bool",
        label: "Keep when a plugin fails",
        hint: "Every file, if any plugin fails",
        service: true,
        inactive: (r) => (r.archiveWav && r.archiveM4a && r.callLog ? "Everything is kept anyway" : undefined),
      },
      // (Pager and ACARS channels: a plugin decodes them, and the modem noise is nobody's to hear.)
      { key: "dataOnly", kind: "bool", label: "Data only", hint: "Keep what plugins decode, not the audio; nothing decoded, no call", service: true },
    ],
  },
];

/** Whether `r` does anything for voice in `codecs` (none given: any). */
const speaks = (r: Rule, codecs?: readonly CodecName[]) => !codecs || !("codecs" in r) || !!r.codecs?.some((x) => codecs.includes(x));

const ruleShown = (r: Rule) => !((r.kind === "bool" || r.kind === "num") && r.service && !can("service"));

/** The option `v` is; the first for one that isn't listed. */
const choiceOf = (r: Rule & { kind: "choice" }, v: unknown) => r.options.find((o) => o.value === v) ?? r.options[0];

/** Why `r` does nothing with these settings, if it doesn't. */
const inactive = (r: Rule, s: RecordingRules) => ("inactive" in r ? r.inactive?.(s) : undefined);

function ruleValue(r: Rule, v: Recording[keyof Recording] | undefined): string {
  if (r.kind === "bool") return v ? "on" : "off";
  if (r.kind === "text") return (v as string) || "the usual layout";
  if (r.kind === "choice") return choiceOf(r, v).label;
  return v === 0 && r.zero ? r.zero : String(v);
}

/** Call rules for the whole recorder (the Recording tab): those of `groups`. */
function CallRules(props: { c: Config; groups: typeof RULE_GROUPS }) {
  const r = props.c.recording;
  const m4a = useM4aPlugins().map((p) => p.manifest!.name);
  const set = <K extends keyof RecordingRules>(k: K, v: RecordingRules[K]) => updateConfig((x) => void ((x.recording as RecordingRules)[k] = v));
  return (
    <section className="set-card">
      {props.groups.filter((g) => g.rules.some(ruleShown)).map((g) => (
        <Group key={g.title} title={g.title} hint={g.hint}>
          {g.rules.filter(ruleShown).map((rule) =>
            rule.kind === "bool" ? (
              <Toggle
                key={rule.key}
                label={rule.label}
                hint={inactive(rule, r) ?? rule.note?.(m4a) ?? rule.hint}
                checked={!!r[rule.key]}
                disabled={!!inactive(rule, r)}
                onChange={(v) => set(rule.key, v)}
              />
            ) : rule.kind === "num" ? (
              <Field key={rule.key} label={rule.label} hint={rule.hint}>
                <LimitSlider
                  at={`Recording.${rule.key}`}
                  label={rule.label}
                  value={r[rule.key]}
                  placeholder={rule.zero ? `0 = ${rule.zero}` : undefined}
                  onChange={(v) => set(rule.key, within(`Recording.${rule.key}`, v ?? 0))}
                />
              </Field>
            ) : rule.kind === "choice" ? (
              <Field key={rule.key} label={rule.label} hint={inactive(rule, r) ?? choiceOf(rule, r[rule.key]).hint}>
                <select disabled={!!inactive(rule, r)} value={choiceOf(rule, r[rule.key]).value} onChange={(e) => set(rule.key, e.target.value as RecordingRules[typeof rule.key])}>
                  {rule.options.map((o) => (
                    <option key={o.value} value={o.value}>
                      {o.label}
                    </option>
                  ))}
                </select>
              </Field>
            ) : (
              <FilenameEditor
                key={rule.key}
                label={rule.label}
                value={r.filenameFormat}
                fallback={DEFAULT_FORMAT}
                fallbackName="Trunk Recorder's layout"
                root={can("service") ? props.c.recording.captureDir : undefined}
                onChange={(v) => set("filenameFormat", v.trim() ? v : "")}
              />
            ),
          )}
          {g.title === "Archive" && (!(r.archiveWav || r.archiveM4a) || !r.callLog) && !Object.values(props.c.plugins ?? {}).some((p) => p.copies.some((k) => k.enabled)) && (
            <p className="warn small wide">
              No plugin on: {!(r.archiveWav || r.archiveM4a) && !r.callLog ? "calls" : !r.callLog ? "call JSON" : "call audio"} not saved at all
            </p>
          )}
        </Group>
      ))}
    </section>
  );
}

/** The Recording tab's groups a system's own rules are in, by its card's overrides: those named, and the rest. */
const ARCHIVE_GROUPS = ["Files", "Archive"];
const groupsIn = (titles: string[]) => RULE_GROUPS.filter((g) => titles.includes(g.title));
const CALL_GROUPS = RULE_GROUPS.filter((g) => ![DIGITAL_VOICE, ...ARCHIVE_GROUPS].includes(g.title));

/**
 * `sites`: a trunked system's (its rules' suggestions); none for the conventional channels. `codecs`: those its
 * digital voice comes in, whose rules are shown; none given (conventional channels are of any kind): every one's.
 */
type OverrideProps = { c: Config; value: RecordingOverride | undefined; onChange: (fn: (o: RecordingOverride) => void) => void; sites?: number; codecs?: readonly CodecName[]; foldKey: string; name: string };

/**
 * A system's own call rules (or the conventional channels'), in three: what's
 * recorded and kept (Recording), how its decoded voice sounds (Digital voice),
 * and where its files go and which stay (Archive). Each setting left at Default follows the Recording tab.
 */
function RecordingOverrides(props: OverrideProps) {
  return (
    <>
      <RecordingOverridePanel {...props} title="Recording" anchor={`need-callrules-${props.name}`} groups={CALL_GROUPS} />
      <RecordingOverridePanel {...props} title={DIGITAL_VOICE} groups={groupsIn([DIGITAL_VOICE])} />
      <RecordingOverridePanel {...props} title="Archive" groups={groupsIn(ARCHIVE_GROUPS)} />
    </>
  );
}

function RecordingOverridePanel(props: OverrideProps & { title: string; groups: typeof RULE_GROUPS; anchor?: string }) {
  const { c, value, onChange } = props;
  const own = value ?? {};
  const base = c.recording;
  const set = (k: keyof RecordingOverride, v: RecordingOverride[keyof RecordingOverride] | undefined) =>
    onChange((o) => {
      if (v === undefined) delete o[k];
      else (o as Record<string, unknown>)[k] = v;
    });
  const rules = props.groups.flatMap((g) => g.rules).filter((r) => ruleShown(r) && speaks(r, props.codecs));
  const m4a = useM4aPlugins().map((p) => p.manifest!.name);
  const mine = rules.filter((r) => own[r.key] !== undefined);
  // The settings this system ends up with (its own, else the Recording tab's).
  const effective = { ...base, ...own } as RecordingRules;
  const suggested = (r: Rule) => (r.kind === "bool" && props.sites !== undefined ? r.suggest?.(props.sites, effective) : undefined);
  const suggestions = rules.filter(suggested).length;
  // Where a rule left alone is from, and the way there.
  const fromRecording = { from: "Recording", onShow: () => setSetupTab("recording") };
  if (!rules.length) return null;
  return (
    <Fold
      kind="quiet"
      foldKey={`${props.foldKey}:${props.title}`}
      id={props.anchor}
      className="override"
      head={
        <>
          <b className="fold-name">{props.title}</b>
          {mine.length ? <span className="chip accent">{mine.length} changed</span> : <span className="fold-line">as Recording</span>}
          {suggestions > 0 && <span className="chip warn">{suggestions} suggested</span>}
        </>
      }
      actions={
        mine.length > 0 && (
          <button className="btn ghost small" onClick={() => onChange((o) => rules.forEach((r) => delete o[r.key]))}>
            Reset
          </button>
        )
      }
    >
      <div className="override-grid">
        {rules.map((rule) => {
          const mineNow = own[rule.key] !== undefined;
          const origin = mineNow ? { changed: true, changedTitle: `Changed here · Recording: ${ruleValue(rule, base[rule.key])}` } : fromRecording;
          if (rule.kind === "text")
            return (
              <FilenameEditor
                key={rule.key}
                label={rule.label}
                value={own.filenameFormat ?? ""}
                fallback={base.filenameFormat || DEFAULT_FORMAT}
                fallbackName={base.filenameFormat ? "from Recording" : "Trunk Recorder's layout"}
                root={can("service") ? base.captureDir : undefined}
                onChange={(v) => set("filenameFormat", v.trim() ? v : undefined)}
              />
            );
          const off = inactive(rule, effective);
          return (
            <Field key={rule.key} label={rule.label} origin={origin} hint={suggested(rule) || off || (rule.kind === "bool" && rule.note?.(m4a)) || (rule.kind === "choice" && choiceOf(rule, effective[rule.key]).hint) || undefined}>
              {rule.kind === "bool" ? (
                <select
                  disabled={!!off}
                  value={own[rule.key] === undefined ? "" : own[rule.key] ? "on" : "off"}
                  onChange={(e) => set(rule.key, e.target.value === "" ? undefined : e.target.value === "on")}
                >
                  <option value="">As Recording ({ruleValue(rule, base[rule.key])})</option>
                  <option value="on">On</option>
                  <option value="off">Off</option>
                </select>
              ) : rule.kind === "choice" ? (
                <select disabled={!!off} value={own[rule.key] ?? ""} onChange={(e) => set(rule.key, (e.target.value || undefined) as RecordingRules[typeof rule.key] | undefined)}>
                  <option value="">As Recording ({ruleValue(rule, base[rule.key])})</option>
                  {rule.options.map((o) => (
                    <option key={o.value} value={o.value}>
                      {o.label}
                    </option>
                  ))}
                </select>
              ) : (
                <LimitSlider
                  at={`Recording.${rule.key}`}
                  label={rule.label}
                  value={own[rule.key]}
                  fallback={base[rule.key]}
                  placeholder={String(base[rule.key])}
                  onChange={(v) => set(rule.key, v === undefined ? undefined : within(`Recording.${rule.key}`, v))}
                />
              )}
            </Field>
          );
        })}
      </div>
    </Fold>
  );
}

/**
 * Setup → Data (desktop app): where the recorder keeps what it keeps (the
 * call index, talkgroups, aliases, the radio registry, the dashboard's
 * history) and how much it writes. The store reads most of these only when
 * the app starts: each one saved since says so (the recorder's `appRestart`).
 * What's in it and how big: the dashboard's Platform → Storage.
 */
function DataTab(props: { c: Config }) {
  const st = props.c.storage;
  const waiting = useApp().appRestart;
  // (A setting saved that the store takes only when the app next starts: a chip beside it.)
  const nextStart = (...keys: StoreSetting[]) =>
    keys.some((k) => waiting.includes(k)) && (
      <span className="chip warn" title="Saved · the store takes it when Trunk Recorder Pro next starts">
        Next app start
      </span>
    );
  const set = (patch: Partial<StorageSettings>) => updateConfig((x) => void (x.storage = { backend: "sqlite", url: "", retentionDays: 120, commitSeconds: 300, ...x.storage, ...patch }));
  const low = !!st?.lowWrite;
  const registryRadios = st?.registryRadios ?? 20000;
  // The two optional call indexes: what each finds, what it costs in writes, what's shown without it.
  const indexes = [
    { key: "talkgroupIndex", label: "Talkgroup call history", use: INDEX_USES.calls_system_tg_start, on: st?.talkgroupIndex !== false, cost: "Medium", level: undefined },
    { key: "radioIndex", label: "Radio call history", use: INDEX_USES.transmissions_radio, on: st?.radioIndex !== false, cost: "High", level: "warn" },
  ] as const;
  return (
    <Section title="Data" hint="Kept between runs">
      <section className="set-card">
        <Group
          title="Store"
          hint={
            <>
              Everything but recordings
              <Info>Talkgroups, talker aliases, band plans, the radio registry, the call index and the dashboard&apos;s history. Recordings stay in the recordings folder.</Info>
            </>
          }
        >
          <Field label="Kept in" hint={nextStart("backend")}>
            <select value={st?.backend ?? "sqlite"} onChange={(e) => set({ backend: e.target.value as "sqlite" | "postgres" })}>
              <option value="sqlite">This computer (SQLite)</option>
              <option value="postgres">A PostgreSQL server</option>
            </select>
          </Field>
          {st?.backend === "postgres" && (
            <Field
              label="PostgreSQL connection"
              hint={
                <>
                  {nextStart("url")} One recorder per database or schema
                </>
              }
              wide
            >
              <TextInput className="mono" value={st.url ?? ""} placeholder="postgres://user:password@host/database" onChange={(v) => set({ url: v })} />
            </Field>
          )}
        </Group>
        <Group
          title="Writing less"
          hint={
            <>
              For SD cards and eMMC
              <Info>Each index and commit is writes a card wears out by.</Info>
            </>
          }
        >
          <div className="field wide">
            <span className="field-label">Writes</span>
            <div className="seg small" role="radiogroup" aria-label="Writes">
              <button role="radio" aria-checked={!low} className={low ? "" : "on"} onClick={() => set({ lowWrite: undefined })}>
                Normal
              </button>
              <button role="radio" aria-checked={low} className={low ? "on" : ""} onClick={() => set({ lowWrite: true })}>
                Low-write
              </button>
            </div>
            {nextStart("lowWrite")}
            {low && (
              <Figs
                inline
                items={[
                  // (Saved and not yet in force: said first, so the figures read as what's to come.)
                  waiting.includes("lowWrite") && { k: "From", v: "Next app start", level: "warn" },
                  { k: "Call lists", v: "Recent calls only", title: "No call index" },
                  { k: "Dashboard history", v: "Hourly" },
                  { k: "Commit", v: "Hourly" },
                ]}
              />
            )}
          </div>
          {!low &&
            indexes.map((x) => (
              <div className="field wide index-switch" key={x.key}>
                <div className="row">
                  <Switch label={x.label} checked={x.on} onChange={(v) => set({ [x.key]: v ? undefined : false })} />
                  <Info label={x.label}>
                    Finds {x.use.finds}. Used by {x.use.used}. On a busy system the radio index is most of what the store writes, the talkgroup index about a third as much.
                  </Info>
                  {nextStart(x.key)}
                </div>
                <Figs
                  inline
                  items={[
                    { k: "Writes", v: x.cost, level: x.level },
                    { k: "Off", v: "Recent calls only", title: `Off: ${x.use.without}` },
                  ]}
                />
              </div>
            ))}
          <Field
            label="Write every, s"
            hint={
              <>
                {nextStart("commitSeconds")} Longer: fewer writes
              </>
            }
            info="Calls show at once either way."
          >
            <NumberInput label="Write every, s" value={st?.commitSeconds ?? 300} onChange={(v) => set({ commitSeconds: within("StorageSettings.commitSeconds", Math.round(v ?? 300)) })} />
          </Field>
        </Group>
        <Group
          title="Radio registry"
          hint={
            <>
              Talkgroups and radios heard
              <Info>
                Every talkgroup, radio and pair of radios each system has heard (the Radio page, first-heard alerts). Held in memory, about 2 kB a radio, and saved as it changes. Past either
                limit, what was heard least recently is forgotten, and comes back as new if heard again.
              </Info>
            </>
          }
        >
          <Field
            label="Radios kept, per system"
            hint={registryRadios > 0 ? <>≈ <Fig v={Math.max(1, Math.round((registryRadios * 2) / 1000))} u="MB memory" /> · 0: no limit</> : "No limit but the days"}
            info="Talkgroups: a quarter as many, 5,000 at least."
          >
            <NumberInput label="Radios kept, per system" value={registryRadios} onChange={(v) => set({ registryRadios: Math.max(0, Math.round(v ?? 20000)) })} />
          </Field>
          <Field label="Forget after, days unheard" hint="0: never" info="A talkgroup, radio or pair not heard for this long.">
            <NumberInput label="Forget after, days unheard" value={st?.registryDays ?? 365} onChange={(v) => set({ registryDays: Math.max(0, Math.round(v ?? 365)) })} />
          </Field>
          {!low && (
            <div className="field wide index-switch">
              <div className="row">
                <Switch label="Activity by site" checked={st?.siteActivity !== false} onChange={(v) => set({ siteActivity: v ? undefined : false })} />
                <Info label="Activity by site">
                  For a system of several sites: where each talkgroup is heard (its page's Sites card, the Talkgroups list's most active site), where each radio last affiliated, and which sites use each frequency. A system of one site keeps nothing more either way.
                </Info>
              </div>
              <Figs
                inline
                items={[
                  { k: "Writes", v: "Low", title: "A little more of the registry written each time a talkgroup is heard: a day by hour, the week by day, per site" },
                  { k: "Off", v: "No Sites card" },
                ]}
              />
            </div>
          )}
        </Group>
        <Group title="How long">
          <Field
            label="Call history, days"
            hint={
              <>
                {nextStart("retentionDays")} 0: forever · files untouched
              </>
            }
            info="How long calls stay findable by talkgroup and radio. Their files aren't touched.">
            <NumberInput label="Call history, days" value={st?.retentionDays ?? 120} onChange={(v) => set({ retentionDays: Math.max(0, Math.round(v ?? 120)) })} />
          </Field>
          <Field
            label="Dashboard history, days"
            hint={
              <>
                {nextStart("statsDays")} Hourly · 0: forever
              </>
            }
            info="How far back the dashboard's charts go, kept by the hour.">
            <NumberInput label="Dashboard history, days" value={st?.statsDays ?? 365} onChange={(v) => set({ statsDays: Math.max(0, Math.round(v ?? 365)) })} />
          </Field>
        </Group>
      </section>
      <ManageData />
    </Section>
  );
}

/** The tab showing now (for showTodo, outside React). */
let shownTab: SetupTab = "systems";
const currentTab = () => shownTab;
/** The half of the Plugins tab showing now. */
let shownHalf = "settings";
const currentHalf = () => shownHalf;

/** The setup tabs, in groups by what they're for: what's recorded, where it's kept, who it goes to. */
const TAB_GROUPS: { label: string; tabs: { id: SetupTab; label: string; icon: () => React.ReactNode }[] }[] = [
  {
    label: "Capture",
    tabs: [
      { id: "systems", label: "Systems", icon: IconTower },
      { id: "radios", label: "Radios", icon: IconDongle },
    ],
  },
  {
    label: "Recordings",
    tabs: [
      { id: "recording", label: "Recording", icon: IconFolder },
      { id: "data", label: "Data", icon: IconDatabase },
    ],
  },
  {
    label: "Connections",
    tabs: [
      { id: "access", label: "Access", icon: IconLock },
      { id: "plugins", label: "Plugins", icon: IconPuzzle },
      { id: "interfaces", label: "Interfaces", icon: IconWindow },
    ],
  },
];

/** Whether a setup tab is offered here (by what this build and this user can do). */
const tabOffered = (id: SetupTab) => (id !== "plugins" || can("plugins")) && (id !== "interfaces" || can("interfaces")) && (id !== "access" || can("service")) && (id !== "data" || !web);

/** The setup page's tabs, a group at a time: how many of each, and what an import left to do there. */
function SetupTabs(props: { c: Config; tab: SetupTab; pages: () => React.ReactNode }) {
  const s = useApp();
  const todos = waiting(s);
  const { sites, channels } = newFound(props.c, s.found);
  const fresh = sites.length + channels;
  const count: Record<SetupTab, number | null> = {
    systems: systemCount(props.c),
    radios: props.c.sources.length,
    recording: null,
    access: null,
    data: null,
    plugins: s.plugins ? s.plugins.plugins.length : null,
    interfaces: s.interfaces ? s.interfaces.interfaces.length : null,
  };
  return (
    <div className="setup-bar">
      <ScrollRow as="nav" className="setup-tabs" role="tablist" aria-label="Setup">
        {TAB_GROUPS.map((g) => ({ ...g, tabs: g.tabs.filter((t) => tabOffered(t.id)) }))
          .filter((g) => g.tabs.length)
          .map((g) => (
            <div key={g.label} className="tab-group" role="group" aria-label={g.label}>
              <span className="tab-group-label" aria-hidden="true">
                {g.label}
              </span>
              <div className="tab-group-tabs">
                {g.tabs.map((t) => {
                  const todo = todos.filter((x) => x.target && tabOf(x.target) === t.id).length;
                  return (
                    <button key={t.id} role="tab" aria-selected={props.tab === t.id} className={props.tab === t.id ? "on" : ""} onClick={() => setSetupTab(t.id)}>
                      <t.icon />
                      <span>{t.label}</span>
                      {count[t.id] !== null && <span className="tab-count">{count[t.id]}</span>}
                      {t.id === "systems" && fresh > 0 && (
                        <span className="tab-count found" title={`${fresh} discovered, not set up`}>
                          +{fresh}
                        </span>
                      )}
                      {todo > 0 && (
                        <span className="tab-todo" title={`${todo} to do here`}>
                          {todo}
                        </span>
                      )}
                    </button>
                  );
                })}
              </div>
            </div>
          ))}
      </ScrollRow>
      <div className="setup-tools">
        <SaveStatus />
        <SetupSearch pages={props.pages} />
      </div>
    </div>
  );
}

/**
 * How what's set stands. Whether this browser's changes are saved: each
 * setting typed is saved once it's done (left, or Enter), each switch at
 * once, so this says it took. Then what a saved change still waits for:
 * plugin changes held until Apply, a restart of the recording, the app's
 * next start (the store's settings).
 */
function SaveStatus() {
  const s = useSelect((x) => ({ status: x.saveStatus, error: x.saveError, held: x.held.length, restart: isRecording(x.phase) && x.restartNeeded, app: x.appRestart.length > 0, live: isRecording(x.phase) }));
  const text = { idle: "", saving: "Saving…", saved: s.live && !s.held && !s.restart ? "Saved · live" : "Saved", failed: "Couldn't save" }[s.status];
  const toWaiting = () => document.getElementById("waiting")?.scrollIntoView({ behavior: scrollBehavior(), block: "start" });
  return (
    <>
      {s.held > 0 && (
        <button type="button" className="chip warn" title="Plugin changes held until Apply: show them" onClick={toWaiting}>
          {s.held} not applied
        </button>
      )}
      {s.restart && (
        <button type="button" className="chip warn" title="Some changes take effect when recording next starts: show them" onClick={toWaiting}>
          Restart to apply
        </button>
      )}
      {s.app && (
        <button type="button" className="chip warn" title="Saved · the store takes it when Trunk Recorder Pro next starts" onClick={() => setSetupTab("data")}>
          Next app start
        </button>
      )}
      {text && (
        <span className={`save-status ${s.status}`} role="status" title={s.error ?? undefined}>
          {text}
        </span>
      )}
    </>
  );
}

export function Setup() {
  const s = useApp();
  const c = s.config;
  const tab = s.setupTab;
  shownTab = tab;
  shownHalf = s.storeTab.plugins;
  if (!c) return <p className="muted">Connecting to the recorder…</p>;
  // Every tab's page, for the search to read what's on each (SetupSearch.tsx): drawn out of sight, asking the recorder nothing.
  const pages = () =>
    TAB_GROUPS.flatMap((g) => g.tabs)
      .filter((t) => tabOffered(t.id))
      .map((t) => (
        <div key={t.id} data-tab={t.id} data-tab-label={t.label}>
          <TabPage c={c} tab={t.id} quiet />
        </div>
      ));
  return (
    <div className="setup">
      <WaitingPanel />
      <SetupTabs c={c} tab={tab} pages={pages} />
      <div className="setup-page">
        <TabPage c={c} tab={tab} />
      </div>
    </div>
  );
}

/** One setup tab's page. `quiet`: drawn only to be read (the search's list of settings): its Settings half, nothing looked up. */
function TabPage(props: { c: Config; tab: SetupTab; quiet?: boolean }) {
  const { c, tab } = props;
  const s = useApp();
  // A source just added on the Radios tab (measuring its roll-off is offered).
  const [freshSource, setFreshSource] = useState<string | null>(null);
  // Better centres and rates for the sources, while they're shown.
  const heard = useHeard(tab === "radios" && !props.quiet ? c : null);
  const advice = useSourceAdvice(tab === "radios" && !props.quiet ? c : null, heard);
  const half = props.quiet ? "settings" : undefined;
  return (
    <>
      {tab === "systems" && <SystemsTab c={c} />}

      {tab === "radios" && (
        <Section
          title="Radios"
          actions={
            <>
              <ExpandAll keys={c.sources.map(srcKey)} />
              <button
                className="btn"
                onClick={() => {
                  updateConfig((x) => {
                    const n = newDongle();
                    x.sources.push(n);
                    numberSource(x, n);
                    const card = srcKey(n, x.sources.length - 1, x.sources);
                    addCard(c.sources.map(srcKey), card);
                    setFreshSource(card);
                  });
                }}
              >
                Add a source
              </button>
            </>
          }
        >
          <SourcesAdvice advice={advice} />
          {c.sources.map((x, i) => (
            <SourceCard key={srcKey(x, i, c.sources)} c={c} i={i} advice={advice} heard={heard} fresh={freshSource === srcKey(x, i, c.sources)} onFreshDone={() => setFreshSource(null)} />
          ))}
          <details className="help">
            <summary>Dongle not showing up?</summary>
            {web ? (
              <ul>
                <li>Needs Chrome or Edge (WebUSB).</li>
                <li>
                  <b>Windows:</b> install the WinUSB driver for “Bulk-In, Interface 0” with Zadig.
                </li>
                <li>
                  <b>Linux:</b> add a udev rule giving your user access to USB 0bda:2838 and 0bda:2832, and unload <code>dvb_usb_rtl28xxu</code>.
                </li>
                <li>For several dongles or long unattended runs, the desktop app is sturdier.</li>
              </ul>
            ) : (
              <ul>
                <li>
                  <b>Windows:</b> install the WinUSB driver for “Bulk-In, Interface 0” with Zadig.
                </li>
                <li>
                  <b>Linux:</b> add a udev rule giving your user access to USB 0bda:2838 and 0bda:2832, and unload the DVB driver (<code>sudo rmmod dvb_usb_rtl28xxu</code>) if it holds the dongle.
                </li>
                <li>
                  <b>macOS:</b> works as-is. Quit other SDR apps that hold the dongle.
                </li>
              </ul>
            )}
          </details>
        </Section>
      )}

      {tab === "recording" && (
        <Section title="Recorder">
          <section className="set-card">
            <Group title="Storage">
              {web ? (
                <p className="muted small wide">
                  In this browser; export from <i>Recorded calls</i>
                </p>
              ) : (
                <>
                  <Field label="Recordings folder" wide needs={folderProblem(c.recording.captureDir) ?? undefined} hint={<FolderCheck name="recordings" path={c.recording.captureDir} />}>
                    <TextInput className="mono" value={c.recording.captureDir} onChange={(v) => updateConfig((x) => void (x.recording.captureDir = v))} />
                  </Field>
                  <Toggle
                    label="RAM spool"
                    hint="Upload queue in memory; from next start"
                    info="Calls waiting to upload go to a RAM disk, not the recordings folder: an SSD is spared the writes of calls uploaded, then deleted."
                    checked={c.recording.ramSpool?.enabled ?? false}
                    onChange={(v) => updateConfig((x) => void (x.recording.ramSpool = { sizeMb: 256, ...x.recording.ramSpool, enabled: v }))}
                  />
                  {c.recording.ramSpool?.enabled && (
                    <Field label="RAM spool size, MB" hint="Overflow: the recordings folder">
                      <NumberInput
                        label="RAM spool size, MB"
                        value={c.recording.ramSpool.sizeMb}
                        onChange={(v) => updateConfig((x) => void (x.recording.ramSpool = { ...x.recording.ramSpool!, sizeMb: within("Recording.ramSpool.sizeMb", Math.round(v || 256)) }))}
                      />
                    </Field>
                  )}
                </>
              )}
            </Group>
            <Group title="Recording" cols={3}>
              <Field label="Recorders" hint="Calls recorded at once">
                <NumberInput label="Recorders" value={c.recording.maxRecorders} onChange={(v) => updateConfig((x) => void (x.recording.maxRecorders = within("Recording.maxRecorders", Math.round(v || 32))))} />
              </Field>
              <Field label="Pre-roll, s" hint="Audio before each grant">
                <LimitSlider at="Recording.prerollS" label="Pre-roll, s" value={c.recording.prerollS} onChange={(v) => updateConfig((x) => void (x.recording.prerollS = within("Recording.prerollS", v || 0)))} />
              </Field>
              <Toggle
                label="One copy per multi-site call"
                hint="The cleanest, or the Preferred Site's"
                checked={c.recording.dropDuplicateCalls ?? true}
                onChange={(v) => updateConfig((x) => void (x.recording.dropDuplicateCalls = v))}
              />
            </Group>
            {can("service") && (
              <Group title="Startup">
                <Toggle label="Record when the app starts" checked={c.server.autoStart} onChange={(v) => updateConfig((x) => void (x.server.autoStart = v))} />
              </Group>
            )}
            {can("macIcon") && (
              <Group title="Mac app">
                <Field label="Icon" hint="Its menu shows the recording, Start and Quit">
                  <select value={c.server.macIcon ?? "menuBar"} onChange={(e) => updateConfig((x) => void (x.server.macIcon = e.target.value as Config["server"]["macIcon"]))}>
                    <option value="menuBar">Menu bar</option>
                    <option value="dock">Dock</option>
                    <option value="both">Menu bar and Dock</option>
                    <option value="none">None</option>
                  </select>
                </Field>
              </Group>
            )}
          </section>
        </Section>
      )}
      {tab === "access" && can("service") && <AccessSection c={c} />}
      {tab === "recording" && can("keys") && s.lockable.length > 0 && (
        <Section
          title="Key containers"
          hint={
            <>
              KFDtool containers without a password file
              <Info>Unlocked keys stay in memory until you lock them or the app quits; the password is never saved.</Info>
            </>
          }
        >
          {s.lockable.map((k) => (
            <KeyContainer key={k.name} k={k} />
          ))}
        </Section>
      )}
      {tab === "recording" && (
        <Section title="Call rules" hint="Defaults; each system can override">
          <CallRules c={c} groups={[...CALL_GROUPS, ...groupsIn(ARCHIVE_GROUPS)]} />
        </Section>
      )}
      {tab === "recording" && (
        <Section title="Advanced">
          <CallRules c={c} groups={groupsIn([DIGITAL_VOICE])} />
          {can("service") && (
            <>
              <M4aSettings />
              <SignalTaps />
              <LogPanel c={c} />
            </>
          )}
        </Section>
      )}

      {tab === "data" && !web && <DataTab c={c} />}
      {tab === "plugins" && can("plugins") && <PluginSetupPanel half={half} />}
      {tab === "interfaces" && can("interfaces") && <InterfaceSetupPanel half={half} />}
    </>
  );
}
