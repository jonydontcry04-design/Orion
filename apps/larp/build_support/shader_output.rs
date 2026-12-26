use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

/// Whether `bytes` is a whole shader container: the `DXBC` magic and a size
/// field equal to the file's length. A compile that was cut short, or a file
/// damaged on disk, fails this and is compiled again even though it is newer
/// than its source.
pub fn whole_container(bytes: &[u8]) -> bool {
    bytes.len() >= 32
        && bytes.starts_with(b"DXBC")
        && u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]) as usize == bytes.len()
}

/// Only update a folder created by this build. The loader scans regular
/// files, so keep temporary files inside the marker directory.
pub fn stage(dir: &Path, built: &[PathBuf]) -> io::Result<bool> {
    let marker = dir.join(".orion-build");
    match fs::create_dir(dir) {
        Ok(()) => fs::create_dir(&marker)?,
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {
            if !marker.is_dir() || dir.is_symlink() || marker.is_symlink() {
                return Ok(false);
            }
        }
        Err(e) => return Err(e),
    }
    for source in built {
        let name = source.file_name().unwrap();
        let dest = dir.join(name);
        let bytes = fs::read(source)?;
        if fs::read(&dest).is_ok_and(|current| current == bytes) {
            continue;
        }
        let part = marker.join(name);
        fs::write(&part, bytes)?;
        fs::rename(part, dest)?;
    }
    Ok(true)
}
