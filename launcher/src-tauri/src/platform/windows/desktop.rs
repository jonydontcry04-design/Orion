use anyhow::{Context, Result};
use std::{ffi::OsStr, path::PathBuf};
use tauri::Manager;

pub(crate) fn open(target: &OsStr) -> Result<()> {
    let explorer = std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .context("The Windows folder could not be located")?
        .join("explorer.exe");
    super::command(explorer)
        .arg(target)
        .spawn()
        .context("Opening the target with Explorer")?;
    Ok(())
}

fn window_error_message(spanish: bool, error: &str, runtime_available: bool) -> String {
    if spanish {
        let mut message = format!("Orion no pudo abrir la ventana del launcher.\n\n{error}");
        if !runtime_available {
            message.push_str(
                "\n\nEl launcher usa Microsoft Edge WebView2 para mostrar su interfaz y Windows no lo encuentra. \
                 Instala o repara «Evergreen WebView2 Runtime» y vuelve a abrir el launcher.\n\n\
                 https://developer.microsoft.com/es-mx/microsoft-edge/webview2/",
            );
        }
        return message;
    }
    let mut message = format!("Orion could not open the launcher window.\n\n{error}");
    if !runtime_available {
        message.push_str(
            "\n\nThe launcher uses Microsoft Edge WebView2 to display its interface. \
             Windows could not detect the runtime. Install or repair the Evergreen WebView2 Runtime, \
             then reopen the launcher.\n\nhttps://developer.microsoft.com/en-us/microsoft-edge/webview2/",
        );
    }
    message
}

fn show_window_error(spanish: bool, error: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    use windows::core::{HSTRING, w};

    let message = window_error_message(spanish, error, tauri::webview_version().is_ok());
    // The webview failed to open, so there is no parent window or web UI to show this error.
    unsafe {
        let _ = MessageBoxW(
            None,
            &HSTRING::from(message),
            w!("Orion Launcher"),
            MB_OK | MB_ICONERROR,
        );
    }
}

#[test]
fn webview_guidance_only_appears_when_runtime_detection_fails() {
    let missing = window_error_message(false, "window creation failed", false);
    assert!(missing.contains("window creation failed"));
    assert!(missing.contains("Evergreen WebView2 Runtime"));
    let other = window_error_message(false, "access denied", true);
    assert!(other.contains("access denied"));
    assert!(!other.contains("WebView2"));
    let missing = window_error_message(true, "acceso denegado", false);
    assert!(missing.contains("no pudo abrir") && missing.contains("acceso denegado"));
    assert!(missing.contains("Evergreen WebView2 Runtime"));
    assert!(!window_error_message(true, "acceso denegado", true).contains("WebView2"));
}

pub(crate) fn startup_error(app: &tauri::AppHandle, message: String) {
    let language = app.try_state::<crate::Launcher>().map_or_else(|| "es".into(), |s| crate::config::shown_language(&s.base));
    show_window_error(spanish(&language), &message);
    app.exit(1);
}

fn previous_message(spanish: bool, current: &str, previous: &str) -> String {
    if spanish {
        format!(
            "Orion {current} no logró abrirse las últimas veces.\n\n¿Volver a Orion {previous}? Se descarga de GitHub y se \
             comprueba antes de instalarlo. Puede tardar un minuto sin mostrar nada, y Orion se abre solo al terminar. \
             Tus ajustes, partidas y la caché de sombreadores se conservan."
        )
    } else {
        format!(
            "Orion {current} did not manage to open the last few times.\n\nGo back to Orion {previous}? It is downloaded from \
             GitHub and checked before it is installed. This can take a minute without showing anything, and Orion opens by \
             itself when it is done. Your settings, saves and shader cache are kept."
        )
    }
}

fn spanish(language: &str) -> bool {
    language.to_ascii_lowercase().starts_with("es")
}

/// Shown before any window exists, so the web page's texts are out of reach.
pub(crate) fn offer_previous(language: &str, current: &str, previous: &str) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{IDYES, MB_ICONWARNING, MB_SETFOREGROUND, MB_YESNO, MessageBoxW};
    use windows::core::{HSTRING, w};
    let message = HSTRING::from(previous_message(spanish(language), current, previous));
    unsafe { MessageBoxW(None, &message, w!("Orion Launcher"), MB_YESNO | MB_ICONWARNING | MB_SETFOREGROUND) == IDYES }
}

pub(crate) fn previous_failed(language: &str, error: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MessageBoxW};
    use windows::core::{HSTRING, w};
    let intro = if spanish(language) { "No se pudo volver a la versión anterior." } else { "Could not go back to the previous version." };
    unsafe {
        MessageBoxW(None, &HSTRING::from(format!("{intro}\n\n{error}")), w!("Orion Launcher"), MB_OK | MB_ICONERROR | MB_SETFOREGROUND);
    }
}
