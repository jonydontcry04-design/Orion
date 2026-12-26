use super::command;
use crate::process::Output;
use std::{path::Path, process::Command};
pub(crate) fn ps_single_quote(text: &str) -> String {
    // PowerShell reads U+2018, U+2019, U+201A and U+201B as a single quote too.
    let mut quoted = String::with_capacity(text.len() + 2);
    quoted.push('\'');
    for c in text.chars() {
        quoted.push(c);
        if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}') {
            quoted.push(c);
        }
    }
    quoted.push('\'');
    quoted
}

/// Windows PowerShell by its full path in the system folder. A bare
/// `powershell.exe` is looked up beside the launcher first, and the install
/// folder is writable without administrator rights: a file planted there
/// would be the one that asks for elevation.
pub(crate) fn system_powershell() -> std::path::PathBuf {
    let mut buffer = [0u16; 260];
    // SAFETY: Windows writes at most the buffer's length and returns the count.
    let length = unsafe { windows::Win32::System::SystemInformation::GetSystemDirectoryW(Some(&mut buffer)) } as usize;
    let system = if (1..buffer.len()).contains(&length) {
        std::path::PathBuf::from(String::from_utf16_lossy(&buffer[..length]))
    } else {
        std::path::PathBuf::from(r"C:\Windows\System32")
    };
    system.join(r"WindowsPowerShell\v1.0\powershell.exe")
}

/// Why this program may not be run as administrator, if it may not. Only the
/// runtime built together with this launcher is elevated: any other file the
/// configuration names (another version, another program) is refused before
/// Windows asks. This is a pairing check, not proof of origin: the stamp is
/// plain text inside the file, and the release is not code-signed.
pub(crate) fn elevation_refusal(exe: &Path) -> Option<String> {
    paired(crate::updater::installed_build_id(exe).as_deref(), env!("ORION_BUILD_ID"))
}

fn paired(runner: Option<&str>, launcher: &str) -> Option<String> {
    match runner {
        Some(build) if build == launcher => None,
        Some(build) => Some(format!(
            "Not run as administrator: the runtime is build {build}, and this launcher is build {launcher}. Install both from the same ORION package."
        )),
        None => Some(
            "Not run as administrator: the configured runtime does not carry an ORION build stamp.".into(),
        ),
    }
}

/// A declined UAC prompt exits 1223 (ERROR_CANCELLED), not `exit $null` (0).
#[cfg(windows)]
pub(crate) fn run_nvprofile_elevated(exe: &Path, root: &Path) -> bool {
    if elevation_refusal(exe).is_some() {
        return false;
    }
    let script = format!(
        "try {{ $p = Start-Process -FilePath {} -ArgumentList 'nvprofile' -WorkingDirectory {} -Verb RunAs -WindowStyle Hidden -Wait -PassThru -ErrorAction Stop }} catch {{ exit 1223 }}; if (-not $p) {{ exit 1223 }}; exit $p.ExitCode",
        ps_single_quote(&exe.to_string_lossy()),
        ps_single_quote(&root.to_string_lossy()),
    );
    command(system_powershell())
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
            &script,
        ])
        .status()
        .is_ok_and(|s| s.success() || s.code() == Some(3))
}

pub(crate) fn nvprofile_probe(gpu: Option<&str>, exe: &Path, root: &Path) -> Option<Command> {
    if !gpu.is_some_and(|name| name.to_ascii_lowercase().contains("nvidia")) || !exe.is_file() {
        return None;
    }
    let mut probe = command(exe);
    probe.current_dir(root).arg("nvprofile");
    Some(probe)
}

/// Silently ensures the NVIDIA driver shader-heap profile is registered for
/// `orion.exe` before launching Play; prompts UAC once only when exit code 2
/// indicates the profile needs administrator privileges to be created/updated.
pub(crate) fn ensure_nvprofile(exe: &Path, root: &Path, output: &mut Output) {
    let Some(mut probe) = nvprofile_probe(crate::hardware::detect().gpu.as_deref(), exe, root)
    else {
        return;
    };
    let Ok(status) = probe.status() else {
        return;
    };
    if status.code() == Some(2) {
        if let Some(reason) = elevation_refusal(exe) {
            output.note(format!("Skipped NVIDIA driver shader heap profile. {reason}"));
            return;
        }
        output.message("Applying NVIDIA driver shader profile (UAC prompt)…");
        output.note("NVIDIA driver shader heap profile needs one-time administrator approval.");
        if run_nvprofile_elevated(exe, root) {
            output.note("NVIDIA driver shader heap profile applied.");
        } else {
            output.note("Skipped NVIDIA driver shader heap profile (elevation canceled or failed); continuing launch.");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_runtime_built_with_this_launcher_is_elevated() {
        assert_eq!(paired(Some("abc-1"), "abc-1"), None);
        let other = paired(Some("abc-0"), "abc-1").unwrap();
        assert!(other.contains("abc-0") && other.contains("abc-1"), "{other}");
        assert!(paired(None, "abc-1").unwrap().contains("build stamp"));
        // A file with no stamp (any other program) is refused before Windows asks.
        let dir = tempfile::tempdir().unwrap();
        let stranger = dir.path().join("orion.exe");
        std::fs::write(&stranger, b"MZ not the runtime").unwrap();
        assert!(elevation_refusal(&stranger).is_some());
        assert!(!run_nvprofile_elevated(&stranger, dir.path()));
        assert!(elevation_refusal(&dir.path().join("absent.exe")).is_some());
    }

    #[test]
    fn powershell_is_named_by_its_full_path_in_the_system_folder() {
        let path = system_powershell();
        assert!(path.is_absolute() && path.is_file(), "{}", path.display());
        let text = path.to_string_lossy().to_ascii_lowercase();
        assert!(text.ends_with(r"\system32\windowspowershell\v1.0\powershell.exe"), "{text}");
        let beside = std::env::current_exe().unwrap().parent().unwrap().to_path_buf();
        assert!(!path.starts_with(beside));
    }
}
