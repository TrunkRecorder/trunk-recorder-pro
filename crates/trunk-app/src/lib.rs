//! The app layer shared by the desktop app (`trunk-pro`) and the web build
//! (`trunk-web`): the config, conventional channel CSVs, a
//! platform-independent recording [`Session`] and the first-run
//! [`survey`] that finds a system.

#[macro_use]
mod choice;
pub mod backoff;
pub mod calls;
pub mod channels;
pub mod config;
pub mod delay;
pub mod ekc;
pub mod facts;
pub mod filename;
pub mod files;
pub mod found;
pub mod gain;
pub mod heard;
pub mod homes;
pub mod keys;
pub mod licenses;
pub mod limits;
pub mod log;
pub mod migrate;
pub mod place;
pub mod plugins;
pub mod problems;
pub mod profile;
pub mod protocol;
pub mod radioreference;
pub mod rates;
pub mod retired;
pub mod samples;
pub mod saving;
pub mod session;
pub mod share;
pub mod sites;
pub mod stats;
pub mod survey;
pub mod tags;
pub mod taps;
#[cfg(not(target_arch = "wasm32"))]
pub mod tetra_codec;
pub mod tune;
pub mod versions;

pub use config::Config;
pub use session::{Feeder, Output, PluginTopics, Session};
