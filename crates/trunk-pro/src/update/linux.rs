//! Linux: the program is one file, usually `/usr/local/bin/trunk-pro`, put there by the release's `install.sh`.

use std::path::Path;

use super::install::Cannot;
use super::{Platform, Restart};

pub struct Linux;

impl Platform for Linux {
    fn cannot(&self, _program: &Path) -> Option<Cannot> {
        Some(Cannot::not_yet("Linux"))
    }

    fn asset(&self, version: &str) -> String {
        format!("trunk-pro-{version}-linux-{}.tar.gz", std::env::consts::ARCH)
    }

    fn restart(&self) -> Restart {
        Restart::InPlace
    }
}
