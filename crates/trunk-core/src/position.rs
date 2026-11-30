//! A radio's GPS position, sent while it talks, as any protocol's decoder
//! hands it to the engine ([`crate::trunk::voice::TrackerOut::Position`]).
//! The decoders: P25 (Motorola, L3Harris) in [`crate::p25::gps`],
//! DMR (standard, Hytera) in [`crate::dmr::gps`].

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Position {
    pub unit: u32,
    /// Decimal degrees, north and east positive.
    pub lat: f64,
    pub lon: f64,
    /// Which decoder ("MotoP25_FDMA", "HarrisP25_TDMA", …).
    pub source: &'static str,
}

impl Position {
    /// Radio `unit`'s position if it is believable: a radio (not 0, none), on the globe, and not
    /// the 0, 0 of no fix. The one check every decoder's position goes through.
    pub fn new(unit: u32, lat: f64, lon: f64, source: &'static str) -> Option<Position> {
        (unit != 0 && lat.abs() <= 90.0 && lon.abs() <= 180.0 && (lat, lon) != (0.0, 0.0)).then_some(Position { unit, lat, lon, source })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_position_is_believable() {
        assert!(Position::new(7, 38.9, -77.0, "x").is_some());
        for (unit, lat, lon) in [(0, 38.9, -77.0), (7, 0.0, 0.0), (7, 90.5, 0.0), (7, 0.0, -180.5), (7, f64::NAN, 0.0)] {
            assert_eq!(Position::new(unit, lat, lon, "x"), None, "{unit} {lat} {lon}");
        }
        assert!(Position::new(7, 0.0, 5.0, "x").is_some() && Position::new(7, -90.0, 180.0, "x").is_some());
    }
}
