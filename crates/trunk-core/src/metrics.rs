//! Measurement plumbing. The decoder's parts keep plain running counters and
//! current values in their own fields — no locks, no allocation, nothing on
//! the sample path beyond an increment — and say what they are when asked
//! ([`Instrumented::report`]), about once a second. Rates, history, storage
//! and presentation belong to whoever asks (trunk-app's `stats`), not to them.
//!
//! Names are short, `/`-separated and stable: they become series keys
//! (`sys/<shortName>/cc/good`), so renaming one loses its history.

/// Where an [`Instrumented`] part reports to.
pub trait Sink {
    /// A running total (it only grows, but may restart from 0 when the part
    /// is replaced: a control channel retuned). The reader makes rates of it.
    fn counter(&mut self, name: &str, total: u64);
    /// A current value (a level, an estimate). Non-finite values are dropped.
    fn gauge(&mut self, name: &str, value: f64);
}

/// A part that can say what it has measured.
pub trait Instrumented {
    fn report(&self, sink: &mut dyn Sink);
}

/// A sink that puts `prefix/` before every name.
pub struct Scoped<'a> {
    prefix: String,
    inner: &'a mut dyn Sink,
    name: String,
}

impl<'a> Scoped<'a> {
    pub fn new(inner: &'a mut dyn Sink, prefix: impl Into<String>) -> Scoped<'a> {
        Scoped { prefix: prefix.into(), inner, name: String::new() }
    }

    fn key(&mut self, name: &str) -> &str {
        self.name.clear();
        self.name.push_str(&self.prefix);
        self.name.push('/');
        self.name.push_str(name);
        &self.name
    }
}

impl Sink for Scoped<'_> {
    fn counter(&mut self, name: &str, total: u64) {
        let k = self.key(name).to_string();
        self.inner.counter(&k, total);
    }
    fn gauge(&mut self, name: &str, value: f64) {
        if value.is_finite() {
            let k = self.key(name).to_string();
            self.inner.gauge(&k, value);
        }
    }
}

/// A series key's part: no `/` (it separates parts), trimmed.
pub fn key_part(s: &str) -> String {
    s.trim().replace('/', "_")
}

/// Where system `short_name`'s series go: `sys/<short name>`, and its
/// series under it (`sys/<short name>/calls`…).
pub fn system_key(short_name: &str) -> String {
    format!("sys/{}", key_part(short_name))
}

/// A radio as its series and a source's events know it: its kind (a source's `type`, "rtlsdr")
/// and the serial it opened, or a radio on the network's address.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Device {
    pub kind: String,
    #[serde(flatten)]
    pub id: DeviceId,
}

/// What tells a radio apart from others of its kind: `{"serial": …}` or `{"address": …}`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum DeviceId {
    Serial(String),
    /// A radio on the network's (`host:port`, a stream's host and path), without a login.
    Address(String),
}

impl Device {
    /// Its series' key: `src/<kind>-<serial or address>`, each a key part ([`key_part`]): `src/rtlsdr-200`.
    fn key(&self) -> String {
        let (DeviceId::Serial(id) | DeviceId::Address(id)) = &self.id;
        format!("src/{}-{}", key_part(&self.kind), key_part(id))
    }
}

/// Where each of `sources` (each its number and its radio) has its series (`src/…`, and its series under
/// it: `src/rtlsdr-200/dropped`…): its radio's ([`Device::key`]), so a radio's history follows it to
/// another row or order and another radio in the row starts its own; or its number, `src/<id>`, for one
/// with no radio to go by (a capture file, a radio that gives no serial) and for every one of those that
/// would share a radio's key (two dongles that both say serial 00000001), so no two share one. A radio
/// given as None isn't known yet (not opened: nothing to record), and has no key.
pub fn source_keys(sources: &[(crate::trunk::SourceId, Option<Option<&Device>>)]) -> Vec<Option<String>> {
    let keys: Vec<Option<String>> = sources.iter().map(|(_, d)| d.map(|d| d.map(Device::key).unwrap_or_default())).collect();
    sources
        .iter()
        .zip(&keys)
        .map(|((id, _), k)| {
            let k = k.as_ref()?;
            let shared = keys.iter().filter(|o| o.as_ref() == Some(k)).count() > 1;
            Some(if k.is_empty() || shared { format!("src/{id}") } else { k.clone() })
        })
        .collect()
}

/// Where conventional frequency `hz` of system `short_name` has its series:
/// `sys/<short name>/ch/<Hz>`.
pub fn channel_key(short_name: &str, hz: f64) -> String {
    format!("{}/ch/{}", system_key(short_name), hz.round() as u64)
}

/// |X|² per FFT bin (the channelizer's units) as dBFS, for an `n`-point FFT.
pub fn bin_dbfs(power: f64, n: usize) -> f64 {
    10.0 * (power / (n as f64 * n as f64) + 1e-14).log10()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Collect(Vec<(String, f64)>);
    impl Sink for Collect {
        fn counter(&mut self, name: &str, total: u64) {
            self.0.push((name.to_string(), total as f64));
        }
        fn gauge(&mut self, name: &str, value: f64) {
            self.0.push((name.to_string(), value));
        }
    }

    #[test]
    fn scopes_nest_and_drop_non_finite_gauges() {
        let mut c = Collect::default();
        {
            let mut a = Scoped::new(&mut c, "sys/dcfd");
            let mut b = Scoped::new(&mut a, "cc");
            b.counter("good", 7);
            b.gauge("sep", f64::INFINITY);
            b.gauge("offset", -12.5);
        }
        assert_eq!(c.0, vec![("sys/dcfd/cc/good".to_string(), 7.0), ("sys/dcfd/cc/offset".to_string(), -12.5)]);
        assert_eq!(key_part(" file a/b.cu8 "), "file a_b.cu8");
    }

    /// A source's series go by its radio (its kind and serial, or its address), each part a key
    /// part; by its number with no radio to go by, or when another would have the same key; and
    /// nowhere before its radio is known.
    #[test]
    fn a_source_is_keyed_by_its_radio_unless_it_has_none_or_shares_one() {
        use crate::trunk::SourceId;
        let dev = |kind: &str, id: DeviceId| Device { kind: kind.into(), id };
        let sn = |s: &str| DeviceId::Serial(s.into());
        let (a, b) = (dev("rtlsdr", sn("200")), dev("airspy", sn(" 2C8 / 1 ")));
        let (net, stream) = (dev("spyserver", DeviceId::Address("pi.local:5555".into())), dev("stream", DeviceId::Address("feeds.example.com/123".into())));
        let keys = source_keys(&[(SourceId(1), Some(Some(&a))), (SourceId(2), Some(Some(&b))), (SourceId(3), Some(Some(&net))), (SourceId(4), Some(Some(&stream))), (SourceId(5), Some(None)), (SourceId(6), None)]);
        let want = ["src/rtlsdr-200", "src/airspy-2C8 _ 1", "src/spyserver-pi.local:5555", "src/stream-feeds.example.com_123", "src/5"];
        assert_eq!(keys, want.iter().map(|k| Some(k.to_string())).chain([None]).collect::<Vec<_>>());
        // Two dongles that say one serial: both by their numbers; another kind's same serial is another radio.
        let (one, two, hack) = (dev("rtlsdr", sn("00000001")), dev("rtlsdr", sn("00000001")), dev("hackrf", sn("00000001")));
        let keys = source_keys(&[(SourceId(7), Some(Some(&one))), (SourceId(8), Some(Some(&two))), (SourceId(9), Some(Some(&hack))), (SourceId(10), None)]);
        assert_eq!(keys, [Some("src/7".to_string()), Some("src/8".into()), Some("src/hackrf-00000001".into()), None]);
    }
}
