//! Plugins for Trunk Recorder Pro.
//!
//! A plugin is a program of its own that the recorder starts, sends events to
//! (calls starting, ending and landing on disk; radios registering; live
//! audio; status) and stops. It only watches: nothing it does changes what is
//! recorded. The [`protocol`] is JSON lines over stdin/stdout, so a plugin
//! can be written in anything; this crate is the Rust side of it.
//!
//! ```no_run
//! use trunk_recorder_plugin::{ConcludedCall, Host, Manifest, NoConfig, Outcome, Plugin, Setup, Topic};
//!
//! struct Hello { host: Host }
//!
//! impl Plugin for Hello {
//!     type Config = NoConfig;
//!     type SystemConfig = NoConfig;
//!     fn manifest() -> Manifest {
//!         Manifest { name: "Hello".into(), subscribe: vec![Topic::CallConcluded], ..trunk_recorder_plugin::manifest!() }
//!     }
//!     fn start(host: Host, _: Setup<NoConfig, NoConfig>) -> Result<Self, String> {
//!         Ok(Hello { host })
//!     }
//!     fn call_concluded(&mut self, call: ConcludedCall) {
//!         self.host.info(format!("TG {} for {} ms", call.call.talkgroup, call.call.audio_ms()));
//!         self.host.call_result(&call.path, Outcome::Ok, "", "");
//!     }
//! }
//!
//! fn main() {
//!     trunk_recorder_plugin::run::<Hello>();
//! }
//! ```

// (The recorder matches talkgroups as plugins do: its plugin delays.)
pub mod fate;
pub mod filter;
pub mod health;
pub mod http;
mod multipart;
pub mod problem;
pub mod product;
pub mod protocol;
pub mod tap;
pub mod topic;
pub mod unit;
#[cfg(feature = "sdk")]
mod queue;
#[cfg(feature = "sdk")]
pub mod schema;
#[cfg(feature = "sdk")]
mod sdk;
#[cfg(feature = "sdk")]
pub mod testing;
pub use fate::{fates, CallEnd, CallLoss, CopyFate, CopyFateInfo, FateInfo, Fates, NotRecorded, NotSaved};
pub use filter::{TalkgroupFilter, Talkgroups};
#[cfg(feature = "sdk")]
pub use queue::{Attempt, CallQueue, QueueOptions};

pub use multipart::Multipart;
pub use problem::{About, Problem, What};
pub use product::{AcarsMessage, Page, PageFormat, Product, ProductCall, ProductData, Segment, Transcript, PRODUCT_KINDS, PRODUCT_TOPIC};
pub use protocol::*;
pub use topic::Topic;
pub use unit::{UnitEvent, UnitWhat};
pub use tap::{AirFrame, Carries, FrameErrors, Tap, TapChunk, TapData, TapInfo, TapNote, TapSet, VoiceMode, TAPS, TAP_TOPIC};
#[cfg(feature = "sdk")]
pub use sdk::*;
