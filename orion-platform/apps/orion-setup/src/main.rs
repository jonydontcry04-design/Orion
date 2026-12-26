//! Orion's setup: installs, updates and uninstalls for the current user.
//! With a window by default; `--silent` does the same work without one.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

use orion_setup::{APP_EXE, Plan, install, installed_version, uninstall};
use serde_json::{Value, json};
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::{Icon, WindowBuilder};
use wry::{WebContext, WebViewBuilder};

const PAYLOAD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/payload.bin"));
const VERSION: &str = env!("CARGO_PKG_VERSION");
const PAGE: &str = include_str!("setup.html");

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

fn local() -> PathBuf {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir)
}

struct Setup {
    plan_dir: PathBuf,
    register: bool,
    uninstalling: bool,
    me: Option<PathBuf>,
}

impl Setup {
    fn plan(&self, desktop: bool) -> Plan {
        Plan { dir: self.plan_dir.clone(), register: self.register, desktop_shortcut: desktop }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |name: &str| args.iter().any(|a| a == name);
    let value = |name: &str| args.iter().position(|a| a == name).and_then(|at| args.get(at + 1)).map(PathBuf::from);
    let me = std::env::current_exe().ok();
    let custom_dir = value("--dir");
    let setup = Setup {
        plan_dir: custom_dir.clone().or_else(|| flag("--uninstall").then(|| me.as_ref().and_then(|p| p.parent().map(PathBuf::from))).flatten()).unwrap_or_else(|| local().join("Programs").join("Orion")),
        register: !flag("--no-register"),
        uninstalling: flag("--uninstall"),
        me,
    };

    // The uninstaller cannot delete the folder it runs from: it continues
    // from a copy in the temporary folder.
    if setup.uninstalling
        && !flag("--from-temp")
        && let Some(me) = setup.me.as_ref().filter(|me| me.starts_with(&setup.plan_dir))
    {
        let copy = std::env::temp_dir().join("OrionUninstall.exe");
        if std::fs::copy(me, &copy).is_ok() {
            let mut again = Command::new(&copy);
            again.args(&args).arg("--from-temp");
            if custom_dir.is_none() {
                again.arg("--dir").arg(&setup.plan_dir);
            }
            if again.spawn().is_ok() {
                return;
            }
        }
    }

    if flag("--silent") {
        let result = if setup.uninstalling {
            uninstall(&setup.plan(false), flag("--remove-data").then(|| local().join("OrionPlatform")).as_deref()).map(|()| "desinstalado".to_owned())
        } else {
            install(PAYLOAD, &setup.plan(false), VERSION, setup.me.as_deref(), &|_, _| {}).map(|before| match before {
                Some(old) => format!("actualizado de {old} a {VERSION}"),
                None => format!("instalado {VERSION}"),
            })
        };
        match result {
            Ok(text) => println!("{text}"),
            Err(error) => {
                eprintln!("{error}");
                std::process::exit(1);
            }
        }
        return;
    }
    window(Arc::new(setup));
}

fn window(setup: Arc<Setup>) {
    let event_loop = EventLoopBuilder::<String>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let icon = Icon::from_rgba(include_bytes!("../../../assets/brand/orion-64.rgba").to_vec(), 64, 64).ok();
    let window = WindowBuilder::new()
        .with_title(if setup.uninstalling { "Desinstalar Orion" } else { "Instalar Orion" })
        .with_inner_size(LogicalSize::new(720.0, 470.0))
        .with_resizable(false)
        .with_window_icon(icon)
        .build(&event_loop)
        .expect("the window could not be created");
    let mut context = WebContext::new(Some(std::env::temp_dir().join("OrionSetup-webview")));
    let worker = Arc::clone(&setup);
    let webview = WebViewBuilder::new_with_web_context(&mut context)
        .with_html(PAGE.replace("{{MARK}}", &base64(include_bytes!("../../../assets/brand/orion-128.png"))))
        .with_ipc_handler(move |request| {
            let (setup, proxy, body) = (Arc::clone(&worker), proxy.clone(), request.body().clone());
            std::thread::spawn(move || {
                let message: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                let send = |script: String| {
                    let _ = proxy.send_event(script);
                };
                let done = |result: Result<Value, String>| match result {
                    Ok(value) => send(format!("window.done({value})")),
                    Err(error) => send(format!("window.failed({})", json!(error))),
                };
                match message["cmd"].as_str().unwrap_or("") {
                    "info" => send(format!(
                        "window.info({})",
                        json!({ "version": VERSION, "installed": installed_version(&setup.plan_dir), "dir": setup.plan_dir, "uninstall": setup.uninstalling, "empty": PAYLOAD.is_empty() })
                    )),
                    "install" => {
                        let progress = |fraction: f32, what: &str| send(format!("window.progress({fraction}, {})", json!(what)));
                        done(install(PAYLOAD, &setup.plan(message["desktop"].as_bool().unwrap_or(false)), VERSION, setup.me.as_deref(), &progress).map(|before| json!({ "before": before })));
                    }
                    "uninstall" => {
                        let data = message["data"].as_bool().unwrap_or(false).then(|| local().join("OrionPlatform"));
                        done(uninstall(&setup.plan(false), data.as_deref()).map(|()| json!({ "removed": true })));
                    }
                    "launch" => {
                        let _ = Command::new(setup.plan_dir.join(APP_EXE)).current_dir(&setup.plan_dir).spawn();
                        send("window.close_setup()".into());
                    }
                    _ => send("window.close_setup()".into()),
                }
            });
        })
        .build(&window)
        .expect("the interface could not be created: the WebView2 runtime is missing");

    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        match event {
            Event::UserEvent(script) if script == "window.close_setup()" => *flow = ControlFlow::Exit,
            Event::UserEvent(script) => {
                let _ = webview.evaluate_script(&script);
            }
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => *flow = ControlFlow::Exit,
            _ => {}
        }
    });
}
