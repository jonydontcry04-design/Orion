//! The guest's file system: named mounts, each a folder on the host. A guest
//! path is `mount:/a/b`; nothing a guest can write names a host path, steps
//! out of its mount, or reaches a mount it was not given.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Mount {
    pub name: String,
    pub root: PathBuf,
    pub writable: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Vfs {
    mounts: Vec<Mount>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VfsError {
    BadPath,
    NoSuchMount,
    ReadOnly,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Resolved {
    pub path: PathBuf,
    pub writable: bool,
}

const MAX_PATH_BYTES: usize = 512;

fn component_is_safe(part: &str) -> bool {
    const RESERVED: [&str; 22] = [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4",
        "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    let stem = part.split('.').next().unwrap_or("");
    !part.is_empty()
        && part != "."
        && part != ".."
        && !part.ends_with(['.', ' '])
        && !part.chars().any(|c| c.is_control() || matches!(c, '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
        && !RESERVED.iter().any(|r| r.eq_ignore_ascii_case(stem))
}

impl Vfs {
    pub fn mount(&mut self, name: &str, root: &Path, writable: bool) {
        self.mounts.retain(|m| m.name != name);
        self.mounts.push(Mount { name: name.to_owned(), root: root.to_owned(), writable });
    }

    pub fn mounts(&self) -> &[Mount] {
        &self.mounts
    }

    /// The host path a guest path names. `write` asks for a writable mount.
    pub fn resolve(&self, guest_path: &str, write: bool) -> Result<Resolved, VfsError> {
        if guest_path.len() > MAX_PATH_BYTES {
            return Err(VfsError::BadPath);
        }
        let (name, rest) = guest_path.split_once(":/").ok_or(VfsError::BadPath)?;
        let mount = self.mounts.iter().find(|m| m.name == name).ok_or(VfsError::NoSuchMount)?;
        if write && !mount.writable {
            return Err(VfsError::ReadOnly);
        }
        let mut path = mount.root.clone();
        let mut parts = 0;
        for part in rest.split('/') {
            if !component_is_safe(part) {
                return Err(VfsError::BadPath);
            }
            path.push(part);
            parts += 1;
        }
        if parts == 0 {
            return Err(VfsError::BadPath);
        }
        Ok(Resolved { path, writable: mount.writable })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vfs() -> Vfs {
        let mut vfs = Vfs::default();
        vfs.mount("data", Path::new("C:/orion/data"), false);
        vfs.mount("save", Path::new("C:/orion/save"), true);
        vfs
    }

    #[test]
    fn paths_stay_inside_their_mount() {
        let vfs = vfs();
        assert_eq!(vfs.resolve("save:/a/b.bin", true).unwrap().path, Path::new("C:/orion/save").join("a").join("b.bin"));
        for bad in [
            "save:/../x", "save:/a/../../x", "save:/", "save:/a//b", "save:/C:/x", "save:/a\\b", "/etc/passwd", "C:\\Windows\\x",
            "save:/NUL", "save:/con.txt", "save:/a/..", "save:/x.", "save:/a\0b", "save:x", "",
        ] {
            assert_eq!(vfs.resolve(bad, false), Err(VfsError::BadPath), "{bad:?}");
        }
        assert_eq!(vfs.resolve(&format!("save:/{}", "a".repeat(600)), false), Err(VfsError::BadPath));
    }

    #[test]
    fn mounts_keep_their_rights() {
        let vfs = vfs();
        assert!(vfs.resolve("data:/level.bin", false).is_ok());
        assert_eq!(vfs.resolve("data:/level.bin", true), Err(VfsError::ReadOnly));
        assert_eq!(vfs.resolve("host:/x", false), Err(VfsError::NoSuchMount));
    }
}
