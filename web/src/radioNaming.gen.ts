// Written from the recorder's cases (trunk-app config.rs, RADIO_NAMING): don't edit.
// `TRP_WRITE=1 cargo test -p trunk-app the_webs_radio_naming_cases_are_these` writes it again.

/** A source of `kind` named `named` among those `found` takes the one at `takes` (null: none), as the recorder's `Takes` picks it. */
export const RADIO_NAMING: { kind: string; found: string[]; named: string; takes: number | null; why: string }[] = [
  { kind: "airspy", found: ["0000000000000001", "735863DC2F650AE3"], named: "735863DC2F650AE3", takes: 1, why: "as its driver lists it" },
  { kind: "airspy", found: ["0000000000000001", "735863DC2F650AE3"], named: "0x735863DC2F650AE3", takes: 1, why: "as airspy_info prints it" },
  { kind: "airspy", found: ["0000000000000001", "735863DC2F650AE3"], named: "0X735863dc2f650ae3", takes: 1, why: "in any case" },
  { kind: "airspy", found: ["0000000000000001", "735863DC2F650AE3"], named: " 735863DC2F650AE3 ", takes: 1, why: "with spaces round it" },
  { kind: "airspy", found: ["0000000000000001", "735863DC2F650AE3"], named: "0x1", takes: 0, why: "without its leading zeros" },
  { kind: "airspy", found: ["0000000000000001", "735863DC2F650AE3"], named: "0x2", takes: null, why: "a serial none has" },
  { kind: "airspy", found: ["0000000000000001", "735863DC2F650AE3"], named: "", takes: 0, why: "the first found" },
  { kind: "hydrasdr", found: ["1A2B3C4D5E6F7081"], named: "0x1A2B3C4D5E6F7081", takes: 0, why: "as hydrasdr_info prints it" },
  { kind: "hydrasdr", found: ["1A2B3C4D5E6F7081"], named: "1a2b3c4d5e6f7081", takes: 0, why: "in any case" },
  { kind: "hackrf", found: ["000000000000000088869dc2386a1b2f", "0000000000000000457863c82b6e4a5f"], named: "0000000000000000457863c82b6e4a5f", takes: 1, why: "as its driver lists it and hackrf_info prints it" },
  { kind: "hackrf", found: ["000000000000000088869dc2386a1b2f", "0000000000000000457863c82b6e4a5f"], named: "457863C82B6E4A5F", takes: 1, why: "without its leading zeros" },
  { kind: "hackrf", found: ["000000000000000088869dc2386a1b2f", "0000000000000000457863c82b6e4a5f"], named: "0x0000000000000000457863c82b6e4a5f", takes: 1, why: "with 0x" },
  { kind: "bladerf", found: ["9f00ab12cd34ef56789a0b1c2d3e4f50", "00a1b2c3d4e5f60718293a4b5c6d7e8f"], named: "00a1b2c3d4e5f60718293a4b5c6d7e8f", takes: 1, why: "as libbladeRF lists it" },
  { kind: "bladerf", found: ["9f00ab12cd34ef56789a0b1c2d3e4f50", "00a1b2c3d4e5f60718293a4b5c6d7e8f"], named: "00a1b2c3", takes: 1, why: "by the start of its serial, as bladeRF-cli -p's label shows it" },
  { kind: "bladerf", found: ["9f00ab12cd34ef56789a0b1c2d3e4f50", "00a1b2c3d4e5f60718293a4b5c6d7e8f"], named: "0xA1B2", takes: 1, why: "its start, with 0x, in any case, without leading zeros" },
  { kind: "bladerf", found: ["9f00ab12cd34ef56789a0b1c2d3e4f50", "00a1b2c3d4e5f60718293a4b5c6d7e8f"], named: "f12ce103", takes: null, why: "a start none has" },
  { kind: "rtlsdr", found: ["00000001", "00000102"], named: "00000102", takes: 1, why: "as rtl_test prints it" },
  { kind: "rtlsdr", found: ["00000001", "00000102"], named: "102", takes: null, why: "an RTL-SDR's serial is text: its zeros count" },
  { kind: "rtlsdr", found: ["12", "0x12"], named: "0x12", takes: 1, why: "and 0x is part of it" },
];
