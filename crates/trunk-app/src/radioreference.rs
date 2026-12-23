//! What an interface is told of RadioReference (the recorder asks it: trunk-pro's
//! `radioreference`): whose login is kept, the systems with a System ID, and
//! how each linked system's last update went. Never the login itself.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use trunk_core::trunk::Merged;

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

/// How a system's last update from RadioReference went.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Updated {
    /// The trunked system taken from (0: a conventional system's, from `subcats`).
    pub sid: u32,
    /// The subcategories a conventional system's channels were taken from.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub subcats: Vec<u32>,
    /// When (Unix s).
    pub at: u64,
    /// What it did to the talkgroups (a conventional system's: to its channels; none are
    /// renamed or dropped, only added).
    pub merged: Merged,
    /// Sites given RadioReference's names (or renamed as it renamed them).
    pub sites_named: usize,
    /// Why it didn't (the list is as it was).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// RadioReference as the recorder has it now: the login's account (none: signed out),
/// whether this build has an app key (else a sign-in gives one), and each linked
/// system's last update, by short name.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Status {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<Account>,
    pub app_key: bool,
    pub updates: BTreeMap<String, Updated>,
}
