//! Resolves where the program may read and write. Environment values are only used
//! to locate directories; the sandbox then limits access to exactly these paths.

use std::env;
use std::fs::{self, DirBuilder, Permissions};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::PathBuf;

use crate::sandbox::Policy;

pub const O_NONBLOCK: i32 = 0o4000;
#[cfg(target_arch = "aarch64")]
pub const O_NOFOLLOW: i32 = 0o100000;
#[cfg(not(target_arch = "aarch64"))]
pub const O_NOFOLLOW: i32 = 0o400000;

#[derive(Debug, Clone, Default)]
pub struct Paths {
    pub config_dir: Option<PathBuf>,
    pub projects: Option<PathBuf>,
    pub state_dir: Option<PathBuf>,
}

fn absolute_env(name: &str) -> Option<PathBuf> {
    let value = PathBuf::from(env::var_os(name)?);
    value.is_absolute().then_some(value)
}

impl Paths {
    pub fn from_env() -> Self {
        let home = absolute_env("HOME");
        let config_dir = absolute_env("CLAUDE_CONFIG_DIR").or_else(|| home.as_ref().map(|h| h.join(".claude")));
        let state_dir = absolute_env("XDG_CACHE_HOME")
            .or_else(|| home.as_ref().map(|h| h.join(".cache")))
            .map(|cache| cache.join("mclaude-statusbar"));
        let projects = config_dir.as_ref().map(|c| c.join("projects"));
        Self { config_dir, projects, state_dir }
    }

    /// Must run before the sandbox is applied. Landlock rules follow the path they are
    /// given, so a symlink here could widen access; such a directory is refused instead.
    pub fn prepare(&mut self) {
        let is_symlink = |path: &PathBuf| fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink());
        if self.projects.as_ref().is_some_and(is_symlink) {
            self.projects = None;
        }
        let Some(dir) = &self.state_dir else { return };
        let created = DirBuilder::new().recursive(true).mode(0o700).create(dir).is_ok();
        let real_dir = fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir());
        if !(created && real_dir && fs::set_permissions(dir, Permissions::from_mode(0o700)).is_ok()) {
            self.state_dir = None;
        }
    }

    pub fn policy(&self) -> Policy {
        Policy {
            read: self.projects.iter().cloned().collect(),
            write: self.state_dir.iter().cloned().collect(),
        }
    }
}
