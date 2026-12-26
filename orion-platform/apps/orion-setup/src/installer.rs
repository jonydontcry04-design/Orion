//! What Orion's setup does, without its window: packing and unpacking the
//! payload, installing with rollback, updating in place, registering with
//! Windows for the current user, and uninstalling. Nothing here needs
//! administrator rights: everything lives under the user's own folders and
//! the user's own registry hive.

use std::path::{Component, Path, PathBuf};

pub mod system;

const MAGIC: &[u8; 8] = b"ORIONPK1";
const MAX_FILES: usize = 4096;
const MAX_UNPACKED: usize = 1 << 30;
pub const APP_EXE: &str = "orion-desktop.exe";
pub const UNINSTALLER: &str = "uninstall.exe";
pub const VERSION_FILE: &str = "version.txt";
/// Folders inside the installation that an update keeps.
const KEPT: &[&str] = &["orion-data"];

pub struct Plan {
    pub dir: PathBuf,
    /// Start-menu entry, uninstall entry in Windows settings.
    pub register: bool,
    pub desktop_shortcut: bool,
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) -> Result<(), String> {
    for entry in std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.is_dir() {
            walk(root, &path, out)?;
        } else {
            let name = path.strip_prefix(root).map_err(|e| e.to_string())?.to_string_lossy().replace('\\', "/");
            out.push((name, path));
        }
    }
    Ok(())
}

/// Packs every file under `folder`: a list of names and sizes, then the
/// files' bytes, compressed together.
pub fn pack(folder: &Path) -> Result<Vec<u8>, String> {
    let mut files = Vec::new();
    walk(folder, folder, &mut files)?;
    files.sort();
    let mut raw = Vec::new();
    raw.extend_from_slice(&(files.len() as u32).to_le_bytes());
    let mut bodies = Vec::new();
    for (name, path) in &files {
        let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        raw.extend_from_slice(&(name.len() as u16).to_le_bytes());
        raw.extend_from_slice(name.as_bytes());
        raw.extend_from_slice(&(data.len() as u64).to_le_bytes());
        bodies.push(data);
    }
    bodies.iter().for_each(|b| raw.extend_from_slice(b));
    let mut out = MAGIC.to_vec();
    out.extend_from_slice(&(raw.len() as u64).to_le_bytes());
    out.extend_from_slice(&orion_checksum(&raw).to_le_bytes());
    out.extend(miniz_oxide::deflate::compress_to_vec(&raw, 8));
    Ok(out)
}

/// FNV-1a, to notice a damaged download before anything is written.
fn orion_checksum(data: &[u8]) -> u64 {
    data.iter().fold(0xCBF2_9CE4_8422_2325, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01B3))
}

fn safe(name: &str) -> bool {
    !name.is_empty() && !name.contains([':', '\\']) && Path::new(name).components().all(|c| matches!(c, Component::Normal(_)))
}

/// Unpacks a payload in memory, refusing anything damaged or any name that
/// would land outside the installation folder.
pub fn unpack(payload: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    const DAMAGED: &str = "el paquete de instalación está dañado";
    if payload.is_empty() {
        return Err("este instalador se compiló sin contenido".into());
    }
    if payload.len() < 24 || &payload[..8] != MAGIC {
        return Err(DAMAGED.into());
    }
    let size = u64::from_le_bytes(payload[8..16].try_into().expect("eight bytes")) as usize;
    let sum = u64::from_le_bytes(payload[16..24].try_into().expect("eight bytes"));
    if size > MAX_UNPACKED {
        return Err(DAMAGED.into());
    }
    let raw = miniz_oxide::inflate::decompress_to_vec_with_limit(&payload[24..], size).map_err(|_| DAMAGED.to_owned())?;
    if raw.len() != size || orion_checksum(&raw) != sum {
        return Err(DAMAGED.into());
    }
    let take = |at: &mut usize, n: usize| -> Result<&[u8], String> {
        let slice = at.checked_add(n).and_then(|end| raw.get(*at..end)).ok_or(DAMAGED)?;
        *at += n;
        Ok(slice)
    };
    let mut at = 0;
    let count = u32::from_le_bytes(take(&mut at, 4)?.try_into().expect("four bytes")) as usize;
    if count > MAX_FILES {
        return Err(DAMAGED.into());
    }
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        let len = u16::from_le_bytes(take(&mut at, 2)?.try_into().expect("two bytes")) as usize;
        let name = std::str::from_utf8(take(&mut at, len)?).map_err(|_| DAMAGED.to_owned())?.to_owned();
        let size = u64::from_le_bytes(take(&mut at, 8)?.try_into().expect("eight bytes")) as usize;
        if !safe(&name) {
            return Err(format!("el paquete contiene un nombre no permitido: {name}"));
        }
        entries.push((name, size));
    }
    entries.into_iter().map(|(name, size)| Ok((name, take(&mut at, size)?.to_vec()))).collect()
}

pub fn installed_version(dir: &Path) -> Option<String> {
    std::fs::read_to_string(dir.join(VERSION_FILE)).ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

fn sibling(dir: &Path, suffix: &str) -> PathBuf {
    let mut name = dir.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    dir.with_file_name(name)
}

/// Installs or updates. The new files are written beside the destination
/// and swapped in at the end, so a failure at any point leaves the previous
/// installation exactly as it was.
pub fn install(payload: &[u8], plan: &Plan, version: &str, setup_exe: Option<&Path>, progress: &dyn Fn(f32, &str)) -> Result<Option<String>, String> {
    progress(0.02, "Comprobando el paquete");
    let files = unpack(payload)?;
    if !files.iter().any(|(name, _)| name == APP_EXE) {
        return Err("el paquete no contiene la aplicación".into());
    }
    let dir = &plan.dir;
    if dir.parent().is_none_or(|p| p.as_os_str().is_empty()) || !dir.is_absolute() {
        return Err("la carpeta de destino no es válida".into());
    }
    let before = installed_version(dir);
    if dir.exists() && before.is_none() && std::fs::read_dir(dir).map_err(|e| e.to_string())?.next().is_some() {
        return Err(format!("{} ya existe y no es una instalación de Orion", dir.display()));
    }
    let (staging, previous) = (sibling(dir, ".new"), sibling(dir, ".previous"));
    for leftover in [&staging, &previous] {
        if leftover.exists() {
            std::fs::remove_dir_all(leftover).map_err(|e| format!("{}: {e}", leftover.display()))?;
        }
    }
    let written = (|| -> Result<(), String> {
        let total = files.len() as f32;
        for (index, (name, data)) in files.iter().enumerate() {
            let target = staging.join(name);
            std::fs::create_dir_all(target.parent().expect("inside staging")).map_err(|e| e.to_string())?;
            std::fs::write(&target, data).map_err(|e| format!("{name}: {e}"))?;
            progress(0.05 + 0.75 * (index + 1) as f32 / total, name);
        }
        std::fs::write(staging.join(VERSION_FILE), version).map_err(|e| e.to_string())?;
        if let Some(exe) = setup_exe {
            std::fs::copy(exe, staging.join(UNINSTALLER)).map_err(|e| format!("desinstalador: {e}"))?;
        }
        Ok(())
    })();
    if let Err(error) = written {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(error);
    }
    progress(0.85, "Activando la nueva versión");
    if dir.exists() {
        if let Err(e) = std::fs::rename(dir, &previous) {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(format!("no se pudo sustituir la instalación anterior ({e}). Cierra Orion y vuelve a intentarlo."));
        }
        for kept in KEPT {
            if previous.join(kept).is_dir() {
                let _ = std::fs::rename(previous.join(kept), staging.join(kept));
            }
        }
    }
    if let Err(e) = std::fs::rename(&staging, dir) {
        // Put everything back as it was.
        if previous.exists() {
            for kept in KEPT {
                if staging.join(kept).is_dir() {
                    let _ = std::fs::rename(staging.join(kept), previous.join(kept));
                }
            }
            let _ = std::fs::rename(&previous, dir);
        }
        let _ = std::fs::remove_dir_all(&staging);
        return Err(format!("no se pudo activar la instalación: {e}"));
    }
    let _ = std::fs::remove_dir_all(&previous);
    if plan.register {
        progress(0.93, "Registrando Orion en Windows");
        system::register(dir, version, plan.desktop_shortcut)?;
    }
    progress(1.0, "Listo");
    Ok(before)
}

/// Removes the installation. `data` is the application's own data folder,
/// removed only when the user asked for it.
pub fn uninstall(plan: &Plan, data: Option<&Path>) -> Result<(), String> {
    let dir = &plan.dir;
    if installed_version(dir).is_none() {
        return Err(format!("{} no es una instalación de Orion", dir.display()));
    }
    if plan.register {
        system::unregister();
    }
    std::fs::remove_dir_all(dir).map_err(|e| format!("no se pudo quitar {} ({e}). Cierra Orion y vuelve a intentarlo.", dir.display()))?;
    if let Some(data) = data.filter(|d| d.is_dir()) {
        std::fs::remove_dir_all(data).map_err(|e| format!("{}: {e}", data.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("orion-setup-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn release(root: &Path, marker: &str) -> Vec<u8> {
        let src = root.join(format!("src-{marker}"));
        std::fs::create_dir_all(src.join("guests")).unwrap();
        std::fs::write(src.join(APP_EXE), marker).unwrap();
        std::fs::write(src.join("guests").join("hello.dll"), vec![7u8; 100_000]).unwrap();
        pack(&src).unwrap()
    }

    fn plan(root: &Path) -> Plan {
        Plan { dir: root.join("Orion"), register: false, desktop_shortcut: false }
    }

    #[test]
    fn installs_updates_keeping_data_and_uninstalls() {
        let root = scratch("cycle");
        let plan = plan(&root);
        assert_eq!(install(&release(&root, "one"), &plan, "1.0.0", None, &|_, _| {}).unwrap(), None);
        assert_eq!(installed_version(&plan.dir).as_deref(), Some("1.0.0"));
        assert_eq!(std::fs::read(plan.dir.join("guests/hello.dll")).unwrap().len(), 100_000);
        std::fs::create_dir_all(plan.dir.join("orion-data")).unwrap();
        std::fs::write(plan.dir.join("orion-data/kept.txt"), "mine").unwrap();
        std::fs::write(plan.dir.join("stale.txt"), "old file").unwrap();

        assert_eq!(install(&release(&root, "two"), &plan, "1.1.0", None, &|_, _| {}).unwrap().as_deref(), Some("1.0.0"));
        assert_eq!(std::fs::read_to_string(plan.dir.join(APP_EXE)).unwrap(), "two");
        assert_eq!(std::fs::read_to_string(plan.dir.join("orion-data/kept.txt")).unwrap(), "mine");
        assert!(!plan.dir.join("stale.txt").exists());
        assert!(!sibling(&plan.dir, ".previous").exists() && !sibling(&plan.dir, ".new").exists());

        let data = root.join("data");
        std::fs::create_dir_all(&data).unwrap();
        uninstall(&plan, None).unwrap();
        assert!(!plan.dir.exists() && data.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_failed_update_leaves_the_old_version_working() {
        let root = scratch("rollback");
        let plan = plan(&root);
        install(&release(&root, "one"), &plan, "1.0.0", None, &|_, _| {}).unwrap();
        // A file held open makes the swap fail, as a running Orion would.
        let held = std::fs::File::open(plan.dir.join(APP_EXE)).unwrap();
        let error = install(&release(&root, "two"), &plan, "1.1.0", None, &|_, _| {}).unwrap_err();
        drop(held);
        assert!(error.contains("Cierra Orion"), "{error}");
        assert_eq!(std::fs::read_to_string(plan.dir.join(APP_EXE)).unwrap(), "one");
        assert_eq!(installed_version(&plan.dir).as_deref(), Some("1.0.0"));
        assert!(!sibling(&plan.dir, ".new").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn damaged_or_hostile_payloads_are_refused_before_writing() {
        let root = scratch("damaged");
        let plan = plan(&root);
        let good = release(&root, "one");
        let mut flipped = good.clone();
        let last = flipped.len() - 5;
        flipped[last] ^= 0x40;
        for bad in [&flipped[..], &good[..good.len() / 2], b"not a package at all, just bytes", &[]] {
            assert!(install(bad, &plan, "1.0.0", None, &|_, _| {}).is_err());
            assert!(!plan.dir.exists());
        }
        for name in ["../escape.txt", "C:/Windows/x", "a\\b", "/abs", ""] {
            assert!(!safe(name), "{name}");
        }
        // A folder that is not an Orion installation is never replaced.
        std::fs::create_dir_all(&plan.dir).unwrap();
        std::fs::write(plan.dir.join("someone-elses.txt"), "x").unwrap();
        assert!(install(&good, &plan, "1.0.0", None, &|_, _| {}).is_err());
        assert!(uninstall(&plan, None).is_err());
        assert!(plan.dir.join("someone-elses.txt").exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
