// The messages between the interface and the recorder (crates/trunk-pro/src/
// server.rs). The desktop app carries them over a WebSocket; the web build
// carries the same messages between the page and its engine worker.
//
// This file is the protocol's definition for other interfaces too
// (docs/api/README.md). After changing it, run `npm run schema` to update
// docs/api/protocol.schema.json; trunk-pro's tests check what the recorder
// sends against that.

/** I/Q samples as bytes: 8-bit offset, 16-bit signed or 32-bit float (a capture file's, a SpyServer's on the link). */
export type SampleFormat = "cu8" | "cs16" | "cf32";

/** Samples on a radio's link (a USRP's or bladeRF's `wireFormat`): 16-bit, 12-bit packed, or 8-bit IQ; absent, the driver chooses. */
export type WireFormat = "sc16" | "sc12" | "sc8";

/**
 * A radio, or a capture to replay (`type`), its own keys beside the ones every
 * source has: `centerHz`, `rateHz`, `ppm`, and `autoTune`: correct its
 * channels for the frequency error measured on the control channels (Trunk
 * Recorder's autoTune); the error is measured and shown either way. And
 * `guardHz`: left unused at each edge of its band, where the anti-alias filter
 * rolls off (default 75 000; Setup can measure it — `profileSource`). And `name`:
 * what to call it beside its number.
 */
export type Source = (
  /**
   * An RTL-SDR: on USB (`serial` "" = the first free one; or `deviceIndex`, its place among the dongles plugged in,
   * counted from 0, for one with no serial or another's: replugging, a restart or another hub can move it), or on
   * another machine through its `rtl_tcp` server
   * (`address`: `host` or `host:port`, 1234 if left off; nothing to install, and it answers nothing, so what the
   * source says it's set to is what it asked for). `agc`: the tuner's AGC instead of `gainDb`. `biasTee`: power for
   * an LNA on the antenna cable (an RTL-SDR Blog V3 / V4). `bufLen` and `buffers` are USB's: bytes per transfer
   * (Trunk Recorder's buflen), a multiple of 512, 0 = the driver's 16384 bytes; transfers in flight, 0 = the
   * driver's 128 (about 2 MiB). Desktop app only.
   */
  | { type: "rtlsdr"; serial: string; deviceIndex?: number; address?: string; gainDb: number; agc: boolean; biasTee: boolean; bufLen?: number; buffers?: number }
  /**
   * USRP through UHD (desktop app, UHD installed). `args` "" = first found; `agc` the device's AGC (B200/B210).
   * `wireFormat`: samples on the wire, "sc16", "sc12" (B2xx), "sc8"; absent = sc16, or sc12 for a B2xx on USB 2.0 above 8 MSPS.
   */
  | { type: "usrp"; args: string; gainDb: number; agc: boolean; antenna: string; wireFormat?: WireFormat }
  /** Airspy R2 / Mini by the driver built in (desktop app). */
  | ({
      type: "airspy";
      serial: string;
      biasTee: boolean;
      /** 12-bit samples packed on the USB: a quarter less of the bus (default true). */
      packing: boolean;
    } & AirspyGains)
  /** HydraSDR RFOne, by the driver built in (desktop app). `rfPort`: the input, 0 ANT (the one with the bias-T), 1 CABLE1, 2 CABLE2. */
  | ({
      type: "hydrasdr";
      serial: string;
      /** On the ANT input only (the source won't start with it on another). */
      biasTee: boolean;
      /** 12-bit samples packed on the USB (default true). */
      packing: boolean;
      rfPort: number;
    } & AirspyGains)
  /**
   * bladeRF 2.0 micro (xA4 / xA9) or original bladeRF through libbladeRF (desktop app). `serial` "" = the first;
   * `bandwidthHz` the analog filter, 0 = the sample rate; `agc` the board's AGC instead of `gainDb`; `biasTee` bladeRF 2.0 only.
   * `oversample`: the AD9361 at twice its rate, 6.25–122.88 MSPS, with sc8 or sc12 samples (bladeRF 2.0 only; `bandwidthHz` 0).
   * `wireFormat`: samples on the USB, "sc16", "sc12" (packed, no timestamps), "sc8" (bladeRF 2.0 only); absent = sc16,
   * or sc8 oversampling.
   */
  | { type: "bladerf"; serial: string; bandwidthHz: number; gainDb: number; agc: boolean; biasTee: boolean; oversample?: boolean; wireFormat?: WireFormat }
  /**
   * HackRF One, natively (desktop app; nothing to install). `serial` "" = the first. Gain by stage: `lnaDb` the IF LNA
   * 0–40 (8 dB steps), `vgaDb` the baseband VGA 0–62 (2 dB steps), `amp` the +14 dB RF amp; `biasTee` powers an LNA on the antenna port.
   */
  | { type: "hackrf"; serial: string; lnaDb: number; vgaDb: number; amp: boolean; biasTee: boolean }
  /**
   * A receiver another machine publishes with Airspy's `spyserver` (an Airspy R2 / Mini / HF+, or an RTL-SDR behind it; desktop
   * app, nothing to install). `address`: `host` or `host:port` (5555 if left off). `iqFormat`: how its I/Q travels, as a
   * capture file's samples are (`cu8` takes the least of the link). `gain`: the server's own gain step, not dB. `digitalGainDb`: what it multiplies the stream by before
   * quantising it for the link; absent: the reference clients' rule. `rateHz` is one it offers: its top rate halved.
   */
  | { type: "spyserver"; address: string; iqFormat: SampleFormat; gain: number; digitalGainDb?: number }
  /**
   * Any SDR with a SoapySDR module (desktop app). `args` "" = first found ("driver=hackrf,serial=…");
   * `agc` the device's AGC; else `gainDb` overall (null: left as it is), then each stage in `gains`
   * (HackRF LNA / VGA / AMP …); `settings` device settings ("biastee=true").
   */
  | { type: "soapy"; args: string; agc: boolean; gainDb: number | null; gains: Record<string, number>; antenna: string; settings: string }
  | { type: "file"; path: string; realtime: boolean; format?: SampleFormat }
  /**
   * An internet audio stream (desktop app): the HTTP or HTTPS address of an MP3 or WAV feed, someone else's receiver
   * demodulated already. No band and no gain: its conventional rows are the ones with no frequency, each recording its
   * left channel, its right or both (`Channel.stereo`). `url` may carry a login (`https://user:password@host/feed`),
   * sent and never shown (a listen-only page isn't sent it). Its `rateHz` is its audio's, 8000.
   */
  | { type: "stream"; url: string }
) & {
  /** Its number, the same across edits (a serial, an address, a move in the list) and runs: what its series and events, its kept AutoTune score and a system's `receiveOn` name it by. Given by the recorder when it's saved (a browser that adds one takes the next, `nextSourceId`); never reused. */
  id?: number;
  /** Its centre, Hz; 0 = placed over the channels it's for. */
  centerHz: number;
  rateHz: number;
  /** Its frequency error, ppm (a capture's: 0). */
  ppm: number;
  autoTune?: boolean;
  guardHz?: number;
  /** A name for it, shown beside its number ("Source 2 (Whip)"; "Whip", "Multicoupler"); absent: none. It only names it: changing it takes effect while recording. */
  name?: string;
};

export type AirspyGainMode = "linearity" | "sensitivity" | "manual";

/**
 * An Airspy's gain (a HydraSDR's too: the same tuner and tables). `gainStep`: a 0–21 step of the linearity or
 * sensitivity table (`gainMode`); "manual": each stage's step, LNA 0–14, mixer 0–15, VGA 0–15, with `agc` its own on LNA and mixer.
 */
export interface AirspyGains {
  gainMode: AirspyGainMode;
  gainStep: number;
  lnaStep: number;
  mixerStep: number;
  vgaStep: number;
  agc: boolean;
}
/** What names a radio: its serial, device arguments (USRP, SoapySDR), or a server's address (a radio on the network). The recorder's `Device`. */
export type RadioBy = "serial" | "args" | "address";

/**
 * What a radio said it is when it was last opened in this run (by a source, or to ask it: an Airspy or a HydraSDR is,
 * a radio on the network when its address is entered): its `model` ("R2", "Mini", "RFOne", "bladeRF 2.0") and the
 * sample rates it runs at, Hz: only those (`rates`) or any in a span (`rateRange`).
 */
export interface RadioCaps {
  model?: string;
  rates?: number[];
  rateRange?: [number, number];
  /** What it runs at oversampling, Hz, when it can (a bladeRF 2.0's). */
  oversampleRange?: [number, number];
  /** The gains it can be set to, where they aren't its kind's own (an RTL-SDR's tuner behind `rtl_tcp`; a SpyServer's steps, 0 up). */
  gains?: number[];
}

/**
 * The last time this recorder tried to open a radio, something else had it (another program, another recorder): a
 * past observation, not a live state, so it says when (`at`, Unix s) and what the driver said. Forgotten when the
 * radio is tried again and when it's no longer found; never found out by opening it to list it.
 */
export interface Taken {
  at: number;
  why: string;
}

/**
 * A radio found: by its driver (an RTL-SDR on USB, an Airspy, a SoapySDR device…), or on the network where a source
 * names it (an `rtl_tcp` server, a SpyServer). One record for every kind, in the `radios` message, in each driver's
 * order (an RTL-SDR's place among the RTL-SDRs on USB is its index).
 */
export interface FoundRadio {
  /** Its kind: a source's `type`. */
  kind: Source["type"];
  /** What names it; `id`: that name as a source gives it, "" when it has none (a source opens it as the first found). A radio on the network's is the address its source gives. */
  by: RadioBy;
  id: string;
  /** What it's called in a list ("Airspy R2 · SN 735863DC2F650AE3"). */
  label: string;
  /** The USB bus (host controller) it's plugged into: dongles on one share its bandwidth (RTL-SDR). */
  bus?: string;
  /** The SoapySDR driver that found it ("airspy"): a SoapySDR device's. */
  driver?: string;
  /** What it said it is; absent: not opened or asked yet in this run. */
  caps?: RadioCaps;
  /** Why asking it failed (a radio on the network that didn't answer). */
  error?: string;
  /** Something else had it the last time this recorder tried to open it. */
  taken?: Taken;
  /** The source (its `id`) of this recorder's that has it open now: recording, a survey, a roll-off measurement. */
  openBy?: number;
}

/** A driver of the desktop app: whether it's there (a library loaded at run time, or built in) and its library and version or why not; `searched`: its radios were looked for (a USRP's or SoapySDR's search waits for findRadios). */
export interface DriverState {
  available: boolean;
  detail: string;
  searched: boolean;
}
/** A SoapySDR module (one per device family): the drivers it registered, or why it didn't load. */
export interface SoapyModule {
  name: string;
  path: string;
  version: string;
  drivers: string[];
  error: string;
}
/** A SoapyRemote server found on the local network (it announces `_soapy._tcp`). */
export interface SoapyServer {
  /** Its host name ("radiopi.local"). */
  host: string;
  /** Where it's reached, `host:port`. */
  server: string;
  /** The radios it offers, as asked when it was found (absent: not asked, a source uses it). */
  radios?: number;
  /** Why they couldn't be listed (SoapyRemote's client module missing here, among others). */
  error?: string;
}
/** SoapySDR, its modules (null: this SoapySDR, 0.7, can't list them, or it isn't there), where it looks for them, and the SoapyRemote `servers` found on the network. */
export interface SoapyState extends DriverState {
  modules: SoapyModule[] | null;
  searchPaths: string[];
  servers: SoapyServer[];
}
/** Each driver's state, by the kind of source it opens: not radios (those are the `radios` list). */
export interface Drivers {
  usrp: DriverState;
  /** Built in: always available. */
  hackrf: DriverState;
  airspy: DriverState;
  hydrasdr: DriverState;
  bladerf: DriverState;
  soapy: SoapyState;
}

/**
 * A conventional channel. `talkgroup` (TG Number) is what calls are filed
 * under; absent: the talkgroup the air names (P25, DMR, NXDN), else the
 * frequency in kHz. `squelchDb` defaults to the section's.
 */
export interface Channel {
  /** Hz; 0: a stream's row, received on a stream source (`receiveOn` names it), filed under its `talkgroup` (needed: no frequency to file under). */
  freqHz: number;
  mode: "fm" | "am" | "p25" | "dmr" | "nxdn48" | "nxdn96" | "auto";
  name: string;
  talkgroup?: number;
  /** The code it records: FM's CTCSS tone or DCS code ("151.4", "D023N"), P25's NAC ("293"), DMR's colour code ("1"), NXDN's RAN ("5"); absent / "": any. */
  code?: string;
  /** DMR: record only this slot (1, 2). */
  slot?: number;
  /** P25, DMR, NXDN: record only transmissions naming this talkgroup. */
  matchTalkgroup?: number;
  description?: string;
  tag?: string;
  group?: string;
  /** Its own open threshold, dB above the noise floor (as its system's `squelchDb`). */
  squelchDb?: number;
  /** FM / AM: the channel filter's width, kHz; absent = the mode's (FM 11, AM 11 or 16 from 225 MHz). */
  bandwidthKhz?: number;
  enabled: boolean;
  /** The sources it may be received on, by their `id` (wherever they are in `sources`, whatever they are set to); absent: any that reaches it. Rows sharing a frequency share them. */
  receiveOn?: number[];
  /** Digital rows: its calls' carrier offsets score its source's AutoTune (a repeater output to trust, not radios on simplex). Absent: off. */
  autoTune?: boolean;
  /** A stream's row: which of its audio channels it records; absent: both, mixed. */
  stereo?: Stereo;
  /** FM, AM and auto (its analog calls): the steady noise in its calls' .m4a, those plugins upload too, is reduced by up to this, whole dB, in place of its system's `denoiseDb`; 0: not on this channel; absent: as its system. The .wav and live audio stay as received. */
  denoiseDb?: number;
}

/** Which of a stream's channels a row records. */
export type Stereo = "mix" | "left" | "right";

/** How a conventional system's analog channels are demodulated; each left out is the default. */
export interface Demod {
  /** FM: undo 750 µs pre-emphasis (default true). */
  fmDeemphasis?: boolean;
  /** AM: how fast the level follows the carrier (default fast: 50 ms; slow: 0.5 s). */
  amLevel?: "fast" | "slow";
  /** AM: audio high-pass corner, Hz (default 200; 0 = none). */
  amLowCutHz?: number;
  /** Carrier held this long before the audio opens, ms (default 30). */
  squelchOpenMs?: number;
  /** Audio kept open this long after the carrier goes, ms (default 2). */
  squelchHangMs?: number;
}

/** Who is licensed on a frequency: its call sign, who holds it (as the FCC has it; absent: not looked up), and where that came from: the user (never replaced), the air (a Motorola base station ID), or a license lookup. */
export interface FccLicense {
  callSign: string;
  name?: string;
  from?: "user" | "air" | "lookup";
}
/** A system's FCC licenses by frequency (Hz on the 6.25 kHz raster, as a string). Optional, for reference; plugins are told them. */
export type FccLicenses = Record<string, FccLicense>;

/** A system's record in the community directory: its ID. (Its version and when it was last shared are kept beside the config, not in it.) */
export interface DirectoryLink {
  id: string;
}

/** A system's RadioReference system: its `sid` (the number in its page's address), and whether its talkgroups are taken again each day. */
export interface RadioReferenceLink {
  sid: number;
  keepUpdated?: boolean;
}

/** A conventional system's RadioReference subcategories (each `scid`, the number in its page's address: a county's or agency's Fire, Law Dispatch …), and whether their channels are taken again each day. */
export interface RadioReferenceChannels {
  subcats: number[];
  keepUpdated?: boolean;
}

/** Whose RadioReference login the recorder keeps (never the login), and until when it's premium (as RadioReference writes the date). */
export interface RadioReferenceAccount {
  username: string;
  premiumUntil: string;
}

/** A RadioReference trunked system a search by System ID found. */
export interface RadioReferenceFoundSystem {
  sid: number;
  name: string;
  city: string;
  /** When it was last changed there ("": not said). */
  updated: string;
}

/** One of a RadioReference site's frequencies: its LCN (EDACS's, LTR's, DMR's) when it gives one, whether it's marked a control channel (or an alternate one), DMR's colour code. */
export interface RadioReferenceFreq {
  hz: number;
  lcn?: number;
  control: boolean;
  colorCode?: number;
}

/** One of a RadioReference system's sites: its numbers, name, where it is (when said), its frequencies; SmartNet 800 MHz's band plan (rebanded, splinter). */
export interface RadioReferenceSite {
  rfss: number | null;
  site: number | null;
  nac: number | null;
  name: string;
  lat: number | null;
  lon: number | null;
  freqs: RadioReferenceFreq[];
  rebanded: boolean;
  splinter: boolean;
}

/** A RadioReference trunked system, to add: its kind in RadioReference's words and as the recorder's (null: one it doesn't know by them), its System IDs, sites and talkgroups. */
export interface RadioReferenceSystem {
  sid: number;
  name: string;
  city: string;
  rrType: string;
  kind: NonNullable<System["type"]> | null;
  nxdnType: "typeC" | "typeD" | null;
  sysIds: { sysId: number; wacn: number | null }[];
  sites: RadioReferenceSite[];
  talkgroups: Talkgroup[];
}

/** What taking a list into a system's talkgroups did: added, given new names, names kept (yours), dropped (gone from the list). */
export interface MergedRows {
  added: number;
  updated: number;
  kept: number;
  removed: number;
}

/** One talkgroup taking a list would do something with: `was` as it is (absent: added), `theirs` with the list's names (absent: removed; `kept`: what the list calls it, yours staying). */
export interface RowChange {
  change: "added" | "updated" | "kept" | "removed";
  was?: Talkgroup;
  theirs?: Talkgroup;
}

/** What taking a system's names from RadioReference would do; nothing of it is kept. */
export interface RadioReferencePreview {
  sid: number;
  /** The RadioReference system's name and city. */
  name: string;
  city: string;
  merged: MergedRows;
  changes: RowChange[];
  /** The whole list as it would be, each row with its origin (setTalkgroups takes it, with no `from`). */
  talkgroups: Talkgroup[];
  /** The sites it would name: each one's place in the system's `sites`, its name now ("": none), RadioReference's. */
  sites: { site: number; was: string; name: string }[];
}

/** What a system has taken from RadioReference, and how its last try went. */
export interface RadioReferenceUpdated {
  /** The trunked system taken from (0: a conventional system's, from `subcats`). */
  sid: number;
  /** The subcategories a conventional system's channels came from. */
  subcats?: number[];
  /** When it was last tried (Unix s). */
  at: number;
  /** When it was last taken (Unix s; 0: never): `at`, unless that one failed. */
  succeededAt: number;
  /** What it did when it was last taken. */
  merged: MergedRows;
  /** Sites given RadioReference's names. */
  sitesNamed: number;
  /** Why the last try didn't (the list is as it was). */
  error?: string;
}

/** RadioReference as the recorder has it: the login's account (absent: signed out), whether this build has an app key (else signing in takes one), each linked system's last update by the system's `id`. */
export interface RadioReferenceStatus {
  account?: RadioReferenceAccount;
  appKey: boolean;
  updates: Record<string, RadioReferenceUpdated>;
}

/** A shared system's sharing: no FCC call sign yet (not shared until it has one), waiting (to decode it a while first), shared (when last), or its last error, until a share is taken. */
export interface ShareStatus {
  state: "needsCallSign" | "waiting" | "shared" | "error";
  lastShared: number | null;
  error: string | null;
  /** When a share that failed is tried again by itself, Unix s (`shareNow`: at once); null while it's being tried, and when none failed. */
  retryS?: number | null;
}

/** A kind of system, as the recorder names it (`SystemKind`; the server's tests check the list; "other": one a newer version names). */
export type SystemKindName = "p25" | "smartnet" | "dmr" | "nxdn" | "edacs" | "ltr" | "tetra" | "conventional" | "other";

/** What a channel's voice is, as the recorder names it (`VoiceMode`; the server's tests check the list). */
export type VoiceModeName = "p25" | "p25_phase2" | "dmr" | "nxdn48" | "nxdn96" | "provoice" | "tetra" | "fm" | "am";

/** A vocoder's frames, as the recorder names it (`Codec`; the server's tests check the list). */
export type CodecName = "imbe" | "ambe" | "acelp";

/** What a signal the survey found is, as the recorder names it (`survey::Kind`; the server's tests check the list). */
export type SurveyKind = "control" | "smartnet" | "edacs" | "tetra" | "p25" | "dmrControl" | "dmr" | "nxdnControl" | "nxdn" | "fm" | "am" | "other";

/**
 * A site's identity (NAC, WACN, System ID are hex on the air): what a site in
 * the config expects (absent: any), and what a control channel said of itself
 * in status and the survey (absent: not heard yet). Compare with `!= null`.
 * P25 states nac…site; SmartNet sysId, site; DMR colorCode (Tier III also
 * network, site, as sent); NXDN ran (Type-C also sysId, its system, and site);
 * TETRA mcc, network (its MNC), colorCode and site (its location area). A
 * neighbour's address (`AdjacentSite`) is written the same way.
 */
export interface SiteIdentity {
  nac?: number | null;
  wacn?: number | null;
  sysId?: number | null;
  rfss?: number | null;
  site?: number | null;
  colorCode?: number | null;
  mcc?: number | null;
  network?: number | null;
  ran?: number | null;
}

/** A SmartNet band plan the survey learned, in Trunk Recorder's names (Hz; offset a channel number). */
export interface SmartnetBandplan {
  /** "800_standard" | "800_reband" | "800_splinter" | "900" | "400_custom". */
  bandplan: string;
  bandplanBaseHz?: number;
  bandplanSpacingHz?: number;
  bandplanOffset?: number;
  bandplanHighHz?: number;
}

/**
 * A trunked system: its talkgroups, radios, rules and plugin settings, and
 * the sites it is recorded from — each a control channel to follow. A call
 * heard on several of its sites is one call (saved once, from the site that
 * heard it best).
 */
export interface System {
  /** Its number, the same across renames (the store keeps everything of it by this). Given by the recorder when it's saved; never reused. */
  id?: number;
  shortName: string;
  /** What people call it ("County Public Safety"); the short name is its folder. */
  name?: string;
  /** The sources its channels may be received on, by their `id` (wherever they are in `sources`, whatever they are set to); absent: any that reaches them. */
  receiveOn?: number[];
  /** Its FCC licenses by frequency (control, voice): see FccLicenses. */
  fcc?: FccLicenses;
  /** Share it with the community directory (trunkrecorder.pro/directory): its sites, channels, the
   *  talkgroups heard (numbers, how often, encrypted), and the names below unless switched off. P25, SmartNet, DMR and NXDN. */
  share?: boolean;
  /** Its shares say the names its sites were given too (absent: yes, once `share` is on). */
  shareSiteNames?: boolean;
  /** Its shares say its name and its talkgroups' names (alpha tags, descriptions, tags, groups, modes, priorities), each row with where it came from: typed, a file, RadioReference (absent: yes, once `share` is on). */
  shareTalkgroups?: boolean;
  /** Names for sites it isn't recorded from (the neighbours its control channels announce), for the interface alone. A recorded site's name is its own (Site.name). */
  siteNames?: SiteName[];
  /** The directory's record of it, from its last share (shares land on it). */
  directory?: DirectoryLink;
  /** The RadioReference system its talkgroups (and its sites' names) are taken from, with your own premium login. */
  radioReference?: RadioReferenceLink;
  /** "smartnet": a Motorola SmartNet / SmartZone control channel (voice P25 or analog FM).
   *  "dmr": a trunked DMR site (Capacity Plus, Capacity Max, Connect Plus, Tier III); every
   *  control channel and `dmrChannelsHz` frequency is watched.
   *  "nxdn": an NXDN site (Type-C: a control channel; Type-D / IDAS: every repeater listed);
   *  every control channel and `nxdnChannelsHz` frequency is watched.
   *  "edacs": an EDACS Standard, Networked or Extended Addressing site (voice analog FM or ProVoice); `lcnTableHz`
   *  is its channel list.
   *  "ltr": an LTR Standard, LTR-Net or Passport site (voice analog FM): every repeater listed as a
   *  control channel is watched; `lcnTableHz` names their LCNs (else learned from the air).
   *  "tetra": a TETRA trunked mode site; its calls are recorded when the speech codec's tables are set up, else followed. */
  type: Exclude<SystemKindName, "conventional" | "other">;
  /** NXDN: "typeC" (a control channel; the default) or "typeD" (IDAS distributed: list every repeater). */
  nxdnType?: "typeC" | "typeD";
  /** SmartNet: the voice of a talkgroup never heard granted. */
  defaultMode?: "digital" | "analog";
  enabled: boolean;
  /** Its own recording rules; each left out is the Recording tab's. */
  recording?: RecordingOverride;
  /** Which of its talkgroups it records (left out: every one). Those left out aren't recorded (`notPicked`), unless patched with one that is. */
  recordTalkgroups?: TalkgroupPick;
  /** Names for its radios (Trunk Recorder's unitTagsFile and unitTagsMode). */
  unitNames?: UnitNames;
  /** Desktop: the P25 encryption keys it decrypts with, a key source's name (Config's `keys`). */
  keys?: string;
  /** Plugins' settings for this system, by plugin id, then by copy number (see SystemPluginValues). */
  plugins?: Record<string, SystemPluginValues>;
  /** How long plugins wait for its calls; these come before the whole recorder's (see DelayRule). */
  pluginDelays?: DelayRule[];
  /** The tone signals it sends (pages, alerts, digit strings, Morse IDs): see SignalDef. */
  signals?: SignalDef[];
  /** Multi-site: the site (by name) whose copy of a call is kept for the talkgroups whose row names none. */
  preferredSite?: string;
  /** Where it is recorded from: one site, or several of one system. */
  sites: Site[];
}

/** A call's tone pattern, as the call JSON's `tone_patterns` names it ("other": one a newer version names, the recorder doesn't know). */
export type TonePatternKind = "two_tone" | "long" | "hi_low" | "pulsed" | "digits" | "morse" | "sequence" | "beep" | "other";

/**
 * A tone signal a system sends: a page (two tones), an alert, a warble, a digit string, a Morse ID. Its `id` is unique
 * within its system (written "CLMRN:CSP_FIRE" where the system isn't said): calls carrying it list it (the call JSON's
 * `signals`), and plugins hear it named (topic `tone_pattern`). Start refuses a config with one it can't use (SignalDef::problem).
 */
export interface SignalDef {
  id: string;
  /** What people call it (absent: its id). */
  name?: string;
  /** A pattern the recorder doesn't know (a newer version's) is sent, and saved, as written: a problem. */
  pattern: TonePatternKind | (string & {});
  /** Its tones, Hz, in order (as the call JSON's `tones`; digits: none). */
  tonesHz?: number[];
  /** Digits: the string; Morse: the text. */
  digits?: string;
  /** Digits: KNOX's tones, not DTMF's. */
  knox?: boolean;
  /** How long each tone is, s, as the call JSON's `lengths` (for playing it back; not matched on). */
  lengthsS?: number[];
  /** How much further than the recorder allows by itself (which `signalNote` says in figures) a heard tone may be, % of it. */
  extraTolerancePct?: number;
  /** The talkgroups it's sent on: numbers, ranges ("1000-1099") and patterns ("507*"); absent: any. */
  talkgroups?: string[];
}

/** What a site a system announces is called. Nothing records by it, and it's never shared. */
export interface SiteName {
  /** Its address, in the fields its kind's sites state (P25: wacn, sysId, rfss, site); a network field left out is the system's own. */
  site: SiteIdentity;
  /** Its name; absent: only where it is (`near`) is known. */
  name?: string;
  /** The city or county of its licensed tower, as the directory places it. Not a name. */
  near?: string;
  /** Where its name came from: typed, the directory (absent: not known, so yours). A source renames only what it named. */
  origin?: Origin;
}

/** One site of a system: a control channel to follow, and how. */
export interface Site {
  /** Its number, the same across renames and runs, never another site's (any system's): what plugins know it by. Given by the recorder. */
  id?: number;
  /** Its name, unique in its system (absent: the system's short name). The talkgroup file's
   *  Preferred Site names it; calls and plugins say it. */
  name?: string;
  /** The community directory's ID for it, from the system's last share. */
  directoryId?: string;
  /** Where its name came from: typed, a directory, RadioReference, a file (absent: not known, so yours, or it has none). A source renames only what it named, and a share says it. */
  nameOrigin?: Origin;
  enabled: boolean;
  controlChannelsHz: number[];
  modulation: "auto" | "fsk4" | "qpsk";
  /** Only follow a control channel with this identity (this site, not a neighbour). */
  expect: SiteIdentity;
  /** Voice channels the survey heard (for placing sources). */
  voiceChannelsHz: number[];
  /** SmartNet: "800_standard" | "800_reband" | "800_splinter" | "900" | "400_custom" (with base / spacing / offset / high; offset a channel number). */
  bandplan?: string;
  bandplanBaseHz?: number;
  bandplanSpacingHz?: number;
  bandplanOffset?: number;
  bandplanHighHz?: number;
  /** DMR: logical channel number → frequency, Hz (Trunk Recorder's lcnTable); the rest is learned.
   *  NXDN: the channel table, channel number → frequency (Type-D: repeater number → frequency).
   *  EDACS: the site's channel list, LCN (1–25) → frequency; checked against the air.
   *  LTR: each repeater's LCN (1–20; Passport's up to 2047) → frequency; the rest is learned. */
  lcnTableHz?: Record<string, number>;
  /** DMR: voice frequencies to watch besides the control channels (Trunk Recorder's channels). */
  dmrChannelsHz?: number[];
  /** DMR: only this colour code. */
  colorCode?: number;
  /** NXDN: the control channel's (Type-D: the repeaters') rate; default "nxdn48". */
  nxdnRate?: "nxdn48" | "nxdn96";
  /** NXDN: voice frequencies to watch besides the control channels (Type-D: the repeaters).
   *  A grant to a channel number not in `lcnTableHz` is learned when its call comes up on one. */
  nxdnChannelsHz?: number[];
  /** NXDN: only this RAN. */
  ran?: number;
  /** EDACS: the system scrambles its control channel with ESK 0xA0. */
  esk?: boolean;
  /** EDACS: the site uses Extended Addressing (EA): its control channel's messages are laid out another way. */
  extendedAddressing?: boolean;
}

/**
 * Plugins wait this long for the calls its fields pick, each left out
 * picking all. When several apply, one that narrows another (a system's
 * over every system's, a talkgroup's over its system's, a plugin's over
 * every plugin's) replaces it; of the rest, the longest wins.
 */
export interface DelayRule {
  /** Plugin ids (one copy: "openmhz#2"). Absent: every plugin. */
  plugins?: string[];
  /** Which talkgroups, as `recordTalkgroups` picks them: every one (absent), only some (less any excepted), or all but some. */
  talkgroups?: TalkgroupPick;
  /** Seconds (0: none, as for what it narrows). */
  delayS: number;
}

/** A plugin, as the config has it: each copy of it set up (crates/trunk-app/src/config.rs PluginSetup). A copy's settings for each system are in that system's `plugins`. */
export interface PluginSetup {
  /** Run this executable instead of the installed plugin (a build of the user's own): every copy. */
  path?: string;
  /** The number the next copy added gets: above every copy's, so a removed copy's isn't given again. */
  nextCopyId?: number;
  /** Each copy of it, each a process of its own. */
  copies: PluginCopy[];
}

/** One copy of a plugin: a process of its own, with its own settings (its own server, say), on for the systems it isn't turned off for. */
export interface PluginCopy {
  /** Its number, for good: 1 for the first; never another copy's once it's removed. A copy after the first goes by `<plugin id>#<id>` (delay rules, its data folder). */
  id: number;
  /** What it's called: needed once a plugin has several copies, each its own. */
  name?: string;
  enabled: boolean;
  /** As the plugin's `config` schema describes them. */
  settings?: PluginValues;
  /** Give it calls decrypted with the recorder's keys (their audio and files). Off: none are. */
  shareDecrypted?: boolean;
  /** The systems (by `id`) it's turned off for: nothing about them is sent to it (of `totals`, their sites' and channels' figures; the radios' still are). */
  systemsOff?: number[];
  /** The sites (by `id`) it's turned off for: their unit events, status and log lines aren't sent (calls are their system's). */
  sitesOff?: number[];
}

/** The settings each system can set again for itself (crates/trunk-app/src/config.rs RecordingOverride). */
export interface RecordingRules {
  /** A call ends this long after its last grant or audio, s. */
  callTimeoutS: number;
  /** A call is the talkgroup's conversation, until it's quiet for `callTimeoutS`. Off: each transmission is a call of its own (for several sites, the best copy of each is kept). Trunked and conventional, analog too. */
  conversationMode: boolean;
  /** Talkgroups not in the talkgroup file. */
  recordUnknown: boolean;
  recordEncrypted: boolean;
  recordUnitToUnit: boolean;
  /** Keep calls with no audio (encrypted, nothing decoded). */
  keepSilentCalls: boolean;
  /** Keep an analog conventional call that held one steady sound throughout (hiss, a whistle), not speech; off, it isn't saved (`noise`). */
  keepNoiseCalls: boolean;
  /** Drop calls with less audio than this, s; 0 = keep all (Trunk Recorder's minDuration). */
  minCallS: number;
  /** Save a call this long and carry on in a new one, s; 0 = no limit (maxDuration). */
  maxCallS: number;
  /** Leave out transmissions shorter than this, s; 0 = keep all (minTransmissionDuration). */
  minTransmissionS: number;
  /** Bring every call's speech to the same loudness. */
  normalizeAudio: boolean;
  /** Then raise or lower digital calls, dB (digitalLevels). */
  digitalLevelDb: number;
  /** Then raise or lower analog calls, dB (analogLevels). */
  analogLevelDb: number;
  /** Desktop: analog calls' steady noise (hiss) reduced by up to this in the .m4a made of each, whole dB; 0 = off. The .wav stays as received. A conventional channel's own `denoiseDb` wins. */
  denoiseDb: number;
  /** How much a tone's level may vary, dB, and still count as one. Raise it for a patched analog feed's fading tones. */
  toneSteadyDb: number;
  /**
   * What plays P25 Phase 1 and ProVoice calls (IMBE): "standard" (the standard's synthesis), "radio" (shaped like the
   * radios' own decoder; the default), "enhanced" (Trunk Recorder's) or "mbelib".
   */
  vocoder: VocoderName;
  /** What plays P25 Phase 2, DMR and NXDN calls (AMBE+2): the same choice, "enhanced" by default. */
  ambeVocoder: VocoderName;
  /** How far the background between words is turned down in digital voice, dB; 0 = as sent. Radios do 12. Not by "mbelib". */
  quietDb: number;
  /** Desktop: keep each call's .wav once every upload plugin has handled it (with archiveM4a, Trunk Recorder's audioArchive). */
  archiveWav: boolean;
  /** Desktop: keep an .m4a of each call (Trunk Recorder's compressWav). */
  archiveM4a: boolean;
  /** Desktop: keep the call's JSON then (callLog). */
  callLog: boolean;
  /** Desktop: when an upload failed, keep the files anyway (archiveFilesOnFailure). */
  archiveFilesOnFailure: boolean;
  /**
   * Its calls are data (pagers, ACARS): what a plugin decodes from each is kept with the call (its
   * `products`), the audio isn't, and a call nothing was decoded from isn't kept (`noData`).
   */
  dataOnly: boolean;
  /** Where calls go under the recordings folder ("" = <short name>/<year>/<month>/<day>/). */
  filenameFormat: string;
}

export type RecordingOverride = Partial<RecordingRules>;

/** What can play decoded voice ({@link RecordingRules.vocoder}, {@link RecordingRules.ambeVocoder}). */
export type VocoderName = "standard" | "radio" | "enhanced" | "mbelib";

/**
 * Which names a system's radios go by — Trunk Recorder's unitTagsMode:
 * "user" (its own names first, then the aliases heard; the default), "ota"
 * (the aliases first), "user_only", "none". Its own names are kept beside
 * the config ({@link UnitName}).
 */
export interface UnitNames {
  mode?: "" | "user" | "ota" | "user_only" | "none";
}

/**
 * One of a system's own names for its radios: a line of Trunk Recorder's
 * unitTagsFile, as the recorder keeps it. `unit`: the radio's ID, or a
 * regular expression between slashes naming many (`/^1(\d{3})$/`, named
 * `Engine $1`); the first row that matches names a radio.
 */
export interface UnitName {
  unit: string;
  name: string;
  origin?: Origin;
}

/** How a talkgroup's or radio's names came in (crates/trunk-core/src/trunk/names.rs). */
export type OriginKind = "file" | "radioReference" | "directory" | "trunkRecorder" | "edited";

/** Where a row's names came from: its last change, not its history. `name`: the file's or directory's; `at`: Unix s. */
export interface Origin {
  kind: OriginKind;
  name?: string;
  at: number;
}

/** Where a list sent came from (`setTalkgroups`, `setUnitNames`): the recorder gives it the time. */
export type OriginFrom = Omit<Origin, "at">;

/** How serious a log line is, least first: the SDK's `Level`. */
export const LOG_LEVELS = ["trace", "debug", "info", "warning", "error", "fatal"] as const;
export type LogLevel = (typeof LOG_LEVELS)[number];

/** The log (desktop app), with Trunk Recorder's options (crates/trunk-app/src/config.rs LogSettings). */
export interface LogSettings {
  level: LogLevel;
  console: boolean;
  file: boolean;
  /** "" = logs/ beside the config. */
  dir: string;
  syslogFriendly: boolean;
  syslog: boolean;
  /** "" (colour on a terminal) | "console" | "logfile" | "all" | "none". */
  color: string;
  frequencyFormat: "exp" | "mhz" | "hz";
  talkgroupDisplayFormat: "id" | "id_tag" | "tag_id";
  statusAsString: boolean;
  controlWarnRatePerS: number;
}

/** A signal tap, described (the recorder's list: rules.ts signalTaps). */
export interface TapInfo {
  /** As configs, plugin topics (`tap.<id>`) and file names have it: `<stage>.<what>`. */
  id: string;
  title: string;
  about: string;
  /** The channels it comes from. */
  from: string;
  carries: "samples" | "frames" | "notes";
}

/** A signal tap saved to files beside the calls (a plugin takes one by subscribing to `tap.<id>`: no row). */
export interface TapRoute {
  tap: string;
  /** System ids; absent: every system. */
  systems?: number[];
}

export interface Recording extends RecordingRules {
  captureDir: string;
  /** Air from before each grant added to the start of a trunked call, s. */
  prerollS: number;
  /** Calls recorded at once, across all trunked systems. */
  maxRecorders: number;
  /** Desktop: the signal taps saved to files (Setup → Recording → Advanced). */
  taps?: TapRoute[];
  /** A call heard on several sites of one system: save the best copy only. */
  dropDuplicateCalls: boolean;
  /** M4A for the plugins that upload it, and for compressWav (desktop app). */
  m4a?: {
    /** The encoder: "auto" (the first found), one by name, or "none" (no M4A). */
    encoder: M4aEncoder;
    /** Its bitrate, kbps. */
    bitrateKbps: number;
  };
  /**
   * Desktop: files only the upload plugins need wait in RAM, not on the disk
   * (macOS: a RAM disk the app makes; Linux: /dev/shm). `dir`: a RAM-backed
   * folder of your own instead.
   */
  ramSpool?: {
    enabled: boolean;
    /** Its size, MB (Linux: the most it may hold). */
    sizeMb: number;
    dir?: string;
  };
}

/** The M4A encoders a config may name (crates/trunk-app/src/config.rs M4aEncoder). */
export type M4aEncoder = "auto" | "ffmpeg" | "afconvert" | "fdkaac" | "none";

/**
 * A conventional system (Trunk Recorder's conventional / conventionalP25 /
 * conventionalDMR): energy-detected channels with their own short name,
 * squelch, channel file, recording rules, unit names and upload settings.
 * A frequency belongs to one system.
 */
export interface Conventional {
  /** Its number, as a trunked system's (numbered together). */
  id?: number;
  /** Folder / record name of its calls. */
  shortName: string;
  /** What people call it; the short name is its folder. */
  name?: string;
  /** Its channels' FCC licenses by frequency (they can be different licensees'): see FccLicenses. */
  fcc?: FccLicenses;
  /** The RadioReference subcategories its channels are taken from, with your own premium login. */
  radioReference?: RadioReferenceChannels;
  enabled: boolean;
  /** Open threshold above the noise floor, dB (each channel may have its own). */
  squelchDb: number;
  /** Each channel learns its open threshold from what its openings carry (hiss and whistles, undecodable carriers, or traffic), `squelchDb` the lowest it goes. */
  autoSquelch: boolean;
  demod?: Demod;
  /** Desktop: a CSV the channels are read from ("" = the list here). Changed with the channelFile message. */
  channelFile?: string;
  channels: Channel[];
  /** How the channel file last read (from the recorder). */
  channelFileStatus?: string;
  /** Plugins' settings for it (one more system to them), by plugin id, then by copy number (see SystemPluginValues). */
  plugins?: Record<string, SystemPluginValues>;
  /** How long plugins wait for its calls (as System's). */
  pluginDelays?: DelayRule[];
  /** The tone signals it sends (as System's). */
  signals?: SignalDef[];
  /** Its own recording rules; each left out is the Recording tab's. */
  recording?: RecordingOverride;
  unitNames?: UnitNames;
  /** Desktop: the encryption keys its P25 channels decrypt with (as System's). */
  keys?: string;
}

/** A key source that is a key container with no password file: unlocked with a password typed in (desktop). */
export interface LockableKeys {
  name: string;
  /** The systems that decrypt with it. */
  systems: string[];
  unlocked: boolean;
}

/** Where a set of encryption keys comes from: file names only, never a key (desktop). */
export interface KeySource {
  /** A keys file (JSON) or a KFDtool key container (`.ekc`), absolute or relative to the config file's folder. */
  file: string;
  /** A container's password, in a file of its own. */
  passwordFile?: string;
}

/** The config. Its numbers' ranges are the recorder's (crates/trunk-app/src/limits.rs): the schema states them as `minimum` / `maximum`, and the recorder holds a config that comes in to them. */
export interface Config {
  /** The config's shape (crates/trunk-app/src/config.rs CONFIG_VERSION): the recorder refuses one newer than it reads, and upgrades an older one. Sent back as it came. */
  configVersion?: number;
  sources: Source[];
  systems: System[];
  conventional: Conventional[];
  /** The next system id the recorder gives: above every one given, so none is given twice. */
  nextSystemId?: number;
  /** The next site id the recorder gives, as `nextSystemId`. */
  nextSiteId?: number;
  /** The next source id, as `nextSystemId`. */
  nextSourceId?: number;
  recording: Recording;
  server: {
    /** The address every interface listens on. */
    bind: string;
    /** The built-in interface's port. */
    port: number;
    autoStart: boolean;
    /** Web pages from other origins that may use the built-in interface's API ("http://host:port", "null" a file, "*" any). */
    allowedOrigins?: string[];
    /** The other interfaces, by id, each on a port of its own (desktop app; docs/interfaces). */
    interfaces?: Record<string, InterfaceSetup>;
    /** Where the trunkrecorder.pro API is, for the survey's license lookup (absent: https://trunkrecorder.pro). */
    trpApi?: string;
    /** Signing in, on every interface's port (absent: off). Not in a listen-only connection's config. */
    auth?: AuthSetup;
    /** HTTPS on every interface's port (absent: plain HTTP). Read as the app starts; a renewed certificate is picked up without a restart. */
    tls?: TlsSetup;
    /** The name this computer is reached by over HTTPS (its certificate's): the URLs the recorder logs and opens, and where passkeys work besides localhost (absent: none). With a port ("radio.example.com:8443"): the dashboard's, where a proxy in front serves it. */
    hostname?: string;
    /** Announce the built-in interface on the local network (mDNS / Bonjour, `_trunk-pro._tcp`) while it listens on more than this computer (absent: true). Applies at once. Not in a listen-only connection's config. */
    advertise?: boolean;
    /** What apps on the local network list this recorder as (absent: this computer's name). Two recorders on one computer with one name: the second is "<name> (2)". */
    name?: string;
    /** Where the Mac app has an icon (absent: the menu bar). Applies at once; only with the `macIcon` capability. Not in a listen-only connection's config. */
    macIcon?: "menuBar" | "dock" | "both" | "none";
  };
  /** The plugins, by id (desktop app). Their settings for each system are in the system. */
  plugins?: Record<string, PluginSetup>;
  /** How long plugins wait for calls, on every system (desktop app); a system's own come first. */
  pluginDelays?: DelayRule[];
  /** Encryption key sources, by name; a system names one in its `keys` (desktop app). */
  keys?: Record<string, KeySource>;
  /** The log (desktop app). */
  log?: LogSettings;
  /** What's kept on disk beside the config (desktop app): the call store. */
  storage?: StorageSettings;
  /** Find signals while recording: transmissions on frequencies that aren't set up are named and listed (the `found` message). Off (the default), nothing of it runs. */
  findSignals?: boolean;
  /** Rules that record what the radios receive when something happens. */
  diagnostics?: Diagnostics;
  /** What the dashboard watches on the computer (desktop app). */
  monitor?: MonitorSettings;
}

export interface StorageSettings {
  /** Which database keeps what the recorder keeps (the call index, talkgroups, aliases, the radio registry, the dashboard's history): "sqlite" (a file beside the config; the default) or "postgres" (a database server, `url`). */
  backend: "sqlite" | "postgres";
  /** Write as little as can be (an SD card): no call index (the call list is the recent calls), the dashboard's history by the hour only, a commit an hour. */
  lowWrite?: boolean;
  /** PostgreSQL's connection string (postgres://user:password@host/db); one recorder per database or schema. Not sent to listen-only connections (it can hold a password). */
  url?: string;
  /** Days of calls the call store indexes (default 120); 0 keeps them all. The calls' files on disk aren't touched. */
  retentionDays: number;
  /** Seconds between the call store's commits under load (default 300). Each commit writes whole pages, so longer is gentler on flash. */
  commitSeconds: number;
  /** Days of the dashboard's history kept, as hours (default 365); 0 keeps it all. */
  statsDays?: number;
  /** Index calls by their radios (default true), so a radio's calls page back as far as the store keeps them; off, a radio's list is its recent calls. Most of what the call index writes on a busy system. */
  radioIndex?: boolean;
  /** Radios the radio registry keeps a system (default 20,000): past it, the least recently heard go (talkgroups a quarter as many, 5,000 at least). 0: no cap, `registryDays` alone bounding it. */
  registryRadios?: number;
  /** Days a talkgroup, radio or pair the registry hasn't heard is kept (default 365); 0 keeps it however old. */
  registryDays?: number;
  /** Index calls by their talkgroups (default true), so a talkgroup's calls page back as far as the store keeps them; off, a talkgroup's list is its recent calls. */
  talkgroupIndex?: boolean;
  /** Keep where each talkgroup and radio is heard, for a system of several sites (default true): a talkgroup's Sites card and most active site, and each frequency's sites. Off under `lowWrite`. */
  siteActivity?: boolean;
}

export interface MonitorSettings {
  /** Hosts to check the network reaches (host:port, a TCP connect every checkEveryS). Empty (the default): none; the dashboard goes by the services the plugins report. Applies at once. */
  checkHosts: string[];
  /** How often each of checkHosts is tried, s (5 at least). */
  checkEveryS: number;
  /** Off: neither checkHosts nor the time server are asked, whatever's set. Applies at once. */
  networkChecks: boolean;
  /** The time server asked how far off the clock is (SNTP every 15 min; port 123 unless given). It only measures. Empty: not asked. Applies at once. */
  timeServer: string;
  /** The clock off by this much or more, ms: a warning, and calls marked clock_off (a problem at 5 s, or 4 times this). */
  clockWarnMs: number;
  /** Ask GitHub once a day for the app's latest release: the dashboard says when there's a newer one (default true). Applies at once. */
  checkUpdates: boolean;
}

/**
 * What a page may do with the recorder's API. "listen": see what the recorder does and play its
 * calls, change nothing (its config is only what its pages show: no plugin settings, key sources, users, addresses or folders). "control":
 * everything the built-in interface can.
 */
export type ApiAccess = "listen" | "control";

/**
 * Signing in. `enabled`: a request gets the lower of its port's access and its user's — signed in with their access
 * token's secret as `Authorization: Bearer`, `?token=`, or the cookie POST /api/login (or a passkey's sign-in) sets, or
 * by the `proxy` in front — and without one, `anonymous`'s (absent: it must sign in; GET /api/session says so). Enabled,
 * it needs a user with control access and a token or a passkey (or a proxy set), and `anonymous` can't be "control".
 */
export interface AuthSetup {
  enabled: boolean;
  anonymous?: ApiAccess;
  /** Who may sign in, by name. Made with createToken (the token's secret is shown once); removed by taking them out. */
  users?: Record<string, AuthUser>;
  /** A reverse proxy in front that signs people in, and says who in a header. Absent: none. */
  proxy?: AuthProxy;
}

/**
 * A reverse proxy that signs people in (Authelia, oauth2-proxy, tailscale serve): the name in its `header` is believed
 * from the addresses in `from` alone (IPs or CIDR blocks; one that's neither isn't saved), and only when no token or
 * session says who. With `cloudflare` set, Cloudflare Access instead: the email in its signed token, checked, from any
 * address (`from` and `header` unused). The name is the user `users` maps it to, else the user of that name, with their
 * role; any other name gets `other` (absent: not signed in; "control" is refused).
 */
export interface AuthProxy {
  /** Empty with `cloudflare` set. */
  from: string[];
  /** Default "Remote-User". */
  header?: string;
  /** Cloudflare Access in front. Absent: none. */
  cloudflare?: AuthCloudflare;
  /** The proxy's names for users whose name here differs ("luke@example.com": "luke"). */
  users?: Record<string, string>;
  other?: ApiAccess;
}

/**
 * Cloudflare Access's application: its tokens (`Cf-Access-Jwt-Assertion`) are checked against `team`'s keys (its name,
 * or `https://<team>.cloudflareaccess.com`), for its Audience (AUD) tag `aud`. Either not so isn't saved.
 */
export interface AuthCloudflare {
  team: string;
  aud: string;
}

/** Someone (or a program) who may sign in: what they may do, and what they sign in with (neither: nothing yet). */
export interface AuthUser {
  access: ApiAccess;
  token?: AuthToken;
  /** Their passkeys: added by them, signed in, from a browser (POST /api/passkey/register/…); removed or renamed by editing this. */
  passkeys?: AuthPasskey[];
}

/** A passkey: its name ("iPhone"), when it was added (Unix s), its credential id (base64url) and `key`, WebAuthn's record of it (its public key and counter; the recorder's to read). */
export interface AuthPasskey {
  name: string;
  created: number;
  id: string;
  key: unknown;
}

/** A passkey of the signed-in user's, as the session lists it: never its key. */
export type OwnPasskey = Pick<AuthPasskey, "id" | "name" | "created">;

/** An app signed in by way of the browser (/app/sign-in), as the session and GET /api/apps list it: never its token. */
export interface SignedInApp {
  id: string;
  /** What it called itself. */
  name: string;
  /** Whose say-so it has: it does no more than they may. */
  user: string;
  /** What it may do now. */
  access: ApiAccess;
  /** When it signed in, and when that ends, Unix s. */
  created: number;
  until: number;
}

/** GET /api/session: how the recorder sees this request. */
export interface Session {
  /** Signing in is on. */
  auth: boolean;
  /** What this request may do; null: sign in first. */
  access: ApiAccess | null;
  /** The user it signed in as, by name; null when it didn't (a token of no user, signing in off, not signed in). */
  user: string | null;
  /** The proxy in front signed it in (then it's the proxy's to sign out of). */
  proxy?: boolean;
  /** Passkeys work here: the built-in interface's port, on a host they work on. */
  passkeys?: boolean;
  /** The one origin passkeys work at (from any port: a page elsewhere links there); absent when none. */
  passkeyOrigin?: string;
  /** The signed-in user's own passkeys; absent when none, or not signed in as a user. */
  ownPasskeys?: OwnPasskey[];
  /** An app signs in by way of the browser here (/app/sign-in): the built-in interface's port, signing in on. */
  appSignIn?: boolean;
  /** The apps signed in so: the user's own; every user's for an Admin on the built-in interface's port. Absent when none. */
  apps?: SignedInApp[];
  /** Asked with an app's token: which app. */
  app?: { id: string; name: string; until: number };
}

/** An access token: its secret's SHA-256 (hex). The secret itself is never kept. */
export interface AuthToken {
  hash: string;
  /** When it was made, Unix s. */
  created: number;
}

/**
 * HTTPS: PEM files on the recorder's computer, each absolute, `~/…` or relative to the config file's folder. `cert`: the
 * certificate, its chain after it (Let's Encrypt's fullchain.pem); `key`: its private key. A config whose pair can't be
 * read, or whose key isn't the certificate's, isn't saved.
 */
export interface TlsSetup {
  cert: string;
  key: string;
  /** Strict-Transport-Security, a year: browsers keep to HTTPS on every port of this host name (absent: off). */
  hsts?: boolean;
}

/** An interface besides the built-in one: static web files, served with the API beside them on a port of its own. */
export interface InterfaceSetup {
  port: number;
  /** Served (false: kept, not served). */
  enabled: boolean;
  access: ApiAccess;
  /** A folder of your own (absolute, ~/…, or relative to the config file's folder); absent: the copy installed from the store. */
  path?: string;
}

/** What an interface says it is: interface.json in its folder. */
export interface InterfaceManifest {
  /** Lowercase letters, digits and -. */
  id: string;
  name: string;
  version: string;
  description: string;
  /** The interface API it's written for (hello's `api`). */
  api: number;
  /** What it needs. */
  access: ApiAccess;
  license?: string;
  homepage?: string;
  repository?: string;
  /** Pictures of it: files in its folder (PNG, JPEG or WebP, at most 6). The built-in interface's port serves
   * installed ones at /interfaces/<id>/screenshots/<n>. */
  screenshots?: { path: string; caption?: string }[];
}

/** An interface on this recorder, and how it's doing. Its port, access and on/off are the config's. */
export interface InterfaceInfo {
  id: string;
  /** The folder it's served from. */
  folder: string;
  /** Installed from the store (false: a folder of your own). */
  installed: boolean;
  /** Served this run only (`trunk-pro --ui <folder>`); not in the config. */
  dev: boolean;
  /** Its interface.json (null: it has none). */
  manifest: InterfaceManifest | null;
  /** The repository it was installed from. */
  repository: string | null;
  /** Installed from the store's list (false: a GitHub release nobody reviewed, or a folder of your own). */
  reviewed: boolean;
  port: number;
  access: ApiAccess;
  /** Being served on its port now. */
  serving: boolean;
  /** Why it isn't served (no index.html, its port taken…); null when it's fine or off. */
  problem: string | null;
  /** How its manifest's `api` fits this recorder: `needsUpdate`, older than `apiOldest` (its author has to update
   * it; it's served still), `needsNewer`, newer than `api`. A folder without interface.json: `fits`. */
  apiFit: ApiFit;
  /** What to say of one that doesn't fit, the recorder's sentence; null when it fits. */
  apiWhy: string | null;
}

/** How an interface's API fits this recorder (`InterfacesList`'s `apiOldest`…`api`). */
export type ApiFit = "fits" | "needsUpdate" | "needsNewer";

export interface InterfacesList {
  interfaces: InterfaceInfo[];
  /** The interface API this recorder speaks. */
  api: number;
  /** The oldest interface API it still takes: one written for an older one needs an update from its author. */
  apiOldest: number;
}

/** An interface in the store (crates/trunk-pro/src/interfaces/store.rs): one release of it, pinned. */
export interface InterfaceListing {
  id: string;
  name: string;
  description: string;
  repository: string;
  homepage?: string;
  license: string;
  tier: "official" | "community" | "unlisted";
  version: string;
  api: number;
  /** What it needs: installed with this access. */
  access: ApiAccess;
  tag: string;
  commit: string;
  /** Its release archive (web files: the same on every computer). */
  asset: { url: string; sha256: string };
  /** Pictures of it, each a file of its release. The built-in interface's port serves them, checked, at /store/screenshots/<sha256>. */
  screenshots?: { url: string; sha256: string; caption?: string }[];
  /** Why this recorder can't install it (a newer interface API); null when it can. */
  unavailable: string | null;
}


/** The radio a running source opened: its serial and model, each "" when it doesn't say. */
export interface OpenedRadio {
  serial: string;
  model: string;
}

/** A radio as its series and a source's events go by it: its kind (a source's `type`) and the serial it opened, or a radio on the network's address (`host:port`, a stream's host and path; no login). */
export interface SourceDevice {
  kind: Source["type"];
  serial?: string;
  address?: string;
}

export type Phase = "idle" | "starting" | "running" | "stopping";

export interface PhaseState {
  phase: Phase;
  error: string | null;
  ended: boolean;
  /** The config was edited, since Start, in what a run reads only when it starts (the recorder's Config::needs_restart): Stop, then Start, to take it. */
  restartNeeded: boolean;
  /** The storage settings saved since the app started that its store reads only then (the recorder's StorageSettings::waits_for_app_start): they take effect when Trunk Recorder Pro next starts. Absent: none. */
  appRestart?: StoreSetting[];
}

/** A storage setting read only when the app starts, by its key in `StorageSettings`. */
export type StoreSetting = "backend" | "url" | "lowWrite" | "radioIndex" | "talkgroupIndex" | "commitSeconds" | "retentionDays" | "statsDays";

/** One system being recorded: trunked (with a site running) or conventional. `index` is what calls and audio carry as `system`. */
export interface SystemStatus {
  index: number;
  /** Its id (the config's) and its series' key (`sys/<short name>`). */
  id: number;
  key: string;
  shortName: string;
  activeCalls: number;
  recording: number;
  /** Its conventional frequencies with a signal on them now. */
  conventionalOpen: number;
  callsConcluded: number;
  /** Its sharing with the community directory; null when it isn't shared. */
  share?: ShareStatus | null;
  /** Its switch (`enabled`): false while recording goes on without it (switched off since Start): its calls ended and its channels closed; its radios stay open. */
  enabled?: boolean;
  /** Its sites following their control channels, in order (conventional: none). */
  sites: SiteStatus[];
}

/** A patch standing now: the supergroup, and the talkgroups patched into it. */
export interface Patch {
  supergroup: TalkgroupName;
  members: TalkgroupName[];
}

/** One running site, as its control channel describes it. `index` is what calls carry as `site`. */
export interface SiteStatus {
  index: number;
  /** Its id (the config's) and its series' key (`sys/<system>`, or `sys/<system>/site/<site>`: the recorder's SiteKey::stats_key; its control channel's series are under `<key>/cc/…`). */
  siteId: number;
  key: string;
  /** Its name (a system of one site: the system's short name). */
  name: string;
  nowS: number;
  controlChannelHz: number | null;
  /** The source (its index) its control channel is received on; null while none is open. */
  source: number | null;
  identity: SiteIdentity;
  good: number;
  bad: number;
  modulation: string | null;
  activeCalls: number;
  recording: number;
  callsConcluded: number;
  /** The control channel is another system's / site's: why (its grants are not followed). */
  mismatch: string | null;
  /** What's received is another carrier of the site (TETRA), and the one it says its control channel is on, Hz, can't be: no source covers it, or it doesn't decode. Null otherwise. */
  controlElsewhereHz?: number | null;
  /** Neighbouring sites its control channel announces (once each, with a channel). */
  adjacent: AdjacentSite[];
  /** Every call sign its base station IDs say, each with the channel it's for (a site's licenses can be one a channel). */
  callsigns?: { callSign: string; freqHz: number | null }[];
  /** P25 SYNC_BCST: the system's own clock less the recording's, ms (positive: the recording's is behind), and when it was heard, Unix s. */
  radioClock?: { offsetMs: number; at: number; valid: boolean } | null;
}

/**
 * A neighbouring site a control channel announces: its address, in the
 * fields its kind's sites state (`SiteIdentity`, as the recorder builds it:
 * P25 wacn, sysId, rfss, site, another system's for a neighbouring system;
 * NXDN sysId, site; LTR-Net site; TETRA mcc, network, site), and its control channel.
 */
export interface AdjacentSite {
  identity: SiteIdentity;
  freqHz: number;
}

/** One running site's detail (decodeDetail): what its control channel announces. */
export interface SiteDetail {
  index: number;
  name: string;
  /** A watched site's (DMR, NXDN, LTR); null for the others. */
  watched: WatchedDetail | null;
}

/** A watched site's detail, one shape whatever its protocol (the recorder's WatchedDetail). */
export interface WatchedDetail {
  /** "DMR Tier III", "NXDN Type-C", "LTR-Net"…; null: not known yet. */
  kind: string | null;
  /** What it says of itself, in order: "CC 14", "Rest LSN 2 (463.3750)", "Keyed" (no value: a flag). */
  facts: { label: string; value?: string; freqHz?: number }[];
  /** What its frequencies are numbered by: "Channel", "Repeater", "LCN". */
  number: string;
  /** Calls a frequency carries at once: DMR's two slots, else one. */
  slots: number;
  /** Every watched frequency: what it is now ("control", "rest", "heard"), its number (learned from the air or
   *  configured), its own code where it isn't the site's ("CC 3"), and each slot's call now. */
  carriers: { freqHz: number; role: "control" | "rest" | "heard" | null; number: number | null; learned: boolean; other: string | null; calls: (CarrierCall | null)[] }[];
  /** Number → frequency: from the config, or learned from the air. */
  channels: { number: number; freqHz: number; configured: boolean }[];
  /** Numbers a call was named on whose frequency isn't known yet. */
  unknown: number[];
  /** DMR Tier III / Capacity Max: the System Identity Code its control channel sends, its model (how
   *  it splits into the network and site the site's `identity` carries) and which category of
   *  radio may use the site. */
  sysCode: { code: number; model: "Tiny" | "Small" | "Large" | "Huge"; category: "reserved" | "A" | "B" | "A+B" } | null;
}

/** A call on a frequency now: its talkgroup and who is talking (0: not named yet). */
export interface CarrierCall extends TalkgroupName {
  source: number;
}

/** Where a source's samples were lost (the recorder's LossKind). */
export type LossKind = "driver" | "queue" | "unreported";

/** A source's samples lost, by where: reported by its driver, dropped for want of room in the queue to its decoder, and reported by nobody (found as its sample clock fell behind the computer's). */
export type Lost = Record<LossKind, number>;

/** A talkgroup and its alpha tag from the system's talkgroup file ("" when not in it). */
export interface TalkgroupName {
  talkgroup: number;
  alphaTag: string;
}

export interface EngineStatus {
  nowS: number;
  activeCalls: number;
  /** Recorders in use (shared by every system). */
  recording: number;
  channelsOpen: number;
  conventionalOpen: number;
  callsConcluded: number;
  systems: SystemStatus[];
  /** Every system's short name, by the number its calls and live audio carry as `system` (trunked systems first, then conventional). */
  systemNames: string[];
  /** Every system's id (the config's), by the same number: what `listen`'s filters name a system by. */
  systemIds: number[];
}

export interface SourceStatus {
  index: number;
  /** Its number (`settings.id`): what its events, problems and commands name it by, and how Setup's source is matched to it. */
  id: number;
  /** Its series' key (`key/noise`…): its radio's (`src/rtlsdr-200`, so its history follows the radio), or `src/<id>` when its radio gives no serial or another source's says the same one. Null until its radio opens (a radio on the network, a stream and a capture file have one from the start). */
  key?: string | null;
  /** The radio it goes by, once known (absent: none, or not opened yet). */
  device?: SourceDevice | null;
  /** What it opens ("RTL-SDR SN 200"), for showing: it changes with its serial, address or arguments. */
  label: string;
  centerHz: number;
  rateHz: number;
  rateMeasured: number;
  /** The gain its radio is set to, when that isn't the gain asked for (the radio's nearest step, or within its range here). */
  gainSet?: string | null;
  /** Samples lost this run, in all (`lost`: by where). */
  dropped: number;
  /** Its samples lost this run, by where (`lossKinds`, in rules.ts, says what each is and most likely points at). */
  lost?: Lost;
  /** The share of the time its decoding thread was busy over the last few seconds, % (time in decoding work, waits for a CPU included: not CPU use): near 100, decoding can't keep up. Null until measured, and for a source not fed from a thread of its own. */
  decodingPct?: number | null;
  /** Its queue to the decoder at its fullest over the last few seconds, % of the blocks it holds: at 100, blocks are dropped (`lost.queue`). Null until measured. */
  queuePct?: number | null;
  /** The longest a block took from its driver to its decoder over the last few seconds, ms: its time in the queue, and any time spent making it ready. Null until measured. */
  waitedMs?: number | null;
  errors: number;
  /** The last error, for 5 minutes after it. */
  lastError: string | null;
  /** When it was, Unix seconds. */
  lastErrorS?: number | null;
  /** Down: it failed and has sent no samples since. Since its first failure in a row, Unix seconds (null: it isn't down). Its `radioError` problem lasts while it is. */
  downS?: number | null;
  /** When it's opened again, Unix seconds: a source on the network waits longer each time it fails in a row (2 s, doubling to 30 s), a radio on this computer its driver's few seconds. Null: not down, being opened now, or not tried again (the browser build). */
  retryS?: number | null;
  ended: boolean;
  /** Its radio released while recording (`releaseRadio`): closed, so it can be swapped or looked at, until `resumeRadio`. The engine treats it as a radio gone quiet. */
  released?: boolean;
  /** The settings it runs with (Setup's may have changed since Start: they apply at the next). */
  settings: Source;
  /** The radio it opened last, as the radio says ("" where it doesn't): which one, when `settings` names none (the first found). Absent until it opens. */
  opened?: OpenedRadio | null;
  /** Its frequency error, ppm (+: signals come in high), against `settings.ppm`: the median of its last control channel and call measurements; null until measured. */
  errorPpm?: number | null;
  /** Voice channels opened on it this run, and conventional calls begun on it. */
  voiceChannels?: number;
  /** Nothing the config lists needs it (other sources reach all it does, or it was placed alongside them) and no call has used it this run: it can probably be removed. */
  unused?: boolean;
  /** The ppm that removes `errorPpm` (`settings.ppm` less it, as the radio takes it: an RTL-SDR whole ppm); null until measured. */
  ppmApply?: number | null;
  /** The radio's crystal error, measured from its sample clock against this computer's clock, ppm (+: fast); null until measured (about 10 s), and for a radio over the network whose rate is past any crystal's (±1000 ppm: samples missing, counted as `lost.unreported`). */
  clockPpm?: number | null;
  /** The correction autoTune applies now, ppm. */
  tunePpm?: number;
  /** The correction is an earlier run's score (nothing measured yet). */
  tuneSeeded?: boolean;
}

export interface CallView {
  id: number;
  /** Its system's number this run (EngineStatus.systemNames names it). */
  system: number;
  systemName: string;
  /** The site it is on (its name; none for a conventional system's call). */
  site?: string;
  talkgroup: number;
  /** Conventional P25 / DMR / NXDN: the talkgroup the air named (a channel row may file the call under another). */
  talkgroupOta?: number | null;
  alphaTag: string;
  freqHz: number;
  /** Its TDMA slot, as its system numbers them: P25 Phase 2 and DMR 0–1, TETRA 1–4. */
  slot: number | null;
  analog: boolean;
  /** An NXDN call: its rate. */
  nxdn: "nxdn48" | "nxdn96" | null;
  /** NXDN: the RAN its frames carried. */
  ran: number | null;
  /** Conventional FM: the CTCSS tone ("151.4 Hz") or DCS code ("D023N") heard. */
  tone?: string | null;
  state: "recording" | "monitoring";
  reason: NotRecordedWhy | null;
  encrypted: boolean;
  /** Its encrypted voice is being decrypted (the system has the key). */
  decrypted: boolean;
  emergency: boolean;
  startS: number;
  sources: number[];
  /** The talkgroups patched with this one during the call. */
  patched?: TalkgroupName[];
  /** The other sites of its system carrying this call, by name (one copy is saved). */
  alsoOn?: string[];
}

export interface LogLine {
  /** Seconds into the recording (the decoder's lines; 0 for the recorder's own). */
  timeS: number;
  /** The recorder's own lines (not the decoder's): when, Unix seconds, and how serious ("info", "warning", "error"…). Warnings and errors go to every connection, the rest to those watching `log`. */
  time?: number;
  level?: LogLevel;
  kind: string;
  text: string;
  /** The system's short name, for its messages, and the site's name. */
  system?: string;
  site?: string;
}

/** One vocoder frame (20 ms; ACELP 30 ms) as the recorder decoded it: the `voice` plugin topic's, and a line of the `voice.frames` signal tap's sidecar. */
export interface VoiceFrame {
  /** "imbe": P25 Phase 1, ProVoice (88 bits); "ambe": AMBE+2 half rate, P25 Phase 2, DMR, NXDN (49 bits);
   *  "acelp": TETRA (137 bits, 30 ms; the others 20 ms). */
  codec: CodecName;
  /** Information bits after FEC, as hex: MSB first, the last byte zero-padded. */
  bits: string;
  /** IMBE: bit errors corrected in u0. AMBE: 0. */
  e0: number;
  /** Bit errors the FEC corrected in the whole frame. */
  errs: number;
  /** Known lost: `errs` is then meaningless. */
  erased: boolean;
  /** What the vocoder made of it. */
  kind: "voice" | "repeat" | "muted" | "erasure" | "tone";
  /** AMBE+2: the tone played for it, [ID, level]. */
  tone?: [number, number];
  /** Frames sent just before this one that never arrived, so are in neither the audio nor the frames
   *  (0: none are known to be missing). Absent: not known. */
  lost?: number;
}

/** A digital call's live voice as vocoder frames: the `voice` plugin topic's chunk, as it is. */
export interface VoiceChunk {
  call_id: number;
  /** Its system's number this run. */
  system: number;
  /** Its system's id: the same across renames and runs. */
  system_id: number;
  short_name: string;
  talkgroup: number;
  /** Who is talking (0: not known yet), and their name. */
  unit: number;
  unit_name?: string;
  /** Of a call decrypted with the recorder's keys. */
  decrypted: boolean;
  frames: VoiceFrame[];
}

/** What a radio did: the SDK's `UnitWhat` keys, in the order the recorder lists them (`kind`). */
export const UNIT_KINDS = [
  "registration",
  "deregistration",
  "affiliation",
  "acknowledge",
  "location",
  "data_grant",
  "answer_request",
  "private_call",
  "call_alert",
  "emergency_alarm",
  "position",
  "alias",
  "other",
] as const;
export type UnitKind = (typeof UNIT_KINDS)[number];

/** Something a radio did, on the control channel or a call: the `unit` plugin topic's event, as it is (topic `unit`). */
export interface UnitEvent {
  /** Its system's number this run. */
  system: number;
  /** Its system's id: the same across renames and runs. */
  system_id: number;
  short_name: string;
  /** The site whose control channel told it (its name), and its id. None of a position or an alias. */
  site?: string;
  site_id?: number;
  kind: UnitKind;
  /** A position's coordinates (`kind: "position"`), decimal degrees. */
  lat?: number;
  lon?: number;
  /** An alias (`kind: "alias"`): what the radio is called. */
  text?: string;
  /** Radio ID, and its name (the units file, its talker alias). */
  unit: number;
  tag?: string;
  /** The talkgroup involved (affiliation, location, call alert, emergency alarm, a position or alias heard on a call), or the radio called (an answer request, a private call), and the talkgroup's name. */
  talkgroup: number | null;
  alpha_tag?: string;
  /** The message said it is an emergency (an emergency alarm, a data grant's options). */
  emergency: boolean;
  /** Unix seconds. */
  time: number;
}

/** Trunk Recorder's call JSON: each call's .json file, and `record` in `concluded` and `hello.history`. */
export interface CallRecord {
  /** The call's number since the recorder started. */
  call_num: number;
  /** The same on every copy of one transmission saved from a system's sites: `<shortName>-<talkgroup>-<radio>-<start ms>`. */
  transmission_id?: string;
  /** Why it ended (absent: not said). */
  end_reason?: CallEndWhy;
  short_name?: string;
  /** The site its copy was kept from (a system of one site: its short name). */
  site?: string;
  /** Its system's and its site's ids (the same across renames and runs). */
  system_id?: number;
  site_id?: number;
  /** Every copy of it, the best first: each site that recorded it (a conventional call: its one), how well, and what became of it. */
  copies?: CallCopy[];
  talkgroup: number;
  /** Conventional P25 / DMR / NXDN: the talkgroup the air named (`talkgroup` is what the call is filed under, which a channel row may set to another number). */
  talkgroup_ota?: number;
  talkgroup_tag: string;
  talkgroup_description: string;
  /** The talkgroup file's Tag and Category columns. */
  talkgroup_group_tag: string;
  talkgroup_group: string;
  /** Hz. */
  freq: number;
  /** How far off its channel the voice was, Hz (0: not measured). */
  freq_error: number;
  /** Unix seconds and ms. */
  start_time: number;
  stop_time: number;
  start_time_ms: number;
  stop_time_ms: number;
  /** Seconds and ms of audio. */
  call_length: number;
  call_length_ms: number;
  /** 1 / 0. */
  emergency: number;
  encrypted: number;
  /** The cipher its encryption sync named: P25 ALGID and key ID; -1 when none was heard (absent in calls saved before). */
  algid?: number;
  key_id?: number;
  /** 1: its encrypted voice was decrypted, at least in part (absent in calls saved before). */
  decrypted?: number;
  /** true: its times may be off: the recorder's clock was measured 250 ms or more off, or the operating system said it wasn't synchronized, when it ended (absent otherwise). */
  clock_off?: boolean;
  phase2_tdma: number;
  duplex: number;
  /** Its P25 priority and service-option mode bit. */
  priority: number;
  mode: number;
  /** TDMA / DMR slot (0 otherwise). */
  tdma_slot: number;
  /** P25: the NAC its voice carried (conventional) or its site's (trunked), in hex as channel files write it ("293"); "" otherwise (absent in calls saved before). */
  nac?: string;
  /** DMR color code; -1 otherwise. */
  color_code: number;
  /** NXDN RAN; -1 otherwise (absent in calls saved before NXDN). */
  ran?: number;
  audio_type: "analog" | "digital" | "digital tdma";
  /** The kind of system it came on (absent in calls saved before). */
  system_type?: SystemKindName;
  /** What its voice was: a conventional row's mode, or a trunked grant's (absent in calls saved before). */
  voice_mode?: VoiceModeName;
  /** What made its audio of its voice frames (absent: analog, TETRA, no frames, and calls saved before; "fixed": saved by 0.8.6 or before). */
  vocoder?: VocoderName | "fixed";
  /** Conventional analog: the tone it was matched on ("ctcss" / "dcs"), "search" (identified, not required), else "off". */
  tone_mode: "ctcss" | "dcs" | "search" | "off";
  /** The tone heard ("151.4 Hz", "D023N"), or "". */
  tone_detected: string;
  tone_confidence: number;
  /** Always 0 (Trunk Recorder's fields). */
  source_num: number;
  recorder_num: number;
  /** Reception: the channel's level and the noise under it (dBFS), their difference (dB), and the share of voice frames decoded cleanly (digital). */
  signal?: number | null;
  noise?: number | null;
  snr?: number | null;
  clean_voice_pct?: number | null;
  /** Every talkgroup patched with this one, its own included (only when patched). */
  patched_talkgroups?: number[];
  /** The frequencies it was on (one here): `time` Unix s, `pos` / `len` s into the audio. */
  freqList: { freq: number; time: number; pos: number; len: number; error_count: number; spike_count: number }[];
  /** Voice-frame errors over the call (digital), by interval: `pos` / `len` s into the audio. */
  errorList: { pos: number; len: number; frames: number; error_count: number; bad_frames: number; max_frame_errors: number; lost_frames?: number }[];
  /** Voice frames sent that never arrived (a fade), so in neither the audio nor `errorList`'s `frames`: its intervals' `lost_frames` together. 0: none known to be missing; absent: not known (analog, or a call saved before it was told). */
  lost_frames?: number;
  /**
   * The radios that talked: `time` Unix s, `pos` s into the audio. `tag`: the unit's name (the unit names
   * file or the alias heard, by the system's mode); `tag_ota`: the alias heard. `lat`, `lon`: where the radio said it was (GPS, decimal degrees), when it did.
   */
  srcList: { src: number; time: number; pos: number; emergency: number; encrypted?: number; duplex?: number; mode?: number; priority?: number; signal_system: string; tag: string; tag_ota: string; lat?: number; lon?: number }[];
  /**
   * In-band tones sent in its voice, in order (only when there were any): `type` "dtmf" | "knox" | "call_progress" | "tone";
   * `value` the digit, "350+440", or a single tone's Hz; `pos` / `len` s into the audio; `src` the radio talking (0: not known);
   * `origin` "frame" (the vocoder's tone frames) or "audio"; `level` dBm0 (tone frames).
   */
  tones?: { type: "dtmf" | "knox" | "call_progress" | "tone"; value: string; pos: number; len: number; src: number; origin: "frame" | "audio"; level?: number }[];
  /** What its tones make up (pages, alerts, digit strings, Morse), in order (only when there were any): see the recordings guide. */
  tone_patterns?: { pattern: TonePatternKind; tones: number[]; lengths: number[]; digits?: string; knox?: boolean; cycles?: number; format?: string; pos: number; len: number; src: number; origin: "frame" | "audio"; text: string; signals?: string[] }[];
  /** The system's signals it carried (their ids), in the order first heard (only when there were any). */
  signals?: string[];
}

/** Why a call wasn't recorded (`calls/why/<key>`, a call's `reason`): the recorder's `NotRecorded`, labels from `callFates()`. */
export type NotRecordedWhy = "ignored" | "notPicked" | "unknownTg" | "encrypted" | "noSource" | "noRecorder" | "noFrequency" | "noDecoder" | "decoderFailed";

/** Why a recorded call wasn't kept (`notSaved/why/<key>`): the recorder's `NotSaved`. */
export type NotSavedWhy = "silent" | "short" | "encrypted" | "writeFailed" | "noData" | "noise";

/** How a call ended (`end_reason`): the recorder's `CallEnd`. */
export type CallEndWhy = "terminator" | "squelch" | "nextTransmission" | "timeout" | "tooLong" | "reassigned" | "moved" | "released" | "stopped" | "decoderFailed";

/** What became of a copy of a call (`copies[].fate`): the recorder's `CopyFate`. The best copy's says why it was the best. */
export type CopyFateKey = "only" | "preferred" | "mostAudio" | "fewestErrors" | "earliest" | "ownAudio" | "duplicate";

/** One copy of a call (`copies[]`): a site's recording of it, how well it came in, and what became of it (the SDK's `CallCopy`). */
export interface CallCopy {
  /** Its site (absent: a conventional channel's). */
  site_id?: number;
  site?: string;
  /** The radio it was recorded on, by its id (`status.sources[].id`, a config source's `id`); absent: not known (a call saved before copies named it by id). */
  source_id?: number;
  fate?: CopyFateKey;
  /** Kept, then not saved (too short, say): its call is told by another copy. */
  not_saved?: NotSavedWhy;
  /** Its site is the one preferred for the call. */
  preferred?: boolean;
  /** Ms of audio, and of it decoded cleanly (copies are ranked by this). */
  audio_ms: number;
  clean_ms: number;
  /** Voice frames, those too damaged to play, and bit errors corrected (0: analog). */
  frames: number;
  bad_frames: number;
  error_count: number;
  /** Voice frames this copy missed (as the record's `lost_frames`). */
  lost_frames?: number;
  /** dB while heard (null: not measured). */
  signal: number | null;
  snr: number | null;
}

/**
 * A call lost (`callDropped`, `history.dropped`): recorded and then not kept
 * (`stage` `notSaved`, `why` a {@link NotSavedWhy}), or followed and never
 * recorded for want of a radio (`notRecorded`: `noSource`, no radio's band
 * takes it in; `noRecorder`, every recorder was busy). Calls passed over on
 * purpose (an encrypted grant, a talkgroup not on the list) aren't lost.
 */
export interface DroppedCall {
  /** Its call's number: a saved call's `call_num`, `status.calls[].id`. */
  callNum: number;
  /** Its system's short name. */
  system: string;
  site?: string;
  talkgroup: number;
  /** Its talkgroup's name ("": none). */
  alphaTag: string;
  freqHz: number;
  /** The source it was recorded on (its `id`); absent when none was. */
  source?: number;
  /** Unix seconds. */
  startTime: number;
  /** Seconds from its grant until it was lost. */
  lengthS: number;
  /** Where it was lost: the recorder's `CallLoss`, a `notSaved` call with a {@link NotSavedWhy}, a `notRecorded` one with a {@link NotRecordedWhy}. */
  stage: "notSaved" | "notRecorded";
  why: NotSavedWhy | NotRecordedWhy;
  /** The recorder's own words (a write's error). */
  detail?: string;
  /** dBFS while recorded (`notSaved`). */
  signal?: number;
  noise?: number;
  /** Voice frames decoded, and how many were bad (`notSaved`, but not `writeFailed` or `noData`). */
  voiceFrames?: number;
  badFrames?: number;
}

/** What a call's fates are called, from the recorder (`callFates()` in rules.ts): its SDK's `fates()`. */
export interface CallFates {
  notRecorded: { key: NotRecordedWhy; label: string }[];
  notSaved: { key: NotSavedWhy; label: string }[];
  callEnd: { key: CallEndWhy; label: string }[];
  /** `kept`: the copy was kept (every fate but `duplicate`: the SDK's `CopyFate::kept`). */
  copy: { key: CopyFateKey; label: string; kept: boolean }[];
}

/** A recorded call: `path` (no extension) under the capture folder. */
export interface CallEntry {
  path: string;
  record: CallRecord;
  /**
   * Whether its audio / its JSON stay in the recordings folder once the
   * plugins are done (Keep audio / Keep call JSON). False: they're gone, or
   * soon will be. Missing: kept (the browser version).
   */
  audio?: boolean;
  json?: boolean;
  /** What plugins made of it (a transcript, decoded pages), as they came; absent: nothing. */
  products?: Product[];
}

/** What was said in a call's audio (a {@link Product} of kind `transcript`). */
export interface Transcript {
  text: string;
  /** BCP 47 ("en", "es-MX"). */
  language?: string;
  /** What made it ("whisper-large-v3"). */
  model?: string;
  /** The text in pieces: ms from the start of the call's audio, the radio talking where known, how sure (0–1). */
  segments?: { start_ms: number; end_ms: number; text: string; unit?: number; confidence?: number }[];
}

/** A pager message (a {@link Product} of kind `page`). */
export interface Page {
  protocol: "pocsag" | "flex" | (string & {});
  /** Symbols a second. */
  baud: number;
  /** The pager it's for: POCSAG's RIC, FLEX's capcode. */
  address: number;
  /** POCSAG's function bits, 0–3. */
  function?: number;
  format: "alpha" | "numeric" | "tone" | "binary";
  text: string;
  /** Bit errors corrected. */
  errors?: number;
}

/** An ACARS block (a {@link Product} of kind `acars`). */
export interface AcarsMessage {
  mode: string;
  /** The aircraft's registration ("N12345"). */
  registration: string;
  flight?: string;
  /** What kind of message: two characters ("H1", "Q0"). */
  label: string;
  block_id?: string;
  ack?: string;
  message_no?: string;
  text: string;
  /** More blocks of the message follow. */
  more?: boolean;
  errors?: number;
}

/**
 * Something a plugin made of a call (the plugin protocol's `call.product`, as trunk-recorder-plugin's
 * `Product`): its `kind` says what `data` is. A kind without a type here is shown by its `data.text`.
 */
export type Product = {
  /** The call it's of: its record's `transmission_id`. */
  transmission_id: string;
  /** The plugin that made it (its id). */
  by: string;
  /** Unix seconds: when it was heard (a page) or made (a transcript). */
  time: number;
  /** The call in brief, on a `product` message (an entry's own products leave it out). */
  call?: { system_id: number; short_name: string; talkgroup: number; talkgroup_tag?: string; freq_hz: number; path?: string };
} & ({ kind: "transcript"; data: Transcript } | { kind: "page"; data: Page } | { kind: "acars"; data: AcarsMessage });

/** A recorded call's system: its record's short_name, else its folder. */
export const systemOf = (c: CallEntry) => c.record.short_name || c.path.split("/")[0] || "";

export interface Spectrum {
  source: number;
  centerHz: number;
  rateHz: number;
  bins: number[];
}

/**
 * How a source's band rolls off at its edges (answers profileSource), or why
 * it couldn't be looked at. Spectra run from −rateHz/2 to +rateHz/2 (1024
 * points, dB, uncalibrated); `rows`: a waterfall of the capture, oldest first,
 * whole dB. `lowHz` / `highHz`: how far in from each edge the noise floor is
 * 3 dB or more below its mid-band level (`referenceDb`); `lowDropDb` /
 * `highDropDb`: how far below it is at the very edge.
 */
export type SourceProfile =
  | { source: number; error: string }
  | {
      source: number;
      centerHz: number;
      rateHz: number;
      spectrum: number[];
      floor: number[];
      rows: number[][];
      referenceDb: number;
      lowHz: number;
      highHz: number;
      lowDropDb: number;
      highDropDb: number;
      /** The guard band to leave at each edge, Hz. */
      suggestedGuardHz: number;
    };

// ── first-run survey (crates/trunk-app/src/survey.rs) ────────────────────────

/** A band the survey can scan. */
export interface SurveyBand {
  id: string;
  label: string;
  loHz: number;
  hiHz: number;
  defaultOn: boolean;
}

/** A range of frequencies, Hz. */
export interface HzRange {
  loHz: number;
  hiHz: number;
}

/** A band scanned (`id` one of the SurveyBand ids), or a range of one's own (`id` null). */
export interface ScanRange extends HzRange {
  id: string | null;
}

/** What a scan covers: bands by id (SurveyBand), and ranges of one's own. Neither: the bands on by default. */
export interface SurveyScan {
  bands: string[];
  ranges?: HzRange[];
}

/** A signal the scan found. `freqHz` as heard (uncorrected); `correctedHz` once the ppm is known. `band`: the hop's band or range; null: a frequency looked for outside every band. */
export interface SurveyCandidate extends SignalReading {
  correctedHz: number | null;
  band: ScanRange | null;
  /** The frequency looked for it was probed for (surveyStart's lookFor), if one. */
  targetHz?: number | null;
  /** A frequency looked for: the share of the time its carrier was up. */
  up?: number | null;
}

/** What was made of a signal: a scan's candidate and a found signal both say it so (crates/trunk-app/src/found.rs). */
export interface SignalReading {
  /** Where it was heard (a candidate: by the radio's own reckoning; a found signal: its channel). */
  freqHz: number;
  snrDb: number;
  widthHz: number;
  kind: SurveyKind;
  /** What it is, as a person reads it ("P25 control channel"). */
  label: string;
  frames: number;
  good: number;
  bad: number;
  modulation: string;
  identity: SiteIdentity;
  /** DMR: the trunking its control blocks are ("DMR Capacity Plus", …) and its colour code. */
  dmr?: { variant: string | null; colorCode: number | null } | null;
  /** NXDN: its rate and RAN, and (a control channel) its system and site codes. */
  nxdn?: { rate: "nxdn48" | "nxdn96"; ran: number | null; system: number | null; site: number | null } | null;
  /** TETRA: what its cell says of itself: its main carrier, where the control channel is (null: not said yet). */
  tetra?: { mainHz: number | null } | null;
  /** FM: its CTCSS tone or DCS code, as a row's Code has it; null: none heard. */
  tone?: string | null;
}

/** A signal found on the air, by any scan or while recording (the config's `findSignals`): kept between runs, a suggestion until it's set up or ignored. */
export interface FoundSignal extends SignalReading {
  /** Times heard: once a scan, once a pass of one kept going, and each transmission heard while recording. */
  heard: number;
  /** Unix ms. */
  firstMs: number;
  lastMs: number;
  ignored: boolean;
  /** Listens to it running, while recording, that told nothing new. */
  dry: number;
  /** A conventional channel's code, as a row's Code has it ("" none heard); null: not one's. Every code heard on it: the `heard` message. */
  code: string | null;
}

/** What a site looked for showed: heard (`active`), another site's, something not confirmed as it, nothing, or not listened to. */
export type SiteVerdict = "active" | "otherSite" | "unconfirmed" | "inactive" | "notChecked";

/** A site looked for, judged by what its frequencies showed (the recorder's sitecheck). */
export interface SurveySite {
  label: string;
  verdict: SiteVerdict;
  why: string;
  /** The frequency it rests on, how well that decoded, and its level (dB over the floor). */
  freqHz: number | null;
  quality: "good" | "marginal" | "poor" | null;
  snrDb: number | null;
}

/** What the survey looks for (surveyStart's lookFor): its sites' frequencies (or, none, licensed ones), each listened to `listenS`. */
export interface SurveyLookFor {
  freqsHz: number[];
  sites: { label: string; freqsHz: number[]; expect: SiteIdentity; colorCode?: number }[];
  type?: System["type"];
  listenS?: number;
  /** Any one frequency will do (licensed ones: which is the control channel isn't known): once a control channel is heard on one, those scanned with it aren't listened to for all of `listenS`. */
  untilFound?: boolean;
}

export interface SurveyMonitor {
  freqHz: number | null;
  /** The kind of system the control channel is: its neighbours' and the sites added from it. */
  kind: "p25" | "smartnet";
  heardHz: number;
  identity: SiteIdentity;
  /** The frequency the control channel announces for itself. */
  advertisedHz: number | null;
  secondary: number[];
  /** Neighbouring sites it announces. */
  adjacent: AdjacentSite[];
  voice: { freqHz: number; grants: number; tdma: boolean }[];
  idens: number;
  good: number;
  bad: number;
  /** Seconds of air the decoded messages account for (P25), of `elapsedS`. */
  airS?: number;
  modulation: string;
  snrDb: number | null;
  offsetHz: number | null;
  /** Total correction to set, ppm. */
  ppm: number | null;
  gain: { state: "off" | "waiting" | "running" | "done"; steps: { gainDb: number; snrDb: number; okRatio: number; clipped: number }[]; bestDb: number | null };
  elapsedS: number;
  ready: boolean;
  /** A SmartNet control channel: the band plan learned from where granted channels light up. */
  smartnet: {
    ccChan: number | null;
    altChans: number[];
    channels: number[];
    points: { chan: number; hz: number; riseDb: number }[];
    spacingHz: number | null;
    inliers: number | null;
    bandplan: SmartnetBandplan | null;
  } | null;
}

/** What to put in the config. */
export interface SurveySuggestion {
  type: "p25" | "smartnet";
  /** SmartNet: the learned band plan. */
  bandplan: SmartnetBandplan | null;
  controlChannels: number[];
  ppm: number | null;
  /** As the source takes it (an RTL-SDR: whole ppm). */
  ppmApply: number | null;
  gainDb: number | null;
  centerHz: number;
  voiceCovered: number;
  voiceTotal: number;
  spanHz: number;
  /** The site it heard. */
  identity: SiteIdentity;
  voiceChannels: number[];
}

/** An FCC license near the user on a frequency the survey heard (the trunkrecorder.pro API's). */
export interface SurveyLicense {
  callSign: string | null;
  licensee: string | null;
  serviceCode: string | null;
  serviceDesc: string | null;
  freqHz: number | null;
  emission: string | null;
  distanceM: number | null;
  bearingDeg: number | null;
  bearingCardinal: string | null;
  city: string | null;
  state: string | null;
  /** "A" active; anything else has lapsed. */
  status: string | null;
  locationKind: string | null;
}

/** Who holds a call sign (the trunkrecorder.pro API's). */
export interface CallSignHolder {
  callSign: string;
  licensee: string | null;
  serviceCode: string | null;
  serviceDesc: string | null;
  status: string | null;
  city: string | null;
  state: string | null;
}

/** The licenses found on one frequency looked up; `historical`: none active on it, so these have lapsed. */
export interface LicenseResultRow {
  freqHz: number;
  historical: boolean;
  licenses: SurveyLicense[];
}

export type SurveyState =
  | { stage: "idle" }
  | {
      stage: "scanning" | "monitoring" | "done";
      /** The source it scans with; null: a spare radio (`radio` names it), beside the recording. */
      source: number | null;
      radio?: string | null;
      /** Looking for a system: how many of its frequencies, how many listened to so far, for how long each. */
      lookFor?: { freqs: number; probed: number; listenS: number; type: System["type"] | null } | null;
      /** Its sites, judged so far. */
      sites?: SurveySite[];
      message: string;
      error: string | null;
      /** Where it is; `pass`: which time round, from 1, for one kept going (surveyStart's `repeat`); null: it goes once. */
      progress: { hop: number; hops: number; band: ScanRange | null; centerHz: number; pass: number | null } | null;
      candidates: SurveyCandidate[];
      monitor: SurveyMonitor | null;
      suggest: SurveySuggestion | null;
    };

// ── plugins (desktop app) ─────────────────────────────────────────────────────

/** A plugin's settings, as JSON Schema — the subset the settings form draws (trunk-recorder-plugin's schema.rs). */
export interface PluginSchema {
  type?: "object" | "string" | "integer" | "number" | "boolean" | "array";
  title?: string;
  description?: string;
  default?: unknown;
  properties?: Record<string, PluginSchema>;
  "x-order"?: string[];
  enum?: (string | number)[];
  "x-enum-labels"?: string[];
  format?: string;
  "x-secret"?: boolean;
  /** Filled in by the plugin (`settings.save`), not typed: shown, not edited. */
  readOnly?: boolean;
  /**
   * On a list of objects: the plugin says which items there are (`settings.save`), the user edits each one's fields
   * (those that aren't `readOnly`) but adds and removes none.
   */
  "x-fixed"?: boolean;
  /** A read-only web address: its open button's label ("Open" when not given). */
  "x-open"?: string;
  /** A read-only value shown large in a box of its own, with a copy button: one to find at a glance and read off (a code to match). */
  "x-callout"?: boolean;
  "x-multiline"?: boolean;
  minimum?: number;
  maximum?: number;
  /** A number's step (a slider's, with `x-slider`). */
  multipleOf?: number;
  /**
   * A number drawn as a slider alone, from `minimum` to `maximum` in steps of `multipleOf` (a level: "+3"). Without
   * it, a number with both a `minimum` and a `maximum` is a slider with its box to type in.
   */
  "x-slider"?: boolean;
  /** What few change: folded under the other settings, as "More", until it's set. */
  "x-advanced"?: boolean;
  items?: PluginSchema;
  /** Fields that have to be filled in (of an object). */
  required?: string[];
  /** This field has to be filled in (as the plugin marked it; SDK 0.1.0 leaves it on the field). */
  "x-required"?: boolean;
  /** A system's short name: drawn as a menu of the systems. */
  "x-system"?: boolean;
  /** A list of systems' short names: drawn as the systems to tick. */
  "x-systems"?: boolean;
  /** A list of tones typed in (each `{pattern, tonesHz, digits, lengthsS, toleranceHz}`, as a signal's): drawn as tones to build, with ▶. */
  "x-tones"?: boolean;
  /** A list of signals, as `system:ID`: drawn as every system's signals to tick. */
  "x-signals"?: boolean;
  /**
   * Names items of the top-level list it names (`"destinations"`), by their `id`, else their `name`: drawn as a menu
   * (a string) or the items to tick (a list). Renaming an item renames what names it.
   */
  "x-ref"?: string;
  /** An object in a list: the field whose value titles it ("name"). */
  "x-title"?: string;
  /** An object in a list: its line in the list, as segments ("{event}", "{systems|any system}", "→ {to}"). */
  "x-summary"?: string[];
  /**
   * Shown only when the object's other fields are so: `{"type": "command"}`, `{"event": ["signal", "tone"]}`. Each
   * field's condition is a value, a list of values, `{"pattern": "<regular expression>"}` (its text matches, in
   * either case) or `{"not": <any of these>}`.
   */
  "x-when"?: Record<string, unknown>;
  /**
   * Can be set only when the object's other fields are so (conditions as `x-when`'s): when not, it's shown switched
   * off and greyed, and keeps its value. For what only applies with another setting as it is (what only the user's
   * own server takes); the plugin itself must leave it out then too.
   */
  "x-enabled-when"?: Record<string, unknown>;
  /** On a list of strings: talkgroups, typed as everywhere else in the app ("1001 1000-1099; 507*") and checked. */
  "x-talkgroups"?: boolean;
  /** Buttons on this object (an item of a list, or the whole settings): each sends the plugin the object as edited. */
  "x-actions"?: PluginActionDef[];
}

/** A plugin's button (`x-actions`): the plugin is sent `action` and answers how it went. */
export interface PluginActionDef {
  id: string;
  label: string;
  hint?: string;
  /** Can be pressed only while the object's fields are so (as a field's `x-enabled-when`): when not, it's shown greyed. */
  "x-enabled-when"?: Record<string, unknown>;
}

/** A button a plugin adds elsewhere (`contribute`): it adds `item` (its `{placeholders}` filled in) to the settings list `append`. */
export interface PluginContribution {
  /** Where: `signal` (each of a system's signals in Setup: `{system}`, `{signal}` = system:ID, `{id}`, `{name}`). */
  on: "signal";
  label: string;
  hint?: string;
  append: string;
  item: unknown;
}

/** What a plugin says it is (`<plugin> --describe`). */
export interface PluginManifest {
  id: string;
  name: string;
  version: string;
  description: string;
  api: number;
  subscribe: string[];
  audio_formats: string[];
  config?: PluginSchema;
  system_config?: PluginSchema;
  /** Those of its settings (`config`'s top-level keys) a system may set again for itself; none: every system has the plugin's. */
  system_overrides?: string[];
  /** Those of its settings for each system (`system_config`'s top-level keys) a site may set again for itself; none: a system's sites have its settings. */
  site_overrides?: string[];
  homepage?: string;
  repository?: string;
  authors?: string[];
  license?: string;
  /** A page of its own in the navigation, for settings too many for its card. */
  page?: { title?: string };
  contribute?: PluginContribution[];
  /** It takes changes to its settings as they're made, without restarting. */
  live_settings?: boolean;
}

/** A service a plugin talks to, as the plugin reports it. */
export interface PluginEndpoint {
  name: string;
  state: "unknown" | "up" | "degraded" | "down";
  latencyMs?: number;
  lastOk?: number;
  lastError?: string;
}

/** What a plugin says of its work (its `metrics` message; every field optional). */
export interface PluginMetrics {
  queued?: number;
  retrying?: number;
  inFlight?: number;
  retries?: number;
  bytesSent?: number;
  latencyMs?: number;
  /** Unix seconds. */
  lastOk?: number;
  lastError?: number;
  lastErrorText?: string;
  endpoints?: PluginEndpoint[];
  extra?: Record<string, unknown>;
}

/** How a plugin is doing, worst last: the SDK's `State` (a plugin says ok, warning or error; the recorder says off and starting). */
export const PLUGIN_STATES = ["off", "starting", "ok", "warning", "error"] as const;
export type PluginState = (typeof PLUGIN_STATES)[number];

/** What became of a call at a plugin: the SDK's `Outcome`. */
export type PluginOutcome = "ok" | "skipped" | "declined" | "failed";

/** A setting a copy of a plugin requires and has left empty (`runtime.copies[].needs`). */
export interface PluginNeed {
  /** Its key in the plugin's settings, and its title. */
  key: string;
  title: string;
  /** One of the settings for each system (`system_config`): the copy runs, without the systems it's empty for. Else one of its own: it isn't started. */
  perSystem: boolean;
  /** The systems it's empty for, by id (none: for no system, the copy's own settings decide). */
  systems: number[];
}

/** One copy of a plugin, how it's doing (`runtime.copies[]`): its words are its own, not said to be the copy's. */
export interface PluginCopyRuntime {
  copy: number;
  state: PluginState;
  message: string;
  ok: number;
  skipped: number;
  declined: number;
  failed: number;
  unreported: number;
  lastFailure: string;
  metrics?: PluginMetrics | null;
  /** Its required settings left empty, its own and its systems': the recorder judges it, the copy on or off, recording or not. */
  needs: PluginNeed[];
  /** A change to its own settings is taken as it runs; false: it restarts with it (the plugin doesn't take them live, or a system has settings of its own for this copy). */
  live: boolean;
}

/** How a plugin is doing while recording. */
export interface PluginRuntime {
  state: PluginState;
  message: string;
  ok: number;
  /** Not for it (a system it isn't set up for, a filtered talkgroup). */
  skipped: number;
  /** The service answered and turned it away, as it means to (it has the call already). */
  declined: number;
  failed: number;
  lastFailure: string;
  /** Why calls were skipped, declined or failed (what the plugin said of each; never "ok"), most first. */
  reasons?: { outcome: PluginOutcome; reason: string | null; rest?: boolean; calls: number }[];
  /** The keys of its own required settings some copy that's on leaves empty: the recorder judges it, recording or not. That copy isn't started until they're filled in (which copy, and what its systems need: `copies[].needs`). */
  needs: string[];
  /** Its recent log lines, each with the copy that said it (its number). */
  log: { time: number; copy: number; level: LogLevel; text: string }[];
  metrics?: PluginMetrics | null;
  /** Unix seconds of its last result, success, failure. */
  lastResult?: number | null;
  lastOk?: number | null;
  lastFail?: number | null;
  /** Its process: restarts, events dropped (fell behind), seconds up. */
  restarts?: number;
  dropped?: number;
  uptimeS?: number | null;
  /** Finished calls waiting out a delay for it. */
  held?: number;
  /** Calls it was given and never reported on within the hour the recorder waits: none of the counts above, which are what it said. */
  unreported?: number;
  /** Results per minute, the last hour: [minute start (Unix s), [ok, skipped, declined, failed, unreported]]. */
  minutes?: [number, [number, number, number, number, number]][];
  /** What it says stays true until it says otherwise (settings to fix), beside `message`; `state` is the worst of these and its status. */
  notices?: { state: PluginState; message: string }[];
  /** Each copy's own, by its number (a copy's block shows its own; the plugin's state, counts and `metrics` are what they come to): every copy the config has, once the plugin can be asked what it is. */
  copies?: PluginCopyRuntime[];
}

export type PluginValues = Record<string, unknown>;
/** A system's settings for a plugin, by copy number ("1", "2"…): for each, what the plugin's
 * `system_config` describes, with `override` (those of the copy's own settings the plugin lets a
 * system change, for this system) and `perSite` (each site's own, by site id). A copy the system
 * has nothing for is told of it with no settings. */
export type SystemPluginValues = Record<string, PluginValues>;

/** The key in a system's settings for a plugin that holds the plugin settings it overrides. */
export const OVERRIDE = "override";

/** The key in a system's settings for a plugin that holds each site's own (by site id): what it sets again of the system's. */
export const PER_SITE = "perSite";

/** A system's settings for copy `copy` of a plugin (`plugins[id]`), if it has any. */
export function copySettings(v: SystemPluginValues | undefined, copy: number): PluginValues | undefined {
  return v?.[String(copy)];
}

/** A copy's own settings (without what it overrides, nor its sites'). */
export function copyOwn(v: PluginValues | undefined): PluginValues {
  const { [OVERRIDE]: _, [PER_SITE]: __, ...own } = v ?? {};
  return own;
}

/** Each site's own settings in a copy, by site id. */
export function copyPerSite(v: PluginValues | undefined): Record<string, PluginValues> {
  const o = v?.[PER_SITE];
  return o && typeof o === "object" && !Array.isArray(o) ? (o as Record<string, PluginValues>) : {};
}

/** The plugin settings a copy overrides. */
export function copyOverride(v: PluginValues | undefined): PluginValues {
  const o = v?.[OVERRIDE];
  return o && typeof o === "object" && !Array.isArray(o) ? (o as PluginValues) : {};
}

/** A setting with nothing in it. */
export const blankValue = (x: unknown) => x === undefined || x === null || x === "" || (Array.isArray(x) && x.length === 0);

/** Settings with nothing in them: nothing to keep. */
export function blank(v: PluginValues | undefined): boolean {
  return !v || Object.values(v).every(blankValue);
}

/** A copy from its parts, each left out when there's nothing in it: its own settings, what it overrides, its sites' own. */
export function copyOf(own: PluginValues, over: PluginValues, perSite: Record<string, PluginValues>): PluginValues {
  const sites = Object.fromEntries(Object.entries(perSite).filter(([, v]) => !blank(v)));
  return { ...own, ...(blank(over) ? {} : { [OVERRIDE]: over }), ...(Object.keys(sites).length ? { [PER_SITE]: sites } : {}) };
}

/** An installed plugin (or one the config names), and what it is. Whether it's on, and its settings, are in the config. */
export interface PluginInfo {
  id: string;
  /** Its executable. */
  path: string;
  /** A build of the user's own (not installed in the plugins folder). */
  custom: boolean;
  /** The GitHub repository it was installed from, when that wasn't the registry (nobody reviewed it). */
  unlistedFrom?: string | null;
  /** Null when it can't be asked (see `problem`). */
  manifest: PluginManifest | null;
  problem: string | null;
  runtime: PluginRuntime;
}

export interface PluginsList {
  plugins: PluginInfo[];
  /** The M4A encoder found for the config's choice (null: none). */
  encoderFound: string | null;
}

/** A plugin in the registry (crates/trunk-pro/src/plugins/store.rs): one release of it, pinned. */
export interface PluginListing {
  id: string;
  name: string;
  description: string;
  repository: string;
  homepage?: string;
  license: string;
  tier: "official" | "community" | "unlisted";
  version: string;
  api: number;
  tag: string;
  commit: string;
  /** Its release downloads, by target ("aarch64-unknown-linux-gnu", "universal-apple-darwin", …). */
  assets: Record<string, { url: string; sha256: string }>;
  /** Why this recorder can't install it (no build for this computer, a newer plugin API); null when it can. */
  unavailable: string | null;
}

/** Which store: the plugins' (the registry) or the interfaces'. */
export type StoreKind = "plugin" | "interface";

/** A store's list, and where it came from. */
interface StoreList {
  /** "registry": just fetched; "saved": fetched before (it couldn't be reached); "built-in": this version's copy. */
  source: "registry" | "saved" | "built-in";
  /** When it was fetched, Unix seconds. */
  fetched: number | null;
  /** Why it couldn't be reached. */
  problem: string | null;
}

export type Store =
  | (StoreList & {
      kind: "plugin";
      /** This computer's release target, e.g. universal-apple-darwin. */
      target: string | null;
      listings: PluginListing[];
    })
  | (StoreList & { kind: "interface"; listings: InterfaceListing[] });

/** One listing of either store. */
export type StoreListing = PluginListing | InterfaceListing;

/** An install (of a plugin or an interface) as it goes. `key` is what was asked for: an id, or a repository. */
export interface InstallProgress {
  kind: StoreKind;
  key: string;
  /** What it installs, once known. */
  id: string;
  stage: "finding" | "downloading" | "checking" | "installing" | "done" | "failed";
  message: string | null;
}

/** A code a conventional frequency carried (crates/trunk-app/src/heard.rs), in a row's Tone form ("" = none). */
export interface HeardCode {
  code: string;
  /** Calls recorded with it. */
  calls: number;
  /** Transmissions no row took. */
  skipped: number;
  lastMs: number;
}

/** A folder on the recorder's computer and its subfolders; `parent` null at the top. */
export interface DirListing {
  path: string;
  parent: string | null;
  dirs: string[];
  /** Its .json files. */
  files?: string[];
  home: string;
  sep: string;
  error: string | null;
}

// ── The dashboard ────────────────────────────────────────────────────────────
//
// Series are named by `/`-separated keys (crates/trunk-app/src/stats):
//   <source>/{noise,peak,clipPct,quiet,samples,dropped,errors,ppm,tune,lateMs}   (<source>: SourceStatus.key, src/<kind>-<serial or address> or src/<id>; lateMs: over the network)
//   sys/<shortName>/{active,recording,calls,airMs,audioBytes,notSaved,dup}  notSaved/why/<silent|short|encrypted|writeFailed|noData|noise>
//   <site>/cc/{good,bad,locked,syncs,nidFails,flywheels,eqResets,frames,sep,offset,signal,noise,snr,inSync,deviation,airSym,coverage,syncLossSym,phaseErr}
//   <site>, <channel>: calls/{started,recorded,skipped}  calls/why/<ignored|notPicked|unknownTg|encrypted|noSource|noRecorder|noFrequency|noDecoder|decoderFailed>
//                      voice/<imbe|ambe|acelp>/{frames,bad,errors}   (each copy of a call, where it was heard)
//                      notSaved, notSaved/why/<silent|short|encrypted|writeFailed|noData|noise>  (a system's: the sum of its sites' and channels')
//   <channel>/{open,signal,closed,noise,snr}
//     <site> = sys/<shortName>, or sys/<shortName>/site/<site> (several sites); <channel> = sys/<shortName>/ch/<Hz>
//   all/{calls,airMs,audioBytes}  day/{calls,airS,audioBytes}  eng/{load,recording,channels,recorders}
//   plat/{cpu,proCpu,proCores,proMem,mem,memAvail,swap,memPsi,memLevel,load1,temp,throttledUs,piThrottled}
//   plat/disk/<recordings|data>/{free,freePct}  net/{rx,tx,errors,up,rtt,dns}
//   plg/<id>/{state,ok,skipped,declined,failed,dropped,restarts,held,queued,latency,bytes}
// Running totals arrive as rates per second; everything else as it is.

/** What a dashboard watches: `spectrum:<source>`, `log` (every system's log lines) or `log:<shortName>` (one system's), `rf:<source>`, `decode:<shortName>`, `platform`, `unit`. */
export type Topic = string;

/** One series from the history: points every `stepS` from `t0`; null where nothing was measured. */
export interface SeriesData {
  t0: number;
  stepS: number;
  /** Averages. */
  v: (number | null)[];
  /** Lowest and highest in each step. */
  lo: (number | null)[];
  hi: (number | null)[];
  /** The minutes measured in each step (a rate × n × 60 is the amount). */
  n: number[];
}

/** A channel listened to now, with its power and the noise floor under it. */
export interface ChannelSnapshot {
  system: string;
  /** The site it is for (none: a conventional channel). */
  site?: string | null;
  freqHz: number;
  source: number;
  kind: "control" | "voice" | "carrier" | "conventional";
  powerDb: number;
  noiseDb: number;
  snrDb: number;
  offsetHz: number | null;
  /** The receiver's eye opening (~10+ clean, ~1 noise). */
  quality: number | null;
  /** CQPSK's phase error, RMS degrees (under 10 clean, ~25 noise). */
  phaseErrDeg: number | null;
  calls: number;
  /** A conventional channel: its mode. */
  mode?: Channel["mode"];
  /** A conventional channel: its rows' names, each once. */
  names?: string[];
  /** A conventional channel: its open threshold now, dB over the noise floor, and whether it's learned (`autoSquelch`). */
  squelchDb?: number;
  squelchAuto?: boolean;
}

/** What a problem is about, by id (crates/trunk-app/src/problems.rs `About`): a source (`settings.id`), a site or a system (the config's `id`); a plugin (its id), a folder calls are written to or a disk watched (as `host.platform` names them: `recordings`, `spool`, `data`); the computer; the clock; the call store. Its name is the page's to show. */
export type ProblemAbout =
  | { of: "source"; id: number }
  | { of: "site"; id: number }
  | { of: "system"; id: number }
  /** A copy of a plugin, by its label (`copyLabel`: the plugin's id for its first copy, `id#N` for copy N). */
  | { of: "plugin"; id: string }
  | { of: "folder"; id: string }
  | { of: "disk"; id: string }
  | { of: "computer" }
  | { of: "clock" }
  | { of: "store" };

/** A problem's kind and its figures (crates/trunk-app/src/problems.rs `What`). */
export type ProblemWhat =
  /** A source losing samples, a second: calls lose audio. */
  | { kind: "dropping"; perS: number }
  /** What its radio said went wrong (in the last minute). */
  | { kind: "radioError"; error: string }
  /** Its samples at full scale, %: its gain is too high. */
  | { kind: "clipping"; pct: number }
  /** Its peaks, dBFS, at full scale: its gain is too high. */
  | { kind: "fullScale"; peakDb: number }
  /** A suggestion: its samples a few ADC steps tall for a minute, and for a day no call on it, nor a control channel that decoded well (`peakDb`: their average); not when the gain tuner found no better gain. */
  | { kind: "gainLow"; peakDb: number }
  /** Its frequency error, ppm (AutoTune off), and the ppm that removes it. */
  | { kind: "ppmOff"; ppm: number; apply: number | null }
  /** The rate it delivers samples at, and its own, Hz. */
  | { kind: "rateOff"; measuredHz: number; rateHz: number }
  /** A site whose control channel isn't in any source's band. */
  | { kind: "noControlChannel" }
  /** The control channel heard is another system's or site's: why. */
  | { kind: "otherSystem"; why: string }
  /** A TETRA carrier whose site's control channel, on this frequency (Hz), no source receives: no calls on it can be followed. */
  | { kind: "controlElsewhere"; hz: number }
  /** Its control channel stopped decoding: hunting; `hz`, the control channel it's on (as it hunts, the one it tries; null: none yet). */
  | { kind: "controlLost"; hz: number | null }
  /** Control messages lost, %. */
  | { kind: "controlPoor"; lostPct: number }
  /** Messages a second decoded, against its usual (the same quarter hour on earlier days, from the dashboard's history). */
  | { kind: "underUsual"; rate: number; usual: number }
  /** A system that lost calls in the last 5 minutes for want of a free recorder. */
  | { kind: "noRecorder" }
  /** A system that lost calls in the last 5 minutes outside every source's band. */
  | { kind: "outOfBand" }
  /** A system whose voice needs a codec that doesn't come with the app and isn't set up (TETRA's tables; `host.platform.tetraCodec` says where they go): its calls are followed, not recorded. */
  | { kind: "noCodec" }
  /** A site's control channel decoding (`hz` empty), or a conventional system's channels on these frequencies (Hz), panicked, were reset three times and are left off until recording starts again. */
  | { kind: "decoderStopped"; hz: number[] }
  /** A folder calls are written to takes no files: why, in a few words (`host.platform.folders` has the detail and fix), and the files not written since. */
  | { kind: "unwritable"; why: string; lost: number }
  /** A disk under 10% free (warning), under 5% (error): its share used, %. */
  | { kind: "diskFull"; usedPct: number }
  /** The RAM spool went and wasn't made again: calls go to the recordings folder. */
  | { kind: "spoolGone" }
  /** The RAM spool was deleted while running (made again) this many times, the last within a day. */
  | { kind: "spoolRemoved"; times: number }
  /** The RAM spool under 25% free (warning: uploads aren't keeping up), under 10% (error): its share used, %. */
  | { kind: "spoolFilling"; usedPct: number }
  /** Memory used over 90%, the OS's pressure stall over 10% or its word low (warning); over 97% or its word critical (error). */
  | { kind: "memoryShort"; usedPct: number | null }
  /** CPU busy over 90%. */
  | { kind: "cpuBusy"; pct: number }
  /** A Raspberry Pi throttled (under-voltage or heat). */
  | { kind: "throttled" }
  /** Hotter than 80 °C. */
  | { kind: "hot"; celsius: number }
  /** Of the hosts checked (`monitor.checkHosts`), the share answering, % (none: error), and those that don't (`host:port`). */
  | { kind: "hostsDown"; upPct: number; down: string[] }
  /** The clock's verdict (`host.platform.clock.problem`), in its words. */
  | { kind: "clockOff"; why: string }
  /** Calls are to be kept as M4A (`archiveM4a`, or a plugin that's on takes it) and can't be: encoding is off (`m4a.encoder` none), or no encoder was found. They're kept as WAV. */
  | { kind: "noEncoder"; off: boolean }
  /** The call store couldn't be opened, what it said: nothing is kept until it opens (the calls' index, talkgroups, aliases, the radio registry, the dashboard's history). */
  | { kind: "storeOff"; error: string }
  /** The call store's writer stopped: nothing more is written to it. */
  | { kind: "writerStopped" }
  /** The call store's last batch of writes failed, what it said (lost to it until the next start indexes the calls from their files). */
  | { kind: "writeFailed"; error: string }
  /** Its daily backup of what can't be rebuilt failed. */
  | { kind: "backupFailed"; error: string }
  /** Cutting calls past `storage.retentionDays` failed. */
  | { kind: "retentionFailed"; error: string }
  /** A plugin that's on can't be run: why. */
  | { kind: "pluginProblem"; why: string }
  /** A service a plugin talks to isn't answering. */
  | { kind: "serviceDown"; name: string; error: string }
  /** A plugin says it isn't well, in its words (its level is the problem's). */
  | { kind: "pluginState"; message: string }
  /** A plugin failed more than 5% of its last hour's calls (10 or more). */
  | { kind: "callsFailing"; failed: number; tries: number }
  | { kind: "callsUnreported"; calls: number }
  /** What's done for a system in the background with `service` keeps failing, 3 times in a row or more, and what was last said of it: its daily update from RadioReference, or its share with the directory. A suggestion (`info`): it's tried again by itself, and recording goes on. Control access only. */
  | { kind: "updateFailing"; service: "radioReference" | "directory"; error: string };

/** Something wrong now, as the recorder judges it (crates/trunk-app/src/problems.rs): the page shows these and judges nothing. `level` `info` is a suggestion. */
export interface Problem {
  about: ProblemAbout;
  level: "info" | "warning" | "error";
  what: ProblemWhat;
  /** Since when, Unix s. */
  since: number;
}

/** What every event has (crates/trunk-app/src/stats/events.rs `MonitorEvent`): when, Unix seconds, and how serious (a problem's own level; of the one-offs, `spoolFull` an error, `clockStep` a warning, the rest `info`). */
interface EventBase {
  type: "monitorEvent";
  t: number;
  level: Problem["level"];
}

/** A talkgroup heard for the first time (its name as its call has it; "": none). */
export interface TgFirstSeenEvent extends EventBase {
  kind: "tgFirstSeen";
  system: string;
  talkgroup: number;
  alphaTag: string;
}

/** A radio heard for the first time (once the registry has a baseline). */
export interface UnitFirstSeenEvent extends EventBase {
  kind: "unitFirstSeen";
  system: string;
  unit: number;
  alias: string;
}

/** Made for the recorder's own watchers, never sent: a call began, a radio transmitted or affiliated, a minute's calls. */
export interface WatchersEvent extends EventBase {
  kind: "tgActive" | "unitActive" | "unitAffiliated" | "callVolume";
  system: string;
  talkgroup?: number;
  unit?: number;
  units?: number[];
  perMin?: number;
}

/** A call's tones made one of the system's signals: what was heard ("two-tone 781.25 → 875 Hz, 0.98 + 2.98 s (Quick Call II)"), and the signals it is (their ids). */
export interface TonePatternEvent extends EventBase {
  kind: "tonePattern";
  system: string;
  talkgroup: number;
  alphaTag?: string;
  text: string;
  signals: string[];
}

/**
 * A problem appeared, or got more serious (`problem`; once it has lasted 10 s), or went (`problemGone`, as it last was): an
 * edge of the recorder's problems list, the only events troubles have. `problem.about` is what it's about, by id; `system`,
 * `site`, `title` and `device` are what that was called then (a site's or system's system by short name, a site's own name,
 * a source's title and radio), for the feed to say after the config changed. A problem's events are its episode: its id,
 * when it first started, Unix s, and how many times it started (more than once); a start replaces its episode's events, an
 * end (`ends`) its end.
 */
export interface ProblemEvent extends EventBase {
  kind: "problem" | "problemGone";
  problem: Problem;
  system?: string;
  site?: string;
  title?: string;
  device?: SourceDevice;
  episode?: number;
  sinceS?: number;
  times?: number;
  ends?: boolean;
}

/** The RAM spool had no room: calls that went to the recordings folder. */
export interface SpoolFullEvent extends EventBase {
  kind: "spoolFull";
  calls: number;
}

/** A plugin's alert: its headline and text, what in the plugin raised it (a rule's name), and what it's about: a system by short name and id, a talkgroup, a radio, a call concluded (`transmissionId`, filed at `path`) or still running (`callId`). */
export interface AlertEvent extends EventBase {
  kind: "alert";
  plugin: string;
  title: string;
  text?: string;
  rule?: string;
  system?: string;
  /** The system's id, as the plugin named it (absent: none, or one the recorder doesn't have). */
  systemId?: number;
  talkgroup?: number;
  unit?: number;
  transmissionId?: string;
  callId?: number;
  path?: string;
}

/** The wall clock jumped, ms (positive: forward): its time service set it, or the computer slept. */
export interface ClockStepEvent extends EventBase {
  kind: "clockStep";
  byMs: number;
}

/** Something notable (crates/trunk-app/src/stats/events.rs `MonitorEvent`), by `kind`: a trouble's events are its problem's (`problem`, `problemGone`); the rest are one-offs. */
export type MonitorEvent = TgFirstSeenEvent | UnitFirstSeenEvent | WatchersEvent | TonePatternEvent | ProblemEvent | SpoolFullEvent | AlertEvent | ClockStepEvent;

/** A folder calls are written to, and whether it takes them: checked at startup and when it changes, then told by every write. */
export interface FolderRow {
  /** "recordings", "spool" (while it's on). */
  name: string;
  /** Where: not sent to listen-only connections, nor `detail` and `fix`, which name it. */
  path?: string;
  /** null: not checked yet. */
  ok: boolean | null;
  /** While it fails: why in a few words, what the system said, what to do, since (Unix s), and files not written since. */
  why?: string;
  detail?: string;
  fix?: string | null;
  since?: number;
  lost?: number;
}

/** Which computers an address listened on lets connect directly (crates/trunk-pro/src/reach.rs). */
export type Listen = "thisComputer" | "every" | "one";
export interface Bind {
  address: string;
  listen: Listen;
}
/** One way to the built-in interface: this computer, a network's address of it (`iface`), its tailnet's, Tailscale Serve or Funnel, a Cloudflare Tunnel, or `server.hostname`. */
export interface Route {
  via: "local" | "network" | "tailnet" | "tailscaleServe" | "funnel" | "cloudflare" | "hostname";
  url: string;
  iface?: string;
  /** From anywhere on the internet. */
  public: boolean;
  /** Gone when the recorder listens on this computer only. */
  direct: boolean;
}
/** Where the built-in interface can be reached this run. */
export interface Reach {
  /** Listened on this run. */
  now: Bind;
  /** `server.bind` as saved: the next start's, unless `--bind` is given then. */
  saved: Bind;
  /** This run's address is `--bind`'s, on the command line. */
  flag: boolean;
  routes: Route[];
  /** The name apps on the local network list it by, while it's announced there (server.advertise; absent: it isn't). */
  advertised?: string;
}

/**
 * How the copy of the recorder that's running gets a newer release (`host.platform.update.install`; not sent to listen-only connections). `kind`:
 * - `here`: `installUpdate` installs it and starts again on it
 * - `container`: its image is updated instead
 * - `unofficial`: this copy wasn't made by the project's release workflow (built from source, say), or a Mac's app isn't signed with a Developer ID, so it isn't replaced
 * - `folder`: the recorder's user can't write to the folder it's in
 * - `outsideApp`, `translocated`: a Mac's program run by itself, outside its app; the app opened from where macOS put a copy aside, not from Applications
 * - `unsupported`: this version can't replace itself on this kind of computer
 *
 * `why`: why not, in words (absent for `here`). `command`: what updates it, run on the recorder's computer, where there's one command that does.
 */
export interface UpdateInstall {
  kind: "here" | "container" | "unofficial" | "folder" | "outsideApp" | "translocated" | "unsupported";
  why?: string;
  command?: string;
}

/**
 * The recorder's update of itself as it goes (`update`), after an `installUpdate`: `finding` the latest release, `downloading`, `checking` it (its checksum, and that
 * it's for this computer), `trying` it (run once beside this one, writing nothing: whether it starts, reads this config, and what it would do with the call store
 * and the plugins). `ready`: `findings` has something to know first, and it waits for a second `installUpdate`. Then `stopping` the recording, `copying` the call
 * store (when its format changes), `installing`, `restarting`: the connection closes (4005). `failed`: `message` says why, and the version before is running.
 */
export interface UpdateState {
  stage: "finding" | "downloading" | "checking" | "trying" | "ready" | "stopping" | "copying" | "installing" | "restarting" | "failed";
  /** The version it's to, once found. */
  version?: string;
  message?: string;
  /** What to know before going on, in words, one each. */
  findings?: string[];
}

/** The computer, as last sampled (desktop app). Missing values are listed in `unavailable`. */
export interface PlatformInfo {
  os: string;
  arch: string;
  host: string | null;
  cores: number;
  /** "docker" | "podman" | "kubernetes" | "lxc", inside one. */
  container: string | null;
  cpuLimitCores: number | null;
  memTotal: number;
  uptimeS: number;
  /** "recordings", "data", and "spool" (the RAM spool, with its `kind`, calls `overflowed` to the disk, times it was `removed` while running, and `missing`: gone and not made again). */
  disks: { name: string; /** (Not sent to listen-only connections: where on the computer.) */ path?: string; mount?: string; totalBytes: number; freeBytes: number; kind?: string; overflowed?: number; removed?: number; missing?: boolean }[];
  folders?: FolderRow[];
  /** macOS: whether Spotlight indexes the recordings folder (null: not checked yet, or not macOS; not sent to listen-only connections). */
  spotlight?: { path: string; state: "indexed" | "excluded" | "unknown"; why: string } | null;
  /** A newer release on GitHub than the one running (checked once a day); null when up to date, not checked yet, or `monitor.checkUpdates` is off. */
  update?: { version: string; url: string; install?: UpdateInstall } | null;
  /** With a TETRA system set up: where the recorder looks for its speech codec's tables (ETSI's EN 300 395-2 archive) and whether they're there (looked for every 30 s; while they aren't, each such system has a `noCodec` problem); null without one. Not sent to listen-only connections. */
  tetraCodec?: { folder: string; found: boolean; problem: string | null } | null;
  probes: ProbeRow[];
  clock: ClockInfo;
  /** With the `platform` topic: each core's use, %, and the interfaces' traffic since the last sample. */
  perCore: number[] | null;
  interfaces: { name: string; rx: number; tx: number; state: string }[] | null;
  unavailable: { field: string; why: string }[];
  /** The store (desktop app): each table's and index's size, measured every 15 minutes; absent until measured, or with the store off. */
  store?: {
    backend: "sqlite" | "postgres";
    radioIndex: boolean;
    talkgroupIndex: boolean;
    /** How full the radio registry is: each system's rows against the caps (null: none). */
    registry: { caps: { talkgroups: number | null; radios: number | null; pairs: number | null; days: number | null }; systems: { system: string; talkgroups: number; radios: number; pairs: number }[] };
    sizes: StoreSizes;
    /** What it has written to disk: `of` "store" (SQLite's writer, counted by the OS: Linux), or "server" (PostgreSQL's write-ahead log, the whole server's); else `why` not. Its rate is the `store/written` series. */
    written: { bytes: number; of: "store" | "server" } | { why: string };
  };
}

/** The store's tables and indexes, biggest first, and its files. */
export interface StoreSizes {
  objects: { name: string; table: string; index: boolean; bytes: number; rows?: number }[];
  /** SQLite: the database file; PostgreSQL: its tables and indexes added up. */
  fileBytes: number;
  /** SQLite's write-ahead log. */
  walBytes: number;
  /** SQLite: pages free inside the file (used again before it grows). */
  freeBytes: number;
}

/** Something checked again and again and how it's been answering: an internet target, or the time server. */
export interface ProbeRow {
  target: string;
  ok: boolean | null;
  rttMs: number | null;
  lastOk: number | null;
  lastFail: number | null;
  downSince: number | null;
  tries: number;
  fails: number;
}

/**
 * The computer's clock: what the operating system says of it, and what the time server
 * (monitor.timeServer) measured. Read only: the OS's time service keeps the clock.
 */
export interface ClockInfo {
  /** The warning threshold, ms (monitor.clockWarnMs). */
  warnMs: number;
  /** The OS's word (Linux, macOS; null elsewhere). maxErrorMs: its own loose bound. */
  os: { synced: boolean; maxErrorMs: number } | null;
  /** The time service keeping the clock, when it says (Linux: chrony, systemd-timesyncd). lastSync: Unix s. */
  service: { name: string; server: string | null; stratum: number | null; lastSync: number | null } | null;
  /** While recording: the wall clock less the recording's own clock (the wall clock at Start, carried on monotonically), ms. Shown, not judged: call times are corrected for it. */
  driftMs: number | null;
  /** The radio systems' own clocks (P25 SYNC_BCST) against the calls' times: offsetMs > 0 when the calls' are behind; `sane`: near enough to be the right time at all; `valid`: the system vouches for it (only then is it gone by). */
  radio: { site: string; offsetMs: number; at: number; sane: boolean; valid: boolean }[];
  /** The time server asked (null: none set, or not asked yet). */
  server: string | null;
  /** Its last answer: offsetMs > 0 when this clock is behind; `at` Unix s; `current`: recent enough to go by. */
  measured: { offsetMs: number; delayMs: number; stratum: number; at: number; current: boolean } | null;
  /** Why the last query failed, while it fails. */
  error: string | null;
  /** What's wrong with the clock, decided by the recorder (the light and the events go by it). */
  problem: { level: "warn" | "bad"; cause: "clock" | "radio" | "os"; why: string } | null;
  /** The time server's check: tries, failures, last answer. */
  check: ProbeRow | null;
}

/**
 * The tones log (`radioQuery` "tones"): one tone pattern as heard on one talkgroup over the span, every time it was
 * (the same pattern, digits and tones) counted together.
 */
export interface ToneRow {
  tg: number;
  alphaTag: string;
  pattern: TonePatternKind;
  /** Hz, as the call JSON's `tones`. */
  tones: number[];
  /** Seconds, each the typical (median) of the times heard. */
  lengths: number[];
  /** Digits: the string; Morse: the text. */
  digits: string;
  /** Digits: KNOX's tones, not DTMF's. */
  knox: boolean;
  /** Hi-low: its tones; pulsed: its pulses. */
  cycles: number;
  /** A two-tone page's format by its timing ("Quick Call II"), or "". */
  format: string;
  /** What was heard, for a person: "two-tone 781.25 → 875 Hz, 0.98 + 2.98 s (Quick Call II)", "DTMF 072864". */
  text: string;
  count: number;
  /** Unix s. */
  first: number;
  last: number;
  /** The radios that sent it, most first. */
  radios: { unit: number; name: string | null; n: number }[];
  /** From the vocoder's tone frames (Phase 2's are on a 31.25 Hz grid). */
  frame: boolean;
  /** Paging codes it may be, likeliest first ("QC2 126/128"). */
  ids: string[];
  /** The system's signals it is (their ids), as the system's signals are now. */
  signals: string[];
  /** Where the newest call it was heard on that was kept is filed (its `path`: `callsQuery`'s `path`, `/api/v1/calls/{path}`); absent: none was. */
  callPath?: string;
}

/** A talkgroup as heard (radioQuery talkgroups / tg). */
export interface TgRow {
  tg: number;
  alphaTag: string;
  /** In the system's talkgroup file. */
  known: boolean;
  ignore: boolean;
  first: number;
  last: number;
  /** In the query's hours. */
  calls: number;
  secs: number;
  totalCalls: number;
  /** Its calls in the query's hours that were encrypted, as a percentage. */
  encPct: number;
  /** The ciphers its calls' encryption sync named in the query's hours, most recent first. */
  ciphers: CipherSeen[];
  /** First heard in the last day (once the system has a baseline). */
  new: boolean;
  /** Calls per hour, oldest first. */
  hourly: number[];
  /** A system of several sites: the site it was most active on in the query's hours (by airtime; none when two are level to the tenth of a second), and how many it was heard on. */
  site?: string | null;
  siteCount?: number;
}

/** One site's part of a talkgroup (radioQuery sites), the most active first. */
export interface TgSiteRow {
  /** Its name now. */
  site: string;
  /** Its id (a rename keeps it). */
  siteId: number;
  /** Grants of the talkgroup on that site in the query's hours, recorded or not, whichever site's copy was kept. */
  calls: number;
  /** The air they held. */
  secs: number;
  /** Its percentage of the sites' airtime together. */
  share: number;
  /** When it was last heard on that site, ever (Unix s; 0: never, radios only). */
  last: number;
  /** Radios affiliated with the talkgroup at that site now. */
  affiliated: number;
  /** The most active site. */
  top: boolean;
}

/** A cipher heard on a talkgroup: P25 ALGID and key ID. */
export interface CipherSeen {
  algid: number;
  keyId: number;
  /** What the ALGID is called ("ADP", "AES-256", …). */
  name: string;
  calls: number;
  /** Unix seconds. */
  last: number;
}

/** A radio as heard (radioQuery units / unit). */
export interface UnitRow {
  unit: number;
  alias: string;
  first: number;
  last: number;
  lastTx: number | null;
  tx: number;
  txSecs: number;
  /** The talkgroup it's affiliated with, and since when. */
  aff: number | null;
  affT: number | null;
  reg: boolean | null;
  /** [talkgroup, transmissions], most first. */
  tgs: [number, number][];
  /** [radio, calls together], most first. */
  partners: [number, number][];
  new: boolean;
}

/** A frequency's voice decoding (radioQuery freqs: one with a call recorded). */
export interface FreqRow {
  freqHz: number;
  /** The sites its calls were on (the copy kept), by name, the latest heard first. Empty: a system of one site, `siteActivity` off, or no call since it was kept. */
  sites: string[];
  calls: number;
  frames: number;
  errors: number;
  errPerFrame: number | null;
  totalCalls: number;
  allErrPerFrame: number | null;
  /** Voice frames that couldn't be decoded, % (in the query's hours; all time). */
  badPct: number | null;
  allBadPct: number | null;
  snr: number | null;
  freqError: number | null;
  clean: number | null;
  last: number;
  /** Bad frames % by hour, oldest first. */
  hourly: (number | null)[];
}

/** A frequency granted that no source covered (radioQuery freqs: out of band in the query's hours). */
export interface OutOfBandRow {
  freqHz: number;
  /** The sites that granted it, as a FreqRow's. */
  sites: string[];
  /** Calls on it, in the query's hours; all time. */
  calls: number;
  totalCalls: number;
  /** The last, Unix s. */
  last: number;
  /** Calls by hour, oldest first. */
  hourly: number[];
}

export interface LengthHistogram {
  /** Bin starts, s (the last is open-ended). */
  edges: number[];
  counts: number[];
}

export interface RadioSummary {
  since: number;
  talkgroups: number;
  tgs24h: number;
  units: number;
  units1h: number;
  units24h: number;
  newUnits24h: number;
  newTgs: { tg: number; first: number; alphaTag: string }[];
  unknownTgs24h: number;
  /** Heard long enough that "new" means new. */
  baseline: boolean;
}

/** Answers radioQuery; which fields come depends on `what`. */
export type RadioResult = { type: "radioResult" } & RadioResultBody;

export interface RadioResultBody {
  id: number;
  what: "summary" | "talkgroups" | "units" | "tg" | "sites" | "unit" | "freqs" | "lengths" | "tones";
  error?: string;
  system?: string;
  /** summary */
  systems?: Record<string, RadioSummary>;
  /** summary: the registry's caps a system (null: none; a `limit` of `radios` is every radio heard), and the days an unheard row is kept. */
  caps?: { talkgroups: number | null; radios: number | null; days: number | null };
  /** talkgroups, units, freqs, tones */
  hours?: number;
  total?: number;
  rows?: (TgRow | UnitRow | FreqRow | ToneRow)[];
  /** freqs: the frequencies out of band, the most calls first. */
  outOfBand?: OutOfBandRow[];
  /** tg / unit: the one asked about (null: never heard). */
  tg?: number;
  unit?: number;
  row?: TgRow | UnitRow | null;
  /** tg: calls per hour over the week; who talks on it; who's affiliated with it; its call lengths. */
  week?: number[];
  talkers?: { unit: number; alias: string; n: number; lastTx: number }[];
  affiliated?: { unit: number; alias: string }[];
  lengths?: LengthHistogram;
  /** sites: where the talkgroup (tg) is heard (null: it never was; empty: a system of one site). */
  sites?: TgSiteRow[] | null;
  /** unit: its latest transmissions, affiliations, talkgroups, and the radios it's heard with. */
  recent?: { t: number; tg: number; alphaTag: string; secs: number }[];
  affiliations?: { t: number; tg: number; alphaTag: string }[];
  tgs?: { tg: number; alphaTag: string; n: number }[];
  partners?: { unit: number; alias: string; n: number }[];
  /** lengths */
  histogram?: LengthHistogram;
}

/**
 * Something a recorder can do beyond recording (`hello.capabilities`).
 * - `service`: a program of its own on a computer: quit, start recording when it starts, log files, M4A encoding, files by path (capture files, channel files, browsing folders, a Trunk Recorder config, the recordings folder, the RAM spool, keeping audio and JSON once plugins are done)
 * - `drivers`: radio drivers beyond RTL-SDR (USRP, Airspy, SoapySDR), finding radios, an RTL-SDR's USB transfer sizes
 * - `plugins`: plugins (listing, adding, the store, their settings)
 * - `interfaces`: other interfaces, served on ports of their own
 * - `host`: the computer's and plugins' figures (`host`)
 * - `keys`: key containers opened with a password
 * - `calls`: the call store (`callsQuery`); the desktop app has it while its call store is open
 * - `tuneGain`: tuning a radio's gain while recording (`tuneGain`, `tune`)
 * - `releaseRadio`: releasing a radio while recording, and resuming it (`releaseRadio`, `resumeRadio`)
 * - `audioOpus`: live audio as Opus on request (`listen`'s `codec: "opus"`, binary frame type 3)
 * - `deflateText`: long text messages compressed (binary frame type 4) for a connection that asked in its address, `/api/ws?deflate=1`
 * - `update`: installing a newer release of itself and starting again on it (`installUpdate`, `update`); only where this copy can be replaced
 *
 * A binary message's first byte says what it is (client.js's `FRAME`): 2 live audio as PCM, 3 as Opus, 4 a text message compressed.
 */
export type Capability = "service" | "drivers" | "plugins" | "interfaces" | "host" | "keys" | "calls" | "history" | "tuneGain" | "releaseRadio" | "audioOpus" | "deflateText" | "macIcon" | "update";

/** One of what a `listen` wants: a system's calls (its `id`) and / or one of its talkgroups'. Neither: every call. */
export interface ListenFilter {
  system?: number | null;
  talkgroup?: number | null;
}

/** A gain as set: each knob (`lna`, `mixer`, `vga`, `amp`, `pga`; `step`: an Airspy table's; `gain`: the overall dB) and its value. */
export type GainSetting = [string, number][];

/** How a candidate gain compared with the one it would replace, over the rounds: `diff` (candidate less incumbent, 0–100 points) and its standard error `se`; `snr`, the same of the control channel's SNR (dB), the tie-break where decoding is already full. */
export interface GainCmp {
  diff: number;
  se: number;
  incumbent: number;
  candidate: number;
  snr?: { diff: number; se: number };
}

/** One system's figures in a comparison: [incumbent, candidate]. */
export interface TuneSystemFigures {
  system: string;
  /** Scored, not only watched. */
  scored: boolean;
  controlPct: [number, number];
  voiceLostPct?: [number, number];
  phaseErr?: [number, number];
  snrDb?: [number, number];
}

export interface TuneTry {
  candidate: GainSetting;
  against: GainSetting;
  /** None: refused (`why`). */
  cmp?: GainCmp;
  kept: boolean;
  why?: string;
  systems: TuneSystemFigures[];
  clipPct: number;
  /** The best against where it started. */
  finalCheck?: boolean;
}

/** A radio's gain being tuned (`tuneGain`), each time it moves. `planned`: what it would do (`check`), nothing changed. */
export interface TuneReport {
  phase: "planned" | "running" | "done" | "stopped" | "failed";
  /** The radio's `id`. */
  source: number;
  radio: string;
  /** The plan for the radio's kind, a line a step: which stage moves first, which way, in what steps. */
  plan: string[];
  scored: string[];
  watched: string[];
  start: GainSetting;
  tried: TuneTry[];
  now?: GainSetting;
  estimateS: number;
  elapsedS: number;
  best?: GainSetting;
  applied: boolean;
  /** The radio was changed in Setup since: what it found was about the gain it had then. */
  outdated?: boolean;
  error?: string;
}

/** `tuneGain`: tune the gain of the source numbered `source` (its `id`) by what its systems decode, while recording. Each candidate goes on the air as a trial, not saved; at the end the radio goes back, or `apply` saves the best. */
export interface TuneRequest {
  source: number;
  /** Score only these systems (short names); the radio's others are watched and guarded by `protect` (points). */
  systems?: string[];
  protect?: number | null;
  sliceS?: number;
  settleS?: number;
  rounds?: number;
  maxSteps?: number;
  margin?: number;
  /** An Airspy's or HydraSDR's: search this gain mode instead. */
  mode?: "linearity" | "sensitivity" | "manual" | null;
  /** Compare this one setting with the radio's, and nothing else. */
  try?: GainSetting | null;
  apply?: boolean;
  /** Only say what it would do: answered with a `tune` of phase `planned`. */
  check?: boolean;
}

/**
 * A system's talkgroup: one row of its talkgroup file (Trunk Recorder's
 * columns), as the recorder keeps it. CSV is only for a file loaded or
 * downloaded.
 */
/**
 * Which talkgroups: every one, only some (less any excepted), or all but some. Entries are numbers, ranges
 * (`1000-1099`) or patterns (`2????`: `*` any digits, `?` one). The plugin SDK's `Talkgroups`: a system's
 * `recordTalkgroups`, a plugin delay rule's `talkgroups`, and a plugin's system settings (flattened among them). A list its mode doesn't use is kept.
 */
export interface TalkgroupPick {
  talkgroupMode?: TalkgroupMode;
  talkgroupAllow?: string[];
  talkgroupDeny?: string[];
}

export type TalkgroupMode = "all" | "only" | "allBut";

export interface Talkgroup {
  number: number;
  /** "D", "A", "E", "T", "DE", "TE"… (Trunk Recorder's Mode). */
  mode: string;
  alphaTag: string;
  description: string;
  tag: string;
  category: string;
  /** 1 when the file gives none; −1: ignore it (Trunk Recorder's way). */
  priority: number;
  /** Multi-site: the site whose copy of a call to keep, by NAC (or RFSS and site, `RRRRssss`); 0: none. */
  preferredNac: number;
  /** Multi-site: the same by the site's short name; "": none. */
  preferredSite: string;
  /** Never record it (the Ignore column, or priority −1). */
  ignore: boolean;
  /** The `#` comment line(s) directly above its row in the file it came from. */
  comment?: string;
  /** Columns this app doesn't know, [name, value]: kept for the file it's downloaded as. */
  extra?: [string, string][];
  /** Where its names came from (not in the file). */
  origin?: Origin;
}

/** What an edit of one talkgroup sets; what's left out stays as it is. */
export interface TalkgroupEdit {
  alphaTag?: string;
  description?: string;
  tag?: string;
  category?: string;
  /** Never record it. */
  ignore?: boolean;
}

/** A table of the store's, as Setup → Data exports it: `GET /api/v1/export/{table}` (`?system=<id>`), a CSV file. */
export type DataTable = "calls" | "transmissions" | "talkgroups" | "unit-names" | "talker-aliases" | "radios" | "heard-talkgroups" | "dashboard-history";

/** A kind of the store's data, as Setup → Data deletes it. `calls`: the call index and each call's transmissions (the recordings stay); `registry`: the radios, talkgroups, pairs and frequencies heard. */
export type DataKind = "calls" | "talkgroups" | "unitNames" | "talkerAliases" | "registry" | "dashboardHistory";

/** How many of each the store has (dataSummary) or deleted (dataDeleted). */
export interface DataCounts {
  calls: number;
  talkgroups: number;
  unitNames: number;
  talkerAliases: number;
  /** The radio registry's radios and talkgroups heard. */
  radios: number;
  heardTalkgroups: number;
  /** The dashboard's series. */
  historySeries: number;
}

/** A recording of what the radios received. */
export interface IqCapture {
  /** Its folder's name. */
  name: string;
  path: string;
  /** What it's of. */
  tier: "wideband" | "control" | "voice";
  /** `healthy` (made by hand) or `rule`. */
  purpose: string;
  /** The rule that made it. */
  rule?: string;
  seconds: number;
  radios: number;
  bytes: number;
  note: string;
  /** Samples the radios lost during it. */
  lostSamples: number;
  /** Control channel messages decoded and failed while it was made. */
  messagesGood: number;
  messagesBad: number;
  /** Calls that ended while it was made. */
  calls: number;
  /** How sending it to the corpus stands, if it has been. */
  send?: IqCaptureSend;
}

/** How the sending of a capture to the corpus stands. */
export interface IqCaptureSend {
  state: "sending" | "sent" | "failed";
  receipt: string;
  id: string;
  doneBytes: number;
  totalBytes: number;
  error?: string;
}

/** A radio's power by frequency over time, as levels 0–255, in hex. */
export interface IqWaterfall {
  width: number;
  height: number;
  levels: string;
}

/** What to keep when a capture rule fires. */
export interface CaptureTarget {
  tier: "wideband" | "control" | "voice";
  /** How long before, and after, it fired ("30s", "5m"). */
  before?: string;
  after?: string;
}

/** When to record what the radios receive: an event, a condition on it in CEL, and what to keep. */
export interface CaptureRule {
  id: string;
  enabled: boolean;
  on: string;
  /** Only these systems (none: any). */
  systems?: string[];
  if?: string;
  /** Fire only after this many matches in a window, counted apart for each value of `by`. */
  repeat?: { count: number; within: string; by: string };
  /** A `schedule` rule: how often. */
  every?: string;
  capture: CaptureTarget[];
  limit?: { cooldown: string };
}

/** Capture rules and what they may use. */
export interface Diagnostics {
  /** Where captures of the radios go (none: `iq-captures` in the recordings folder). */
  captureDir?: string;
  rules?: CaptureRule[];
  budget?: { capturesPerDay: number; mbPerDay: number; ramMb: number };
}

/** What a capture asked for by hand records: every radio (or one: its `id` in `status.sources`), one site's control channel (its `index`), or the next call on a system (on one of its talkgroups). */
export type CaptureWhat = { kind: "radios"; source?: number } | { kind: "control"; site: number } | { kind: "call"; system: string; talkgroup?: number };

/** A capture asked for by hand that waits on the air: a control channel recording for `seconds`, or the next call. */
export interface IqCaptureWaiting {
  key: number;
  /** What it's of, in words. */
  text: string;
  seconds?: number;
  elapsedS: number;
}

/** What a capture takes on disk, bytes a second: one channel's (a control channel, a call; about), and each radio's whole band (`source`: its `id` in the status; a stream's audio isn't captured). */
export interface IqPerSecond {
  channel: number;
  radios: { source: number; bytes: number }[];
}

/** A capture being made. */
export interface IqCaptureActive {
  name: string;
  /** What it's of, in words ("Every radio", "Source 2 (north)"). */
  text: string;
  seconds: number;
  elapsedS: number;
}

/** A system the store keeps data of: one of the config's (`inConfig`), or one removed whose data stayed. */
export interface DataSystem extends DataCounts {
  id: number;
  shortName: string;
  inConfig: boolean;
}

export type FromRecorder =
  /**
   * The last message of a connection's greeting. Every message before it said
   * how the recorder is now, as ordinary messages (state, config, talkgroups,
   * units, heard, history, radios, survey, monitorEvent for each recent event,
   * host; with control access also devices, keys, plugins and interfaces): the
   * interface is caught up. Wait for it before treating what's missing as
   * missing (a system with no talkgroups message has no talkgroups).
   */
  | {
      type: "hello";
      version: string;
      platform: string;
      /** This computer's name: what the recorder is called (tab title, rail) when `server.name` is empty. */
      computer?: string;
      /** When this recorder started, Unix s: Stop and Start don't change it, an update's restart does. Absent: the browser build. */
      startedAt?: number;
      /** The interface API this recorder speaks (docs/interfaces). */
      api: number;
      /** The config file (control access only). */
      configPath?: string;
      surveyBands: SurveyBand[];
      /** What this recorder can do beyond recording: show only what works. The desktop app can do all of them; the browser build, none. */
      capabilities: Capability[];
      /** What this connection may do: its port's access, and no more than its user's with signing in on. */
      access: ApiAccess;
      /** The user it signed in as, by name. */
      user?: string;
    }
  /** The latest calls, newest first: on connecting (then `concluded` for each new one). `dropped`: this run's calls lost in the last 30 minutes (≤ 200), newest first (then `callDropped` for each new one). */
  | { type: "history"; entries: CallEntry[]; next?: string; dropped: DroppedCall[] }
  /** A system's talker aliases as saved (Trunk Recorder's unitTagsOTA CSV): one for each system with some, on connecting (then `unitAlias` for each new one). */
  | { type: "units"; system: string; csv: string }
  /** A system's radios whose IDs came in MDC1200 (the radio registry's): one for each system with some, on connecting (then each call's `srcList` says it). */
  | { type: "mdcUnits"; system: string; units: number[] }
  /** Which key containers are unlocked, after an unlock, a lock or a config change. */
  | { type: "keys"; sources: LockableKeys[] }
  /** Every radio found, of every kind (to control connections), and each driver's state (null: the browser build, which has no drivers). Answers listRadios and findRadios; sent again when the radios on the network change. */
  | { type: "radios"; radios: FoundRadio[]; drivers: Drivers | null }
  | ({ type: "state" } & PhaseState)
  /** The config, and its version: what an edit of it (setConfig) is sent with. */
  | { type: "config"; config: Config; version: number }
  /** Answers setConfig: the config's version now; `error` when the edit wasn't taken (it was of an older version — the config changed elsewhere meanwhile — or bad) or wasn't saved. */
  | { type: "configSaved"; version: number; error?: string }
  /** A system's talkgroups: one message for each system with some on connecting, and again whenever they change (setTalkgroups). Kept beside the config, not in it. */
  | { type: "talkgroups"; system: string; talkgroups: Talkgroup[] }
  /** One talkgroup of system `system`'s edited (setTalkgroup): make the same edit to the talkgroups kept, by `origin` (talkgroups.ts withEdit). */
  | { type: "talkgroupEdited"; system: string; talkgroup: number; edit: TalkgroupEdit; origin: Origin }
  /** A system's own names for its radios, as `talkgroups` (setUnitNames). */
  | { type: "unitNames"; system: string; unitNames: UnitName[] }
  /** Radio `unit` of system `system` named `name` (setUnitName; "": its own name taken out): make the same edit, by `origin` (units.ts withUnitName). */
  | { type: "unitNameEdited"; system: string; unit: number; name: string; origin: Origin }
  | { type: "status"; status: EngineStatus; sources: SourceStatus[]; load: number; calls: CallView[] }
  /** Live voice as vocoder frames, beside its live audio: only while listening with `voice`. */
  | { type: "voice"; chunk: VoiceChunk }
  /** Topic `unit`: something a radio did on the control channel. */
  | { type: "unitEvent"; event: UnitEvent }
  | ({ type: "spectrum" } & Spectrum)
  | { type: "log"; lines: LogLine[] }
  | { type: "concluded"; entry: CallEntry }
  /** A call lost: recorded and not kept, or followed and never recorded for want of a radio. */
  | ({ type: "callDropped" } & DroppedCall)
  /** A call's upload plugins are done and it kept other than its entry said (an upload failed, so its files stay). */
  | { type: "callFiles"; path: string; audio: boolean; json: boolean }
  /** What a plugin made of a stored call, as it's filed: one more of its entry's `products`. */
  | ({ type: "product" } & Product)
  /** A radio's talker alias, newly heard on system `system` (its short name). */
  | { type: "unitAlias"; system: string; unit: number; alias: string }
  | { type: "heard"; heard: Record<string, HeardCode[]> }
  /** Every signal found (scans'): on connecting, and when it changes. */
  | { type: "found"; signals: FoundSignal[] }
  | ({ type: "survey" } & SurveyState)
  | ({ type: "surveySpectrum" } & Spectrum)
  /** A radio's gain being tuned, to control connections; on connecting, the last. */
  | ({ type: "tune" } & TuneReport)
  /** Answers licenseQuery: the licenses found on each frequency, or why there are none. */
  | { type: "licenseResult"; id: number; results: LicenseResultRow[]; error: string | null }
  /** Answers callSignQuery: each active call sign's holder (unknown or lapsed ones left out), or why there are none. */
  | { type: "callSignResult"; id: number; results: CallSignHolder[]; error: string | null }
  /** RadioReference as the recorder has it (whose login, each linked system's last update): on connecting and as it changes. Control only. */
  | ({ type: "radioReference" } & RadioReferenceStatus)
  /** Answers radioReferenceFind: the systems with that System ID, or why there are none. */
  | { type: "radioReferenceFound"; id: number; systems: RadioReferenceFoundSystem[]; error: string | null }
  /** Answers radioReferenceSignIn, radioReferenceSignOut, radioReferenceUpdate and radioReferenceChannels: done, or why not. */
  | { type: "radioReferenceDone"; id: number; error: string | null }
  /** Answers radioReferencePreview: what the update would do, or why it can't. */
  | { type: "radioReferencePreview"; id: number; preview: RadioReferencePreview | null; error: string | null }
  /** Answers radioReferenceSystem: the system, to add, or why not. */
  | { type: "radioReferenceSystem"; id: number; system: RadioReferenceSystem | null; error: string | null }
  | ({ type: "sourceProfile" } & SourceProfile)
  /** A folder on the recorder's computer (answers listDir). */
  | ({ type: "dir" } & DirListing)
  /** A Trunk Recorder config.json and the talkgroup / channel files it names, by the name it gives (answers readTrConfig). */
  | { type: "trConfig"; path: string; text?: string; files?: Record<string, string>; error: string | null }
  /** `save`: something this browser changed couldn't be saved (the config, a talkgroup edit). */
  | { type: "error"; message: string; save?: boolean }
  | { type: "notice"; message: string }
  | ({ type: "plugins" } & PluginsList)
  | { type: "pluginRuntime"; id: string; runtime: PluginRuntime }
  /** How a plugin's button went, as the plugin says (answers `pluginAction` `id`). */
  | { type: "pluginActionResult"; id: number; ok: boolean; message?: string }
  /** A store's list (answers `store`). */
  | ({ type: "store" } & Store)
  /** An install from a store or a GitHub release as it goes, to every connection with control access. */
  | ({ type: "installProgress" } & InstallProgress)
  /** The recorder's update of itself, to control connections: each stage as it comes (`installUpdate`); on connecting, the one it's at, or how the last try failed. */
  | ({ type: "update" } & UpdateState)
  /** Control access only (as the plugin messages). */
  | ({ type: "interfaces" } & InterfacesList)
  /** Every second while recording: each series' value now (see the series names above), and the problems with its sources, sites and systems. */
  | { type: "stats"; t: number; values: Record<string, number>; problems: Problem[] }
  /** Every 2 s (desktop app): the computer's and the plugins' series, the computer's own figures, and the problems with the computer, its disks, folders and clock, and the plugins (a listen-only connection isn't told the plugins'). */
  | { type: "host"; t: number; values: Record<string, number>; platform: PlatformInfo; problems: Problem[] }
  /** Every 2 s (desktop app), to control access only: where the built-in interface can be reached. */
  | ({ type: "reach" } & Reach)
  /** Topic rf:<source>, every second: the noise floor across the band (64 equal slices, fewer under 1.92 MS/s; dBFS per bin) and the channels on it. */
  | { type: "rfDetail"; source: number; profile: number[]; channels: ChannelSnapshot[] }
  /** Topic decode:<shortName>, every second: a system's decoding, for those watching its `decode:<short name>` topic: its channels, each running site's detail, the patches standing now (each once, however many sites hear it). */
  | { type: "decodeDetail"; system: string; channels: ChannelSnapshot[]; sites: SiteDetail[]; patches: Patch[] }
  | MonitorEvent
  /** Answers subscribe: what this connection now watches. */
  | { type: "subscribed"; topics: Topic[] }
  /** Answers statsQuery: `loading` while the history files are still being read; `since`: how far back the history goes (Unix s, any series; null: nothing yet). */
  | { type: "statsResult"; id: number; from: number; to: number; loading: boolean; since?: number | null; series: Record<string, SeriesData> }
  | ({ type: "radioResult" } & RadioResultBody)
  /** Answers callsQuery: newest first (by start, then path); `next`: more remain, ask again with it as the `cursor`; `error`: only the recent calls (the call store is off). */
  | { type: "callsResult"; id: number; entries: CallEntry[]; next?: string; error?: string }
  /** Answers iqCaptures, iqCaptureStart and iqCaptureDelete: the captures on disk in `root`, newest first; `active`: the capture of every radio (or one) being made; `waiting`: those asked for that wait on the air; `recording`: the radios are running; `presets`: the capture rules shipped; `canSend`: there's a corpus service to send captures to; `perSecond`: what a capture takes on disk a second; `error`: why the last request or capture failed. */
  | { type: "iqCaptures"; id: number; active?: IqCaptureActive; waiting: IqCaptureWaiting[]; captures: IqCapture[]; root: string; recording: boolean; presets: CaptureRule[]; canSend: boolean; perSecond: IqPerSecond; error?: string }
  /** Answers iqCaptureReview: what capture `name` would publish. */
  | { type: "iqCaptureReview"; id: number; name: string; metadata: unknown; diagnostics: unknown; waterfalls: IqWaterfall[]; error?: string }
  /** Answers iqRuleCheck: why the rule can't run, if so. */
  | { type: "iqRuleChecked"; id: number; error?: string }
  /** Answers dataSummary: what the store keeps of each system it has (the config's, and those removed from it whose data stayed); `error`: it couldn't say. */
  | { type: "dataSummary"; id: number; systems: DataSystem[]; error?: string }
  /** Answers deleteData: how much went; `error`: not all of it did. */
  | { type: "dataDeleted"; id: number; deleted: DataCounts; error?: string }
  /** Answers compactData: the store's size in bytes before and after (SQLite: its files; PostgreSQL: its tables and indexes); `error`: it couldn't. */
  | { type: "dataCompacted"; id: number; beforeBytes: number; afterBytes: number; error?: string }
  /** Answers createToken, to that connection alone: the new user's access token's `secret`, shown this once (the config keeps its hash); `error`: it wasn't made. */
  | { type: "tokenCreated"; id: number; name: string; secret?: string; error?: string };

/** A span of history back from now (`statsQuery`'s `range`): the recorder's `SPANS` (labels and lengths in spans.gen.ts). */
export type StatsRange = "10m" | "1h" | "6h" | "24h" | "7d" | "30d" | "90d" | "1y";

export type ToRecorder =
  /** The whole config, edited from `version` (the last `config` message's): refused when the config has changed since. */
  | { type: "setConfig"; config: Config; version: number }
  /**
   * System `system`'s talkgroups, all of them (`[]`: none; a number twice: the later row, in the first's place). Everyone gets them back as a `talkgroups` message.
   * `from`: where they came from, the origin of each row that changes; none: each keeps the origin it comes with (a system's moved to its new name).
   */
  | { type: "setTalkgroups"; system: string; talkgroups: Talkgroup[]; from?: OriginFrom }
  /** System `system`'s own names for its radios, as `setTalkgroups` (a unit twice: the later row, in the first's place). Everyone gets them back as a `unitNames` message. */
  | { type: "setUnitNames"; system: string; unitNames: UnitName[]; from?: OriginFrom }
  /** Radio `unit` of system `system` named `name` ("": its own name taken out). Everyone gets it back as a `unitNameEdited` message. */
  | { type: "setUnitName"; system: string; unit: number; name: string }
  /** One talkgroup of system `system`'s: only the cells `edit` sets change (a row added when it has none). Everyone gets it back as a `talkgroupEdited` message. */
  | { type: "setTalkgroup"; system: string; talkgroup: number; edit: TalkgroupEdit }
  /** While recording: put back what waits for the next Start as the recording started with it, keeping every other edit. Answered with the config, as any edit's. */
  | { type: "undoRestart" }
  | { type: "start" }
  | { type: "stop" }
  /** List the radios found (no USRP or SoapySDR search, no radio on the network asked): answered with `radios`. */
  | { type: "listRadios" }
  /** Search for radios, USRPs and SoapySDR devices too, and ask the radios on the network the sources name: answered with `radios` (a search can take seconds). */
  | { type: "findRadios" }
  /** A folder's subfolders, for the folder picker ("" = the home folder). */
  | { type: "listDir"; path: string }
  /** A Trunk Recorder config.json (or a folder with one), with the files it names. */
  | { type: "readTrConfig"; path: string }
  /** Live audio on/off: the calls any of `filters` matches (none, or left out: every call).
   * `voice`: also digital calls' vocoder frames (`voice` messages); `audio: false`: those alone, without the audio (default true).
   * `codec: "opus"`: the audio as Opus (binary frame type 3) when `hello.capabilities` has `audioOpus`; otherwise, or for a codec the recorder doesn't know, PCM (type 2). */
  | { type: "listen"; on: boolean; filters?: ListenFilter[]; voice?: boolean; audio?: boolean; codec?: string }
  /** Open a key container (a key source with no password file) with its password; held in memory only. */
  | { type: "unlockKeys"; source: string; password: string }
  /** Forget a key container's keys: its systems stop decrypting at once. */
  | { type: "lockKeys"; source: string }
  /** Link the conventional channels to a CSV (created from the list if new), reload it (same path), or unlink (""). */
  | { type: "channelFile"; index: number; path: string }
  /** Find a system: scan what SurveyScan says with source `source` (or `radio`, a spare no source uses, beside the recording), then monitor the best control channel. `lookFor`: just its frequencies, its sites judged. `repeat`: go on scanning till `surveyStop`, for the signals that come and go (they go on `found`; no control channel is monitored, and `candidates` stays empty); not with `lookFor`. */
  | ({ type: "surveyStart"; source: number; radio?: Source; findGain: boolean; lookFor?: SurveyLookFor; repeat?: boolean } & SurveyScan)
  /** Stop scanning and monitor this signal (as heard). */
  | { type: "surveyListen"; freqHz: number }
  | { type: "surveyRescan" }
  /** Dismiss the found signal at `freqHz`, or (`ignore` false) take that back. */
  | { type: "foundIgnore"; freqHz: number; ignore: boolean }
  | { type: "surveyStop" }
  | ({ type: "tuneGain" } & TuneRequest)
  /** Stop tuning: the radio goes back as it was. */
  | { type: "tuneStop" }
  /** While recording: close radio `source` (its `id`, as `status.sources[].id`) so it can be swapped or looked at, the others recording on. Not saved: Stop or the next Start takes it back. Radios only: not a capture file or a stream. */
  | { type: "releaseRadio"; source: number }
  /** System `system` (its id, trunked or conventional) switched on or off, as Setup's Record switch: saved, and while recording it acts at once, the others recording on. Off: its calls end and are saved and its channels close; its radios stay open (`releaseRadio` lets one go). On: it starts again when it's part of the recording (else at the next Start: the restart banner says so). */
  | { type: "setSystemEnabled"; system: number; enabled: boolean }
  /** System `system`'s (its id) share with the directory failed (`status.systems[].share`: `state` `error`): try it again now, not at its `retryS`. One that isn't failing isn't sent sooner. */
  | { type: "shareNow"; system: number }
  /** Open released radio `source` again, at the centre and gain it had. */
  | { type: "resumeRadio"; source: number }
  /** Who is licensed on these frequencies within `radiusM` of (lat, lon): sent to trunkrecorder.pro; answered with licenseResult. */
  /** Who holds these call signs (heard on the air): sent to trunkrecorder.pro, no location; answered with callSignResult. */
  | { type: "callSignQuery"; id: number; callSigns: string[] }
  /** Sign in to RadioReference with your own premium login (and an app key, for a build without one): checked with RadioReference, then kept by the recorder, never sent back. */
  | { type: "radioReferenceSignIn"; id: number; username: string; password: string; appKey?: string }
  /** Forget the RadioReference login. */
  | { type: "radioReferenceSignOut"; id: number }
  /** The RadioReference systems with System ID `sysId`: answered with radioReferenceFound. */
  | { type: "radioReferenceFind"; id: number; sysId: number }
  /** Link system `system` (its id) to RadioReference system `sid` and take its talkgroups (what you typed or loaded stays) and its sites' names now. */
  | { type: "radioReferenceUpdate"; id: number; system: number; sid: number }
  /** What radioReferenceUpdate would do, nothing linked or kept: answered with radioReferencePreview. An update within a few minutes takes what this showed. */
  | { type: "radioReferencePreview"; id: number; system: number; sid: number }
  /** Link conventional system `system` (its id) to RadioReference subcategories `subcats` and add their channels now (those it has stay as they are). */
  | { type: "radioReferenceChannels"; id: number; system: number; subcats: number[] }
  /** RadioReference system `sid` as it has it, to add: answered with radioReferenceSystem. */
  | { type: "radioReferenceSystem"; id: number; sid: number }
  | { type: "licenseQuery"; id: number; lat: number; lon: number; radiusM: number; signals: { freqHz: number; widthHz?: number }[] }
  /** Look at source `source`'s band (tuned to `centerHz`; a capture keeps its own) for its roll-off; answered with sourceProfile. Not while recording. */
  | { type: "profileSource"; source: number; centerHz: number }
  | { type: "plugins" }
  /** A plugin executable on the recorder's computer (a build of the user's own); it's added to the config. */
  | { type: "addPlugin"; path: string }
  /** Forget a plugin (in the config too); an installed copy is deleted. */
  | { type: "removePlugin"; id: string }
  /** A store's list (the plugins' registry, or the interfaces'); `refresh` fetches it again now. */
  | { type: "store"; kind: StoreKind; refresh?: boolean }
  /** Install (or update) a plugin or interface from its store. A new interface is served at once on the next free port. */
  | { type: "install"; kind: StoreKind; id: string }
  /** Install from a GitHub release that isn't in the store (its latest, or `tag`); an interface may only listen until given control. */
  | { type: "install"; kind: StoreKind; repository: string; tag?: string }
  /** The interfaces besides the built-in one (answered with `interfaces`). */
  | { type: "interfaces" }
  /** Serve a folder on the recorder's computer as an interface (its interface.json names it, else the folder does). */
  | { type: "addInterface"; path: string }
  /** Stop serving an interface and forget it; an installed copy is deleted. */
  | { type: "removeInterface"; id: string }
  /** What this connection watches (replaces the last): costly messages only go to those that ask. */
  | { type: "subscribe"; topics: Topic[] }
  /** The history of series (names, or prefixes ending in `*`) over `range` back from now, or `from`–`to` (Unix s), in about `points` points. */
  | { type: "statsQuery"; id: number; series: string[]; range?: StatsRange; from?: number; to?: number; points?: number }
  /** Recorded calls from the call store, newest first (by start, then path): by system (its short name), talkgroup and radio (a system's own: without one, each system's), and start time (Unix ms, `from` inclusive to `to` exclusive); `cursor`: the last page's `next`; `limit` 1..500 (100). */
  | { type: "callsQuery"; id: number; system?: string; talkgroup?: number; unit?: number; from?: number; to?: number; cursor?: string; limit?: number; path?: string }
  /** Press plugin `plugin`'s button `action` on `value` (the settings object it's on, as edited). */
  | { type: "pluginAction"; id: number; plugin: string; action: string; value: unknown }
  /** The radio registry: talkgroups, radios, frequencies heard. `key`: the talkgroup or radio for "tg" / "unit"; `limit`: rows at most (default 500, up to the registry's cap: the summary's `caps`). */
  | { type: "radioQuery"; id: number; what: "summary" | "talkgroups" | "units" | "tg" | "sites" | "unit" | "freqs" | "lengths" | "tones"; system?: string; key?: number; hours?: number; limit?: number }
  /** The radios' captures on disk (answered with iqCaptures). */
  | { type: "iqCaptures"; id: number }
  /** Record `what` (every radio, by default) to files, nothing sent anywhere: for `seconds` (every radio or one: 5 to 300; a control channel: 5 to 60; the next call: as long as it is), showing a problem (`problem`) or everything working (answered with iqCaptures). */
  | { type: "iqCaptureStart"; id: number; seconds: number; note?: string; what?: CaptureWhat; problem?: boolean }
  /** Give up capture `key`, asked for and still waiting or running (answered with iqCaptures). */
  | { type: "iqCaptureCancel"; id: number; key: number }
  /** What capture `name` would publish (answered with iqCaptureReview). */
  | { type: "iqCaptureReview"; id: number; name: string }
  /** Send capture `name`, reviewed, to the public corpus (answered with iqCaptures). */
  | { type: "iqCaptureSend"; id: number; name: string }
  /** Withdraw capture `name` from the corpus (answered with iqCaptures). */
  | { type: "iqCaptureWithdraw"; id: number; name: string }
  /** Whether capture rule `rule` could run (answered with iqRuleChecked). */
  | { type: "iqRuleCheck"; id: number; rule: CaptureRule }
  /** Delete capture `name` (answered with iqCaptures). */
  | { type: "iqCaptureDelete"; id: number; name: string }
  /** What the store keeps of each system (answered with dataSummary). A table's CSV is `GET /api/v1/export/{table}` (`?system=<id>`: one system's). */
  | { type: "dataSummary"; id: number }
  /** Delete these kinds of system `system`'s data (its id; none: every system's) from the store and from what the recorder holds; recordings stay on disk. Answered with dataDeleted. */
  | { type: "deleteData"; id: number; kinds: DataKind[]; system?: number }
  /** Give the space deleted data left in the store back to the disk (SQLite: VACUUM; PostgreSQL: VACUUM FULL); writes wait meanwhile. Answered with dataCompacted. */
  | { type: "compactData"; id: number }
  /** A new user `name` (1–64 characters, not taken) with `access` and an access token, put in the config's server.auth.users; works with signing in off too. Answered with tokenCreated. */
  | { type: "createToken"; id: number; name: string; access: ApiAccess }
  /** Install the latest release of the recorder itself and start again on it, saving the calls in progress first (`update` as it goes; the `update` capability). There's no version or address to give: it installs the latest of the project it was made by, or nothing. Sent again at stage `ready`: go on. */
  | { type: "installUpdate" }
  | { type: "quit" };

/** Live audio: one 20 ms (or longer) chunk of a call, 8 kHz. */
export interface AudioChunk {
  callId: number;
  /** The system's number this run: EngineStatus.systemNames names it, `systemIds` has its id. */
  system: number;
  talkgroup: number;
  samples: Float32Array;
}

