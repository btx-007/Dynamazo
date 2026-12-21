//! The PhotoCraft link and other work that must not block the UI (BUILD_PLAN §9): getting PhotoCraft's
//! current picture, sending the result back as a layer, opening a merged picture there as a new document,
//! the global hotkey Ctrl+Alt+D and the single-instance listener. Each task runs on its own thread and
//! reports back with a [`Msg`]; the UI drains the channel every frame.
//!
//! Adapted from Colorazo's `tasks.rs`. Pixel work stays in the worker; this module only moves files.

use crate::i18n::{tr, trf};
use anyhow::Result;
use azo_link::{FetchedImage, LinkConfig, LinkError, DYNAMAZO};
use crossbeam_channel::Sender;
use std::path::{Path, PathBuf};

pub enum Msg {
    /// PhotoCraft's current picture was exported to this file.
    Fetched(FetchedImage),
    /// Something finished; show the text.
    Info(String),
    Error(String),
    /// The Ctrl+Alt+D hotkey was pressed (or the tray menu asked).
    FetchRequested,
    /// Bring the window to the front (second launch, tray).
    Show,
    /// The result is a layer in PhotoCraft now.
    Applied(String),
    /// A second launch asked this Dynamazo to open these files.
    OpenFiles(Vec<PathBuf>),
    /// Quit from the tray icon's menu (closing the window only hides it then).
    Quit,
}

/// Runs `f` on a new thread and sends its message; `wake` repaints the UI.
pub fn spawn<F>(tx: &Sender<Msg>, wake: impl Fn() + Send + 'static, f: F)
where
    F: FnOnce() -> Result<Msg> + Send + 'static,
{
    let tx = tx.clone();
    std::thread::spawn(move || {
        let msg = match f() {
            Ok(m) => m,
            Err(e) => Msg::Error(format!("{e:#}")),
        };
        let _ = tx.send(msg);
        wake();
    });
}

/// Exports PhotoCraft's current picture into the exchange folder.
pub fn fetch() -> Result<Msg> {
    let cfg = LinkConfig::load();
    Ok(Msg::Fetched(azo_link::fetch_active(&cfg, &DYNAMAZO)?))
}

/// Where the worker writes the result before it is placed in PhotoCraft (the file name becomes the
/// layer name).
pub fn result_path() -> PathBuf {
    azo_link::result_path(&LinkConfig::load(), &DYNAMAZO)
}

/// Places the written result `file` in the PhotoCraft document it came from as the layer "Dynamazo".
pub fn send_back(file: PathBuf, from: FetchedImage) -> Result<Msg> {
    let cfg = LinkConfig::load();
    match azo_link::send_back(&cfg, &file, &from) {
        Ok(()) => Ok(Msg::Applied(trf("toast.applied", &[&DYNAMAZO.layer_name]))),
        // Link problems the user must fix first (wrong document, PhotoCraft closed…): report them.
        Err(e)
            if matches!(
                e.downcast_ref::<LinkError>(),
                Some(
                    LinkError::NotRunning
                        | LinkError::AuthFailed
                        | LinkError::NoDocument
                        | LinkError::DocumentChanged
                )
            ) =>
        {
            Err(e)
        }
        // Placing failed: the file is there, show it so it can be dragged in by hand.
        Err(e) => {
            show_in_folder(&file);
            Ok(Msg::Info(trf(
                "toast.apply_failed_file",
                &[&format!("{e:#}"), &file.display()],
            )))
        }
    }
}

/// Opens a written picture in the linked PhotoCraft as a new document, starting PhotoCraft first when
/// needed (probe 2026-12-21: `app.open` opens 16- and 32-bit files as new documents and keeps their path).
/// When that fails the file is shown in its folder instead.
pub fn open_in_photocraft(file: PathBuf) -> Result<Msg> {
    let mut cfg = LinkConfig::load();
    let r = azo_link::launch::start_linked(&mut cfg)
        .and_then(|_| azo_link::launch::open_files(&cfg, std::slice::from_ref(&file)));
    Ok(match r {
        Ok(_) => Msg::Info(trf("toast.opened_in_pc", &[&file_name(&file)])),
        Err(e) => {
            show_in_folder(&file);
            Msg::Info(trf(
                "toast.open_in_pc_failed",
                &[&format!("{e:#}"), &file_name(&file)],
            ))
        }
    })
}

pub fn start_linked_photocraft() -> Result<Msg> {
    let mut cfg = LinkConfig::load();
    Ok(Msg::Info(match azo_link::launch::start_linked(&mut cfg)? {
        azo_link::launch::Started::AlreadyRunning => tr("toast.pc_running").to_string(),
        azo_link::launch::Started::Started { port } => trf("toast.pc_started", &[&port]),
    }))
}

fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Opens the file's folder with the file selected (Windows Explorer); elsewhere the folder.
pub fn show_in_folder(file: &Path) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer")
            .arg(format!("/select,{}", file.display()))
            .spawn();
    }
    #[cfg(not(windows))]
    if let Some(dir) = file.parent() {
        let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
    }
}

/// Listens on the instance port. Returns `false` if another Dynamazo already listens there: then `files`
/// were handed to that one (it opens them and comes to the front) and the caller should exit.
///
/// Protocol (one connection, UTF-8 lines): `open <absolute path>` per file, then `show`.
pub fn single_instance(
    tx: Sender<Msg>,
    wake: impl Fn() + Send + Clone + 'static,
    files: &[PathBuf],
) -> bool {
    use std::io::{BufRead, BufReader, Write};
    use std::net::{TcpListener, TcpStream};
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], DYNAMAZO.instance_port));
    let listener = match TcpListener::bind(addr) {
        Ok(l) => l,
        Err(_) => {
            if let Ok(mut s) = TcpStream::connect(addr) {
                let _ = s.write_all(forward_message(files).as_bytes());
            }
            return false;
        }
    };
    std::thread::spawn(move || {
        for conn in listener.incoming().flatten() {
            let _ = conn.set_read_timeout(Some(std::time::Duration::from_secs(5)));
            let (files, show) = parse_forward(BufReader::new(conn).lines().map_while(|l| l.ok()));
            if show || !files.is_empty() {
                crate::tray::reveal();
            }
            if !files.is_empty() {
                let _ = tx.send(Msg::OpenFiles(files));
            }
            if show {
                let _ = tx.send(Msg::Show);
            }
            wake();
        }
    });
    true
}

/// What a second launch sends to the running Dynamazo. Paths are made absolute: the running one has
/// another working folder.
pub fn forward_message(files: &[PathBuf]) -> String {
    let mut m = String::new();
    for f in files {
        let abs = std::path::absolute(f).unwrap_or_else(|_| f.clone());
        m.push_str(&format!("open {}\n", abs.display()));
    }
    m.push_str("show\n");
    m
}

/// Reads the lines of [`forward_message`] until `show`: (files to open, show the window).
pub fn parse_forward(lines: impl Iterator<Item = String>) -> (Vec<PathBuf>, bool) {
    let mut files = Vec::new();
    for l in lines {
        let l = l.trim_end_matches(['\r', '\n']);
        if l == "show" {
            return (files, true);
        }
        if let Some(p) = l.strip_prefix("open ") {
            if !p.is_empty() {
                files.push(PathBuf::from(p));
            }
        }
    }
    (files, false)
}

/// Registers the global hotkey Ctrl+Alt+D. Must be called on the main thread; keep the returned manager
/// alive. Presses are forwarded as [`Msg::FetchRequested`].
pub fn register_hotkey(
    tx: Sender<Msg>,
    wake: impl Fn() + Send + 'static,
) -> Result<global_hotkey::GlobalHotKeyManager> {
    use global_hotkey::hotkey::{Code, HotKey, Modifiers};
    use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
    let manager = GlobalHotKeyManager::new()?;
    let hotkey = HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyD);
    manager
        .register(hotkey)
        .map_err(|e| anyhow::anyhow!(trf("toast.hotkey_taken", &[&e])))?;
    std::thread::spawn(move || {
        let rx = GlobalHotKeyEvent::receiver();
        while let Ok(ev) = rx.recv() {
            if ev.id == hotkey.id() && ev.state == HotKeyState::Pressed {
                // A window hidden in the tray does not run its UI loop; show it first.
                crate::tray::reveal();
                let _ = tx.send(Msg::FetchRequested);
                wake();
            }
        }
    });
    Ok(manager)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_launch_forwards_its_files() {
        let files = vec![PathBuf::from("a b.RW2"), PathBuf::from("C:\\x\\ü.tif")];
        let m = forward_message(&files);
        assert!(m.ends_with("show\n"));
        let (got, show) = parse_forward(m.lines().map(String::from));
        assert!(show);
        assert_eq!(got.len(), 2);
        assert!(got.iter().all(|p| p.is_absolute()), "{got:?}");
        assert!(got[0].ends_with("a b.RW2"));
        assert!(got[1].ends_with("ü.tif"));
        let (got, show) = parse_forward(["show".to_string()].into_iter());
        assert!(got.is_empty() && show);
    }

    #[test]
    fn the_hotkey_and_layer_are_dynamazos() {
        assert_eq!(DYNAMAZO.hotkey, "Ctrl+Alt+D");
        assert_eq!(DYNAMAZO.layer_name, "Dynamazo");
        assert!(result_path().ends_with("Dynamazo.tif"));
    }
}
