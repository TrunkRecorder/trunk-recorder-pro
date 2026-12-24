//! The signals found on the air and what each is: one list across every scan and every run, so a
//! signal is listened to once to name it and from then on only counted ([`FoundList`]). What's found
//! is a suggestion: the interface adds one to the config, or marks it ignored.
//!
//! Whether a signal is already set up isn't kept here: that's the config's to say, so a channel taken
//! out of it is a suggestion again.
//!
//! The codes a conventional channel carries are kept with every other's ([`crate::heard`]), by the
//! same frequency ([`channel_hz`]).

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use trunk_core::finder::Want;
use trunk_core::identify::{same_signal, Hearing, Kind, Receivers, Signal};
use trunk_core::trunk::conventional::Access;
use trunk_recorder_plugin::{SiteIdentity, SystemKind};

/// Signals kept. Past it one goes: an unidentified one first, then the one heard longest ago; an
/// ignored one last (it would come back).
const MAX_FOUND: usize = 500;

/// A signal nothing was made of is listened to this many times, and one that is known until this many
/// listens running told nothing new (no code it wasn't heard with before).
const TRIES: u32 = 3;
const DRY: u32 = 10;
/// Mere counts are shown this often, ms: a busy band has one every moment.
const COUNTS_MS: f64 = 10_000.0;

/// The channel a carrier heard at `hz` is on, in whole Hz (as a config's frequencies are, and the heard codes' keys):
/// land mobile's rasters, 2.5 kHz on VHF, else 6.25 kHz; the air band's 8.33 kHz. The one raster signals are put
/// on, the interface's too (`channelHz` in rules.ts). (A license's key is another: [`crate::config::fcc_hz`].)
pub fn channel_hz(hz: f64) -> f64 {
    let step = match hz {
        118e6..137e6 => 25_000.0 / 3.0,
        137e6..174e6 => 2_500.0,
        _ => 6_250.0,
    };
    ((hz / step).round() * step).round()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DmrRead {
    pub variant: Option<String>,
    pub color_code: Option<u8>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NxdnRead {
    pub rate: String,
    pub ran: Option<u8>,
    pub system: Option<u32>,
    pub site: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TetraRead {
    pub main_hz: Option<f64>,
}

/// What was made of a signal ([`Signal`]) and how strong it was, as it's sent (protocol.ts's
/// `SignalReading`) and kept: a scan's candidates and the found list both say it so.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reading {
    pub freq_hz: f64,
    pub snr_db: f64,
    pub width_hz: f64,
    pub kind: Kind,
    pub frames: u32,
    pub good: u32,
    pub bad: u32,
    pub modulation: String,
    pub identity: SiteIdentity,
    pub dmr: Option<DmrRead>,
    pub nxdn: Option<NxdnRead>,
    pub tetra: Option<TetraRead>,
    /// FM: its CTCSS tone or DCS code, as a row's Code has it ("151.4", "D023N").
    #[serde(default)]
    pub tone: Option<String>,
}

impl Reading {
    /// `x`, `snr_db` over the noise and `width_hz` wide.
    pub fn new(x: &Signal, snr_db: f64, width_hz: f64) -> Reading {
        Reading {
            freq_hz: x.freq_hz.round(),
            snr_db: (snr_db * 10.0).round() / 10.0,
            width_hz: width_hz.round(),
            kind: x.kind,
            frames: x.frames,
            good: x.good,
            bad: x.bad,
            modulation: x.modulation.to_string(),
            identity: x.identity.to_site(),
            dmr: x.dmr.map(|d| DmrRead { variant: d.variant.map(|v| v.name().to_string()), color_code: d.color_code }),
            nxdn: x.nxdn.map(|n| NxdnRead { rate: n.rate.name().to_string(), ran: n.ran, system: n.location.map(|l| l.0), site: n.location.map(|l| l.1) }),
            tetra: x.tetra.map(|t| TetraRead { main_hz: t.main_hz.map(f64::round) }),
            tone: x.tone.map(|t| t.to_string()),
        }
    }

    /// The code a conventional channel's was sent with, as a row's Code has it ("NAC 293"; "" none
    /// heard); None: it isn't one's (a control channel's, or not known).
    pub fn code(&self) -> Option<String> {
        let access = match self.kind.system()? {
            (_, true) => return None,
            (SystemKind::Conventional, _) => return Some(self.tone.clone().unwrap_or_default()),
            (SystemKind::P25, _) => self.identity.nac.map(|n| Access::P25 { nac: Some(n), tg: None }),
            (SystemKind::Dmr, _) => self.dmr.as_ref().and_then(|d| d.color_code).map(|cc| Access::Dmr { cc: Some(cc), slot: None, tg: None }),
            (SystemKind::Nxdn, _) => self.nxdn.as_ref().and_then(|n| n.ran).map(|ran| Access::Nxdn { ran: Some(ran), tg: None }),
            _ => return None,
        };
        Some(access.map_or(String::new(), |a| a.to_string()))
    }

    /// To set beside another reading of the same signal.
    fn hearing(&self) -> Hearing {
        Hearing { kind: self.kind, good: self.good, bad: self.bad, snr_db: self.snr_db }
    }

    /// Whether it is a site's control channel.
    fn is_control(&self) -> bool {
        self.kind.system().is_some_and(|(_, control)| control)
    }

    /// As it's sent: what it is in words with it.
    pub fn json(&self) -> Value {
        let mut v = json!(self);
        v["label"] = json!(self.kind.label());
        v
    }
}

/// One signal on the list: the best reading of it, on its channel ([`channel_hz`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Found {
    #[serde(flatten)]
    pub reading: Reading,
    /// How many times it was heard: once a scan, once a pass of one kept going, and each transmission heard while recording.
    pub heard: u32,
    /// Unix ms.
    pub first_ms: f64,
    pub last_ms: f64,
    /// Dismissed: it stays so however often it's heard.
    pub ignored: bool,
    /// Listens to it running, while recording, that told nothing new.
    #[serde(default)]
    pub dry: u32,
}

impl Found {
    /// Heard again as `r`, which takes the place of what was known of it when it [should](Hearing::replaces); whether
    /// that is [news](Hearing::is_news), and so there is more to listen for.
    fn heard_as(&mut self, mut r: Reading) -> bool {
        let (new, old) = (r.hearing(), self.reading.hearing());
        let news = new.is_news(&old);
        if news {
            self.dry = 0;
        }
        if new.replaces(&old) {
            // (Heard too briefly to say whose it is: what it said before stands.)
            if r.kind == self.reading.kind && r.identity == SiteIdentity::default() {
                r.identity = self.reading.identity.clone();
            }
            self.reading = r;
        }
        news
    }
}

/// The list. A scan's signals show in it from the start, but a scan learns as it goes (a better
/// reading, the radio's error and so every frequency), so they are kept apart, replaced as the scan
/// goes on, and join what's kept when it's over ([`FoundList::end_scan`]).
#[derive(Default)]
pub struct FoundList {
    kept: Vec<Found>,
    scan: Vec<Reading>,
    scan_ms: f64,
    /// Changed since last saved / since last shown.
    unsaved: bool,
    unshown: bool,
    counts_ms: f64,
}

/// No more than [`MAX_FOUND`] of `items`.
fn trim(items: &mut Vec<Found>) {
    while items.len() > MAX_FOUND {
        let first = (0..items.len()).min_by(|&a, &b| {
            let k = |x: &Found| (x.ignored, x.reading.kind != Kind::Other);
            k(&items[a]).cmp(&k(&items[b])).then(items[a].last_ms.total_cmp(&items[b].last_ms))
        });
        items.remove(first.unwrap());
    }
}

/// `r`, heard at `at_ms`, into `items`.
fn hear(items: &mut Vec<Found>, r: &Reading, at_ms: f64) {
    match nearest(items, r.freq_hz) {
        Some(i) => {
            let x = &mut items[i];
            x.heard_as(r.clone());
            x.heard += 1;
            x.last_ms = x.last_ms.max(at_ms);
        }
        None => items.push(Found { reading: r.clone(), heard: 1, first_ms: at_ms, last_ms: at_ms, ignored: false, dry: 0 }),
    }
}

fn nearest(items: &[Found], hz: f64) -> Option<usize> {
    let off = |x: &Found| (x.reading.freq_hz - hz).abs();
    (0..items.len()).filter(|&i| same_signal(items[i].reading.freq_hz, hz)).min_by(|&a, &b| off(&items[a]).total_cmp(&off(&items[b])))
}

impl FoundList {
    /// What [`FoundList::json`] gave (anything unreadable: nothing).
    pub fn load(text: &str) -> FoundList {
        let items: Vec<Value> = serde_json::from_str(text).unwrap_or_default();
        FoundList { kept: items.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect(), unshown: true, ..Default::default() }
    }

    /// Everything found, the scan's under way too, by frequency.
    pub fn items(&self) -> Vec<Found> {
        let mut out = self.kept.clone();
        for r in &self.scan {
            hear(&mut out, r, self.scan_ms);
        }
        trim(&mut out);
        out.sort_by(|a, b| a.reading.freq_hz.total_cmp(&b.reading.freq_hz));
        out
    }

    /// The list, as it's sent and kept.
    pub fn json(&self) -> Value {
        let one = |x: &Found| {
            let mut v = json!(x);
            v["label"] = json!(x.reading.kind.label());
            v["code"] = json!(x.reading.code());
            v
        };
        Value::Array(self.items().iter().map(one).collect())
    }

    /// What a scan has found so far, all of it, each where the radio heard it once its error is
    /// taken off: in place of what it said before. The recorder's `own` aren't finds, as when it finds signals
    /// itself ([`crate::stats::Shared::want`]), but for a control channel, and one that is on the list (set up since).
    pub fn scan(&mut self, found: impl IntoIterator<Item = Reading>, own: impl Fn(f64) -> bool, at_ms: f64) {
        let mut scan: Vec<Reading> = Vec::new();
        for mut r in found {
            if own(r.freq_hz) && !r.is_control() && !self.lists(r.freq_hz) {
                continue;
            }
            r.freq_hz = channel_hz(r.freq_hz);
            // (Two that turn out to be one channel are heard once.)
            match scan.iter_mut().find(|x| same_signal(x.freq_hz, r.freq_hz)) {
                Some(x) if r.hearing().better(&x.hearing()) => *x = r,
                Some(_) => {}
                None => scan.push(r),
            }
        }
        if scan != self.scan {
            (self.scan, self.scan_ms) = (scan, at_ms);
            self.unshown = true;
        }
    }

    /// The scan is over (or starts again): what it found is kept, each signal heard once more.
    /// What it found, and when.
    pub fn end_scan(&mut self) -> (Vec<Reading>, f64) {
        if !self.scan.is_empty() {
            self.kept = self.items();
            self.unsaved = true;
        }
        (std::mem::take(&mut self.scan), self.scan_ms)
    }

    /// What is wanted of a transmission at `hz`, which isn't the recorder's own: to know what it is, till
    /// that's known or can't be; then the codes it carries, till there are no new ones; then to count it.
    pub fn want(&self, hz: f64) -> Want {
        let Some(x) = nearest(&self.kept, hz).map(|i| &self.kept[i]) else { return Want::Listen(Receivers::ALL) };
        let kind = x.reading.kind;
        let tries = match kind.system() {
            _ if x.ignored => return Want::Nothing,
            // (A control channel says no more than it has.)
            Some((_, true)) => 0,
            Some(_) => DRY,
            None => TRIES,
        };
        if x.dry < tries { Want::Listen(Receivers::again(kind)) } else { Want::Count }
    }

    /// A transmission at `hz` heard while recording: it `began`, or is still up. `r`: what it was made out to
    /// be, when it was listened to; `new_code`: with a code it wasn't heard with before.
    pub fn hear(&mut self, hz: f64, r: Option<Reading>, new_code: bool, began: bool, at_ms: f64) {
        let known = nearest(&self.kept, hz);
        let news = match (known, r) {
            // (Never listened to, it is nothing to list.)
            (None, None) => return,
            (None, Some(mut r)) => {
                r.freq_hz = channel_hz(r.freq_hz);
                let dry = u32::from(r.kind == Kind::Other);
                self.kept.push(Found { reading: r, heard: 1, first_ms: at_ms, last_ms: at_ms, ignored: false, dry });
                trim(&mut self.kept);
                true
            }
            (Some(i), r) => {
                let x = &mut self.kept[i];
                (x.heard, x.last_ms) = (x.heard + u32::from(began), x.last_ms.max(at_ms));
                r.is_some_and(|r| {
                    let news = x.heard_as(Reading { freq_hz: x.reading.freq_hz, ..r }) || new_code;
                    x.dry = if news { 0 } else { x.dry + 1 };
                    news
                })
            }
        };
        self.unsaved = true;
        if news || at_ms - self.counts_ms >= COUNTS_MS {
            (self.unshown, self.counts_ms) = (true, at_ms);
        }
    }

    /// The frequencies that are `own` turn out to be a set up system's (voice channels it granted): off the list,
    /// unless what was found there is a control channel (a neighbouring site's, which may be added).
    pub fn owned(&mut self, own: impl Fn(f64) -> bool) {
        let stays = |r: &Reading| r.is_control() || !own(r.freq_hz);
        let n = (self.kept.len(), self.scan.len());
        self.kept.retain(|x| stays(&x.reading));
        self.scan.retain(stays);
        self.unsaved |= self.kept.len() != n.0;
        self.unshown |= (self.kept.len(), self.scan.len()) != n;
    }

    /// Whether a signal at `hz` is on the list, or found by the scan under way.
    fn lists(&self, hz: f64) -> bool {
        self.kept.iter().map(|x| x.reading.freq_hz).chain(self.scan.iter().map(|r| r.freq_hz)).any(|f| same_signal(f, hz))
    }

    /// The channel a signal heard at `hz` is on the list by (what its codes are kept by): one listed keeps its own.
    pub fn channel(&self, hz: f64) -> f64 {
        nearest(&self.kept, hz).map_or_else(|| channel_hz(hz), |i| self.kept[i].reading.freq_hz)
    }

    /// Dismiss the signal at `freq_hz`, or (`on` false) take that back. False: none there.
    pub fn ignore(&mut self, freq_hz: f64, on: bool) -> bool {
        let i = match nearest(&self.kept, freq_hz) {
            Some(i) => i,
            // (Of the scan under way: on the list from now, heard when the scan ends.)
            None => {
                let Some(r) = self.scan.iter().find(|r| same_signal(r.freq_hz, freq_hz)) else { return false };
                self.kept.push(Found { reading: r.clone(), heard: 0, first_ms: self.scan_ms, last_ms: self.scan_ms, ignored: false, dry: 0 });
                self.kept.len() - 1
            }
        };
        if self.kept[i].ignored != on {
            self.kept[i].ignored = on;
            (self.unsaved, self.unshown) = (true, true);
        }
        true
    }

    /// The JSON to save, when there is news since the last call.
    pub fn take_unsaved(&mut self) -> Option<String> {
        std::mem::take(&mut self.unsaved).then(|| self.json().to_string())
    }

    /// Whether there is news for the interface since the last call.
    pub fn take_unshown(&mut self) -> bool {
        std::mem::take(&mut self.unshown)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heard(freq_hz: f64, kind: Kind, snr_db: f64) -> Reading {
        Reading::new(&Signal { kind, good: 10, ..Signal::unknown(freq_hz) }, snr_db, 12_500.0)
    }
    fn list(f: &FoundList) -> Vec<(f64, Kind, u32)> {
        f.items().iter().map(|x| (x.reading.freq_hz, x.reading.kind, x.heard)).collect()
    }

    #[test]
    fn a_scan_counts_a_signal_once_however_often_it_says_it() {
        let mut f = FoundList::default();
        // Heard, then read better, then the radio's error known: one signal, where it is.
        f.scan([heard(851_016_000.0, Kind::Other, 20.0)], |_| false, 1.0);
        f.scan([heard(851_016_000.0, Kind::Control, 20.0)], |_| false, 2.0);
        f.scan([heard(851_012_600.0, Kind::Control, 20.0)], |_| false, 3.0);
        assert_eq!(list(&f), [(851_012_500.0, Kind::Control, 1)]);
        assert!(f.take_unshown() && !f.take_unshown());
        f.scan([heard(851_012_600.0, Kind::Control, 20.0)], |_| false, 4.0);
        assert!(!f.take_unshown(), "nothing new");
        assert!(f.take_unsaved().is_none(), "kept when it's over");
        assert_eq!(f.end_scan().0.len(), 1);
        assert!(f.end_scan().0.is_empty());
        // Another scan: heard twice, and a worse reading of it doesn't take its place.
        f.scan([heard(851_012_400.0, Kind::P25, 30.0), heard(460_100_000.0, Kind::Dmr, 9.0)], |_| false, 5.0);
        f.end_scan();
        assert_eq!(list(&f), [(460_100_000.0, Kind::Dmr, 1), (851_012_500.0, Kind::Control, 2)]);
        assert_eq!(f.items()[1].last_ms, 5.0);
        // Another kind of system there now: it's that.
        f.scan([heard(851_012_500.0, Kind::Dmr, 9.0)], |_| false, 6.0);
        assert_eq!(list(&f)[1], (851_012_500.0, Kind::Dmr, 3));
    }

    /// A scan too short to hear whose a site is doesn't forget it; another kind of system there does.
    #[test]
    fn a_site_heard_without_its_name_keeps_it() {
        let site = |sys_id, snr| Reading { identity: SiteIdentity { sys_id, ..Default::default() }, ..heard(855_012_500.0, Kind::SmartNet, snr) };
        let mut f = FoundList::default();
        for (r, id) in [(site(Some(0x8209), 10.0), Some(0x8209)), (site(None, 30.0), Some(0x8209)), (site(Some(0x8210), 40.0), Some(0x8210)), (heard(855_012_500.0, Kind::Control, 9.0), None)] {
            f.scan([r], |_| false, 1.0);
            f.end_scan();
            assert_eq!(f.items()[0].reading.identity.sys_id, id);
        }
    }

    #[test]
    fn ignored_stays_ignored_and_the_list_comes_back_as_saved() {
        let mut f = FoundList::default();
        f.scan([heard(155_752_600.0, Kind::Nxdn, 20.0), heard(460_100_000.0, Kind::Dmr, 9.0)], |_| false, 1.0);
        assert!(f.ignore(155_752_500.0, true), "one of the scan under way");
        assert!(!f.ignore(170_000_000.0, true));
        assert_eq!(list(&f), [(155_752_500.0, Kind::Nxdn, 1), (460_100_000.0, Kind::Dmr, 1)], "still heard once, on VHF's raster");
        f.end_scan();
        let mut back = FoundList::load(&f.take_unsaved().unwrap());
        assert_eq!(back.items(), f.items());
        back.scan([heard(155_752_500.0, Kind::Nxdn, 40.0)], |_| false, 2.0);
        back.end_scan();
        assert!(back.items()[0].ignored);
        assert_eq!(back.items()[0].heard, 2);
        assert!(back.ignore(155_752_500.0, false) && !back.items()[0].ignored);
        assert!(FoundList::load("not json").items().is_empty());
        assert_eq!(FoundList::load(r#"[{"freqHz":1},{"from":"a later version"}]"#).items(), []);
    }

    #[test]
    fn a_full_list_forgets_the_unidentified_first_and_the_ignored_last() {
        let mut f = FoundList::default();
        f.scan([heard(400_000_000.0, Kind::Dmr, 9.0), heard(400_025_000.0, Kind::Dmr, 9.0)], |_| false, 1.0);
        f.ignore(400_000_000.0, true);
        f.end_scan();
        f.scan([heard(400_050_000.0, Kind::Other, 9.0)], |_| false, 2.0);
        f.end_scan();
        f.scan((0..MAX_FOUND - 1).map(|i| heard(410_000_000.0 + 25_000.0 * i as f64, Kind::Dmr, 9.0)), |_| false, 3.0);
        let left: Vec<f64> = f.items().iter().map(|x| x.reading.freq_hz).take(2).collect();
        assert_eq!(left, [400_000_000.0, 410_000_000.0]);
        assert_eq!(f.items().len(), MAX_FOUND);
    }

    #[test]
    fn a_conventional_channels_code_is_said_as_a_rows() {
        let mut r = heard(460e6, Kind::P25, 9.0);
        assert_eq!(r.code().as_deref(), Some(""));
        r.identity.nac = Some(0x293);
        assert_eq!(r.code().as_deref(), Some("NAC 293"));
        r.kind = Kind::Control;
        assert_eq!(r.code(), None);
        // Every kind that is a conventional channel's can say its code.
        for k in Kind::ALL {
            assert_eq!(heard(460e6, k, 9.0).code().is_some(), k.system().is_some_and(|(_, control)| !control), "{k:?}");
        }
    }

    /// Heard while recording: listened to until it's known, then for its codes, then only counted.
    #[test]
    fn a_signal_is_listened_to_until_theres_nothing_more_to_learn() {
        let hz = 460_100_000.0;
        let mut f = FoundList::default();
        assert_eq!(f.want(hz), Want::Listen(Receivers::ALL));
        f.hear(hz, None, false, true, 1.0);
        assert!(f.items().is_empty(), "never listened to: nothing to list");
        let other = || Some(heard(hz + 300.0, Kind::Other, 20.0));
        for i in 1..=TRIES {
            assert_eq!(f.want(hz), Want::Listen(Receivers::ALL), "try {i}");
            f.hear(hz, other(), false, true, 1.0);
        }
        assert_eq!((f.want(hz), list(&f)), (Want::Count, vec![(hz, Kind::Other, TRIES)]));
        // A scan names it: its codes are wanted, by its own receiver.
        f.scan([heard(hz, Kind::Dmr, 20.0)], |_| false, 2.0);
        f.end_scan();
        assert!(matches!(f.want(hz), Want::Listen(r) if r.dmr && !r.p25 && !r.analog));
        f.hear(hz, Some(heard(hz, Kind::Dmr, 20.0)), true, true, 3.0);
        for _ in 0..DRY {
            assert!(matches!(f.want(hz), Want::Listen(_)));
            f.hear(hz, Some(heard(hz, Kind::Dmr, 20.0)), false, true, 4.0);
        }
        assert_eq!(f.want(hz), Want::Count);
        // Still up isn't heard again; ignored, nothing is wanted of it.
        let n = f.items()[0].heard;
        f.hear(hz, None, false, false, 9.0);
        assert_eq!((f.items()[0].heard, f.items()[0].last_ms), (n, 9.0));
        f.ignore(hz, true);
        assert_eq!(f.want(hz), Want::Nothing);
        // A control channel has said it all.
        f.hear(851_012_500.0, Some(heard(851_012_500.0, Kind::Control, 20.0)), false, true, 9.0);
        assert_eq!(f.want(851_012_500.0), Want::Count);
    }

    /// Known as one kind and heard as another since: told at once, on the raster it was, and its codes are listened for.
    #[test]
    fn another_kind_on_a_known_frequency_is_news() {
        let hz = 460_100_000.0;
        let mut f = FoundList::default();
        f.hear(hz, Some(heard(hz, Kind::P25, 30.0)), true, true, 1.0);
        for _ in 0..DRY {
            f.hear(hz, Some(heard(hz, Kind::P25, 30.0)), false, true, 2.0);
        }
        assert!(f.take_unshown() && f.want(hz) == Want::Count);
        f.hear(hz, Some(heard(hz + 400.0, Kind::Fm, 9.0)), false, true, 3.0);
        assert!(f.take_unshown(), "a P25 frequency now FM");
        assert_eq!((list(&f)[0].1, f.items()[0].reading.freq_hz), (Kind::Fm, hz));
        assert!(matches!(f.want(hz), Want::Listen(_)));
        // The same from a scan: there is more to listen for again.
        for _ in 0..DRY {
            f.hear(hz, Some(heard(hz, Kind::Fm, 9.0)), false, true, 4.0);
        }
        assert_eq!(f.want(hz), Want::Count);
        f.scan([heard(hz, Kind::Dmr, 9.0)], |_| false, 5.0);
        f.end_scan();
        assert!(matches!(f.want(hz), Want::Listen(r) if r.dmr));
    }

    #[test]
    fn a_channel_a_system_grants_leaves_the_list_and_a_neighbours_control_channel_doesnt() {
        let mut f = FoundList::default();
        f.hear(851_100_000.0, Some(heard(851_100_000.0, Kind::P25, 20.0)), true, true, 1.0);
        f.hear(851_200_000.0, Some(heard(851_200_000.0, Kind::Control, 20.0)), false, true, 1.0);
        f.owned(|hz| hz < 852e6);
        assert_eq!(list(&f), [(851_200_000.0, Kind::Control, 1)]);
    }

    /// A busy band's counts are shown now and then; news at once.
    #[test]
    fn counts_are_shown_now_and_then() {
        let hz = 460_100_000.0;
        let mut f = FoundList::default();
        f.hear(hz, Some(heard(hz, Kind::Fm, 20.0)), true, true, 1_000.0);
        assert!(f.take_unshown());
        f.hear(hz, None, false, true, 2_000.0);
        assert!(!f.take_unshown());
        f.hear(hz, None, false, true, 12_000.0);
        assert!(f.take_unshown());
    }

    #[test]
    fn channels_are_on_their_bands_raster() {
        assert_eq!([155_752_600.0, 460_103_000.0, 851_011_900.0, 118_008_000.0, 118_016_900.0].map(channel_hz), [155_752_500.0, 460_100_000.0, 851_012_500.0, 118_008_333.0, 118_016_667.0]);
        // On any band a channel is whole Hz, and its own channel: what's added, listed and looked up is one number.
        for hz in (25_000_000..1_300_000_000).step_by(1_234_567).chain((117_990_000..137_010_000).step_by(1_237)) {
            let c = channel_hz(hz as f64);
            assert_eq!((c.fract(), channel_hz(c)), (0.0, c), "{hz}");
        }
    }

    /// The interface's distance between two frequencies of one signal is the recorder's.
    #[test]
    fn the_webs_same_signal_is_this() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/src/signals.gen.ts");
        let ts = format!("// Written from the recorder's rule (trunk-core identify.rs, SAME_SIGNAL_HZ): don't edit.\n// `TRP_WRITE=1 cargo test -p trunk-app the_webs_same_signal_is_this` writes it again.\n\n/** Two carriers closer than this, Hz, are one signal: ask `sameSignal` (config.ts). */\nexport const SAME_SIGNAL_HZ = {};\n", trunk_core::identify::SAME_SIGNAL_HZ);
        if std::env::var_os("TRP_WRITE").is_some() {
            std::fs::write(&path, &ts).unwrap();
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap_or_default(), ts, "web/src/signals.gen.ts is out of date: TRP_WRITE=1 cargo test -p trunk-app the_webs_same_signal_is_this");
    }
}
