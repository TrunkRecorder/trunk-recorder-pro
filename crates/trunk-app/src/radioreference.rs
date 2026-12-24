//! What an interface is told of RadioReference (the recorder asks it: trunk-pro's
//! `radioreference`): whose login is kept, the systems with a System ID, and
//! how each linked system's last update went, and a system as RadioReference has it (to add
//! it). Never the login itself.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use trunk_core::trunk::{Merged, RowChange, SiteId, SystemId, Talkgroup, TalkgroupRow};
use trunk_recorder_plugin::SiteIdentity;

use crate::config::SystemKind;
use crate::sites::ListedSite;

/// Whose a login is, and until when it's premium (as RadioReference writes the date).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Account {
    pub username: String,
    pub premium_until: String,
}

/// A RadioReference trunked system, as a search by System ID finds it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Found {
    /// Its number there (the one in its page's address).
    pub sid: u32,
    pub name: String,
    pub city: String,
    /// When it was last changed there ("": not said).
    pub updated: String,
}

/// What a system has taken from RadioReference, and how its last try went.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Updated {
    /// The trunked system taken from (0: a conventional system's, from `subcats`).
    pub sid: u32,
    /// The subcategories a conventional system's channels were taken from.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub subcats: Vec<u32>,
    /// When it was last tried (Unix s).
    pub at: u64,
    /// When it was last taken (Unix s; 0: never): `at`, unless that one failed.
    pub succeeded_at: u64,
    /// What it did, when it was last taken, to the talkgroups (a conventional system's: to its
    /// channels; none are renamed or dropped, only added).
    pub merged: Merged,
    /// Sites given RadioReference's names (or renamed as it renamed them).
    pub sites_named: usize,
    /// Why the last try didn't (the talkgroups, the sites and the link are as they were).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// RadioReference as the recorder has it now: the login's account (none: signed out),
/// whether this build has an app key (else a sign-in gives one), and each linked
/// system's last update, by its id.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Status {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<Account>,
    pub app_key: bool,
    pub updates: BTreeMap<SystemId, Updated>,
}

/// One of a RadioReference site's frequencies.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RrFreq {
    pub hz: u64,
    /// Its logical channel number there (EDACS's, LTR's, DMR's), when it gives one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lcn: Option<u16>,
    /// Marked a control channel (or an alternate one).
    pub control: bool,
    /// DMR: its colour code, when given.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color_code: Option<u8>,
}

/// One of a RadioReference system's sites.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RrSite {
    pub rfss: Option<u8>,
    pub site: Option<u16>,
    pub nac: Option<u16>,
    pub name: String,
    /// Where it is, when RadioReference says.
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    /// Its frequencies, control and voice.
    pub freqs: Vec<RrFreq>,
    /// SmartNet 800 MHz: rebanded, or a splinter band plan.
    pub rebanded: bool,
    pub splinter: bool,
}

impl RrSite {
    /// It as a site of a system of `kind` to find among yours ([`crate::sites::sites_listed`]): the control channels it
    /// marks, its other frequencies, and its numbers where they're what the site says of itself on the air (P25's; the other kinds' are
    /// RadioReference's own).
    pub fn listed(&self, kind: SystemKind) -> ListedSite {
        let expect = SiteIdentity { rfss: self.rfss.map(u32::from), site: self.site.map(u32::from), nac: self.nac, ..Default::default() };
        let hz = |control| self.freqs.iter().filter(|f| f.control == control).map(|f| f.hz as f64).collect();
        ListedSite {
            directory_id: String::new(),
            expect: if kind == SystemKind::P25 { expect } else { Default::default() },
            control_channels_hz: hz(true),
            unmarked_hz: hz(false),
        }
    }
}

/// One of a RadioReference system's System IDs (P25's with its WACN).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RrSysId {
    pub sys_id: u32,
    pub wacn: Option<u32>,
}

/// A RadioReference trunked system: what it is, its sites and its talkgroups.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RrSystem {
    pub sid: u32,
    pub name: String,
    pub city: String,
    /// What RadioReference calls its kind ("Project 25 Phase II", "Motorola Type II Smartzone").
    pub rr_type: String,
    /// The recorder's kind of system it is (`p25`, `smartnet`, `dmr`, `nxdn`, `edacs`, `ltr`,
    /// `tetra`); none: one this recorder doesn't know by RadioReference's words.
    pub kind: Option<String>,
    /// NXDN: `typeC` or `typeD`, when RadioReference says.
    pub nxdn_type: Option<String>,
    pub sys_ids: Vec<RrSysId>,
    pub sites: Vec<RrSite>,
    pub talkgroups: Vec<Talkgroup>,
}

/// A site an update names.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SiteNamed {
    /// Its id in the config.
    pub site: SiteId,
    /// What it's called now (its system's short name, when it has no name of its own).
    pub was: String,
    /// What it would be: RadioReference's name, numbered when another site or system has it.
    pub name: String,
}

/// What taking a system's names from RadioReference would do (`radioReferencePreview`):
/// nothing of it is kept.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Preview {
    pub sid: u32,
    /// The RadioReference system's name and city: is it the right one?
    pub name: String,
    pub city: String,
    pub merged: Merged,
    /// Each talkgroup added, renamed, kept as the user's or removed.
    pub changes: Vec<RowChange>,
    /// The whole list as it would be, each row with where it's from (`setTalkgroups` takes it).
    pub talkgroups: Vec<TalkgroupRow>,
    /// The sites it would name.
    pub sites: Vec<SiteNamed>,
}
