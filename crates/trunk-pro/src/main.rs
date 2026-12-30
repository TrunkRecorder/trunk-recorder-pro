//! Trunk Recorder Pro — command line.
//!
//! ```text
//! trunk-pro [serve] [--config file.json] [--port 8080] [--bind 127.0.0.1] [--no-open] [--ui folder]
//!     The app: a browser interface at http://localhost:8080 to set up, start
//!     and watch the recorder. Calls go to the capture folder in the config.
//!     --ui: an interface of your own (a folder with an index.html; docs/api)
//!     at / instead; the built-in one is at /builtin/.
//!     Already running on that port? Opens the browser there and exits.
//!     --start (or the config's server.autoStart): start recording right away.
//!     --log-level trace|debug|info|warning|error|fatal: over the config's
//!     log.level. The log goes to stderr (and files / syslog as the config's
//!     `log` section says), in Trunk Recorder's format.
//!
//! trunk-pro replay <capture.cu8> --center Hz --rate Hz --cc Hz[,Hz…] [options]
//! trunk-pro replay --source cap1.cu8,center,rate --source cap2.cu8,center,rate --cc Hz …
//!     Captures: cu8 (rtl_sdr), cs16 or cf32 (GNU Radio / UHD) — from the
//!     extension (.cf32/.cfile/.fc32, .cs16/.sc16) or `--format cu8|cs16|cf32`
//!     (anything else is refused), or a 4th --source field.
//!     Record a trunked system from rtl_sdr captures (unsigned 8-bit IQ), writing
//!     <out>/<tg>-<epoch>_<freq>.wav + .json like Trunk Recorder.
//!     --out calls  --short-name sys1  --talkgroups tg.csv  --bandplan file
//!     --recorders 32  --preroll 1  --timeout 3  --epoch <unix s>
//!     --record-encrypted  --keep-silent  --no-unknown  --quiet
//!     --keys keys.json|keys.ekc [--keys-password-file F] (P25 encryption keys for every system: see trunk-app's keys.rs)
//!     --taps fm.discriminator,voice.air,voice.frames (signal taps saved beside the calls)
//!     --messages (print every control channel message)
//!     --find (find signals on other frequencies too, as findSignals does, and list them)
//!     --summary FILE (each site's control channel blocks as JSON, over all of
//!     it and, for one of our captures, over the part its live figures cover)
//!     --min-call s  --max-call s  --min-transmission s (drop short calls, split long
//!     ones, leave out short transmissions)  --auto-tune (correct the sources'
//!     frequency error as measured on the control channels; reported either way)
//!     --guard Hz (left unused at each edge of a source's band; default 75000)
//!     --transmissions (conversation mode off: each transmission a call)
//!     More systems (or sites): --system name[/site]:Hz[,Hz…][:nac=443,sysid=445,wacn=bee00,rfss=1,site=3]
//!     (repeatable; "dcfd/south" is site south of system dcfd, and a call
//!     heard on several sites of a system is saved once; the identity is
//!     optional — a control channel that disagrees isn't followed). With
//!     several systems, calls go to <out>/<name>/.
//!     SmartNet: --smartnet 800_standard|800_reband|800_splinter|900|400_custom
//!     (400_custom: --bp-base Hz --bp-spacing Hz --bp-offset N --bp-high Hz)
//!     [--analog-default] (talkgroups never heard granted are analog FM)
//!     DMR: --dmr-trunk (the --cc frequencies are a Capacity Plus / Capacity
//!     Max / Tier III site's) [--dmr-channels Hz,…] (more voice frequencies to
//!     watch) [--lcn n=Hz,…] (its channel table) [--color-code N]
//!     TETRA: --tetra [--tetra-codec folder] (without the codec's tables, calls are followed, not recorded)
//!     NXDN: --nxdn-trunk typeC|typeD [--nxdn-rate 48|96] [--nxdn-channels Hz,…]
//!     [--lcn n=Hz,…] [--ran N]
//!     Conventional channels (with or without --cc): --fm Hz[,Hz…]  --am Hz[,Hz…]  --p25 Hz[,Hz…]
//!     --dmr Hz[,Hz…]  --nxdn48 Hz[,Hz…]  --nxdn96 Hz[,Hz…]
//!     or --channels channels.csv (the channel-file format; see README)
//!     --squelch dB (open threshold above the noise floor, default 8)
//!
//! trunk-pro devices [--usrp [args]]
//!     List RTL-SDRs, Airspys and SoapySDR devices, whether the USRP (UHD)
//!     and SoapySDR drivers are installed, and SoapySDR's modules;
//!     --usrp also searches for USRPs.
//! trunk-pro capture <out.cu8> --freq Hz --rate Hz [--gain dB] [--ppm 0] [--serial S | --index N] [--seconds 10]
//!     Record raw u8 IQ, like rtl_sdr.
//!
//! trunk-pro survey [--serial S | --index N] [--bands 800,700,…] [--ranges 420-450,…] [--gain dB | --no-gain] [--ppm 0] [--rate Hz] [--seconds 30] [--repeat]
//! trunk-pro survey <capture> --center Hz --rate Hz [--format cu8|cs16|cf32]
//! trunk-pro survey [--radio '{"type":"bladerf",…}'] --freqs 851.0125,852.5 [--type p25|smartnet|edacs|dmr|nxdn] [--listen s] [--until-found]
//!     either: [--identify lat,lon[,km]] [--api URL] (FCC licenses near there, from trunkrecorder.pro)
//!     Find P25, SmartNet, trunked DMR and NXDN systems: scan the bands (800,
//!     700, 900, uhf, vhf, uhf-fed, uhf-420, biz-uhf, biz-vhf, t-band) and
//!     --ranges of one's own (lo-hi, MHz or Hz as anywhere else: 420-450), or
//!     look at a capture, then listen to the best control channel; JSON lines
//!     of what was found, then the system (IDs, band plan, alternates, neighbours,
//!     voice channels, ppm). --no-gain: keep the default gain rather than
//!     search for the best.
//!
//! trunk-pro rolloff [--serial S | --index N] --center Hz [--rate Hz] [--gain dB] [--full]
//! trunk-pro rolloff <capture> --center Hz --rate Hz [--format cu8|cs16|cf32] [--full]
//!     How far in from each edge the band's noise floor sags, and the guard
//!     band to use (as Setup's "Profile roll-off"); JSON (--full: with the
//!     spectra and waterfall).
//!
//! trunk-pro tool cc|voice|frames <capture.cu8> --center Hz --rate Hz (--cc Hz | --freq Hz) [options]
//!     One P25 channel's decode, as JSON lines (the research/native-bench
//!     format); `frames` only counts the frames of each type.
//! trunk-pro tool p2 | smartnet | dmr | dmrscan | dmrsynth | nxdn | nxdnscan | nxdnsynth | p25synth | perf | snr …
//!     Phase 2 slots, a SmartNet control channel, one DMR / NXDN channel,
//!     every DMR / NXDN carrier in a capture, a synthetic NXDN or P25 capture,
//!     weak-signal curves (each tool's module documents its options).
//! trunk-pro tool revoice <frames.sdr | frames.jsonl> <out.wav> [--profile standard|radio|enhanced|mbelib] [--quiet-db N]
//!     Vocode saved frames (the voice.frames signal tap) again.
//! trunk-pro tool sdr <frames.sdr> [--frames]
//!     A saved .sdr file's metadata as MimoSDR reads it, or its frames as JSON lines.
//! trunk-pro tool tones <call.sdr | call.frames.jsonl | call.wav>… [--patterns] [--steady-db N]
//!     The in-band tones (DTMF, KNOX, …) in saved calls, or (--patterns) the pages and alerts they make up.
//! trunk-pro tool denoise <call.wav> <out.wav> [--db N]
//!     A saved call with its steady noise reduced, as a denoiseDb has its .m4a.
//!
//! trunk-pro plugin search | install | update | uninstall | list | describe | run …
//!     Plugins (set up in the config's `plugins`, and each system's): find them in the registry,
//!     install, update and uninstall them, list them, show one's manifest, or
//!     run one against calls already on disk.
//!
//! trunk-pro interface search | install | update | add | uninstall | list …
//!     Interfaces besides the built-in one (the config's `server.interfaces`), each on a
//!     port of its own: find them in the store, install, update, add a folder of your own.
//!
//! trunk-pro update [--check] [--yes]
//!     The latest release in place of this program, where it can be (update/); --check: what there is.
//!     As root (Linux): of a program that's root's, and every recorder that runs from it.
//!
//! trunk-pro access list | add <name> [--access listen|control] | remove <name> | signout <name> | on | off
//!     Signing in (the config's `server.auth`): its users and their access tokens, and on or off.
//! ```

mod access;
mod advertise;
mod api_v1;
mod child;
mod clock;
mod corpus;
mod data;
mod desktop;
mod diagnostics;
mod iq_capture;
mod iq_rules;
mod iq_send;
mod directory;
mod folder;
mod http;
mod dmrtool;
mod interfaces;
mod kept;
mod licenses;
mod radioreference;
mod logging;
mod mdns;
mod monitor;
mod newest;
mod nxdntool;
mod opus_live;
mod p25synth;
mod paths;
mod pause;
mod perftool;
mod platform;
mod snrtool;
mod plugins;
mod products;
mod profile;
mod radio;
mod reach;
mod runtime;
mod sdr;
mod server;
mod spool;
mod spotlight;
mod db;
mod statstore;
mod store;
mod submission;
mod tape_file;
mod taps;
mod tls;
mod waterfall;
mod toolkit;
#[cfg(test)]
mod protocol_tests;
#[cfg(test)]
mod saved;
mod survey;
mod tetratool;
mod tool;
mod tune;
mod unlock;
mod update;

pub use trunk_app::config;

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::Path;
use std::time::Instant;

use trunk_app::{Output, Session};
use trunk_core::dsp::iq_slice::IqSlice;
use trunk_core::trunk::{ConvConfig, ConvMode, Engine, Voice, Event, DEFAULT_GUARD_HZ};

/// `--key value` / `--flag` arguments after the positionals.
pub struct Args {
    pub positional: Vec<String>,
    pub opts: HashMap<String, Vec<String>>,
}

/// Options that are on or off: they never take the next argument as their
/// value (`--quiet capture.cu8` is a flag and a positional). `--k=v` sets
/// any option, these included (`--start=0`).
const FLAGS: &[&str] = &[
    "analog-default", "auto-tune", "bursts", "check", "diversity", "dmr-trunk", "f32", "find", "frames", "full", "hard-fec", "keep-silent", "kinds", "messages", "no-gain", "no-open",
    "no-unknown", "osw", "patterns", "quality", "quiet", "record-encrypted", "repeat", "s16", "separation", "start", "tetra", "threads", "transmissions", "tray", "until-found", "yes",
];

impl Args {
    pub fn parse(args: &[String]) -> Args {
        let mut a = Args { positional: vec![], opts: HashMap::new() };
        let mut i = 0;
        while i < args.len() {
            if let Some((k, v)) = args[i].strip_prefix("--").and_then(|kv| kv.split_once('=')) {
                a.opts.entry(k.to_string()).or_default().push(v.to_string());
            } else if let Some(k) = args[i].strip_prefix("--") {
                let v = if !FLAGS.contains(&k) && i + 1 < args.len() && !args[i + 1].starts_with("--") {
                    i += 1;
                    args[i].clone()
                } else {
                    "1".into()
                };
                a.opts.entry(k.to_string()).or_default().push(v);
            } else {
                a.positional.push(args[i].clone());
            }
            i += 1;
        }
        a
    }
    pub fn get(&self, k: &str) -> Option<&str> {
        self.opts.get(k).and_then(|v| v.last()).map(|s| s.as_str())
    }
    pub fn all(&self, k: &str) -> Vec<&str> {
        self.opts.get(k).map(|v| v.iter().map(|s| s.as_str()).collect()).unwrap_or_default()
    }
    pub fn num(&self, k: &str, d: f64) -> f64 {
        self.get(k).and_then(|v| v.parse().ok()).unwrap_or(d)
    }
    /// `--profile` (for every codec), `--quiet-db`: how a tool's decoded voice sounds, by default as the recorder's.
    pub fn sound(&self) -> trunk_core::mbe::Sound {
        use trunk_core::mbe::{Profile, Sound};
        let quiet = trunk_app::limits::QUIET_DB;
        let names = || Profile::ALL.map(Profile::name).join("|");
        let sound = self.get("profile").map_or(Sound::default(), |p| Profile::from_name(p).unwrap_or_else(|| die(&format!("--profile: {}", names()))).into());
        Sound {
            quiet_db: quiet.read::<f64>(self.num("quiet-db", Sound::QUIET_DB as f64)).unwrap_or_else(|| die(&format!("--quiet-db: {quiet} dB"))) as f32,
            ..sound
        }
    }
    pub fn flag(&self, k: &str) -> bool {
        self.get(k).is_some_and(|v| v != "0")
    }
}

/// A capture's sample format: `given` (`--format`), else from `path`'s extension.
pub fn sample_format(path: &str, given: Option<&str>) -> config::SampleFormat {
    match given {
        Some("cu8") => config::SampleFormat::Cu8,
        Some("cs16") => config::SampleFormat::Cs16,
        Some("cf32") => config::SampleFormat::Cf32,
        Some(f) => die(&format!("unknown sample format {f} (cu8, cs16, cf32)")),
        None => config::SampleFormat::from_path(path),
    }
}

fn die(msg: &str) -> ! {
    eprintln!("{msg}");
    std::process::exit(2)
}

const USAGE: &str = "\
Trunk Recorder Pro — record P25, SmartNet, DMR and NXDN trunked systems and
conventional channels from SDRs.

usage:
  trunk-pro [serve] [--port 8080] [--bind 127.0.0.1] [--config file.json] [--no-open] [--start] [--ui folder]
      Start the recorder and open its web interface (the default). Use
      --bind 0.0.0.0 to reach it from other machines; turn signing in on
      first (`trunk-pro access`), or anyone who reaches it can run it.
      --ui serves a folder with an index.html as an interface for this run,
      on the next free port, and opens it. See docs/interfaces.
      --start begins recording with the saved settings at once.
      --tray (Windows): an icon by the clock, as trunk-pro-launcher starts it.
      --log-level debug: more in the log (stderr; files and syslog as set up).
  trunk-pro devices [--usrp]
      List RTL-SDRs, HackRFs, Airspys, HydraSDRs, bladeRFs and SoapySDR
      devices (and USRPs with --usrp); shows whether the optional USRP (UHD),
      bladeRF (libbladeRF) and SoapySDR drivers are installed, and which
      SoapySDR modules.
  trunk-pro capture <out.cu8> --freq Hz [--rate 2400000] [--gain dB] [--ppm 0] [--serial S | --index N] [--seconds 10]
      Record raw IQ, like rtl_sdr.
  trunk-pro replay <capture.cu8> --center Hz --rate Hz --cc Hz[,Hz…] [--out calls] …
  trunk-pro replay --source cap.cu8,center,rate [--source …] --cc Hz …
  trunk-pro replay <capture> … --system name[/site]:Hz[,Hz…][:nac=443,site=3] [--system …]
  trunk-pro replay <capture> --center Hz --rate Hz --fm Hz[,Hz…] --am Hz[,Hz…] --p25 Hz[,Hz…] [--squelch 8]
  trunk-pro replay <capture> --center Hz --rate Hz --dmr Hz,… --nxdn48 Hz,… --nxdn96 Hz,…
  trunk-pro replay <capture> --center Hz --rate Hz --cc Hz,… --dmr-trunk [--dmr-channels Hz,…] [--lcn n=Hz,…] [--color-code N]
  trunk-pro replay <capture> --center Hz --rate Hz --cc Hz,… --nxdn-trunk typeC|typeD [--nxdn-rate 48|96] [--nxdn-channels Hz,…] [--lcn n=Hz,…] [--ran N]
  trunk-pro replay <capture> --center Hz --rate Hz --cc Hz,… --tetra [--tetra-codec folder]
  trunk-pro replay <capture> --center Hz --rate Hz --cc Hz --smartnet 800_standard|800_reband|800_splinter|900|400_custom
  trunk-pro replay <capture> --center Hz --rate Hz --channels channels.csv
  trunk-pro replay <capture folder> --tapes dir
      Record calls from captures instead of dongles (a trunked system from
      --cc, more from --system, conventional analog FM / AM / P25 / DMR / NXDN
      channels, or both). --format cu8|cs16|cf32 (else from the extension),
      --guard Hz (each band edge left unused; 75000), --auto-tune (correct
      the frequency error measured on the control channel), --messages
      (print every control channel message), --find (find signals on other
      frequencies too, and list them), --summary file (each site's
      control channel blocks as JSON), --quiet.
  trunk-pro survey [--serial S | --index N] [--bands 800,700,900,uhf,vhf,uhf-fed,uhf-420,biz-uhf,biz-vhf,t-band] [--ranges LO-HI,…] [--gain dB | --no-gain] [--ppm 0] [--rate Hz] [--seconds 30] [--repeat]
  trunk-pro survey <capture> --center Hz --rate Hz [--format cu8|cs16|cf32]
  trunk-pro survey [--radio '{\"type\":\"bladerf\",…}'] --freqs 851.0125,852.5 [--type p25|smartnet|edacs|dmr|nxdn] [--listen s] [--until-found]
                   (just these frequencies, MHz: which of a system's sites are heard here)
      either: [--identify lat,lon[,km]] [--api URL]
      Find P25, SmartNet, trunked DMR and NXDN systems from scratch: scan for
      control channels, then listen to the best one and report its IDs,
      alternates, neighbours, voice channels and the dongle's frequency
      correction (ppm). --no-gain: don't search for the best gain.
      --repeat: go on scanning, for channels only on the air now and then, till
      --seconds or Ctrl-C; each signal is printed as it is found.
  trunk-pro rolloff [--serial S | --index N] --center Hz [--rate Hz] [--gain dB] [--full]
  trunk-pro rolloff <capture> --center Hz --rate Hz [--format cu8|cs16|cf32] [--full]
      How far in from each edge of the band the noise floor sags, and the
      guard band to leave there (--full: with the spectra and waterfall).
  trunk-pro tune [--url http://127.0.0.1:8080] [--source N] [--systems a,b] [--rounds 3] [--apply]
      Ask a recorder that is recording to tune a radio's gain: it follows a
      plan for the radio's kind, compares each candidate with the best so far
      by turns, and finds the one its systems decode best at (control channel,
      then voice). Nothing is saved unless --apply. tune --help: more.
  trunk-pro tool cc|voice|frames|p2 <capture.cu8> --center Hz --rate Hz (--cc Hz | --freq Hz) …
      One P25 channel's decode as JSON lines (diagnostics; frames: counts
      of each frame type; p2: a Phase 2 channel, --nac --sysid --wacn).
  trunk-pro tool smartnet <capture.cu8> --center Hz --rate Hz --cc Hz [--osw]
      A SmartNet control channel's messages.
  trunk-pro tool dmrscan|nxdnscan <capture.cu8> --center Hz
      Every DMR / NXDN carrier in a capture.
  trunk-pro tool dmr|nxdn <capture.cu8> --center Hz --freq Hz [--nxdn 48|96] [--audio out.f32]
      One DMR / NXDN channel's messages.
  trunk-pro tool nxdnsynth <out.cu8> --center Hz [--kind conv|typeC|typeD] [--nxdn 48|96]
      A synthetic NXDN capture, for checking a setup.
  trunk-pro tool dmrsynth <out.cu8> [--center Hz] [--freq Hz]
      A synthetic DMR repeater with one call on slot 1 (replay --dmr Hz).
  trunk-pro tool perf rtl|hackrf|airspy <capture.cu8> [--passes N]
      One radio's read path over a capture, for counting its CPU cost
      (perf/gate.py).
  trunk-pro tool p25synth <out.cu8> [--center Hz] [--freq Hz] [--keys keys.json] [--voice frames.sdr|frames.jsonl] [--wav out.wav]
      A synthetic P25 Phase 1 transmission, encrypted with the first key of
      --keys (or clear), for checking decryption (replay --p25 Hz --keys).
  trunk-pro tool corpus add <capture folder> --manifest file --id ID --protocol P [--tier wideband]
  trunk-pro tool corpus fetch|run [--only a,b] [--tier t] [--out dir] [--against next|V] [--bless next|V]
  trunk-pro tool corpus release <version>
      The recordings regression tests run on (trunkrecorder.pro/corpus): `run` replays them into --out and compares each with its expected output.
  trunk-pro tool snr <capture.cu8> --center Hz --rate Hz --freq Hz --kind dmr|p25|smartnet|p2 [--snr 40,20,…]
      Weak-signal curves: one channel decoded again with noise added.
  trunk-pro tool revoice <frames.sdr | frames.jsonl> <out.wav> [--profile standard|radio|enhanced|mbelib] [--quiet-db N]
      Vocode a call's saved frames (recording setting \"Save vocoder frames\") again.
  trunk-pro tool sdr <frames.sdr> [--frames]
      A saved .sdr file's metadata as MimoSDR reads it, or (--frames) its frames as JSON lines.
  trunk-pro tool tones <call.sdr | call.frames.jsonl | call.wav>… [--patterns] [--steady-db N]
      The in-band tones (DTMF, KNOX, call progress, single tones) in saved calls, found as a
      call's are, or (--patterns) the pages, alert tones and digit strings they make up, as the
      call JSON's tone_patterns (JSON lines). --steady-db: as a system's toneSteadyDb.
  trunk-pro tool denoise <call.wav> <out.wav> [--db N]
      A saved call with its steady noise reduced by up to --db (12), as recording.denoiseDb does
      for its .m4a, and how long that took.
  trunk-pro plugin search | install | update | uninstall | list | describe | run …
      Plugins: find them in the registry, install, update and uninstall them,
      list them, show one's manifest, or run one against calls already on
      disk (`trunk-pro plugin` for the options).
  trunk-pro interface search | install | update | add | uninstall | list …
      Interfaces besides the built-in one, each on a port of its own: find
      them in the store, install and update them, add a folder of your own
      (`trunk-pro interface` for the options).
  trunk-pro update [--config file.json] [--yes]
      Install the latest release in place of this program, where it can be;
      a recorder that's running does it itself, and starts again on it.
      Where install.sh put it (Linux): sudo trunk-pro update.
      --check: only say what's running, the latest release, and how this
      copy is updated.
  trunk-pro access list | add <name> [--access listen|control] | remove <name> | signout <name> | on | off
      Signing in: add and remove users, each with an access token (its
      secret is printed once), and turn it on or off. A running recorder
      takes the change when it's restarted.
  trunk-pro --version

Docs: https://github.com/TrunkRecorder/trunk-recorder-pro
";

fn main() {
    // A panic is logged with its thread and where it was (the recorder resets what panicked and
    // goes on: trunk_core::panics), and said on stderr as always.
    let said = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let text = trunk_core::panics::note(info);
        log::error!("Panic on thread {}: {text}", std::thread::current().name().unwrap_or("?"));
        said(info);
    }));
    // Finder may pass a process serial number (-psn_…) to an app bundle.
    run(std::env::args().skip(1).filter(|a| !a.starts_with("-psn_")).collect());
}

/// `trunk-pro` with arguments `argv`.
fn run(argv: Vec<String>) {
    // (Before anything can replace its file.)
    update::install::remember(&argv);
    match argv.first().map(|s| s.as_str()) {
        Some("--version" | "-V" | "version") => println!("trunk-pro {}", update::version()),
        Some("--help" | "-h" | "help") => print!("{USAGE}"),
        None | Some("serve") => serve(&Args::parse(argv.get(1..).unwrap_or(&[]))),
        Some(s) if s.starts_with("--") => serve(&Args::parse(&argv)),
        Some("replay") => replay(&Args::parse(&argv[1..])),
        Some("tool") => tool::run(&Args::parse(&argv[1..])),
        Some("devices") => devices(&Args::parse(&argv[1..])),
        Some("capture") => capture(&Args::parse(&argv[1..])),
        Some("survey") => survey::cli(&Args::parse(&argv[1..])),
        Some("rolloff") => profile::cli(&Args::parse(&argv[1..])),
        Some("tune") => tune::cli(&Args::parse(&argv[1..])),
        Some("plugin") => plugins::cli::run(&Args::parse(&argv[1..])),
        Some("interface") => interfaces::cli::run(&Args::parse(&argv[1..])),
        Some("update") => update::cli::run(&Args::parse(&argv[1..])),
        Some("access") => access::cli::run(&Args::parse(&argv[1..])),
        _ => die(USAGE),
    }
}

fn devices(a: &Args) {
    let shown = |found: Vec<radio::FoundRadio>| found.iter().for_each(|d| println!("  {}{}", d.label, radio::rates_shown(d)));
    println!("RTL-SDR (built in):");
    for (index, d) in radio::rtl::found().iter().enumerate() {
        println!("  index {index} · {}", d.label);
    }
    println!("HackRF (built in):");
    shown(radio::hackrf::found());
    for lib in radio::airspy::Lib::ALL {
        // (As the docs and the image's smoke test have it: "Airspy: built in".)
        println!("{}: built in", lib.brand());
        shown(radio::airspy::found(lib));
    }
    let bi = radio::bladerf::info();
    println!("bladeRF: {}", bi.detail);
    for d in radio::bladerf::found() {
        println!("  {} · serial {}{}", d.label, d.id, radio::rates_shown(&d));
    }
    let ui = radio::uhd::info();
    println!("USRP: {}", ui.detail);
    if ui.available {
        match a.get("usrp") {
            None => println!("  (search with: trunk-pro devices --usrp)"),
            Some(args) => {
                let args = if args == "1" { "" } else { args };
                match radio::uhd::find(args) {
                    Ok(v) if v.is_empty() => println!("  none found"),
                    Ok(v) => v.iter().for_each(|d| println!("  {d}")),
                    Err(e) => println!("  {e}"),
                }
            }
        }
    }
    let si = radio::soapy::info();
    println!("SoapySDR: {}", si.detail);
    if si.available {
        match radio::soapy::modules() {
            None => println!("  modules: (this SoapySDR can't list them)"),
            Some(m) if m.is_empty() => println!("  no modules installed (looked in {})", radio::soapy::search_paths().join(", ")),
            Some(m) => {
                for m in m {
                    let state = if m.error.is_empty() { format!("drivers: {}", m.drivers.join(", ")) } else { format!("FAILED: {}", m.error) };
                    println!("  module {} {} · {state}", m.name, m.version);
                }
            }
        }
        match radio::soapy::find() {
            Ok(v) if v.is_empty() => println!("  no devices found"),
            Ok(v) => v.iter().for_each(|d| println!("  {} · {}", d.label, d.id)),
            Err(e) => println!("  {e}"),
        }
    }
}

/// `replay`: a capture decoded as the recorder decodes it live — a
/// [`Session`] over file sources, with the config one of our captures was
/// made with, or one made from the flags — the calls written to `--out`.
fn replay(a: &Args) {
    eprintln!("DSP code: {}", trunk_core::dsp::simd::describe());
    // Sources: --source file,center,rate (repeatable) or one positional capture.
    let mut files = Vec::new();
    let mut sources = Vec::new();
    let format_of = |path: &str, given: Option<&str>| sample_format(path, given.or(a.get("format")));
    let file_source = |path: &str, format, center_hz, rate_hz, auto_tune, guard_hz| config::Source {
        id: Default::default(),
        kind: config::SourceKind::File { path: path.into(), realtime: false, format: Some(format) },
        center_hz,
        rate_hz,
        ppm: 0.0,
        auto_tune,
        guard_hz,
        name: String::new(),
    };
    for s in a.all("source") {
        let f: Vec<&str> = s.split(',').collect();
        if !(3..=4).contains(&f.len()) {
            die("--source wants file,center,rate[,cu8|cs16|cf32]");
        }
        files.push(f[0].to_string());
        sources.push(file_source(f[0], format_of(f[0], f.get(3).copied()), f[1].parse().unwrap_or(0.0), f[2].parse().unwrap_or(2_400_000.0), a.flag("auto-tune"), a.num("guard", DEFAULT_GUARD_HZ)));
    }
    // A SigMF capture says what it is (and one of ours, how to decode it).
    let capture = a.positional.first().filter(|p| iq_capture::is_sigmf(p)).map(|p| iq_capture::open(p).unwrap_or_else(|e| die(&e)));
    if let Some(c) = &capture {
        for r in &c.recordings {
            let path = r.data.display().to_string();
            sources.push(file_source(&path, r.format, r.center_hz, r.rate_hz, r.auto_tune, r.guard_hz));
            files.push(path);
        }
    } else if let Some(p) = a.positional.first() {
        files.push(p.clone());
        sources.push(file_source(p, format_of(p, None), a.num("center", 0.0), a.num("rate", 2_400_000.0), a.flag("auto-tune"), a.num("guard", DEFAULT_GUARD_HZ)));
    }
    if files.is_empty() {
        die("replay: no capture given");
    }
    let formats: Vec<config::SampleFormat> = sources.iter().map(|s| if let config::SourceKind::File { format, .. } = &s.kind { format.unwrap_or_default() } else { Default::default() }).collect();
    let out_dir = a.get("out").unwrap_or("calls").to_string();
    fs::create_dir_all(&out_dir).unwrap_or_else(|e| die(&format!("{out_dir}: {e}")));
    let quiet = a.flag("quiet");

    // One of our captures: decoded as the systems it was made with, its radios the files.
    let (mut cfg, names) = match capture.as_ref().and_then(|c| c.config.clone()) {
        Some(mut c) => {
            if c.sources.len() != sources.len() {
                die(&format!("the capture was made with {} radios, and {} are given", c.sources.len(), sources.len()));
            }
            // (Received on its radios, by id: the files' now.)
            for (s, f) in c.sources.iter_mut().zip(&sources) {
                *s = config::Source { id: s.id, name: s.name.clone(), ..f.clone() };
            }
            (c, capture.as_ref().map(|c| c.names.clone()).unwrap_or_default())
        }
        None => replay_config(a, sources),
    };
    // (Held to the ranges as a config that comes into the recorder is: --timeout 60 runs as 30.)
    for line in cfg.hold_to_limits() {
        eprintln!("{line}");
    }
    // (A command line's folder is the shell's: the config's is a full path.)
    cfg.recording.capture_dir = std::path::absolute(&out_dir).map_or(out_dir.clone(), |p| p.display().to_string());
    // --taps fm.discriminator,voice.air: those signal taps saved, of every system.
    if let Some(ids) = a.get("taps") {
        cfg.recording.taps = ids.split(',').map(|id| config::TapRoute { tap: trunk_recorder_plugin::Tap::from_id(id.trim()).unwrap_or_else(|| die(&format!("--taps {id}: no such tap"))), systems: Vec::new() }).collect();
    }
    // --find: signals on frequencies none of its systems use, as the config's findSignals.
    cfg.find_signals |= a.flag("find");
    let tap_files = taps::TapFiles::default();
    let multi = cfg.active_systems().count() > 1;
    let plan_of = cfg.engine_config(0.0, &names);
    let site_keys: Vec<String> = trunk_core::trunk::sites(&plan_of.systems).map(|(n, s)| trunk_app::session::bandplan_key(&plan_of.systems[n as usize], s)).collect();
    // One band plan file per site (with several: <file>.<shortName>, <file>.<shortName>.<site>); else the capture's.
    let bandplans: Vec<String> = a.get("bandplan").map_or_else(Vec::new, |p| site_keys.iter().map(|k| if site_keys.len() > 1 { format!("{p}.{k}") } else { p.to_string() }).collect());
    let kept: Vec<String> = capture.as_ref().map_or_else(Vec::new, |c| c.bandplans.clone());
    let bandplan = |key: &str| {
        let i = site_keys.iter().position(|k| k == key)?;
        bandplans.get(i).and_then(|p| fs::read_to_string(p).ok()).or_else(|| kept.get(i).filter(|b| !b.is_empty()).cloned())
    };
    let epoch_ms = a.num("epoch", 0.0) * 1000.0;
    let mut session = Session::new(cfg.clone(), &names, epoch_ms, &bandplan, runtime::local_offset).unwrap_or_else(|e| die(&e));
    // --keys: every system decrypts with the same keys file (a KFDtool container, with --keys-password-file).
    if let Some(p) = a.get("keys") {
        let l = trunk_app::keys::load(std::path::Path::new(p), a.get("keys-password-file").map(std::path::Path::new)).unwrap_or_else(|e| die(&e));
        for s in &l.skipped {
            eprintln!("--keys: key left out: {s}");
        }
        for w in l.ring.warnings() {
            eprintln!("--keys: {w}");
        }
        let ring = std::sync::Arc::new(l.ring);
        for (id, _) in cfg.system_ids() {
            session.set_keys(id, Some(ring.clone()));
        }
    }
    // (Only when asked for: a replay records no TETRA call without them.)
    if a.get("tetra-codec").is_some() {
        let codec = paths::tetra_codec(a);
        if let Some(e) = codec.look().problem {
            die(&e);
        }
        session.share_codecs(codec.tables());
    }
    if a.get("tapes").is_some() {
        session.keep_tapes(true);
    }
    session.want_audio = false;
    let messages = a.flag("messages");
    session.watch = Some(Box::new(move |ev: &Event, engine: &Engine| print_event(ev, engine, quiet, messages)));

    // Streamed from disk, not read whole: a long capture is gigabytes (a
    // small Raspberry Pi has 1–2 GB of memory).
    let mut data: Vec<(fs::File, usize)> = files
        .iter()
        .map(|f| {
            let h = fs::File::open(f).unwrap_or_else(|e| die(&format!("{f}: {e}")));
            let len = h.metadata().map(|m| m.len() as usize).unwrap_or_else(|e| die(&format!("{f}: {e}")));
            (h, len)
        })
        .collect();
    // Where each file's replay starts, and its gaps, in bytes (a capture's: radios start together).
    let recordings = capture.as_ref().map_or(&[][..], |c| &c.recordings[..]);
    let starts: Vec<usize> = (0..data.len()).map(|i| recordings.get(i).map_or(0, |r| r.skip as usize * formats[i].bytes_per_sample())).collect();
    let mut gaps: Vec<std::collections::VecDeque<(usize, u64)>> = (0..data.len()).map(|i| recordings.get(i).map_or_else(Default::default, |r| r.gaps.iter().map(|g| (g.0 as usize * formats[i].bytes_per_sample(), g.1)).collect())).collect();
    if a.flag("threads") && gaps.iter().any(|g| !g.is_empty()) {
        die("this capture lost samples, which replay --threads can't reproduce: leave --threads off");
    }
    for (i, (file, _)) in data.iter_mut().enumerate() {
        std::io::Seek::seek(file, std::io::SeekFrom::Start(starts[i] as u64)).unwrap_or_else(|e| die(&format!("{}: {e}", files[i])));
    }
    let rates: Vec<f64> = cfg.sources.iter().map(|s| s.rate_hz).collect();
    let rate0 = rates[0];
    let air_s = ((data[0].1 - starts[0]) / formats[0].bytes_per_sample()) as f64 / rate0;
    let mut buf = Vec::new();
    let t0 = Instant::now();
    // One of our captures: each site's counts where the part its live figures cover starts and ends.
    let live_window = capture.as_ref().and_then(|c| c.live_window);
    let mut marks: [Option<Vec<corpus::SiteFrames>>; 2] = [None, None];
    let mut mark = |t: f64, session: &Session| {
        for (m, at) in marks.iter_mut().zip(live_window.map_or([f64::INFINITY; 2], |w| [w.0, w.1])) {
            if m.is_none() && t >= at {
                *m = Some(corpus::SiteFrames::of(&session.status_and_bandplans().0));
            }
        }
    };
    mark(0.0, &session);
    let mut out = Vec::new();
    let mut written = 0;
    // The session's clock: the air fed so far, from the epoch.
    let at = |s: f64| epoch_ms + s * 1000.0;
    let mut deliver = |session: &mut Session, now_s: f64, out: &mut Vec<Output>| {
        session.poll(at(now_s), out);
        written += write_calls(out, session, &out_dir, multi, quiet, &tap_files);
    };
    // Interleave the sources in ~13.6 ms chunks (rtl_sdr's 32768-sample transfers
    // at 2.4 MSPS), so their clocks advance together as they would live.
    let chunk_s = 32768.0 / 2_400_000.0;
    // The session is polled as a recording's is, about this often (its engine thread waits 20 ms for news).
    const POLL_S: f64 = 0.02;
    if a.flag("threads") {
        // --threads: each source fed from a thread of its own, as live — none
        // more than LEAD chunks (~55 ms of air) ahead of the slowest.
        const LEAD: usize = 4;
        let done: Vec<std::sync::atomic::AtomicUsize> = data.iter().map(|_| Default::default()).collect();
        let running = std::sync::atomic::AtomicUsize::new(data.len());
        let feeders: Vec<trunk_app::Feeder> = (0..data.len()).map(|i| session.feeder(i)).collect();
        std::thread::scope(|sc| {
            for ((i, (mut file, len)), feeder) in data.drain(..).enumerate().zip(feeders) {
                let (done, running, files, formats, starts, rates) = (&done, &running, &files, &formats, &starts, &rates);
                std::thread::Builder::new()
                    .name(format!("dsp-{i}"))
                    .spawn_scoped(sc, move || {
                        use std::sync::atomic::Ordering::SeqCst;
                        let bps = formats[i].bytes_per_sample();
                        let n = ((rates[i] * chunk_s) as usize) * bps;
                        let (mut pos, mut k, mut buf) = (starts[i], 0usize, Vec::new());
                        loop {
                            let end = (pos + n).min(len - len % bps);
                            if pos >= end {
                                break;
                            }
                            while done.iter().enumerate().any(|(j, d)| j != i && d.load(SeqCst) + LEAD < k && d.load(SeqCst) != usize::MAX) {
                                std::thread::yield_now();
                            }
                            buf.resize(end - pos, 0);
                            file.read_exact(&mut buf).unwrap_or_else(|e| die(&format!("{}: {e}", files[i])));
                            let t = epoch_ms + ((pos - starts[i]) / bps) as f64 / rates[i] * 1000.0;
                            feeder.push_bytes(formats[i], &buf, 0, t);
                            pos = end;
                            k += 1;
                            done[i].store(k, SeqCst);
                        }
                        // (Finished: no longer holds the others back.)
                        done[i].store(usize::MAX, SeqCst);
                        running.fetch_sub(1, SeqCst);
                    })
                    .expect("thread");
            }
            let n0 = (rate0 * chunk_s) as usize;
            let mut last_s = 0.0;
            while running.load(std::sync::atomic::Ordering::SeqCst) > 0 {
                let k = done[0].load(std::sync::atomic::Ordering::SeqCst);
                if k != usize::MAX {
                    last_s = (k * n0) as f64 / rate0;
                }
                deliver(&mut session, last_s, &mut out);
                mark(last_s, &session);
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        });
    } else {
        let mut pos = starts.clone();
        // Source 0's samples pushed, lost ones too: the air replayed so far.
        let mut fed0 = 0u64;
        let mut polled_s = 0.0;
        loop {
            let mut any = false;
            let now_s = fed0 as f64 / rate0;
            for (i, (file, len)) in data.iter_mut().enumerate() {
                let bps = formats[i].bytes_per_sample();
                let n = ((rates[i] * chunk_s) as usize) * bps;
                let mut end = (pos[i] + n).min(*len - *len % bps);
                // (Samples lost when it was made: silence, as live.)
                let mut lost = 0;
                if let Some(&(at, n)) = gaps[i].front() {
                    if at <= pos[i] {
                        lost = n;
                        fed0 += if i == 0 { n } else { 0 };
                        gaps[i].pop_front();
                        any = true;
                    } else {
                        end = end.min(at);
                    }
                }
                if pos[i] < end {
                    buf.resize(end - pos[i], 0);
                    file.read_exact(&mut buf).unwrap_or_else(|e| die(&format!("{}: {e}", files[i])));
                    session.push_bytes(i, formats[i], &buf, lost, at(now_s));
                    fed0 += if i == 0 { (buf.len() / bps) as u64 } else { 0 };
                    pos[i] = end;
                    any = true;
                } else if lost > 0 {
                    session.push_iq(i, IqSlice::Iq(&[]), lost, at(now_s));
                }
            }
            // (As often as a recording polls its session: every POLL_S of air.)
            let now_s = fed0 as f64 / rate0;
            if now_s - polled_s >= POLL_S || !any {
                polled_s = now_s;
                deliver(&mut session, now_s, &mut out);
            }
            mark(now_s, &session);
            if !any {
                break;
            }
        }
    }
    session.finish(&mut out);
    written += write_calls(&mut out, &mut session, &out_dir, multi, quiet, &tap_files);
    let (st, plans) = session.status_and_bandplans();
    if let Some(dir) = a.get("tapes") {
        write_tapes(&session, &st, &plans, std::path::Path::new(dir), capture.as_ref()).unwrap_or_else(|e| die(&e));
    }
    let cpu = t0.elapsed().as_secs_f64();
    for (p, plan) in bandplans.iter().zip(&plans) {
        let _ = fs::write(p, plan);
    }
    mark(f64::INFINITY, &session);
    println!("\n{air_s:.1} s of air in {cpu:.2} s ({:.0}× real time). {written} call(s) written to {out_dir}/", air_s / cpu);
    for s in &st.sites {
        let id = s.identity.describe(s.id_fields);
        println!(
            "  {}: CC {} good / {} bad {}, {}{}, {} call(s){}",
            if s.site_name == s.short_name { s.short_name.clone() } else { format!("{}/{}", s.short_name, s.site_name) },
            s.good,
            s.bad,
            s.blocks,
            s.modulation,
            if id.is_empty() { id } else { format!(", {id}") },
            s.calls_concluded,
            s.mismatch.as_ref().map_or(String::new(), |m| format!(" — NOT FOLLOWED: {m}")),
        );
    }
    let window = live_window.zip(marks[0].as_ref().zip(marks[1].as_ref())).map(|((from_s, to_s), (start, end))| corpus::WindowFrames { from_s, to_s, sites: corpus::SiteFrames::between(start, end) });
    if let Some(w) = &window {
        println!("  As live counted, {:.1}–{:.1} s:", w.from_s, w.to_s);
        for s in &w.sites {
            println!("    {}: CC {} good / {} bad", if s.site == s.system { s.system.clone() } else { format!("{}/{}", s.system, s.site) }, s.good, s.bad);
        }
    }
    for (i, t) in st.sources.iter().enumerate() {
        if let Some(e) = t.error_ppm {
            println!("  source {}: frequency error {e:+.2} ppm, corrected by {:+.2} ppm", i + 1, t.applied_ppm);
        }
    }
    if cfg.find_signals {
        let found = session.shared().found.lock().unwrap().items();
        println!("  {} signal(s) found", found.len());
        for x in &found {
            let r = &x.reading;
            println!("    {:.5} MHz  {}  {:.0} dB, {:.0} Hz wide  {}  heard {}", r.freq_hz / 1e6, r.kind.label(), r.snr_db, r.width_hz, r.code().unwrap_or_default(), x.heard);
        }
    }
    // --summary FILE: the sites' counts as JSON (tool submission's check).
    if let Some(p) = a.get("summary") {
        let summary = corpus::ReplaySummary { air_s, sites: corpus::SiteFrames::of(&st), live_window: window };
        fs::write(p, serde_json::to_string_pretty(&summary).unwrap_or_default()).unwrap_or_else(|e| die(&format!("{p}: {e}")));
    }
}

/// The config `replay`'s flags describe, over `sources`, and its systems' names
/// (`--talkgroups`, every system's).
fn replay_config(a: &Args, sources: Vec<config::Source>) -> (config::Config, trunk_app::config::NameLists) {
    use trunk_app::config::{Channel, Conventional, NxdnRate, NxdnType, Site, SmartnetMode, System, SystemKind};
    let hz_list = |k: &str| -> Vec<f64> { a.get(k).unwrap_or("").split(',').filter_map(|s| s.trim().parse().ok()).collect() };
    let mut cfg = config::Config { sources, ..Default::default() };
    // Every system goes by the same rules: these flags, else Trunk Recorder's defaults.
    let r = &mut cfg.recording;
    r.call_timeout_s = a.num("timeout", 3.0);
    r.record_unknown = !a.flag("no-unknown");
    r.record_encrypted = a.flag("record-encrypted");
    r.max_call_s = a.num("max-call", 0.0);
    r.conversation_mode = !a.flag("transmissions");
    r.keep_silent_calls = a.flag("keep-silent");
    r.min_call_s = a.num("min-call", 0.0);
    r.min_transmission_s = a.num("min-transmission", 0.0);
    r.preroll_s = a.num("preroll", 1.0);
    r.max_recorders = a.num("recorders", 32.0) as usize;
    // (Replay's own: what the regression runs and the CPU gate measure.)
    (r.vocoder, r.ambe_vocoder) = (config::Vocoder::Enhanced, config::Vocoder::Enhanced);
    let lcns = || lcn_table(a).into_iter().map(|(l, hz)| (l.to_string(), hz as f64)).collect();
    // Trunked systems: --cc (one, named --short-name) and/or --system (repeatable; sites of one system share its name).
    let ccs = hz_list("cc");
    if !ccs.is_empty() {
        let mut sys = System { short_name: a.get("short-name").unwrap_or("replay").into(), sites: Vec::new(), ..Default::default() };
        let mut site = Site { name: String::new(), control_channels_hz: ccs, ..Default::default() };
        // --dmr-trunk: the --cc frequencies are a DMR site's; --dmr-channels
        // more voice frequencies to watch; --lcn 101=452275000,… its channel table.
        // --nxdn-trunk [typeC|typeD]: an NXDN site's (--nxdn-rate 48|96,
        // --nxdn-channels, --lcn for its channel numbers, --ran).
        // --tetra: a TETRA site's.
        // --smartnet <band plan>: a SmartNet site's (--bp-base, --bp-spacing, --bp-offset, --bp-high).
        if a.flag("dmr-trunk") {
            sys.kind = SystemKind::Dmr;
            site.dmr_channels_hz = hz_list("dmr-channels");
            site.lcn_table_hz = lcns();
            site.color_code = a.get("color-code").and_then(|v| v.parse().ok());
        } else if let Some(kind) = a.get("nxdn-trunk") {
            sys.kind = SystemKind::Nxdn;
            sys.nxdn_type = if kind.eq_ignore_ascii_case("typeD") || kind.eq_ignore_ascii_case("d") { NxdnType::TypeD } else { NxdnType::TypeC };
            site.nxdn_rate = serde_json::from_value::<NxdnRate>(serde_json::json!(a.get("nxdn-rate").unwrap_or("48"))).unwrap_or_else(|_| die("--nxdn-rate 48|96"));
            site.lcn_table_hz = lcns();
            site.nxdn_channels_hz = hz_list("nxdn-channels");
            site.ran = a.get("ran").and_then(|v| v.parse().ok());
        } else if a.flag("tetra") {
            sys.kind = SystemKind::Tetra;
        } else if let Some(plan) = a.get("smartnet") {
            sys.kind = SystemKind::Smartnet;
            sys.default_mode = if a.flag("analog-default") { SmartnetMode::Analog } else { Default::default() };
            site.bandplan = if plan == "1" { "800_standard" } else { plan }.into();
            site.bandplan_base_hz = a.num("bp-base", 0.0);
            site.bandplan_spacing_hz = a.num("bp-spacing", 0.0);
            site.bandplan_offset = a.num("bp-offset", 0.0) as u16;
            site.bandplan_high_hz = a.num("bp-high", 0.0);
            // (Checked here: a bad one would make it P25.)
            tool::smartnet_bandplan(a, &site.bandplan);
        }
        sys.sites.push(site);
        cfg.systems.push(sys);
    }
    for spec in a.all("system") {
        let (name, site) = parse_system(spec).unwrap_or_else(|e| die(&format!("--system {spec}: {e}")));
        match cfg.systems.iter_mut().find(|s| s.short_name == name) {
            Some(s) => s.sites.push(site),
            None => cfg.systems.push(System { short_name: name, sites: vec![site], ..Default::default() }),
        }
    }
    // The conventional channels: one system of their own, "conv".
    let mode_channels = |k: &str, mode: ConvMode| hz_list(k).into_iter().map(move |freq_hz| Channel::new(freq_hz, mode));
    let mut channels: Vec<Channel> = mode_channels("fm", ConvMode::Fm)
        .chain(mode_channels("am", ConvMode::Am))
        .chain(mode_channels("p25", ConvMode::P25))
        .chain(mode_channels("dmr", ConvMode::Dmr))
        .chain(mode_channels("nxdn48", ConvMode::Nxdn(trunk_core::nxdn::Rate::N48)))
        .chain(mode_channels("nxdn96", ConvMode::Nxdn(trunk_core::nxdn::Rate::N96)))
        .collect();
    if let Some(p) = a.get("channels") {
        let text = fs::read_to_string(p).unwrap_or_else(|e| die(&format!("{p}: {e}")));
        let parsed = trunk_app::channels::parse(&text).unwrap_or_else(|e| die(&format!("{p}: {e}")));
        for n in &parsed.notes {
            eprintln!("{p}: {n}");
        }
        channels.extend(parsed.channels);
    }
    if !channels.is_empty() {
        cfg.conventional.push(Conventional { short_name: "conv".into(), squelch_db: a.num("squelch", ConvConfig::default().squelch_db), channels, ..Default::default() });
    }
    cfg.assign_system_ids();
    let rows = a.get("talkgroups").map(|p| trunk_core::trunk::parse_rows(&fs::read_to_string(p).unwrap_or_else(|e| die(&format!("{p}: {e}"))))).unwrap_or_default();
    let names = if rows.is_empty() { Default::default() } else { trunk_app::config::talkgroup_lists(cfg.system_ids().map(|(id, _)| (id, rows.clone())).collect::<Vec<_>>()) };
    (cfg, names)
}

/// `--system name[/site]:Hz[,Hz…][:nac=443,sysid=445,wacn=bee00,rfss=1,site=3]` —
/// NAC / SysID / WACN in hex; only a control channel with that identity is
/// followed. `dcfd/south`: site south of system dcfd.
fn parse_system(spec: &str) -> Result<(String, trunk_app::config::Site), String> {
    let mut parts = spec.splitn(3, ':');
    let head = parts.next().unwrap_or("");
    let (name, site) = head.split_once('/').unwrap_or((head, ""));
    let (name, site) = (name.trim(), site.trim());
    if name.is_empty() {
        return Err("no short name".into());
    }
    let ccs: Vec<f64> = parts.next().unwrap_or("").split(',').map(|v| v.trim().parse::<f64>().map_err(|_| format!("bad frequency \"{v}\""))).collect::<Result<_, _>>()?;
    let mut expect = trunk_recorder_plugin::SiteIdentity::default();
    for kv in parts.next().unwrap_or("").split(',').filter(|s| !s.is_empty()) {
        let (k, v) = kv.split_once('=').ok_or_else(|| format!("\"{kv}\": want key=value"))?;
        let h = || u32::from_str_radix(v.trim(), 16).map_err(|_| format!("bad {k} \"{v}\""));
        let d = || v.trim().parse::<u32>().map_err(|_| format!("bad {k} \"{v}\""));
        match k.trim() {
            "nac" => expect.nac = Some(h()? as u16),
            "sysid" => expect.sys_id = Some(h()?),
            "wacn" => expect.wacn = Some(h()?),
            "rfss" => expect.rfss = Some(d()?),
            "site" => expect.site = Some(d()?),
            other => return Err(format!("unknown key {other} (nac, sysid, wacn, rfss, site)")),
        }
    }
    Ok((name.into(), trunk_app::config::Site { name: site.into(), control_channels_hz: ccs, expect, ..Default::default() }))
}

/// "[name] " ("[name/site] ") for a line about `system` (its site `site`)
/// when there are several sites (a conventional one: any); else "".
fn sys_tag(engine: &Engine, system: u16, site: Option<u16>) -> String {
    let systems = engine.systems();
    let sites: Vec<_> = trunk_core::trunk::sites(&systems).collect();
    match site.and_then(|s| sites.get(s as usize)) {
        Some(&(n, s)) if sites.len() > 1 => format!("[{}] ", systems[n as usize].site_key(s)),
        None if site.is_none() && !sites.is_empty() => systems.get(system as usize).map_or(String::new(), |s| format!("[{}] ", s.short_name)),
        _ => String::new(),
    }
}

/// [`sys_tag`] for site `site`.
fn site_tag(engine: &Engine, site: u16) -> String {
    let system = trunk_core::trunk::sites(&engine.systems()).nth(site as usize).map_or(0, |(n, _)| n);
    sys_tag(engine, system, Some(site))
}

/// `replay --tapes`: each channel's tape, a folder of its own.
fn write_tapes(session: &Session, status: &trunk_core::trunk::Status, bandplans: &[String], dir: &std::path::Path, capture: Option<&iq_capture::Opened>) -> Result<(), String> {
    let voice = session.take_voice_tapes();
    for (i, t) in voice.iter().enumerate() {
        tape_file::write_voice(&dir.join(format!("voice-{i:03}-{}", t.freq_hz as u64)), t, serde_json::json!({ "trp:purpose": "healthy" }))?;
    }
    // (A control tape's decoder is built from its capture's systems.)
    let config = capture.and_then(|c| c.config_json.as_ref());
    let control = if config.is_some() { session.control_tapes() } else { Vec::new() };
    for (i, t) in control.iter().enumerate() {
        let freq = status.sites.get(t.site as usize).and_then(|s| s.control_channel_hz).unwrap_or(0) as f64;
        let plan = bandplans.get(t.site as usize).map_or("", String::as_str);
        tape_file::write_control(&dir.join(format!("control-{i:02}-{}", freq as u64)), t, freq, config.unwrap(), plan, serde_json::json!({ "trp:purpose": "healthy" }))?;
    }
    println!("{} voice and {} control channel tapes in {}", voice.len(), control.len(), dir.display());
    Ok(())
}

/// "[name] " for a line about system `system` when there are several trunked
/// ones (a conventional one: any); else "".
fn system_tag(engine: &Engine, system: u16) -> String {
    let systems = engine.systems();
    let trunked = systems.iter().filter(|s| !s.is_conventional()).count();
    match systems.get(system as usize) {
        Some(s) if trunked > if s.is_conventional() { 0 } else { 1 } => format!("[{}] ", s.short_name),
        _ => String::new(),
    }
}

/// What `replay` says of one of the engine's events, as the session handles it.
fn print_event(ev: &Event, engine: &Engine, quiet: bool, messages: bool) {
    match ev {
        Event::ControlChannel { site, freq_hz } if !quiet => println!("{}control channel {:.4} MHz", site_tag(engine, *site), *freq_hz as f64 / 1e6),
        Event::Note { system, site, text, .. } => eprintln!("{}{text}", sys_tag(engine, *system, *site)),
        Event::Message { site, msg } if messages => println!("{:7.2}s  {}{} {}", msg.time_s, site_tag(engine, *site), msg.kind.as_str(), msg.meta),
        Event::CopyStart(c) if !quiet => println!(
            "{:7.2}s  {}CALL {} start TG {} {:.4} MHz{}{}{} → {}",
            c.start_s,
            sys_tag(engine, c.system, c.site),
            c.id,
            c.talkgroup,
            c.freq_hz as f64 / 1e6,
            match c.voice {
                Voice::Am => " AM",
                Voice::Fm => " FM",
                _ => "",
            },
            if let Voice::P25Tdma { slot } = c.voice { format!(" slot {slot}") } else { String::new() },
            if c.patched_talkgroups.is_empty() { String::new() } else { format!(" patched {:?}", c.patched_talkgroups) },
            if c.recording { "recording".into() } else { format!("monitoring ({})", c.reason.map_or("", |r| r.key())) }
        ),
        Event::UnitAlias { system, unit, alias, talkgroup } if !quiet => println!("{}ALIAS unit {unit} = \"{alias}\" (TG {talkgroup})", system_tag(engine, *system)),
        Event::CopyEnd(c) if !quiet => {
            let srcs: Vec<String> = c.sources.iter().map(|s| s.src.to_string()).collect();
            println!("{:7.2}s  {}CALL {} end   TG {} srcs [{}]{}", c.last_update_s.max(c.last_audio_s), sys_tag(engine, c.system, c.site), c.id, c.talkgroup, srcs.join(","), if c.decrypted { " ENC DEC" } else if c.encrypted { " ENC" } else { "" });
        }
        Event::Duplicate { call, kept } if !quiet => {
            println!("         {}CALL {} TG {} not saved: a copy of {}CALL {}", sys_tag(engine, call.system, call.site), call.id, call.talkgroup, sys_tag(engine, kept.system, kept.site), kept.id)
        }
        _ => {}
    }
}

/// The calls among `out` (the rest let go), written to `out_dir` as the
/// recorder names them (several systems: each in `<out>/<shortName>/`). How many.
fn write_calls(out: &mut Vec<Output>, session: &mut Session, out_dir: &str, multi: bool, quiet: bool, taps: &taps::TapFiles) -> usize {
    let mut written = 0;
    let dir_of = |short_name: &str| {
        let dir = if multi { Path::new(out_dir).join(short_name) } else { Path::new(out_dir).to_path_buf() };
        let _ = fs::create_dir_all(&dir);
        dir
    };
    for o in out.drain(..) {
        // A signal tap's stream (--taps), once it has ended: beside the calls, as the recorder names it.
        if let Output::Tap { chunk, save: Some(rel) } = o {
            let dir = dir_of(&chunk.short_name);
            if let Some((rel, file)) = taps.gather(rel, chunk) {
                let name = rel.rsplit('/').next().unwrap_or(&rel).to_string();
                for (ext, bytes) in file.files() {
                    let _ = fs::write(dir.join(format!("{name}.{ext}")), bytes);
                }
                if !quiet {
                    println!("         wrote {name}");
                }
            }
            continue;
        }
        let Output::File { rel, call, wav, record, .. } = o else { continue };
        let dir = dir_of(session.config().short_name_of(call.system).unwrap_or("conv"));
        // (Written: saved, as the recorder counts it.)
        session.saved(&call, record.call_num, &rel, wav.len() as u64);
        // (Its name as the recorder gives it, without the date folders. Appended, not
        // with_extension: a TDMA base name ends in ".<slot>".)
        let name = rel.rsplit('/').next().unwrap_or(&rel).to_string();
        let base = dir.join(&name).display().to_string();
        let _ = fs::write(format!("{base}.wav"), &wav);
        let _ = fs::write(format!("{base}.json"), record.to_json());
        if !quiet {
            println!("         wrote {name}.wav  ({:.1} s audio)", (wav.len().saturating_sub(44) / 2) as f64 / 8000.0);
        }
        written += 1;
    }
    written
}

fn capture(a: &Args) {
    use std::io::Write;
    use std::sync::{atomic::AtomicBool, mpsc, Arc};
    let out = a.positional.first().unwrap_or_else(|| die("capture <out.cu8> --freq Hz …"));
    let cfg = radio::rtl::RtlConfig {
        takes: trunk_app::config::Takes::named(&trunk_app::config::SourceInfo::RTLSDR, a.get("serial").unwrap_or(""), a.get("index").and_then(|n| n.parse().ok())),
        server: a.get("address").map(|a| trunk_app::config::endpoint(a, trunk_app::config::RTL_TCP_PORT)),
        bias_tee: a.flag("bias-tee"),
        center_hz: a.num("freq", 0.0) as u64,
        rate_hz: a.num("rate", 2_400_000.0) as u32,
        gain_db: a.get("gain").and_then(|g| g.parse().ok()),
        ppm: a.num("ppm", 0.0),
        buf_len: a.num("buflen", 0.0) as u32,
        buffers: a.num("buffers", 0.0) as u32,
    };
    let want = (a.num("seconds", 10.0) * cfg.rate_hz as f64) as u64 * 2;
    let (tx, rx) = mpsc::sync_channel(64);
    let stop = Arc::new(AtomicBool::new(false));
    let s2 = stop.clone();
    let c2 = cfg.clone();
    let net = cfg.server.is_some();
    let th = std::thread::spawn(move || sdr::run_with(0, Default::default(), net, c2, None, tx, s2, None));
    let mut f = std::io::BufWriter::new(fs::File::create(out).unwrap_or_else(|e| die(&format!("{out}: {e}"))));
    let (mut got, mut dropped) = (0u64, 0u64);
    let t0 = Instant::now();
    while got < want {
        match rx.recv() {
            Ok(sdr::SourceMsg::Samples { block: sdr::Block::U8(bytes), dropped: d, .. }) => {
                let n = (bytes.len() as u64).min(want - got) as usize;
                let _ = f.write_all(&bytes[..n]);
                got += n as u64;
                dropped += d;
            }
            Ok(sdr::SourceMsg::Error { error, .. }) => eprintln!("{error}"),
            Ok(sdr::SourceMsg::Samples { .. } | sdr::SourceMsg::Tuned { .. } | sdr::SourceMsg::Gain { .. } | sdr::SourceMsg::Opened { .. } | sdr::SourceMsg::Released { .. } | sdr::SourceMsg::Reopened) => {}
            Ok(sdr::SourceMsg::End { .. }) | Err(_) => break,
        }
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    drop(rx);
    let _ = th.join();
    let secs = t0.elapsed().as_secs_f64();
    eprintln!("{} samples in {secs:.2} s ({:.3} of real time), {dropped} dropped", got / 2, (got / 2) as f64 / cfg.rate_hz as f64 / secs);
}

/// A startup failure of the app. Started from Finder / Explorer / a desktop
/// launcher there is no terminal to print to, so also show a dialog.
fn fatal(msg: &str) -> ! {
    use std::io::IsTerminal;
    // (A new version on trial goes back to the one before it instead.)
    update::gone_wrong(msg);
    let text = format!("Trunk Recorder Pro couldn't start.\n\n{msg}");
    if desktop::tray() {
        // (Its console is there, but nobody sees it.)
        desktop::alert(&text);
    } else if !cfg!(test) && !std::io::stderr().is_terminal() {
        // (Not from a test's recorder: nobody's there to answer it.)
        if cfg!(target_os = "macos") {
            let script = format!("display alert \"Trunk Recorder Pro\" message {:?} as critical", text);
            let _ = std::process::Command::new("osascript").args(["-e", &script]).status();
        } else if cfg!(target_os = "linux") {
            let _ = std::process::Command::new("notify-send").args(["-u", "critical", "Trunk Recorder Pro", &text]).status();
        }
    }
    die(msg)
}

fn serve(a: &Args) {
    if let Err(why) = trunk_core::panics::caught(|| recorder(a)) {
        // (The hook said it. A new version on trial goes back; else it ends as a panic does.)
        update::gone_wrong(&why);
        std::process::exit(101);
    }
}

/// The recorder, from its start to its end.
fn recorder(a: &Args) {
    use std::sync::{Arc, Mutex};
    // (Asked now: this moment is when it started, not the first connection's.)
    platform::started_at();
    if a.flag("tray") {
        desktop::ask_tray();
    }
    let config_path = paths::config_path(a.get("config"));
    paths::init(&config_path);
    // (Before anything is read that a version may have changed: an update that failed puts it back first.)
    let began = update::begin(a);
    let mut cfg = config::Config::load(&config_path).unwrap_or_else(|e| fatal(&e));
    let level = a.get("log-level").map(|l| trunk_app::log::Level::parse(l).unwrap_or_else(|| fatal(&format!("--log-level {l}: trace, debug, info, warning, error or fatal"))));
    let (hub, _) = tokio::sync::broadcast::channel(4096);
    logging::init(&cfg.log, config_path.parent().unwrap_or(Path::new(".")), level, hub.clone());
    // (Asked for and not possible: not served over plain HTTP instead.)
    let tls = cfg.server.tls.as_ref().map(|t| tls::Tls::new(t, &config_path).unwrap_or_else(|e| fatal(&format!("{}: HTTPS (server.tls): {e}", config_path.display()))));
    // The call store, and the config as it comes in like any other ([`server::accept`]: new systems
    // numbered above every one the store keeps anything for, and what's wrong with it said). Its
    // numbers are held to their ranges first, as accept holds them (which then finds nothing more
    // to say): the store opens with its commit interval.
    server::hold_to_limits(&mut cfg, &config_path);
    // (Read once: what the store and the dashboard's history go by until the next start, Ctx::opened_storage.)
    let opened_storage = cfg.storage.clone();
    let db = db::Db::from_settings_within(std::time::Duration::from_secs(if began.waits { 20 } else { 0 }), &opened_storage, &paths::data_dir());
    for why in server::accept(&mut cfg, None, &config_path, db.first_free_system_id()) {
        log::warn!("{}: {why}", config_path.display());
    }
    // An older config, upgraded: saved so (the old one kept beside it), and told.
    if !cfg.notes.is_empty() {
        match trunk_app::migrate::save(&cfg, &config_path) {
            Ok(old) => log::info!("{} updated (the old one is {})", config_path.display(), old.display()),
            Err(e) => log::warn!("{}: couldn't save the updated config ({e})", config_path.display()),
        }
        for n in &cfg.notes {
            log::info!("{n}");
        }
    } else if cfg.numbered {
        // (Systems given their ids: kept from here on, so what's stored by them stays theirs.)
        match cfg.save(&config_path) {
            Ok(()) => log::info!("{}: systems numbered", config_path.display()),
            Err(e) => log::warn!("{}: couldn't save the systems' ids ({e})", config_path.display()),
        }
    }
    // (For this run only: the config, saved from the interface, keeps its own.)
    let port = match a.get("port") {
        Some(p) => p.parse::<u16>().unwrap_or_else(|_| fatal(&format!("--port {p}: a port number, 1–65535"))),
        None => cfg.server.port,
    };
    let bind = a.get("bind").unwrap_or(&cfg.server.bind);
    let addr = bind_addr(bind, port).unwrap_or_else(|e| fatal(&format!("bind address: {e}")));
    // (localhost for the loopback address too: browsers allow passkeys there, on no IP address.)
    let host = cfg.server.url_host(&addr.ip().to_string());
    let url = format!("{}://{host}:{}", cfg.server.scheme(), addr.port());
    // (The one it takes over from lets go of the port in a moment.)
    let until = std::time::Instant::now() + std::time::Duration::from_secs(if began.waits { 60 } else { 0 });
    let bound = loop {
        match std::net::TcpListener::bind(addr) {
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse && std::time::Instant::now() < until => std::thread::sleep(std::time::Duration::from_millis(100)),
            bound => break bound,
        }
    };
    let listener = match bound {
        Ok(l) => l,
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            // Launched twice (a double-click on an app that is already
            // running): show the running one.
            if !update::trying() && update::answering(std::net::SocketAddr::new(std::net::Ipv4Addr::LOCALHOST.into(), addr.port())).is_some() {
                log::info!("Trunk Recorder Pro is already running — {url}");
                if !a.flag("no-open") {
                    open_browser(&url);
                }
                return;
            }
            fatal(&format!("Port {} is in use by another program. Start with --port <another port>.", addr.port()));
        }
        Err(e) => fatal(&format!("web server on {addr}: {e}")),
    };
    // A folder served as an interface for this run (an author's test bench), on a port of its own.
    let dev = a.get("ui").map(|d| {
        let d = std::fs::canonicalize(d).unwrap_or_else(|e| fatal(&format!("--ui {d}: {e}")));
        if !d.join("index.html").is_file() {
            fatal(&format!("--ui {}: no index.html there", d.display()));
        }
        let id = match interfaces::Manifest::read(&d) {
            Ok(Some(m)) => m.id,
            Ok(None) => interfaces::slug(&d.file_name().unwrap_or_default().to_string_lossy()),
            Err(e) => fatal(&format!("--ui {}: {e}", d.display())),
        };
        let mut s = cfg.server.clone();
        s.port = port;
        s.interfaces.remove(&id);
        interfaces::Dev { id, folder: d, port: s.free_port(&[]) }
    });
    let ui_url = dev.as_ref().map(|d| format!("{}://{host}:{}/", cfg.server.scheme(), d.port));
    // The dashboard's measurements: the radio registry (from earlier runs) and a week of history.
    let shared = trunk_app::stats::Shared::new();
    // (The systems first: everything kept is kept by their ids.)
    db.set_systems(&cfg);
    // (Systems gone from the config that nothing is kept of: no longer listed in Setup → Data.)
    if !db.is_disabled() {
        match db.forget_removed() {
            Ok(gone) if !gone.is_empty() => log::info!("Call store: forgot {} removed system(s) with nothing kept", gone.len()),
            Ok(_) => {}
            Err(e) => log::warn!("Call store: forgetting removed systems: {e}"),
        }
    }
    kept::load_registry(&db, &shared);
    kept::load_lists(&db, &shared);
    let series = Arc::new(Mutex::new(trunk_app::stats::History::new(statstore::memory_minutes(&db))));
    let store = statstore::Store::start(series.clone(), db.clone(), opened_storage.stats_days, opened_storage.low_write);
    // (Each control channel's usual rate starts from it.)
    let _ = shared.history.set(series.clone());
    {
        // (A change people made that couldn't be saved is told to them.)
        let hub = hub.clone();
        db.on_failure(move |why| runtime::publish(&hub, trunk_app::protocol::ToClient::save_error(why)));
    }
    // TEMPORARY (trunk_app::migrate::files_into_store): talkgroup files and
    // unit names an older version kept beside or in the config, into the
    // store. Delete this block with it.
    if !db.is_disabled() {
        fn import<R: runtime::NameList + PartialEq>(db: &db::Db, path: &std::path::Path, cfg: &config::Config, files: &trunk_app::migrate::OldFiles<R>) {
            let stored = |name: &str| cfg.id_of(name).is_some_and(|id| R::stored(db, id).is_ok_and(|rows| !rows.is_empty()));
            let mut keep = |name: &str, rows: Vec<R>| {
                let id = cfg.id_of(name).ok_or_else(|| format!("no system is named {name}"))?;
                R::keep(db, id, rows.clone());
                db.flush()?;
                // (Renamed only once it reads back as it went in.)
                if R::stored(db, id)? == rows { Ok(()) } else { Err("not read back as written".into()) }
            };
            for n in trunk_app::migrate::files_into_store(path, cfg, files, &stored, &mut keep) {
                log::info!("{n}");
            }
        }
        import(&db, &config_path, &cfg, &trunk_app::migrate::TALKGROUP_FILES);
        import(&db, &config_path, &cfg, &trunk_app::migrate::UNIT_NAME_FILES);
    }
    let names = kept::load_names(&db, &cfg);
    runtime::load_names(&shared, &cfg, &names, &db);
    let radioreference = radioreference::Updates::load(&db, &cfg);
    let ctx = Arc::new(runtime::Ctx {
        config_path: config_path.clone(),
        config: Mutex::new(cfg),
        config_version: std::sync::atomic::AtomicU64::new(1),
        names: Mutex::new(names),
        hub: hub.clone(),
        lifecycle: Mutex::new(runtime::Lifecycle::default()),
        phase: Mutex::new(runtime::PhaseInfo::default()),
        run: Mutex::new(None),
        recent: Mutex::new(std::collections::VecDeque::new()),
        dropped: Mutex::new(std::collections::VecDeque::new()),
        db,
        opened_storage,
        quit: tokio::sync::Notify::new(),
        leaving: Default::default(),
        updater: Default::default(),
        interfaces_due: tokio::sync::Notify::new(),
        survey_last: Mutex::new(None),
        tune: Default::default(),
        products: Default::default(),
        plugins: plugins::manage::Plugins::new(hub.clone(), shared.clone()),
        bind: addr.ip(),
        bind_flag: a.get("bind").is_some(),
        reach_names: Default::default(),
        interfaces: interfaces::Interfaces::new(dev, addr.port()),
        shared,
        series,
        store,
        topics: Mutex::new(Default::default()),
        opus: Default::default(),
        engine: Mutex::new(None),
        host_last: Mutex::new(None),
        problems: Default::default(),
        calls_now: Default::default(),
        reach_last: Mutex::new(None),
        spool: Mutex::new(None),
        folders: Default::default(),
        taps: Default::default(),
        clock: Default::default(),
        unlocked: Default::default(),
        iq: Default::default(),
        sessions: access::Sessions::load(&paths::data_dir()),
        passkeys: Default::default(),
        cloudflare: Default::default(),
        tls: tls.map(std::sync::OnceLock::from).unwrap_or_default(),
        advertiser: Default::default(),
        radioreference,
        radios_asked: Default::default(),
        tetra_codec: paths::tetra_codec(a),
    });
    ctx.plugins.archive.writes_to(ctx.folders.recordings.clone());
    iq_send::resume(&ctx, &iq_capture::root(&ctx.config.lock().unwrap()));
    // What each call kept once its plugins are done, for the history list.
    let weak = Arc::downgrade(&ctx);
    ctx.plugins.archive.on_settle(Box::new(move |rel, audio, json| {
        if let Some(ctx) = weak.upgrade() {
            runtime::call_files(&ctx, rel, audio, json);
        }
    }));
    // Calls held back from plugins by the run before (the archive is told of them, so after on_settle).
    let cfg = ctx.config.lock().unwrap().clone();
    ctx.plugins.open_hold(&cfg);
    // (The live list comes from the store; with it off, from a walk of the capture folder.)
    if !ctx.db.indexes_calls() {
        runtime::load_recent(ctx.clone());
    }
    db::backfill::start(ctx.clone());
    {
        let c = ctx.config.lock().unwrap();
        let l = &c.log;
        log::info!("Trunk Recorder Pro {} — open {url}", update::version());
        log::info!("Using Config file: {}", config_path.display());
        log::info!("DSP code: {}", trunk_core::dsp::simd::describe());
        log::info!("Capture Directory: {}", c.recording.capture_dir);
        // (Checked here, so why it can't take calls is said next to where it is; the monitor checks it again as it runs.)
        ctx.folders.recordings.set_path(Path::new(&c.recording.capture_dir));
        let _ = ctx.folders.recordings.check();
        log::info!("Call store: {}", ctx.db.describe().unwrap_or_else(|| "off (the call files and recent calls only)".into()));
        let dir = if l.dir.is_empty() { config_path.parent().unwrap_or(Path::new(".")).join("logs") } else { config_path.parent().unwrap_or(Path::new(".")).join(&l.dir) };
        log::info!("Log Level: {} · Log to File: {}{} · System log: {}", level.unwrap_or(l.level).name(), l.file, if l.file { format!(" ({})", dir.display()) } else { String::new() }, l.syslog);
    }
    monitor::start(ctx.clone());
    // (After an update, as the run before it was: neither --start nor autoStart is needed to go on, nor starts what was stopped.)
    let auto = began.resume.unwrap_or_else(|| a.flag("start") || ctx.config.lock().unwrap().server.auto_start);
    if auto {
        if let Err(e) = ctx.begin_recording() {
            update::gone_wrong(&format!("it didn't record: {e}"));
            log::error!("Not started: {e}");
        }
    }
    update::running(&ctx, &began, addr);
    if let Some(u) = &ui_url {
        log::info!("--ui: your interface is at {u}");
    }
    let shown = ui_url.unwrap_or(url);
    // (After an update, the page that was open comes back by itself.)
    if !a.flag("no-open") && began.resume.is_none() {
        open_browser(&shown);
    }
    ctx.announce();
    // SoapyRemote servers announced on the local network: their radios, in Setup's list as they're found.
    let sources = { let weak = Arc::downgrade(&ctx); move || weak.upgrade().map(|c| c.config.lock().unwrap().sources.clone()).unwrap_or_default() };
    let (hub, also) = (ctx.hub.clone(), sources.clone());
    radio::soapyremote::watch(sources, move || runtime::publish(&hub, radio::radios(false, &also(), false)));
    // (Beside its icon: the Mac app's in the menu bar or Dock, Windows' by the clock.)
    desktop::run(&ctx.clone(), shown, move || {
        let rt = tokio::runtime::Runtime::new().unwrap_or_else(|e| fatal(&e.to_string()));
        if let Err(e) = rt.block_on(server::serve(ctx.clone(), listener)) {
            fatal(&format!("web server on {addr}: {e}"));
        }
        if ctx.leaving.get() == Some(&trunk_app::protocol::Closing::Update) {
            // (What it still does by itself, saving a config from RadioReference say, ends here: another version is about to run beside this one.)
            rt.shutdown_timeout(std::time::Duration::from_secs(10));
        }
        ctx.advertiser.stop();
        mdns::shutdown();
        spotlight::quit();
        ctx.db.checkpoint();
        if let Err(e) = ctx.db.flush() {
            log::warn!("Call store: {e}");
        }
        log::info!("Cleaning up & Exiting...");
        // (The last thing: after an update, the new version starts here.)
        update::end(&ctx);
    });
}

/// The address to listen on: `bind` (`--bind`, else `server.bind`; [`Server::bind_ip`]) at `port`.
fn bind_addr(bind: &str, port: u16) -> Result<std::net::SocketAddr, String> {
    trunk_app::config::Server::bind_ip(bind).map(|ip| std::net::SocketAddr::new(ip, port)).ok_or_else(|| format!("{bind:?} isn't an IP address (127.0.0.1, 0.0.0.0, ::)"))
}

fn open_browser(url: &str) {
    let r = if cfg!(target_os = "macos") {
        std::process::Command::new("open").arg(url).spawn()
    } else if cfg!(windows) {
        std::process::Command::new("cmd").args(["/C", "start", "", url]).spawn()
    } else {
        std::process::Command::new("xdg-open").arg(url).spawn()
    };
    let _ = r;
}

/// `--lcn 101=452275000,102=…`: a channel table.
fn lcn_table(a: &Args) -> std::collections::BTreeMap<u32, u64> {
    a.get("lcn")
        .unwrap_or("")
        .split(',')
        .filter_map(|e| e.split_once('=').and_then(|(l, h)| Some((l.trim().parse().ok()?, h.trim().parse::<f64>().ok()? as u64))))
        .collect()
}

#[cfg(test)]
mod bind_tests {
    use super::bind_addr;

    /// An IPv6 address with or without its brackets; IPv4 as before. Nothing else (a host name, a
    /// port written in, a link-local zone the interfaces' ports couldn't keep).
    #[test]
    fn an_ipv6_address_with_or_without_brackets() {
        for (bind, want) in [("127.0.0.1", "127.0.0.1:8080"), ("0.0.0.0", "0.0.0.0:8080"), ("::", "[::]:8080"), ("[::]", "[::]:8080"), (" :: ", "[::]:8080"), ("::1", "[::1]:8080"), ("[::1]", "[::1]:8080"), ("fd00::5", "[fd00::5]:8080")] {
            assert_eq!(bind_addr(bind, 8080).map(|a| a.to_string()), Ok(want.to_string()), "{bind}");
        }
        for bind in ["", "localhost", "0.0.0.0:80", "[127.0.0.1]", "[::1", "::1]", "[::]:80", "fe80::1%2", "[fe80::1%2]"] {
            assert!(bind_addr(bind, 8080).is_err(), "{bind}");
        }
    }
}
