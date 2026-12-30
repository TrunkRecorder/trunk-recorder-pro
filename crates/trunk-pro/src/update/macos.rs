//! A Mac: the program is inside `Trunk Recorder Pro.app`, which the release's disk image holds.

use std::path::Path;

use super::install::Cannot;
use super::{Platform, Restart};

pub struct MacOs;

impl Platform for MacOs {
    fn cannot(&self, _program: &Path) -> Option<Cannot> {
        Some(Cannot::not_yet("a Mac"))
    }

    fn asset(&self, version: &str) -> String {
        format!("trunk-pro-{version}-macos.dmg")
    }

    fn restart(&self) -> Restart {
        Restart::HandOver
    }
}
