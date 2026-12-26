//! Orion's desktop application: a window over the engine. Every control in
//! it sends a command to `backend`, which does the work.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod backend;

use std::path::PathBuf;
use std::sync::Arc;

use backend::Backend;
use serde_json::{Value, json};
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::{Icon, WindowBuilder};
use wry::{WebContext, WebViewBuilder};

const PAGE: &str = include_str!("ui.html");

/// The Orion mark, cut from the project's own icon.
fn icon() -> Option<Icon> {
    Icon::from_rgba(include_bytes!("../../../assets/brand/orion-64.rgba").to_vec(), 64, 64).ok()
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = (u32::from(chunk[0]) << 16) | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8) | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            out.push(if i <= chunk.len() { T[(n >> (18 - 6 * i)) as usize & 63] as char } else { '=' });
        }
    }
    out
}

fn data_dir(args: &[String]) -> PathBuf {
    if let Some(at) = args.iter().position(|a| a == "--data-dir")
        && let Some(dir) = args.get(at + 1)
    {
        return PathBuf::from(dir);
    }
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("OrionPlatform")
}

/// Answers a command from the page; file dialogs live here because they are
/// part of the window, not of the work.
fn answer(backend: &Backend, command: &str, args: &Value) -> Result<Value, String> {
    if command == "update" {
        // Updating is running a newer setup: the user picks it, it takes over.
        let Some(file) = rfd::FileDialog::new().set_title("Elegir OrionSetup.exe").add_filter("Instalador de Orion", &["exe"]).pick_file() else {
            return Ok(json!({ "cancelled": true }));
        };
        if !file.file_name().is_some_and(|n| n.to_string_lossy().to_lowercase().starts_with("orionsetup")) {
            return Err("ese archivo no es un instalador de Orion (OrionSetup.exe)".into());
        }
        backend.stop();
        std::process::Command::new(&file).spawn().map_err(|e| format!("el instalador no arrancó: {e}"))?;
        std::process::exit(0);
    }
    if command == "pick" {
        let Some(file) = rfd::FileDialog::new().set_title("Añadir programa de Orion").add_filter("Programa de Orion", &["dll"]).pick_file() else {
            return Ok(json!({ "cancelled": true }));
        };
        return backend.add(&file);
    }
    backend.handle(command, args)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let here = std::env::current_exe().ok().and_then(|p| p.parent().map(PathBuf::from)).unwrap_or_default();
    let backend = Arc::new(Backend::new(&data_dir(&args), &here));

    let event_loop = EventLoopBuilder::<String>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let window = WindowBuilder::new()
        .with_title("Orion")
        .with_inner_size(LogicalSize::new(1180.0, 760.0))
        .with_min_inner_size(LogicalSize::new(900.0, 600.0))
        .with_window_icon(icon())
        .build(&event_loop)
        .expect("the window could not be created");

    let mut context = WebContext::new(Some(backend.data_dir().join("webview")));
    let worker = Arc::clone(&backend);
    let webview = WebViewBuilder::new_with_web_context(&mut context)
        .with_html(PAGE.replace("{{MARK}}", &base64(include_bytes!("../../../assets/brand/orion-128.png"))))
        .with_devtools(cfg!(debug_assertions))
        .with_ipc_handler(move |request| {
            let (backend, proxy, body) = (Arc::clone(&worker), proxy.clone(), request.body().clone());
            // Each command runs off the window's thread, so a slow one never
            // freezes the interface.
            std::thread::spawn(move || {
                let message: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                let result = match answer(&backend, message["cmd"].as_str().unwrap_or(""), &message["args"]) {
                    Ok(value) => json!({ "ok": value }),
                    Err(error) => json!({ "error": error }),
                };
                let _ = proxy.send_event(format!("window.orionReply({}, {result})", message["id"]));
            });
        })
        .build(&window)
        .expect("the interface could not be created: the WebView2 runtime is missing");

    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        match event {
            Event::UserEvent(script) => {
                let _ = webview.evaluate_script(&script);
            }
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                // A program this application started does not outlive it.
                backend.stop();
                *flow = ControlFlow::Exit;
            }
            _ => {}
        }
    });
}
