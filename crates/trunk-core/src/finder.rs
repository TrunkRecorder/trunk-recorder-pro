//! Finding signals as the radio records: transmissions on frequencies nobody asked for, each named once
//! ([`Identifier`]) by listening to it a few seconds. One [`Finder`] a radio, on its channelizer beside the
//! channels being recorded; none unless it's asked for, and then nothing here runs. A scan that is kept going
//! has one at each hop ([`crate::survey::Survey::repeating`]), till it [has settled](Finder::settled) there.
//!
//! ```text
//! spectrum, 4 looks a second ──▶ find_peaks ──▶ carriers up now ──▶ what is wanted of it? ([`Wants`])
//!                                                                      │ listen: Identifier, so many at a time
//!                                                                      ▼
//!                                                               Heard ([`Finder::take`])
//! ```
//!
//! It keeps nothing of what it heard: whose a frequency is, what was found before and whether the
//! computer has time to listen are its caller's to know, asked by [`Wants`] as a carrier comes up and, as a
//! grant may be heard only after the channel is keyed, again when it has been listened to.

use std::sync::Arc;

use crate::dsp::{ChannelWidth, Channelizer, NoiseFloor};
use crate::identify::{same_signal, Identifier, Kind, Receivers, Signal};
use crate::survey::{find_peaks, spectrum_cells, Peak};
use crate::trunk::engine::{SourceConfig, Tuning};

/// A look: spectra over this long, s, and how many. A carrier counts that was up for most of one.
const LOOK_S: f64 = 0.25;
const ROWS: usize = 16;
/// Carriers followed at once.
const MAX_CARRIERS: usize = 64;
/// Seen in this many looks before anything is made of it: a click isn't, and a call's grant has been heard.
const MIN_LOOKS: u32 = 2;
/// Over the noise at least this, dB: weaker, there's little to make out.
const MIN_SNR_DB: f64 = 10.0;
/// One followed is still up at this over the noise, dB, within ± this, Hz ([`NoiseFloor::snr`]). Less of both than
/// a scan's meter asks ([`crate::survey`]): where the carrier is has been seen, a look's spectra are averaged, and an FM
/// one in a pause is a bare line, which a wider meter would lose in the noise beside it.
const STILL_DB: f64 = 3.4;
const METER_HALF_HZ: f64 = 3_000.0;
/// Not seen for this long, s, its transmission is over (a pause between two of a conversation isn't).
const GONE_S: f64 = 1.0;
/// Listened to for this long at most, s, and from this long before (its start: what says what it is is often there).
const LISTEN_S: f64 = 4.0;
const PREROLL_S: f64 = 1.0;
/// Listened to for less than this, s, it is no wonder nothing was made of it.
const MIN_LISTEN_S: f64 = 1.0;
/// One that stays up is told of this often, s.
const STILL_S: f64 = 60.0;

/// What is wanted of a transmission on a frequency.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Want {
    /// Nothing: the recorder's own, or dismissed.
    Nothing,
    /// To know it was heard.
    Count,
    /// To know what it is, by these receivers.
    Listen(Receivers),
    /// The same, but not now.
    Later,
}

/// Says what is wanted of a transmission at a frequency, Hz. Called on the thread that decodes the radio.
pub type Wants = Arc<dyn Fn(f64) -> Want + Send + Sync>;

/// A transmission heard.
#[derive(Clone, Debug)]
pub struct Heard {
    pub freq_hz: f64,
    pub snr_db: f64,
    pub width_hz: f64,
    /// It began (false: one told of before is still up).
    pub began: bool,
    /// What it was made out to be ([`Kind::Other`]: nothing known); None: it wasn't listened to.
    pub signal: Option<Signal>,
}

struct Carrier {
    peak: Peak,
    /// Its signal-to-noise ratio ([`NoiseFloor::snr`]) in each spectrum of this look so far, together.
    level: f64,
    looks: u32,
    seen_s: f64,
    told_s: f64,
    /// Nothing more is to be done about it, but tell of it now and then where it's `counted`.
    done: bool,
    counted: bool,
}

struct Listening {
    offset_hz: f64,
    rx: Identifier,
    until_s: f64,
    since_s: f64,
}

pub struct Finder {
    wants: Wants,
    row: Vec<f32>,
    rows: Vec<f32>,
    /// As it was when this look began.
    floor: NoiseFloor,
    blocks: u64,
    /// Blocks between two of a look's spectra.
    stride: u64,
    looks: u32,
    carriers: Vec<Carrier>,
    /// Listened to now, `most` at once.
    listening: Vec<Listening>,
    most: usize,
    heard: Vec<Heard>,
}

/// `rx` off `chz`.
fn off(rx: &Identifier, chz: &mut Channelizer) {
    rx.heads().for_each(|h| chz.remove_head(h));
}

impl Finder {
    /// On `chz`, listening to `most` carriers at once.
    pub fn new(chz: &Channelizer, wants: Wants, most: usize) -> Finder {
        let stride = ((LOOK_S / ROWS as f64 / chz.block_seconds()).round() as u64).max(1);
        Finder { wants, row: vec![0.0; spectrum_cells(chz)], rows: Vec::new(), floor: NoiseFloor::new(false, chz.fs()), blocks: 0, stride, looks: 0, carriers: Vec::new(), listening: Vec::new(), most, heard: Vec::new() }
    }

    /// `chz`, the channelizer of the last of `cfgs`, ran a block of samples (not of a gap: nothing was heard in
    /// it), its channels placed with `tuning`. What one of the radios before it reaches is left to that one.
    pub fn on_block(&mut self, chz: &mut Channelizer, tuning: Tuning, cfgs: &[SourceConfig]) {
        for l in &mut self.listening {
            l.rx.feed(chz, false);
        }
        self.blocks += 1;
        if !self.blocks.is_multiple_of(self.stride) {
            return;
        }
        if self.rows.is_empty() {
            self.floor.take(chz);
        }
        chz.cell_powers(&mut self.row);
        self.rows.extend_from_slice(&self.row);
        for c in &mut self.carriers {
            let wide = ChannelWidth::narrow(c.peak.width_hz / 2.0).wide();
            c.level += self.floor.snr(chz, c.peak.offset_hz, METER_HALF_HZ, wide).unwrap_or(0.0);
        }
        if self.rows.len() < ROWS * self.row.len() {
            return;
        }
        let Some((cfg, before)) = cfgs.split_last() else { return };
        let now_s = self.now_s(chz);
        // Those followed already: up while there's power on them (an FM one is a bare line in a pause, which
        // is no peak).
        for c in &mut self.carriers {
            let level = std::mem::take(&mut c.level) / ROWS as f64;
            if level >= 10f64.powf(STILL_DB / 10.0) {
                (c.looks, c.seen_s) = (c.looks + 1, now_s);
            }
        }
        let peaks = find_peaks(&self.rows, self.row.len(), chz.fs(), chz.fft_size(), cfg.usable_half_width(), MAX_CARRIERS);
        self.rows.clear();
        self.looks += 1;
        self.look(peaks, now_s);
        self.follow(chz, tuning, before, now_s);
    }

    pub fn wants(&self) -> Wants {
        self.wants.clone()
    }

    /// The transmissions heard since last asked.
    pub fn take(&mut self) -> Vec<Heard> {
        std::mem::take(&mut self.heard)
    }

    /// Every carrier up has been dealt with: listened to, counted or left alone.
    pub fn settled(&self) -> bool {
        self.looks >= MIN_LOOKS && self.listening.is_empty() && self.carriers.iter().all(|c| c.done)
    }

    /// No more is coming: what was made of those being listened to.
    pub fn finish(&mut self, chz: &mut Channelizer, tuning: Tuning) {
        let now_s = self.now_s(chz);
        for l in std::mem::take(&mut self.listening) {
            self.conclude(l, chz, tuning, now_s);
        }
    }

    fn now_s(&self, chz: &Channelizer) -> f64 {
        self.blocks as f64 * chz.block_seconds()
    }

    /// Off `chz`, which goes on without it.
    pub fn remove(self, chz: &mut Channelizer) {
        self.listening.iter().for_each(|l| off(&l.rx, chz));
    }

    fn look(&mut self, peaks: Vec<Peak>, now_s: f64) {
        for p in peaks.into_iter().filter(|p| p.snr_db >= MIN_SNR_DB) {
            let near = self.carriers.iter_mut().filter(|c| same_signal(c.peak.offset_hz, p.offset_hz));
            match near.min_by(|a, b| (a.peak.offset_hz - p.offset_hz).abs().total_cmp(&(b.peak.offset_hz - p.offset_hz).abs())) {
                Some(c) => {
                    if c.seen_s < now_s {
                        (c.looks, c.seen_s) = (c.looks + 1, now_s);
                    }
                    // (As it was at its strongest: its centre and width are read best there.)
                    if p.snr_db > c.peak.snr_db {
                        c.peak = p;
                    }
                }
                None => self.carriers.push(Carrier { peak: p, level: 0.0, looks: 1, seen_s: now_s, told_s: now_s, done: false, counted: false }),
            }
        }
        self.carriers.retain(|c| now_s - c.seen_s < GONE_S);
    }

    fn follow(&mut self, chz: &mut Channelizer, tuning: Tuning, before: &[SourceConfig], now_s: f64) {
        let listening = std::mem::take(&mut self.listening);
        let (over, on): (Vec<_>, Vec<_>) = listening.into_iter().partition(|l| now_s >= l.until_s || self.at(l.offset_hz).is_none_or(|i| self.carriers[i].seen_s < now_s));
        self.listening = on;
        for l in over {
            self.conclude(l, chz, tuning, now_s);
        }
        for i in 0..self.carriers.len() {
            let c = &self.carriers[i];
            let hz = tuning.hz(c.peak.offset_hz);
            if c.done {
                if c.counted && now_s - c.told_s >= STILL_S {
                    self.tell(i, hz, now_s, false, None);
                }
                continue;
            }
            if c.looks < MIN_LOOKS {
                continue;
            }
            if before.iter().any(|s| s.reaches(hz)) {
                self.carriers[i].done = true;
                continue;
            }
            match (self.wants)(hz) {
                Want::Nothing => self.carriers[i].done = true,
                Want::Count => self.tell(i, hz, now_s, true, None),
                Want::Listen(runs) if self.listening.len() < self.most => {
                    let c = &mut self.carriers[i];
                    c.done = true;
                    let rx = Identifier::new(chz, tuning.center_hz, c.peak.offset_hz, Some(c.peak.width_hz), runs, PREROLL_S);
                    self.listening.push(Listening { offset_hz: c.peak.offset_hz, rx, since_s: now_s, until_s: now_s + LISTEN_S });
                }
                Want::Later | Want::Listen(_) => {}
            }
        }
    }

    /// The carrier at `offset_hz`, if it's up.
    fn at(&self, offset_hz: f64) -> Option<usize> {
        self.carriers.iter().position(|c| same_signal(c.peak.offset_hz, offset_hz))
    }

    fn tell(&mut self, i: usize, freq_hz: f64, now_s: f64, began: bool, signal: Option<Signal>) {
        let c = &mut self.carriers[i];
        (c.done, c.counted, c.told_s) = (true, true, now_s);
        self.heard.push(Heard { freq_hz, snr_db: c.peak.snr_db, width_hz: c.peak.width_hz, began, signal });
    }

    /// What was made of one listened to.
    fn conclude(&mut self, mut l: Listening, chz: &mut Channelizer, tuning: Tuning, now_s: f64) {
        l.rx.finish();
        let mut s = l.rx.signal();
        off(&l.rx, chz);
        s.freq_hz = tuning.hz(s.freq_hz - tuning.center_hz);
        // (Its grant heard since: it's the recorder's own after all. Too short: another time.)
        let short = s.kind == Kind::Other && now_s - l.since_s < MIN_LISTEN_S;
        if let Some(i) = self.at(l.offset_hz).filter(|_| (self.wants)(s.freq_hz) != Want::Nothing) {
            self.tell(i, s.freq_hz, now_s, true, Some(s).filter(|_| !short));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::TAU;
    use std::sync::Mutex;

    use num_complex::Complex32;

    use super::*;
    use crate::dsp::MIN_CHANNEL_RATE;

    const FS: f64 = 960_000.0;
    const CENTER: f64 = 460_000_000.0;

    /// `secs` of a quiet band.
    fn air(secs: f64) -> Vec<Complex32> {
        let mut iq = vec![Complex32::default(); (FS * secs) as usize];
        crate::nxdn::synth::add_noise(&mut iq, 0.05, &mut 11);
        iq
    }

    /// Somebody talking on FM from `at_s` for `secs`, `offset_hz` from the centre, under a CTCSS tone (0: none).
    fn talk(iq: &mut [Complex32], offset_hz: f64, at_s: f64, secs: f64, ctcss_hz: f64) {
        let voice = crate::dsp::content::tests::talking(secs);
        let mut ph = 0.0;
        for (i, x) in iq[(at_s * FS) as usize..((at_s + secs) * FS) as usize].iter_mut().enumerate() {
            let t = i as f64 / FS;
            let v = voice[((t * 8000.0) as usize).min(voice.len() - 1)] as f64;
            ph += TAU * (offset_hz + 3000.0 * v + 500.0 * (TAU * ctcss_hz * t).sin()) / FS;
            *x += Complex32::from_polar(0.05, ph as f32);
        }
    }

    /// A DMR repeater keyed for as long as it takes, `offset_hz` from the centre.
    fn dmr(iq: &mut [Complex32], offset_hz: f64, at_s: f64) {
        let tx = crate::dmr::synth::Tx { cc: 3, slot: 1, talkgroup: 101, source: 2001, superframes: 8, idle_before: 4, idle_after: 4, csbks: vec![], mobile: false };
        for (x, y) in iq[(at_s * FS) as usize..].iter_mut().zip(crate::dmr::synth::modulate(&crate::dmr::synth::dibits(&tx), FS, offset_hz, 0.05, &mut 0.0)) {
            *x += y;
        }
    }

    /// What a finder that is told `want` of every frequency hears of `iq`, and what it asked about.
    fn find(iq: &[Complex32], want: impl Fn(f64, usize) -> Want + Send + Sync + 'static, cfgs: &[SourceConfig]) -> (Vec<Heard>, Vec<f64>, usize) {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = asked.clone();
        let wants: Wants = Arc::new(move |hz| {
            let mut a = log.lock().unwrap();
            a.push(hz);
            want(hz, a.len())
        });
        let mut chz = Channelizer::new(FS, MIN_CHANNEL_RATE, 1.0);
        let mut f = Finder::new(&chz, wants, 1);
        let tuning = Tuning { center_hz: CENTER, ppm: 0.0 };
        let (mut at, mut heard, mut listens) = (0, Vec::new(), 0);
        while at < iq.len() {
            let (used, ran) = chz.feed(&iq[at..]);
            at += used;
            if ran {
                let before = f.listening.len();
                f.on_block(&mut chz, tuning, cfgs);
                listens += usize::from(f.listening.len() > before);
                heard.extend(f.take());
            }
        }
        f.remove(&mut chz);
        let asked = asked.lock().unwrap().clone();
        (heard, asked, listens)
    }

    fn radio() -> Vec<SourceConfig> {
        vec![SourceConfig { center_hz: CENTER, rate_hz: FS, guard_hz: 25_000.0, ..Default::default() }]
    }

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 2_500.0
    }

    #[test]
    fn a_transmission_is_named_and_its_tone_read() {
        let mut iq = air(9.0);
        talk(&mut iq, 100_000.0, 2.0, 3.5, 151.4);
        let (heard, _, _) = find(&iq, |_, _| Want::Listen(Receivers::ALL), &radio());
        assert_eq!(heard.len(), 1, "{heard:?}");
        let s = heard[0].signal.as_ref().unwrap();
        assert!(near(s.freq_hz, 460_100_000.0) && heard[0].began, "{s:?}");
        assert_eq!((s.kind, s.tone.map(|t| t.to_string())), (Kind::Fm, Some("151.4".into())));
    }

    #[test]
    fn a_digital_one_is_too() {
        let mut iq = air(7.0);
        dmr(&mut iq, -200_000.0, 1.0);
        let (heard, _, _) = find(&iq, |_, _| Want::Listen(Receivers::ALL), &radio());
        let s = heard[0].signal.as_ref().unwrap();
        assert!(matches!(s.kind, Kind::Dmr | Kind::DmrControl) && s.dmr.is_some(), "{s:?}");
        assert!(near(s.freq_hz, 459_800_000.0));
    }

    /// Known already: it's counted, each transmission once, and never listened to. A quiet band has none.
    #[test]
    fn what_is_known_is_only_counted() {
        let mut iq = air(12.0);
        talk(&mut iq, 100_000.0, 1.0, 2.0, 0.0);
        talk(&mut iq, 100_000.0, 3.4, 2.0, 0.0);
        talk(&mut iq, 100_000.0, 8.0, 2.0, 0.0);
        let (heard, _, listens) = find(&iq, |_, _| Want::Count, &radio());
        assert_eq!((heard.len(), listens), (2, 0), "a pause between two isn't its end: {heard:?}");
        assert!(heard.iter().all(|h| h.began && h.signal.is_none() && near(h.freq_hz, 460_100_000.0)));
        assert_eq!(find(&air(6.0), |_, _| Want::Count, &radio()).0.len(), 0);
    }

    /// The recorder's own aren't listened to nor told of; one whose grant is heard meanwhile isn't either.
    #[test]
    fn the_recorders_own_are_left_alone() {
        let mut iq = air(8.0);
        talk(&mut iq, 100_000.0, 1.0, 5.0, 0.0);
        let (heard, asked, listens) = find(&iq, |_, _| Want::Nothing, &radio());
        assert_eq!((heard.len(), asked.len(), listens), (0, 1, 0));
        let (heard, asked, listens) = find(&iq, |_, n| if n == 1 { Want::Listen(Receivers::ALL) } else { Want::Nothing }, &radio());
        assert_eq!((heard.len(), asked.len(), listens), (0, 2, 1));
        // Another radio before it reaches it: that one's to tell of.
        let two = [radio(), radio()].concat();
        let (heard, asked, _) = find(&iq, |_, _| Want::Count, &two);
        assert_eq!((heard.len(), asked.len()), (0, 0));
    }

    /// Told "later" (a busy computer), nothing listens; it's asked again as long as it's up.
    #[test]
    fn a_busy_computer_listens_later() {
        let mut iq = air(8.0);
        talk(&mut iq, 100_000.0, 1.0, 5.0, 100.0);
        let (heard, _, listens) = find(&iq, |_, _| Want::Later, &radio());
        assert_eq!((heard.len(), listens), (0, 0));
        let (heard, _, listens) = find(&iq, |_, n| if n < 6 { Want::Later } else { Want::Listen(Receivers::again(Kind::Fm)) }, &radio());
        assert_eq!((heard.len(), listens), (1, 1));
        assert_eq!(heard[0].signal.as_ref().unwrap().kind, Kind::Fm);
    }

    /// A radio with nothing else to do listens to several at once, and has settled when each has been dealt with.
    #[test]
    fn several_are_listened_to_at_once_where_asked() {
        let mut iq = air(8.0);
        talk(&mut iq, 100_000.0, 0.0, 8.0, 0.0);
        talk(&mut iq, -150_000.0, 0.0, 8.0, 0.0);
        let mut chz = Channelizer::new(FS, MIN_CHANNEL_RATE, 1.0);
        let mut f = Finder::new(&chz, Arc::new(|_| Want::Listen(Receivers::ALL)), 2);
        let (mut at, mut heard, mut settled_s) = (0, Vec::new(), None);
        while at < iq.len() && settled_s.is_none() {
            let (used, ran) = chz.feed(&iq[at..]);
            at += used;
            if ran {
                f.on_block(&mut chz, Tuning { center_hz: CENTER, ppm: 0.0 }, &radio());
                heard.extend(f.take());
                settled_s = f.settled().then_some(at as f64 / FS);
            }
        }
        assert_eq!(heard.len(), 2, "{heard:?}");
        assert!(settled_s.is_some_and(|s| s > LISTEN_S && s < LISTEN_S + 1.5), "{settled_s:?}");
    }

    /// Two up at once: one is listened to, then the other while it's still up.
    #[test]
    fn one_is_listened_to_at_a_time() {
        let mut iq = air(11.0);
        talk(&mut iq, 100_000.0, 1.0, 9.0, 0.0);
        talk(&mut iq, -150_000.0, 1.0, 9.0, 0.0);
        let (heard, _, _) = find(&iq, |_, _| Want::Listen(Receivers::ALL), &radio());
        assert_eq!(heard.len(), 2, "{heard:?}");
        assert!(heard.iter().all(|h| h.signal.as_ref().is_some_and(|s| s.kind == Kind::Fm)));
    }
}
