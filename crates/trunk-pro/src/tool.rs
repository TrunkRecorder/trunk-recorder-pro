//! `trunk-pro tool cc|voice|frames` — one channel's decode as JSON lines, in
//! the format of research/native-bench's C++ `p25tool`, so the comparison and
//! ground-truth scripts there run against this implementation unchanged.
//! `tool p2` — a Phase 2 TDMA channel: every framed slot (dibits, burst type,
//! AMBE codewords, MAC PDU) given the scrambler seed `--nac --sysid --wacn`;
//! `--audio out.f32 --slot 0|1` vocodes that slot's voice codewords.
//!
//! Receivers: `--demod cqpsk|c4fm|auto` (auto: CQPSK + C4FM), `--diversity 1`
//! (CQPSK + CQPSK/EQ + C4FM, `--eq 9 --mu 0.02`). Decoding: `--trellis
//! greedy|viterbi`, `--soft none|amp`, `--softfec 0|1`, `--flywheel 0|1`,
//! `--nidrecover 0|1`, `--detect 0|1` (`--demod auto`: settle on the kind of receiver the channel needs). Output: `--audio out.f32` (voice), `--iq out.cf32`.
//!
//! `tool smartnet <capture> --center Hz --rate Hz --cc Hz [--bandplan 400_custom
//! --bp-base Hz --bp-spacing Hz --bp-offset N --bp-high Hz] [--osw]` — a
//! SmartNet control channel: its messages (and with `--osw` every OSW) as
//! JSON lines, then OSW counts and the measured carrier offset.
//!
//! `tool revoice <frames.sdr | frames.jsonl | speech.chd> <out.wav> [--profile
//! standard|radio|enhanced|mbelib] [--quiet-db 12] [--seed 1] [--hard-fec]
//! [--f32 | --s16] [--tetra-codec path]` —
//! vocode a transmission's saved frames (the `voice.frames` signal tap, or
//! `tool tetra --speech`'s) again, e.g. with another vocoder profile;
//! `--hard-fec` uses TIA's repeat rule. Instead of a WAV, `--f32` writes the
//! audio as a recording has it before its loudness is set and it's rounded to
//! 16 bits (raw 32-bit floats), `--s16` raw 16-bit samples at the vocoder's own scale. TETRA's frames need its codec's
//! tables (`--tetra-codec`, else the recorder's `tetra-codec` folder).
//!
//! `tool sdr <frames.sdr> [--frames]` — an `.sdr` file's call as MimoSDR
//! projects it (its sidecar JSON), or its frames as JSON lines (what the
//! vocoder shootout's decoders read).

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{BufWriter, Write};
use std::time::Instant;

use trunk_core::dsp::Channelizer;
use trunk_core::mbe::{self, FRAME_SAMPLES};
use trunk_core::p25::diversity::{best_es, best_frame, best_imbe, best_lc, best_pdu, best_tsbks, Bank, BankConfig, Group};
use trunk_core::p25::frame::{duid_name, FramerOptions, HDU, LDU1, LDU2, PDU, TDULC, TSDU};
use trunk_core::p25::mbt::Pdu;
use trunk_core::p25::tsbk::{decode_tsdu, tsbk_opcode, Trellis};
use trunk_core::trunk::frames::{Codec, VoiceFrame};
use trunk_core::p25::voice::{decode_hdu, decode_ldu1_lc, decode_ldu2_es, decode_tdulc, imbe_params_to_bits, ldu_imbe, EncryptionSync, ImbeParams};
use trunk_core::p25::lc::LinkControl;

use crate::toolkit::{hex, AudioOut, Capture};
use crate::{die, Args};

/// Every tool, by name.
const TOOLS: &[(&str, fn(&Args))] = &[
    ("cc", |a| run_p25(a, "cc")),
    ("voice", |a| run_p25(a, "voice")),
    ("frames", |a| run_p25(a, "frames")),
    ("p2", run_p2),
    ("smartnet", run_smartnet),
    ("dmr", crate::dmrtool::run),
    ("dmrscan", crate::dmrtool::run_scan),
    ("dmrsynth", crate::dmrtool::run_synth),
    ("nxdn", crate::nxdntool::run),
    ("nxdnscan", crate::nxdntool::run_scan),
    ("nxdnsynth", crate::nxdntool::run_synth),
    ("tetra", crate::tetratool::run),
    ("tetrascan", crate::tetratool::run_scan),
    ("p25synth", crate::p25synth::run),
    ("perf", crate::perftool::run),
    ("snr", crate::snrtool::run),
    ("channel", crate::tape_file::cli),
    ("corpus", crate::corpus::run),
    ("submission", crate::submission::run),
    ("revoice", run_revoice),
    ("sdr", run_sdr),
    ("tones", run_tones),
    ("denoise", run_denoise),
];

pub fn run(a: &Args) {
    let names = || TOOLS.iter().map(|(name, _)| *name).collect::<Vec<_>>().join("|");
    let mode = a.positional.first().map(String::as_str).unwrap_or_else(|| die(&format!("tool {} … (trunk-pro --help)", names())));
    match TOOLS.iter().find(|(name, _)| *name == mode) {
        Some((_, tool)) => tool(a),
        None => die(&format!("tool {mode}: no such tool ({})", names())),
    }
}

/// `tool cc|voice|frames`: one P25 Phase 1 channel.
fn run_p25(a: &Args, mode: &str) {
    let cap = Capture::from_args(a, mode);
    let (fs, center) = (cap.fs, cap.center);
    let freq = a.num(if mode == "cc" { "cc" } else { "freq" }, 0.0);

    let demod = a.get("demod").unwrap_or("auto");
    let div = a.flag("diversity");
    let cfg = BankConfig {
        cqpsk: demod != "c4fm",
        cqpsk_eq: div && demod != "c4fm",
        c4fm: demod != "cqpsk",
        eq_taps: a.num("eq", 9.0) as usize,
        eq_mu: a.num("mu", 0.02) as f32,
        framer: FramerOptions { flywheel: a.get("flywheel") != Some("0"), nid_recover: a.get("nidrecover") != Some("0"), ..Default::default() },
        soft: a.get("soft") != Some("none"),
        detect: a.get("detect") != Some("0"),
    };
    let greedy = a.get("trellis") == Some("greedy");
    let soft_fec = a.get("softfec") != Some("0");

    let mut chz = Channelizer::new(fs, 24_000.0, 1.0);
    let rate = chz.output_rate();
    // (The engine's width: a control channel's, else a Phase 1 voice channel's.)
    let cutoff = if mode == "cc" { trunk_core::trunk::control::P25_CUTOFF_HZ } else { trunk_core::trunk::voice::VoiceKind::Fdma.width().cutoff_hz };
    let (head, _, _) = chz.add_head(freq - center, a.num("cutoff", cutoff), 0.0);
    let mut bank = Bank::new(rate, cfg);
    let mut iq_out = AudioOut::open(a, "iq");
    let mut audio_out = AudioOut::open(a, "audio");
    let mut vocoder = mbe::Decoder::new(mbe::lcg(1), a.sound());
    if !soft_fec {
        vocoder.hard_fec();
    }
    let stdout = std::io::stdout();
    let mut out = BufWriter::new(stdout.lock());

    let mut st = Stats::default();
    let mut groups = Vec::new();
    let t0 = Instant::now();
    let mut handle = |groups: &mut Vec<Group>, st: &mut Stats, out: &mut BufWriter<_>| {
        for g in groups.drain(..) {
            let f = best_frame(&g);
            *st.frames.entry(duid_name(f.nid.duid)).or_default() += 1;
            match mode {
                "cc" if f.nid.duid == TSDU => {
                    let (good, bad) = if greedy {
                        let r = decode_tsdu(f, Trellis::Greedy);
                        (r.good, r.bad)
                    } else {
                        best_tsbks(&g)
                    };
                    st.bad += bad;
                    for t in good {
                        st.good += 1;
                        let hex = hex(&t);
                        let _ = writeln!(out, "{{\"t\":{:.3},\"nac\":{},\"op\":{},\"hex\":\"{hex}\"}}", f.sample / rate, f.nid.nac, tsbk_opcode(&t));
                    }
                }
                "cc" if f.nid.duid == PDU => match best_pdu(&g) {
                    Pdu::Mbt(m) => {
                        st.good += 1;
                        let hex = format!("{}{}", hex(&m.header), hex(&m.data));
                        let _ = writeln!(out, "{{\"t\":{:.3},\"nac\":{},\"mbt\":{},\"hex\":\"{hex}\"}}", f.sample / rate, f.nid.nac, m.opcode());
                    }
                    Pdu::Other(_) => {}
                    Pdu::Lost => st.bad += 1,
                },
                "voice" => {
                    let chosen = if f.nid.duid == LDU1 || f.nid.duid == LDU2 {
                        Some(if soft_fec { best_imbe(&g) } else { ldu_imbe(f, false) })
                    } else {
                        None
                    };
                    let (lc, es) = if div { (best_lc(&g), best_es(&g)) } else { (decode_ldu1_lc(f, soft_fec), decode_ldu2_es(f, soft_fec)) };
                    let line = voice_line(f, chosen.as_ref(), lc, es, st, &mut vocoder, audio_out.as_mut());
                    let _ = writeln!(out, "{line}");
                }
                _ => {}
            }
        }
    };
    cap.channelize(&mut chz, |chz| {
        let iq = chz.output(head).unwrap();
        if let Some(w) = iq_out.as_mut() {
            w.iq(iq);
        }
        bank.push(iq, &mut groups);
        handle(&mut groups, &mut st, &mut out);
    });
    bank.flush(&mut groups);
    handle(&mut groups, &mut st, &mut out);
    let cpu = t0.elapsed().as_secs_f64();
    let _ = out.flush();

    let air = cap.air();
    let mut s = format!("{{\"mode\":\"{mode}\",\"airS\":{air:.2},\"pctCore\":{:.3},\"demod\":\"{demod}\",\"framesPerRx\":{:?},\"good\":{},\"bad\":{},\"frames\":{{", 100.0 * cpu / air, bank.frames_per_rx(), st.good, st.bad);
    let parts: Vec<String> = st.frames.iter().map(|(k, v)| format!("\"{k}\":{v}")).collect();
    s.push_str(&parts.join(","));
    s.push('}');
    if mode == "voice" {
        let _ = write!(s, ",\"codewords\":{},\"meanFecErrs\":{:.3},\"repeatWorthy\":{}", st.codewords, st.fec_errs as f64 / st.codewords.max(1) as f64, st.repeat_worthy);
        if audio_out.is_some() {
            let _ = write!(s, ",\"vocoder\":{{\"voice\":{},\"repeat\":{},\"muted\":{}}}", st.kinds[0], st.kinds[1], st.kinds[2]);
        }
    }
    s.push('}');
    eprintln!("{s}");
}

#[derive(Default)]
struct Stats {
    frames: BTreeMap<&'static str, u64>,
    good: usize,
    bad: usize,
    codewords: u64,
    fec_errs: u64,
    repeat_worthy: u64,
    kinds: [u64; 3],
}

fn lc_json(key: &str, lc: Option<LinkControl>) -> String {
    let n = |v: Option<u32>| v.map_or(-1, |x| x as i64);
    match lc {
        None => format!(",\"{key}\":null"),
        Some(lc) => format!(
            ",\"{key}\":{{\"lco\":{},\"mfid\":{},\"raw\":\"{}\",\"prot\":{},\"svc\":{},\"tgid\":{},\"target\":{},\"src\":{}}}",
            lc.lco,
            lc.mfid,
            lc.raw.iter().map(|b| format!("{b:02x}")).collect::<String>(),
            lc.protected as u8,
            lc.opts().map_or(-1, |o| o.0 as i64),
            n(lc.group()),
            n(lc.target()),
            n(lc.source())
        ),
    }
}

fn voice_line(
    f: &trunk_core::p25::Frame,
    chosen: Option<&[ImbeParams; 9]>,
    lc: Option<LinkControl>,
    es: Option<EncryptionSync>,
    st: &mut Stats,
    vocoder: &mut mbe::Decoder,
    audio: Option<&mut AudioOut>,
) -> String {
    let mut s = format!("{{\"t\":{:.3},\"duid\":{},\"nac\":{},\"complete\":{},\"nbits\":{},\"raw\":\"", f.symbol as f64 / trunk_core::dsp::c4fm::SYMBOL_RATE, f.nid.duid, f.nid.nac, f.complete as u8, f.raw.len());
    for c in f.raw.chunks(4) {
        let v = (0..4).fold(0u8, |v, j| (v << 1) | c.get(j).copied().unwrap_or(0));
        let _ = write!(s, "{v:x}");
    }
    s.push('"');
    let mut audio = audio;
    match f.nid.duid {
        LDU1 | LDU2 => {
            s.push_str(",\"imbe\":[");
            for (k, p) in chosen.unwrap().iter().enumerate() {
                st.codewords += 1;
                st.fec_errs += p.errs as u64;
                if p.e0 >= 3 || p.errs >= 10 {
                    st.repeat_worthy += 1;
                }
                if let Some(w) = audio.as_mut() {
                    let mut buf = [0f32; FRAME_SAMPLES];
                    let kind = vocoder.imbe(&imbe_params_to_bits(&p.u), p.e0, p.errs, false, &mut buf);
                    st.kinds[kind as usize] += 1;
                    mbe::to_unit(&mut buf);
                    w.samples(&buf);
                }
                let u = &p.u;
                let _ = write!(
                    s,
                    "{}{{\"u\":[{},{},{},{},{},{},{},{}],\"errs\":{},\"e0\":{},\"c\":{:.3},\"mr\":{:.3}}}",
                    if k > 0 { "," } else { "" },
                    u[0], u[1], u[2], u[3], u[4], u[5], u[6], u[7],
                    p.errs,
                    p.e0,
                    p.cost,
                    p.mean_rel
                );
            }
            s.push(']');
            if f.nid.duid == LDU1 {
                s.push_str(&lc_json("lc", lc));
            } else {
                match es {
                    Some(e) => {
                        let _ = write!(s, ",\"es\":{{\"algid\":{},\"keyid\":{},\"mi\":\"{}\"}}", e.algid, e.keyid, hex(&e.mi));
                    }
                    None => s.push_str(",\"es\":null"),
                }
            }
        }
        HDU => match decode_hdu(f, true) {
            Some(h) => {
                let _ = write!(s, ",\"hdu\":{{\"algid\":{},\"keyid\":{},\"mi\":\"{}\",\"mfid\":{},\"tgid\":{}}}", h.es.algid, h.es.keyid, hex(&h.es.mi), h.mfid, h.tgid);
            }
            None => s.push_str(",\"hdu\":null"),
        },
        TDULC => s.push_str(&lc_json("tdulc", decode_tdulc(f, true))),
        _ => {}
    }
    s.push('}');
    s
}

fn num_any(a: &Args, key: &str) -> u32 {
    a.get(key).map_or(0, |v| {
        let v = v.trim();
        if let Some(h) = v.strip_prefix("0x") { u32::from_str_radix(h, 16) } else { v.parse() }.unwrap_or_else(|_| die(&format!("--{key}: not a number")))
    })
}

/// Saved vocoder frames: an `.sdr` file, the `voice.frames` tap's sidecar (`.jsonl`), bare frame
/// lines, or TETRA speech in its standard's layout (`.chd`: [`crate::tetratool::chd_frames`]).
pub(crate) fn load_frames(path: &str) -> Vec<VoiceFrame> {
    let bytes = std::fs::read(path).unwrap_or_else(|e| die(&format!("{path}: {e}")));
    if path.to_lowercase().ends_with(".chd") {
        return crate::tetratool::chd_frames(&bytes);
    }
    if trunk_core::trunk::sdr::is_sdr(&bytes) {
        return trunk_core::trunk::sdr::sdr_frames(&bytes);
    }
    let text = String::from_utf8(bytes).unwrap_or_else(|_| die(&format!("{path}: not an .sdr file or frame JSON lines")));
    if let Some((_, frames)) = trunk_app::taps::sidecar_frames(&text) {
        return frames;
    }
    VoiceFrame::from_jsonl(&text).unwrap_or_else(|e| die(&format!("{path}: {e}")))
}

/// `tool sdr`: an `.sdr` file's call as MimoSDR sees it (its sidecar JSON),
/// or with `--frames` its frames as JSON lines.
fn run_sdr(a: &Args) {
    let path = a.positional.get(1).unwrap_or_else(|| die("tool sdr <frames.sdr> [--frames]"));
    if a.flag("frames") {
        print!("{}", VoiceFrame::to_jsonl(&load_frames(path)));
        return;
    }
    let bytes = std::fs::read(path).unwrap_or_else(|e| die(&format!("{path}: {e}")));
    println!("{}", trunk_core::trunk::sdr::sdr_sidecar_json(&bytes).unwrap_or_else(|| die(&format!("{path}: no call header"))));
}

/// Saved frames back through the vocoders, as a call's are: MBE's (IMBE, AMBE), and TETRA's ACELP,
/// whose tables are read when its first frame comes (`--tetra-codec`, else where the recorder looks
/// for them: [`trunk_app::tetra_codec`]).
struct Vocoders<'a> {
    a: &'a Args,
    mbe: mbe::Decoder,
    acelp: Option<trunk_core::tetra::acelp::Decoder>,
}

impl<'a> Vocoders<'a> {
    fn new(a: &'a Args, mbe: mbe::Decoder) -> Self {
        Vocoders { a, mbe, acelp: None }
    }

    /// `f`'s samples at its vocoder's own scale ([`to_audio`]), and the frame with what the vocoder
    /// made of it (its kind, and the tone it played).
    fn vocode(&mut self, f: &VoiceFrame) -> (Vec<f32>, VoiceFrame) {
        let mut buf = [0f32; FRAME_SAMPLES];
        let kind = match f.codec {
            Codec::Imbe => self.mbe.imbe(&f.bits[..].try_into().unwrap(), f.e0, if f.erased { 0 } else { f.errs }, f.erased, &mut buf),
            Codec::Ambe => self.mbe.ambe(&f.bits[..].try_into().unwrap(), f.errs, &mut buf),
            Codec::Acelp => {
                let a = self.a;
                let d = self.acelp.get_or_insert_with(|| trunk_core::tetra::acelp::Decoder::new(acelp_tables(a)));
                return (d.voice(f).map(f32::from).to_vec(), f.clone());
            }
        };
        (buf.to_vec(), VoiceFrame { kind, tone: self.mbe.tone_played(kind), ..f.clone() })
    }
}

/// TETRA's codec tables, for its frames: `--tetra-codec`'s, else the recorder's ([`trunk_app::tetra_codec`]).
fn acelp_tables(a: &Args) -> std::sync::Arc<trunk_core::tetra::acelp::Tables> {
    let codec = crate::paths::tetra_codec(a);
    if let Some(e) = codec.look().problem {
        die(&format!("TETRA's frames need its speech codec's tables (--tetra-codec <folder or .zip>; see docs/guides/tetra.md): {e}"));
    }
    codec.tables().acelp().unwrap()
}

/// A vocoded frame's samples ([`Vocoders::vocode`]) as audio in [−1, 1], as a recording has it:
/// ACELP's 16-bit samples scaled; MBE's mbelib's way (`mbelib`, a hard clip) or through the limiter.
fn to_audio(codec: Codec, buf: &mut [f32], mbelib: bool) {
    match codec {
        Codec::Acelp => buf.iter_mut().for_each(|v| *v /= 32768.0),
        _ if mbelib => mbe::to_unit(buf),
        _ => mbe::to_limited(buf),
    }
}

/// A vocoded frame's samples as raw 16-bit ones: MBE's at mbelib's ×7, ACELP's as they are.
fn to_s16(codec: Codec, buf: &[f32]) -> impl Iterator<Item = i16> + '_ {
    let gain = if codec == Codec::Acelp { 1.0 } else { 7.0 };
    buf.iter().map(move |&v| (gain * v as f64).round().clamp(-32768.0, 32767.0) as i16)
}

/// `tool tones`: the in-band tones in saved calls, found as a call's are
/// ([`trunk_core::trunk::recorded::Recorded`]): an `.sdr` or `.jsonl`
/// file's frames vocoded again (its tone frames, and its audio), or a
/// `.wav`'s audio.
fn run_tones(a: &Args) {
    use trunk_core::trunk::inband::InBandSpec;
    use trunk_core::trunk::recorded::Recorded;
    let paths = &a.positional[1..];
    if paths.is_empty() {
        die("tool tones <frames.sdr | frames.jsonl | call.wav>… [--patterns] [--steady-db N]");
    }
    // How much a tone's level may vary, as a system's toneSteadyDb (default: the detector's).
    let steady_db = a.get("steady-db").map_or(trunk_core::dsp::inband::audio::TONE_STEADY_DB, |v| v.parse().unwrap_or_else(|_| die("--steady-db: a number of dB")));
    let secs = |n: usize| n as f64 / mbe::SAMPLE_RATE as f64;
    let (mut frames, mut tone_frames, mut calls) = (0usize, 0usize, 0usize);
    let mut kinds = BTreeMap::<&str, u32>::new();
    for path in paths {
        let mut rec = Recorded::new(InBandSpec { steady_db, ..InBandSpec::default() });
        if path.ends_with(".wav") {
            rec.push(&call_audio(path), &[], 0.0);
        } else {
            let mut v = Vocoders::new(a, mbe::Decoder::new(mbe::lcg(1), a.sound()));
            let mut at = 0;
            for f in load_frames(path) {
                let (mut buf, f) = v.vocode(&f);
                frames += 1;
                tone_frames += (f.kind == mbe::Kind::Tone) as usize;
                to_audio(f.codec, &mut buf, false);
                // (k × 20 ms for 20 ms frames.)
                rec.push(&buf, std::slice::from_ref(&f), (at / FRAME_SAMPLES) as f64 * 0.02 + (at % FRAME_SAMPLES) as f64 / mbe::SAMPLE_RATE as f64);
                at += buf.len();
            }
        }
        rec.finish();
        if rec.inband.segs().is_empty() {
            continue;
        }
        calls += 1;
        // --patterns: what they make up, as the call JSON has them (JSON lines).
        if a.flag("patterns") {
            let list: Vec<_> = rec.inband.patterns().iter().map(|p| trunk_core::trunk::record::tone_pattern(p, 0, Vec::new())).collect();
            println!("{}", serde_json::json!({ "path": path, "tone_patterns": list }));
            continue;
        }
        let list: Vec<String> = rec
            .inband
            .segs()
            .iter()
            .map(|t| {
                *kinds.entry(t.kind.name()).or_default() += 1;
                let level = t.level.map_or(String::new(), |l| format!(" {:.1} dBm0", trunk_core::dsp::inband::level_dbm0(l)));
                format!("{} {} @{:.2}s {:.2}s{level} ({})", t.kind.name(), t.kind, secs(t.start), secs(t.len), t.origin.name())
            })
            .collect();
        println!("{path}: {}", list.join(", "));
    }
    eprintln!("{} files: {frames} frames ({tone_frames} played as tones); {calls} with tones: {kinds:?}", paths.len());
}

/// A saved call's audio, from its WAV.
fn call_audio(path: &str) -> Vec<f32> {
    let b = std::fs::read(path).unwrap_or_else(|e| die(&format!("{path}: {e}")));
    let (rate, audio) = trunk_core::wav::decode(&b).unwrap_or_else(|e| die(&format!("{path}: {e}")));
    if rate != mbe::SAMPLE_RATE {
        die(&format!("{path}: {rate} Hz; 8000 Hz audio only"));
    }
    audio
}

/// `tool denoise`: a saved call with its steady noise reduced, as a `denoiseDb` has its .m4a (from the
/// WAV, levelled already, so levelled again: normalised, as calls are by default), and how long that took.
fn run_denoise(a: &Args) {
    use trunk_core::{denoise::Cleaning, dsp::inband::ToneSeg, loudness::{Level, Parts}, trunk::{inband::InBandSpec, recorded::Recorded}};
    let [_, path, out] = &a.positional[..] else { die("tool denoise <call.wav> <out.wav> [--db N]") };
    let range = trunk_app::limits::DENOISE_DB;
    let db: u32 = range.read(a.num("db", 12.0)).unwrap_or_else(|| die(&format!("--db: a whole number, {range} dB")));
    let audio = call_audio(path);
    let mut rec = Recorded::new(InBandSpec::default());
    rec.push(&audio, &[], 0.0);
    rec.finish();
    let tones: Vec<_> = rec.inband.segs().iter().map(ToneSeg::range).collect();
    let n = tones.len();
    let began = std::time::Instant::now();
    let level = Level { parts: Some(Parts::whole(audio.len())), gain_db: 0.0 };
    let audio = Cleaning { audio, max_db: db as f32, tones, level }.cleaned();
    let took = began.elapsed();
    std::fs::write(out, trunk_core::wav::encode(&audio, mbe::SAMPLE_RATE)).unwrap_or_else(|e| die(&format!("{out}: {e}")));
    eprintln!("{out}: {:.1} s of audio, noise reduced by up to {db} dB in {:.1} ms; {n} tones left as they were", audio.len() as f64 / mbe::SAMPLE_RATE as f64, took.as_secs_f64() * 1e3);
}

/// `tool revoice`: a frame capture back through the vocoder.
fn run_revoice(a: &Args) {
    let path = a.positional.get(1).unwrap_or_else(|| die("tool revoice <frames.sdr | frames.jsonl | speech.chd> <out.wav>"));
    let out = a.positional.get(2).unwrap_or_else(|| die("tool revoice: no output .wav"));
    let sound = a.sound();
    let mut dec = mbe::Decoder::new(mbe::lcg(a.num("seed", 1.0) as u32), sound);
    if a.flag("hard-fec") {
        dec.hard_fec();
    }
    let mut v = Vocoders::new(a, dec);
    // --s16: raw 16-bit samples at the vocoder's own scale (mbelib's ×7), no limiter.
    let s16 = a.flag("s16");
    let mut pcm: Vec<i16> = Vec::new();
    let (mut audio, mut kinds, mut differ, mut frames) = (Vec::new(), BTreeMap::<String, u32>::new(), 0u32, 0usize);
    for f in load_frames(path) {
        let (mut buf, made) = v.vocode(&f);
        differ += (made.kind != f.kind) as u32;
        *kinds.entry(format!("{:?}", made.kind).to_lowercase()).or_default() += 1;
        if s16 {
            pcm.extend(to_s16(f.codec, &buf));
        }
        to_audio(f.codec, &mut buf, sound.of(f.codec) == Some(mbe::Profile::Mbelib));
        audio.extend_from_slice(&buf);
        frames += 1;
    }
    let bytes = match (s16, a.flag("f32")) {
        (true, _) => pcm.iter().flat_map(|v| v.to_le_bytes()).collect(),
        (_, true) => audio.iter().flat_map(|v| v.to_le_bytes()).collect(),
        _ => trunk_core::wav::encode(&audio, mbe::SAMPLE_RATE),
    };
    std::fs::write(out, bytes).unwrap_or_else(|e| die(&format!("{out}: {e}")));
    eprintln!("{frames} frames ({:.2} s) → {out}: {kinds:?}; {differ} decoded differently from the recording", audio.len() as f64 / mbe::SAMPLE_RATE as f64);
}

fn run_p2(a: &Args) {
    use trunk_core::dsp::cqpsk::{self, Cqpsk};
    use trunk_core::dsp::Receiver;
    use trunk_core::ambe::decode_vcw;
    use trunk_core::p25::mac::{parse_mac_ptt, MAC_PTT};
    use trunk_core::p25::phase2::{self, *};

    let cap = Capture::from_args(a, "p2");
    let (fs, center, freq) = (cap.fs, cap.center, a.num("freq", 0.0));
    let mask = a.get("nac").map(|_| xor_mask(num_any(a, "nac"), num_any(a, "sysid"), num_any(a, "wacn")));
    let soft = a.get("soft") != Some("none");
    let want_slot = a.num("slot", 0.0) as usize;
    let mut chz = Channelizer::new(fs, 24_000.0, 1.0);
    let rate = chz.output_rate();
    let (head, _, _) = chz.add_head(freq - center, a.num("cutoff", trunk_core::trunk::voice::VoiceKind::Tdma.width().cutoff_hz), 0.0);
    let mut rx = Cqpsk::new(rate, cqpsk::Options { baud: phase2::SYMBOL_RATE, eq_taps: a.num("eq", 0.0) as usize, ..Default::default() });
    let mut framer = phase2::Framer::new();
    let mut vocoder = mbe::Decoder::new(mbe::lcg(1), a.sound());
    let mut audio_out = AudioOut::open(a, "audio");
    let stdout = std::io::stdout();
    let mut out = BufWriter::new(stdout.lock());
    let (mut syms, mut pkts) = (Vec::new(), Vec::new());
    let mut by_type: BTreeMap<i8, u64> = BTreeMap::new();
    let (mut vcw, mut vcw_errs, mut vcw_clean, mut macs, mut mac_fail) = (0u64, 0u64, 0u64, 0u64, 0u64);
    let t0 = Instant::now();
    cap.channelize(&mut chz, |chz| {
        syms.clear();
        pkts.clear();
        rx.push(chz.output(head).unwrap(), &mut syms);
        for s in &syms {
            framer.push(s, &mut pkts);
        }
        for p in &pkts {
            let burst = &p.dibits[10..];
            let kind = duid_decode(burst);
            *by_type.entry(kind).or_default() += 1;
            let mut line = format!("{{\"t\":{:.4},\"slot\":{},\"type\":{kind},\"dibits\":\"", p.sample / rate, p.sf_slot);
            for d in p.dibits {
                line.push((b'0' + d) as char);
            }
            line.push('"');
            let scrambled = matches!(kind, BURST_4V | BURST_2V | BURST_SACCH_S | BURST_LCCH_S | BURST_FACCH_S);
            let mut x = [0u8; BURST_DIBITS];
            x.copy_from_slice(&burst[..BURST_DIBITS]);
            if scrambled {
                if let Some(m) = &mask {
                    for (i, v) in x.iter_mut().enumerate() {
                        *v ^= m[p.sf_slot * SLOT_DIBITS + i];
                    }
                }
            }
            if kind == BURST_4V || kind == BURST_2V {
                line.push_str(",\"vcw\":[");
                let at: &[usize] = if kind == BURST_4V { &VCW_AT_4V } else { &VCW_AT_2V };
                for (k, &o) in at.iter().enumerate() {
                    let rel = &p.rel[2 * (10 + o)..2 * (10 + o + VCW_DIBITS)];
                    let f = decode_vcw(&x[o..o + VCW_DIBITS], soft.then_some(rel));
                    vcw += 1;
                    vcw_errs += f.errs as u64;
                    vcw_clean += (f.errs <= 1) as u64;
                    let bits: String = f.bits.iter().map(|&b| (b'0' + b) as char).collect();
                    let _ = write!(line, "{}{{\"bits\":\"{bits}\",\"errs\":{}}}", if k > 0 { "," } else { "" }, f.errs);
                    if SLOT_CHANNEL[p.sf_slot] == want_slot {
                        if let Some(w) = audio_out.as_mut() {
                            let mut buf = [0f32; FRAME_SAMPLES];
                            vocoder.ambe(&f.bits, f.errs, &mut buf);
                            mbe::to_unit(&mut buf);
                            w.samples(&buf);
                        }
                    }
                }
                line.push(']');
            } else if matches!(kind, BURST_SACCH_S | BURST_SACCH_U | BURST_FACCH_S | BURST_FACCH_U) {
                match decode_acch(&x, None, kind == BURST_FACCH_S || kind == BURST_FACCH_U) {
                    Some(pdu) => {
                        macs += 1;
                        let _ = write!(line, ",\"mac\":{{\"op\":{},\"offset\":{},\"protected\":{},\"hex\":\"{}\"}}", pdu.opcode, pdu.offset, pdu.protected, hex(&pdu.bytes));
                        if pdu.opcode == MAC_PTT && !pdu.protected {
                            let m = parse_mac_ptt(&pdu.bytes);
                            let _ = write!(line, ",\"ptt\":{{\"algid\":{},\"keyid\":{},\"mi\":\"{}\",\"src\":{},\"tg\":{}}}", m.algid, m.keyid, hex(&m.mi), m.source, m.group);
                        }
                    }
                    None => {
                        mac_fail += 1;
                        line.push_str(",\"mac\":null");
                    }
                }
            }
            line.push('}');
            let _ = writeln!(out, "{line}");
        }
    });
    let cpu = t0.elapsed().as_secs_f64();
    let _ = out.flush();
    let air = cap.air();
    let types: Vec<String> = by_type.iter().map(|(k, v)| format!("\"{k}\":{v}")).collect();
    eprintln!(
        "{{\"mode\":\"p2\",\"airS\":{air:.2},\"pctCore\":{:.3},\"symbols\":{},\"syncs\":{},\"packets\":{},\"types\":{{{}}},\"vcw\":{vcw},\"meanErrs\":{:.3},\"cleanFrac\":{:.4},\"mac\":{macs},\"macFail\":{mac_fail}}}",
        100.0 * cpu / air,
        rx.symbols,
        rx.syncs,
        framer.packets,
        types.join(","),
        vcw_errs as f64 / vcw.max(1) as f64,
        vcw_clean as f64 / vcw.max(1) as f64,
    );
}

/// A SmartNet band plan from `--bandplan` and the `--bp-*` options.
pub fn smartnet_bandplan(a: &Args, name: &str) -> trunk_core::smartnet::Bandplan {
    trunk_core::smartnet::Bandplan::from_config(
        name,
        a.num("bp-base", 0.0),
        a.num("bp-spacing", 0.0),
        a.num("bp-offset", 0.0) as u16,
        a.num("bp-high", 0.0),
    )
    .unwrap_or_else(|e| die(&e))
}

fn run_smartnet(a: &Args) {
    use trunk_core::smartnet::{self, Framer, Fsk2, Parser, Word};
    let cap = Capture::from_args(a, "smartnet");
    let fs = cap.fs;
    let mut chz = Channelizer::new(fs, 24_000.0, 1.0);
    let rate = chz.output_rate();
    let (head, _, _) = chz.add_head(a.num("cc", 0.0) - cap.center, smartnet::CHANNEL_CUTOFF_HZ, 0.0);
    let mut rx = Fsk2::new(rate);
    let mut framer = Framer::new();
    let mut parser = Parser::new(smartnet_bandplan(a, a.get("bandplan").unwrap_or("800_standard")));
    let show_osw = a.flag("osw");
    let stdout = std::io::stdout();
    let mut out = BufWriter::new(stdout.lock());
    let (mut bits, mut fout, mut msgs) = (Vec::new(), Vec::new(), Vec::new());
    let mut n_bits = 0u64;
    let t0 = Instant::now();
    cap.channelize(&mut chz, |chz| {
        bits.clear();
        rx.push(chz.output(head).unwrap_or(&[]), &mut bits);
        for b in &bits {
            n_bits += 1;
            fout.clear();
            framer.push(b.soft, &mut fout);
            let t = b.sample / rate;
            for o in &fout {
                match *o {
                    Word::Osw(osw, _) => {
                        if show_osw {
                            let f = parser.bandplan().rx_hz(osw.cmd).map_or("null".into(), |f| f.to_string());
                            let _ = writeln!(out, "{{\"t\":{t:.4},\"osw\":{{\"addr\":{},\"grp\":{},\"cmd\":\"{:03x}\",\"rx_hz\":{f}}}}}", osw.addr, osw.grp, osw.cmd);
                        }
                        parser.osw(osw, t, &mut msgs);
                    }
                    Word::Bad(_) => {
                        if show_osw {
                            let _ = writeln!(out, "{{\"t\":{t:.4},\"bad\":true}}");
                        }
                        parser.bad(t, &mut msgs);
                    }
                }
            }
            for m in msgs.drain(..) {
                let _ = writeln!(
                    out,
                    "{{\"t\":{t:.4},\"kind\":\"{}\",\"tg\":{},\"freq\":{},\"src\":{},\"analog\":{},\"enc\":{},\"meta\":{:?}}}",
                    m.kind.as_str(),
                    m.talkgroup,
                    m.freq_hz,
                    m.source,
                    m.voice.analog(),
                    m.encrypted,
                    m.meta
                );
            }
        }
    });
    let _ = out.flush();
    let air = cap.air();
    eprintln!(
        "{air:.1} s of air in {:.2} s: {} bits, {} good OSWs ({:.1}/s of {:.1}/s), {} lost; offset {:+.0} Hz, deviation ±{:.0} Hz; system {}",
        t0.elapsed().as_secs_f64(),
        n_bits,
        framer.good,
        framer.good as f64 / air,
        smartnet::SYMBOL_RATE / smartnet::osw::FRAME_BITS as f64,
        framer.bad,
        rx.offset_hz(),
        rx.deviation_hz(),
        parser.sys_id.map_or("?".into(), |s| format!("{s:04x}")),
    );
}
