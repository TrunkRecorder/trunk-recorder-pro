//! Demodulator initialization and complete hardware configuration.

use crate::{
    DeviceDescriptor, DirectSampling, Error, GainConfig, Result,
    config::Settings,
    protocol::{Com, DROPPED_BLOCKS, DROPPED_BLOCK_SAMPLES},
    tuners::{Output, Tuner, XTAL_HZ},
    usb::ControlBackend,
};

const DEMOD_INIT: &[(u8, u8, u16, usize)] = &[
    (1, 1, 20, 1),
    (1, 1, 16, 1),
    (1, 21, 0, 1),
    (1, 22, 0, 1),
    (1, 23, 0, 1),
    (1, 24, 0, 1),
    (1, 25, 0, 1),
    (1, 26, 0, 1),
    (1, 27, 0, 1),
    (1, 28, 202, 1),
    (1, 29, 220, 1),
    (1, 30, 215, 1),
    (1, 31, 216, 1),
    (1, 32, 224, 1),
    (1, 33, 242, 1),
    (1, 34, 14, 1),
    (1, 35, 53, 1),
    (1, 36, 6, 1),
    (1, 37, 80, 1),
    (1, 38, 156, 1),
    (1, 39, 13, 1),
    (1, 40, 113, 1),
    (1, 41, 17, 1),
    (1, 42, 20, 1),
    (1, 43, 113, 1),
    (1, 44, 116, 1),
    (1, 45, 25, 1),
    (1, 46, 65, 1),
    (1, 47, 165, 1),
    (0, 25, 5, 1),
    (1, 147, 240, 1),
    (1, 148, 15, 1),
    (1, 17, 0, 1),
    (1, 4, 0, 1),
    (0, 97, 96, 1),
    // The start bit stays clear until the stream starts ([`Hardware::output`]).
    (0, 6, 0, 1),
    (1, 177, 27, 1),
    (0, 13, 131, 1),
];

/// Values quantized to the receiver's integer dividers.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Applied {
    pub frequency_hz: u64,
    pub sample_rate_hz: u32,
}

/// Page 0 0x06's bit 7: the chip's output runs. Cleared, nothing more enters
/// the endpoint FIFO (sdr-rtl findings 19: unlike page 1 0x01 bit 2, the
/// "pause", it leaves the demodulator's signal state alone).
const START_BIT: u8 = 0x80;
/// After the start bit is cleared, before the FIFO is reset: its last packets out.
#[cfg(not(target_arch = "wasm32"))]
const DRAIN: std::time::Duration = std::time::Duration::from_millis(5);

/// How the demodulator takes its input: the registers that differ between
/// a tuner's low IF, a tuner's zero IF (I and Q at baseband: the E4000) and
/// direct sampling (the ADC alone).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct DemodInput {
    /// Page 1 0xB1: en_bbin (baseband in) with DC and IQ correction.
    en_bbin: u8,
    /// Page 0 0x08: the ADCs (0xcd: I and Q; 0x4d: I alone).
    adc: u8,
    /// Page 1 0x15: spectrum inversion.
    spec_inv: u8,
    /// Page 0 0x06 without the start bit (0x10: direct sampling's Q branch).
    output_mode: u8,
    /// Page 0 0x19: the stream's enable, with the digital AGC (0x25) or without.
    agc: u8,
}

impl DemodInput {
    /// A tuner's IF, librtlsdr's defaults for each.
    fn from(output: Output) -> Self {
        match output {
            Output::LowIf(_) => Self { en_bbin: 0x1a, adc: 0x4d, spec_inv: 1, output_mode: 0, agc: 5 },
            Output::ZeroIf => Self { en_bbin: 0x1b, adc: 0xcd, spec_inv: 0, output_mode: 0, agc: 5 },
        }
    }
    /// The ADC's I or Q branch alone, its gain the digital AGC's or none.
    fn direct(branch: DirectSampling, gain: GainConfig) -> Self {
        Self {
            en_bbin: 0x1a,
            adc: 0xcd,
            spec_inv: 0,
            output_mode: if branch == DirectSampling::I { 0 } else { 0x10 },
            agc: if gain == GainConfig::Auto { 0x25 } else { 5 },
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct Hardware {
    pub tuner: Option<Tuner>,
    pub valid: bool,
    pub receiving: bool,
    direct: bool,
    /// Page 0 0x06 without the start bit (0x10: direct sampling's Q branch).
    output_mode: u8,
    /// The settings last applied in full or in part, and what they gave.
    last: Option<(Settings, Applied)>,
}

impl Hardware {
    pub(crate) fn validate_device(
        &self,
        config: &Settings,
        descriptor: &DeviceDescriptor,
    ) -> Result<()> {
        config.validate()?;
        let upconverter = descriptor.board().upconverter();
        if config.frequency_hz < XTAL_HZ && config.direct_sampling == DirectSampling::Off && !upconverter {
            return Err(Error::invalid_config(
                "frequency_hz",
                "below 28.8 MHz requires Blog V4/V4L or direct sampling",
            ));
        }
        if upconverter && config.direct_sampling != DirectSampling::Off {
            return Err(Error::invalid_config(
                "direct_sampling",
                "Blog V4/V4L uses its upconverter; select Off",
            ));
        }
        Ok(())
    }
    /// Apply `config`: in full on first use (or after a failure), else only
    /// what changed — a retune writes the tuner alone, a gain change its gain
    /// registers alone: each control request served while samples flow costs
    /// samples (sdr-rtl findings 16), and a full configuration is ~70 of them.
    pub(crate) async fn configure<C: ControlBackend>(
        &mut self,
        control: &C,
        config: &Settings,
        descriptor: &DeviceDescriptor,
    ) -> Result<Applied> {
        self.validate_device(config, descriptor)?;
        let was_valid = std::mem::replace(&mut self.valid, false);
        let com = Com(control);
        let last = if was_valid { self.last.take() } else { None };
        let result = match last {
            Some((before, applied)) if only_tuner(&before, config) => self.change_inner(&com, &before, config, applied).await,
            last => {
                let rate_changed = last.is_none_or(|(b, _)| b.sample_rate_hz != config.sample_rate_hz);
                self.configure_inner(&com, config, descriptor, !was_valid, rate_changed).await
            }
        };
        // Always close the repeater on returned errors. Cancellation leaves the
        // hardware invalid; the next complete configuration reinitializes it.
        let close = com.i2c_gate(false).await;
        let result = result.and_then(|applied| close.map(|()| applied));
        self.valid = result.is_ok();
        if let Ok(applied) = result {
            self.last = Some((config.clone(), applied));
        }
        result
    }
    /// A retune and/or gain change through the tuner alone.
    async fn change_inner<C: ControlBackend>(
        &mut self,
        com: &Com<'_, C>,
        before: &Settings,
        config: &Settings,
        mut applied: Applied,
    ) -> Result<Applied> {
        let tuner = self.tuner.as_mut().ok_or(Error::UnsupportedTuner)?;
        com.i2c_gate(true).await?;
        if config.frequency_hz != before.frequency_hz {
            applied.frequency_hz = tuner.tune(com, config.frequency_hz).await?;
        }
        if config.gain != before.gain {
            tuner.set_gain(com, config.gain).await?;
        }
        Ok(applied)
    }
    async fn configure_inner<C: ControlBackend>(
        &mut self,
        com: &Com<'_, C>,
        config: &Settings,
        descriptor: &DeviceDescriptor,
        reinitialize: bool,
        rate_changed: bool,
    ) -> Result<Applied> {
        if reinitialize {
            com.usb_u8(0x2000, 0x09).await?;
            com.usb_u16(0x2158, 0x0200).await?;
            com.endpoint(false).await?;
            com.sys_write(0x300b, 0x22).await?;
            com.sys_write(0x3000, 0xe8).await?;
            for &(page, reg, value, width) in DEMOD_INIT {
                com.demod(page, reg, value, width).await?;
            }
            com.i2c_gate(true).await?;
            let kind = Tuner::detect(com).await?;
            let board = descriptor.board();
            if board.tuner().is_some_and(|tuner| tuner != kind) {
                return Err(Error::UnsupportedTuner);
            }
            self.tuner = Some(Tuner::new(kind, board));
            self.direct = false;
        }
        let crystal = corrected_crystal(config.correction_ppm);
        let tuner = self.tuner.as_mut().ok_or(Error::UnsupportedTuner)?;
        tuner.set_crystal_hz(crystal);
        let direct = config.frequency_hz < XTAL_HZ && config.direct_sampling != DirectSampling::Off;
        com.i2c_gate(true).await?;
        let opened = reinitialize || (self.direct && !direct);
        if opened {
            tuner.open(com).await?;
        }
        // While streaming, the start bit stays set through a reconfiguration.
        let start = if self.receiving && !reinitialize { START_BIT } else { 0 };
        let input = if direct { DemodInput::direct(config.direct_sampling, config.gain) } else { DemodInput::from(tuner.output()) };
        if direct && !self.direct {
            tuner.standby(com).await?;
        }
        com.demod(1, 0xb1, u16::from(input.en_bbin), 1).await?;
        com.demod(0, 0x08, u16::from(input.adc), 1).await?;
        com.demod(1, 0x15, u16::from(input.spec_inv), 1).await?;
        self.output_mode = input.output_mode;
        com.demod(0, 0x06, u16::from(self.output_mode | start), 1).await?;
        com.demod(0, 0x19, u16::from(input.agc), 1).await?;
        if !direct {
            tuner.set_gain(com, config.gain).await?;
        }
        self.direct = direct;
        // Sampling correction is applied by these registers, so the resampler
        // divider below must continue to use the nominal crystal frequency.
        let ppm = correction_word(config.correction_ppm);
        com.demod(1, 0x3e, (ppm >> 8) & 0x3f, 1).await?;
        com.demod(1, 0x3f, ppm & 0xff, 1).await?;
        let (ratio, sample_rate_hz) = sample_rate(config.sample_rate_hz);
        com.demod(1, 0x9f, (ratio >> 16) as u16, 2).await?;
        com.demod(1, 0xa1, ratio as u16, 2).await?;
        // The tuner's IF filters follow the rate (E4000; its open narrows them).
        if !direct && (opened || rate_changed) {
            tuner.set_bandwidth(com, u64::from(sample_rate_hz)).await?;
        }
        // Tuner accesses precede closing/resetting the repeater.
        let frequency_hz = if direct {
            config.frequency_hz
        } else {
            tuner.tune(com, config.frequency_hz).await?
        };
        let if_frequency = match tuner.output() {
            _ if direct => config.frequency_hz,
            Output::LowIf(hz) => hz,
            Output::ZeroIf => 0,
        };
        let word = if_word(if_frequency, crystal);
        com.demod(1, 0x19, ((word >> 16) & 0x3f) as u16, 1).await?;
        com.demod(1, 0x1a, ((word >> 8) & 0xff) as u16, 1).await?;
        com.demod(1, 0x1b, (word & 0xff) as u16, 1).await?;
        // The demodulator's soft reset, as librtlsdr does after a new rate —
        // only then: it also resets the signal state, which then takes
        // hundreds of ms to recover (sdr-rtl findings 19).
        if reinitialize || rate_changed {
            com.demod(1, 1, 0x14, 1).await?;
            com.demod(1, 1, 0x10, 1).await?;
        }
        com.gpio(0, config.bias_tee).await?;
        if reinitialize && self.receiving {
            self.arm(com).await?;
            self.output(com, true).await?;
        }
        Ok(Applied {
            frequency_hz: if direct {
                (((config.frequency_hz << 22) / crystal) * crystal) >> 22
            } else {
                frequency_hz
            },
            sample_rate_hz,
        })
    }
    /// Ready to start, with nothing flowing: the chip's dropped-block counter
    /// cleared and the endpoint released. Transfers are queued after this
    /// (to a held endpoint they would stall) and before the start bit (or
    /// the FIFO overflows before anything collects it).
    pub(crate) async fn arm<C: ControlBackend>(&mut self, com: &Com<'_, C>) -> Result<()> {
        com.usb_u8(DROPPED_BLOCKS, 0).await?;
        com.endpoint(true).await
    }
    /// Start the chip's output (after [`Hardware::arm`]: the start bit), or
    /// stop it: the start bit cleared, the FIFO's last packets out, the FIFO
    /// reset and the endpoint held, and the counter read while nothing flows.
    /// The samples the chip dropped since its start (at least: the counter
    /// stops at 255 blocks).
    pub(crate) async fn output<C: ControlBackend>(&mut self, com: &Com<'_, C>, on: bool) -> Result<u64> {
        if on {
            com.demod(0, 0x06, u16::from(self.output_mode | START_BIT), 1).await?;
            self.receiving = true;
            return Ok(0);
        }
        // Record the cleanup intent even if an operation fails or is canceled.
        self.receiving = false;
        com.demod(0, 0x06, u16::from(self.output_mode), 1).await?;
        #[cfg(not(target_arch = "wasm32"))]
        std::thread::sleep(DRAIN);
        com.endpoint(false).await?;
        let blocks = com.usb_read8(DROPPED_BLOCKS).await?;
        if blocks != 0 {
            com.usb_u8(DROPPED_BLOCKS, 0).await?;
        }
        Ok(u64::from(blocks) * DROPPED_BLOCK_SAMPLES)
    }
    /// Left as found: output stopped, the endpoint released (what Linux's DVB
    /// driver leaves held stalls every transfer of whatever opens it next,
    /// sdr-rtl findings 21), bias off, the tuner in standby, the ADCs off.
    pub(crate) async fn shutdown<C: ControlBackend>(&mut self, control: &C) -> Result<()> {
        let com = Com(control);
        let mut result = self.output(&com, false).await.map(drop);
        result = result.and(com.endpoint(true).await);
        // Bias cleanup is independent of tuner health.
        result = result.and(com.gpio(0, false).await);
        if let Some(tuner) = &mut self.tuner {
            let gate = com.i2c_gate(true).await;
            if gate.is_ok() {
                result = result.and(tuner.standby(&com).await);
            }
            result = result.and(gate);
        }
        result = result.and(com.i2c_gate(false).await);
        // ADC I/Q and PLL off, demodulator reset released.
        result = result.and(com.sys_write(0x3000, 0x20).await);
        self.valid = false;
        self.last = None;
        result
    }
}

/// Whether `after` differs from `before` only in what the tuner alone sets:
/// the frequency (outside direct sampling, either side) and the gain.
fn only_tuner(before: &Settings, after: &Settings) -> bool {
    let direct = |s: &Settings| s.frequency_hz < XTAL_HZ && s.direct_sampling != DirectSampling::Off;
    let same = Settings { frequency_hz: before.frequency_hz, gain: before.gain, ..after.clone() };
    same == *before && !direct(before) && !direct(after)
}

pub(crate) fn corrected_crystal(ppm: i32) -> u64 {
    (XTAL_HZ as i64 * (1_000_000 + i64::from(ppm)) / 1_000_000) as u64
}
pub(crate) fn correction_word(ppm: i32) -> u16 {
    (-((i64::from(ppm) * (1 << 24)).div_euclid(1_000_000)) & 0x3fff) as u16
}
/// The resampler word for `rate`, and the rate it gives. Below 0.3 MS/s the
/// ratio needs bit 28, which the registers don't hold: the chip takes it from
/// bit 27 (as librtlsdr reckons the rate it gets).
pub(crate) fn sample_rate(rate: u32) -> (u32, u32) {
    let ratio = ((XTAL_HZ << 22) / u64::from(rate)) as u32 & 0x0ffffffc;
    let runs = ratio | ((ratio & 0x0800_0000) << 1);
    (ratio, ((XTAL_HZ << 22) / u64::from(runs)) as u32)
}
fn if_word(hz: u64, crystal: u64) -> u32 {
    (-(((hz << 22) / crystal) as i64) & 0x3fffff) as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{TunerKind, test_support::FakeTransport};
    #[test]
    fn ppm_changes_correction_registers_without_changing_resampler_divider() {
        let control = FakeTransport::default();
        let descriptor = DeviceDescriptor {
            index: 0,
            vid: 0x0bda,
            pid: 0x2838,
            serial: None,
            manufacturer: None,
            product: None,
        };
        let mut hardware = Hardware::default();
        for ppm in [-488, -100, 0, 100, 488] {
            control.state.control_out_requests.lock().unwrap().clear();
            let config = Settings {
                correction_ppm: ppm,
                ..Settings::default()
            };
            let applied =
                futures_lite::future::block_on(hardware.configure(&control, &config, &descriptor))
                    .unwrap();
            assert_eq!(applied.sample_rate_hz, 2_048_000);
            assert_eq!(
                hardware.tuner.as_ref().unwrap().crystal_hz(),
                corrected_crystal(ppm)
            );
            let writes = control.state.control_out_requests.lock().unwrap();
            let register = |reg: u8| {
                writes
                    .iter()
                    .rev()
                    .find(|r| r.index == 0x11 && r.value == (u16::from(reg) << 8 | 0x20))
                    .unwrap()
                    .data
                    .as_slice()
            };
            // Osmocom's nominal 28.8 MHz / 2.048 MS/s divider is 0x03840000.
            assert_eq!(register(0x9f), [0x03, 0x84]);
            assert_eq!(register(0xa1), [0x00, 0x00]);
            let correction = (u16::from(register(0x3e)[0]) << 8) | u16::from(register(0x3f)[0]);
            assert_eq!(correction, correction_word(ppm));
        }
    }
    #[test]
    fn power_clock_precedes_demod_access_and_configuration_closes_i2c_gate() {
        let control = FakeTransport::default();
        let descriptor = DeviceDescriptor {
            index: 0,
            vid: 0x0bda,
            pid: 0x2838,
            serial: None,
            manufacturer: None,
            product: None,
        };
        let mut hardware = Hardware::default();
        let applied = futures_lite::future::block_on(hardware.configure(
            &control,
            &Settings::default(),
            &descriptor,
        ))
        .unwrap();
        assert_eq!(applied.sample_rate_hz, 2_048_000);
        assert!(applied.frequency_hz.abs_diff(100_000_000) < 100);
        let writes = control.state.control_out_requests.lock().unwrap();
        let clock = writes
            .iter()
            .position(|r| r.value == 0x3000 && r.data == [0xe8])
            .unwrap();
        let demod = writes.iter().position(|r| r.index < 0x20).unwrap();
        assert!(clock < demod);
        let last = writes.last().unwrap();
        assert_eq!(
            (last.value, last.index, last.data.as_slice()),
            (0x0120, 0x11, &[0x10][..])
        );
        assert!(hardware.valid);
    }
    /// Once configured, a retune writes the tuner alone and a gain change its
    /// gain registers alone (through the repeater); the demodulator's soft
    /// reset comes only with the first configuration and a new rate.
    #[test]
    fn a_retune_or_gain_change_writes_the_tuner_alone() {
        let control = FakeTransport::default();
        let descriptor = DeviceDescriptor { index: 0, vid: 0x0bda, pid: 0x2838, serial: None, manufacturer: None, product: None };
        let mut hardware = Hardware::default();
        let mut config = Settings::default();
        let mut apply = |config: &Settings| {
            control.state.control_out_requests.lock().unwrap().clear();
            futures_lite::future::block_on(hardware.configure(&control, config, &descriptor)).unwrap();
            control.state.control_out_requests.lock().unwrap().clone()
        };
        let soft_reset = |w: &[crate::protocol::OutRequest]| w.iter().any(|r| r.index == 0x11 && r.value == 0x0120 && r.data == [0x14]);
        // Demodulator writes other than the repeater's gate (page 1 0x01).
        let demod = |w: &[crate::protocol::OutRequest]| w.iter().filter(|r| r.index < 0x20 && !(r.index == 0x11 && r.value == 0x0120)).count();
        assert!(soft_reset(&apply(&config)), "first configuration");
        config.frequency_hz = 851_000_000;
        let w = apply(&config);
        assert_eq!(demod(&w), 0, "a retune: {w:?}");
        assert!(w.iter().any(|r| r.index == 0x610));
        config.gain = GainConfig::Manual(30.0);
        let w = apply(&config);
        assert_eq!(demod(&w), 0, "a gain change: {w:?}");
        assert!(!soft_reset(&w));
        config.correction_ppm = 3;
        let w = apply(&config);
        assert!(demod(&w) > 0 && !soft_reset(&w), "a new ppm: in full, no soft reset");
        config.sample_rate_hz = 2_400_000;
        assert!(soft_reset(&apply(&config)), "a new rate");
    }

    /// An E4000 dongle: zero IF in the demodulator (no IF shift, both ADCs, no
    /// inversion), its IF filters set to the rate, and tune/gain-only changes.
    #[test]
    fn e4000_configures_zero_if_and_follows_retunes() {
        use std::sync::atomic::Ordering;
        let control = FakeTransport::default();
        control.state.tuner_address.store(0xc8, Ordering::SeqCst);
        let descriptor = DeviceDescriptor { index: 0, vid: 0x0bda, pid: 0x2838, serial: None, manufacturer: None, product: None };
        let mut hardware = Hardware::default();
        let mut config = Settings { frequency_hz: 851_012_500, sample_rate_hz: 2_400_000, ..Settings::default() };
        let applied = futures_lite::future::block_on(hardware.configure(&control, &config, &descriptor)).unwrap();
        assert_eq!(hardware.tuner.as_ref().unwrap().kind(), TunerKind::E4000);
        assert!(851_012_500 - applied.frequency_hz < 500);
        {
            let writes = control.state.control_out_requests.lock().unwrap();
            let last = |page: u16, reg: u8| writes.iter().rev().find(|r| r.index == page | 0x10 && r.value == (u16::from(reg) << 8 | 0x20)).unwrap().data.clone();
            assert_eq!(last(1, 0xb1), [0x1b]);
            assert_eq!(last(0, 0x08), [0xcd]);
            assert_eq!(last(1, 0x15), [0]);
            for reg in [0x19, 0x1a, 0x1b] {
                assert_eq!(last(1, reg), [0], "IF register {reg:#x}");
            }
        }
        let e4k = |reg: u8| *control.state.tuner_registers.lock().unwrap().get(&reg).unwrap_or(&0);
        assert_eq!(e4k(0x11), (14 << 4) | 12, "IF filters at 2.4 MS/s");
        config.frequency_hz = 155_000_000;
        config.gain = GainConfig::Manual(29.0);
        control.state.control_out_requests.lock().unwrap().clear();
        let applied = futures_lite::future::block_on(hardware.configure(&control, &config, &descriptor)).unwrap();
        assert!(155_000_000 - applied.frequency_hz < 500);
        let writes = control.state.control_out_requests.lock().unwrap();
        assert!(writes.iter().all(|r| r.index == 0x610 || (r.index == 0x11 && r.value == 0x0120)), "tuner alone: {writes:?}");
        assert_eq!(e4k(0x14) & 0x0f, 13);
    }

    #[test]
    fn the_low_range_takes_bit_28_from_bit_27() {
        assert_eq!(sample_rate(256_000), (0x0c20_0000, 256_000), "112.5 × 2^22, exact");
        assert_eq!(sample_rate(1_024_000).0 & 0x0800_0000, 0, "the high range never sets bit 27");
    }

    #[test]
    fn divider_and_signed_correction_boundaries() {
        for ppm in [-488, -1, 0, 1, 488] {
            let word = correction_word(ppm);
            let signed = ((word << 2) as i16) >> 2;
            assert!((i64::from(signed) * 1_000_000 + i64::from(ppm) * (1 << 24)).abs() < 1_000_000);
            for rate in [225_001, 256_000, 300_000, 900_001, 1_024_000, 2_048_000, 2_400_000, 3_200_000] {
                let (ratio, actual) = sample_rate(rate);
                assert_eq!(ratio & 3, 0);
                assert!(ratio <= 0x0fff_fffc, "{rate}: fits the registers");
                assert!(actual >= rate && actual - rate < 2, "{rate}: runs at {actual}");
            }
        }
    }
}
