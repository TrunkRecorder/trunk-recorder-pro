// Radios as the recorder's `radios` message lists them, for tests: one found
// radio of any kind, a dongle as the RTL driver labels it, and the message
// with its drivers' state. `npm test`.
import type { DriverState, Drivers, FoundRadio, FromRecorder } from "./protocol.ts";

/** A radio its driver found, by its serial (`more`: caps, taken, openBy…). */
export const radio = (kind: FoundRadio["kind"], id: string, more: Partial<FoundRadio> = {}): FoundRadio => ({ kind, by: "serial", id, label: `${kind} · SN ${id}`, ...more });

/** A dongle as listed ("" no serial), labelled as the recorder's FoundRadio::rtl labels one. */
export const dongle = (serial: string, product = "RTL2838UHIDIR", more: Partial<FoundRadio> = {}): FoundRadio => ({ kind: "rtlsdr", by: "serial", id: serial, label: serial ? `${product} · SN ${serial}` : product, ...more });

/** A driver's state: loaded and not searched with, unless said. */
export const driver = (more: Partial<DriverState> = {}): DriverState => ({ available: true, detail: "built in", searched: false, ...more });

/** The `radios` message: `radios` found, every driver loaded unless `drivers` says otherwise. */
export function radiosMessage(radios: FoundRadio[], drivers: Partial<Drivers> = {}): FromRecorder {
  const d = driver();
  return { type: "radios", radios, drivers: { usrp: d, hackrf: d, airspy: d, hydrasdr: d, bladerf: d, soapy: { ...d, modules: null, searchPaths: [], servers: [] }, ...drivers } };
}
