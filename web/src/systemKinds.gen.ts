// Written from the recorder's tables (trunk-app config.rs, SystemKind::info, Codec::ALL): don't edit.
// `TRP_WRITE=1 cargo test -p trunk-app the_webs_system_kinds_are_these` writes it again.

/** What each kind of system is, beside its name. */
export const SYSTEM_KINDS = {
  p25: { label: "P25", choice: "P25", watched: false, codecs: ["imbe", "ambe"], shareable: true, listenS: 5, siteFields: [{ key: "nac", label: "NAC", hex: true }, { key: "wacn", label: "WACN", hex: true }, { key: "sysId", label: "SysID", hex: true }, { key: "rfss", label: "RFSS", hex: false }, { key: "site", label: "Site", hex: false }], siteLock: [{ key: "nac", label: "NAC", hex: true }, { key: "wacn", label: "WACN", hex: true }, { key: "sysId", label: "SysID", hex: true }, { key: "rfss", label: "RFSS", hex: false }, { key: "site", label: "Site", hex: false }] },
  smartnet: { label: "SmartNet", choice: "SmartNet / SmartZone", watched: false, codecs: ["imbe"], shareable: true, listenS: 5, siteFields: [{ key: "sysId", label: "SysID", hex: true }, { key: "site", label: "Site", hex: false }], siteLock: [{ key: "sysId", label: "SysID", hex: true }, { key: "site", label: "Site", hex: false }] },
  dmr: { label: "DMR", choice: "DMR (trunked)", watched: true, codecs: ["ambe"], shareable: true, listenS: 60, siteFields: [{ key: "colorCode", label: "CC", hex: false }, { key: "network", label: "Network", hex: false }, { key: "site", label: "Site", hex: false }], siteLock: [{ key: "network", label: "Network", hex: false }, { key: "site", label: "Site", hex: false }] },
  nxdn: { label: "NXDN", choice: "NXDN (trunked)", watched: true, codecs: ["ambe"], shareable: true, listenS: 5, siteFields: [{ key: "sysId", label: "SysID", hex: true }, { key: "site", label: "Site", hex: false }, { key: "ran", label: "RAN", hex: false }], siteLock: [{ key: "sysId", label: "SysID", hex: true }, { key: "site", label: "Site", hex: false }] },
  edacs: { label: "EDACS", choice: "EDACS (analog / ProVoice)", watched: true, codecs: ["imbe"], shareable: false, listenS: 5, siteFields: [{ key: "site", label: "Site", hex: false }], siteLock: [{ key: "site", label: "Site", hex: false }] },
  ltr: { label: "LTR", choice: "LTR / LTR-Net / Passport", watched: true, codecs: [], shareable: false, listenS: 5, siteFields: [{ key: "site", label: "Site", hex: false }], siteLock: [{ key: "site", label: "Site", hex: false }] },
  tetra: { label: "TETRA", choice: "TETRA", watched: false, codecs: ["acelp"], shareable: false, listenS: 5, siteFields: [{ key: "mcc", label: "MCC", hex: false }, { key: "network", label: "Network", hex: false }, { key: "colorCode", label: "CC", hex: false }, { key: "site", label: "Site", hex: false }], siteLock: [{ key: "mcc", label: "MCC", hex: false }, { key: "network", label: "Network", hex: false }, { key: "site", label: "Site", hex: false }] },
} as const;

export type SystemKind = keyof typeof SYSTEM_KINDS;

/** The vocoders a site's or channel's frames are counted by (`voice/<codec>/…`), the recorder's `Codec::ALL`. */
export const CODECS = ["imbe", "ambe", "acelp"] as const;
