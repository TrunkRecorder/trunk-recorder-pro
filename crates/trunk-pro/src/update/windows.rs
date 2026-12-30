//! Windows: a folder with `trunk-pro.exe` and `trunk-pro-launcher.exe`, unpacked from the release's zip by whoever installed it.

use std::path::{Path, PathBuf};

use super::install::Cannot;
use super::{Platform, Restart};

pub struct Windows;

impl Platform for Windows {
    fn cannot(&self, _program: &Path) -> Option<Cannot> {
        Some(Cannot::not_yet("Windows"))
    }

    fn asset(&self, version: &str) -> String {
        format!("trunk-pro-{version}-windows-x86_64.zip")
    }

    fn unpack(&self, data: &[u8], into: &Path) -> Result<PathBuf, String> {
        crate::store::unpack(data, true, into)?;
        Ok(crate::store::only_folder(into).unwrap_or_else(|| into.to_path_buf()))
    }

    fn program_in(&self, at: &Path) -> PathBuf {
        at.join("trunk-pro.exe")
    }

    fn restart(&self) -> Restart {
        Restart::HandOver
    }
}
