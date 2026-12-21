//! Notification-area ("tray") icon: the "Keep running in the notification area" choice. Adapted from
//! Colorazo's `tray.rs`.
//!
//! With the choice on, closing the window only hides it. Dynamazo keeps running, so Ctrl+Alt+D answers at
//! once, and after Apply/Cancel with a PhotoCraft picture the window goes back to the tray. The icon's menu
//! shows the window, gets the current PhotoCraft picture or quits; a left click shows the window.
//!
//! A window hidden with Win32 gets no paint events, so egui does not run while it is hidden. Everything
//! that must wake Dynamazo (tray menu, hotkey, second launch) therefore calls [`reveal`] first, from
//! whatever thread it runs on.

#[cfg(windows)]
pub use imp::{create, hide, reveal, set_window, Tray};

#[cfg(not(windows))]
pub use stub::{create, hide, reveal, set_window, Tray};

#[cfg(windows)]
mod imp {
    use crate::i18n::tr;
    use crate::link::Msg;
    use crossbeam_channel::Sender;
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SetForegroundWindow, ShowWindow, SW_HIDE, SW_SHOW,
    };

    static HWND: AtomicIsize = AtomicIsize::new(0);
    static HIDDEN: AtomicBool = AtomicBool::new(false);

    /// Remembers Dynamazo's main window (from eframe's creation context).
    pub fn set_window(hwnd: isize) {
        HWND.store(hwnd, Ordering::SeqCst);
    }

    /// Hides the window (it stays running in the tray).
    pub fn hide() {
        let h = HWND.load(Ordering::SeqCst);
        if h != 0 {
            HIDDEN.store(true, Ordering::SeqCst);
            // SAFETY: plain Win32 call on our own top-level window handle.
            unsafe {
                ShowWindow(h as _, SW_HIDE);
            }
        }
    }

    /// Shows the window again if [`hide`] hid it. Safe to call from any thread, and when not hidden.
    pub fn reveal() {
        let h = HWND.load(Ordering::SeqCst);
        if h != 0 && HIDDEN.swap(false, Ordering::SeqCst) {
            // SAFETY: plain Win32 calls on our own top-level window handle.
            unsafe {
                ShowWindow(h as _, SW_SHOW);
                SetForegroundWindow(h as _);
            }
        }
    }

    const SHOW: &str = "dynamazo.show";
    const FETCH: &str = "dynamazo.fetch";
    const QUIT: &str = "dynamazo.quit";

    /// The tray icon; removed from the notification area when dropped.
    pub struct Tray {
        _icon: tray_icon::TrayIcon,
    }

    impl Drop for Tray {
        fn drop(&mut self) {
            MenuEvent::set_event_handler(None::<fn(MenuEvent)>);
            TrayIconEvent::set_event_handler(None::<fn(TrayIconEvent)>);
            reveal();
        }
    }

    /// Adds the icon. Its menu sends [`Msg::Show`], [`Msg::FetchRequested`] or [`Msg::Quit`]; `wake`
    /// repaints the UI.
    pub fn create(
        tx: Sender<Msg>,
        wake: impl Fn() + Send + Sync + Clone + 'static,
    ) -> anyhow::Result<Tray> {
        let menu = Menu::new();
        menu.append(&MenuItem::with_id(SHOW, tr("tray.show"), true, None))?;
        menu.append(&MenuItem::with_id(
            FETCH,
            format!("{}\tCtrl+Alt+D", tr("tray.fetch")),
            true,
            None,
        ))?;
        menu.append(&PredefinedMenuItem::separator())?;
        menu.append(&MenuItem::with_id(QUIT, tr("tray.quit"), true, None))?;

        let (tx2, wake2) = (tx.clone(), wake.clone());
        MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
            let msg = match e.id.0.as_str() {
                SHOW => Msg::Show,
                FETCH => Msg::FetchRequested,
                QUIT => Msg::Quit,
                _ => return,
            };
            reveal();
            let _ = tx.send(msg);
            wake();
        }));
        TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = e
            {
                reveal();
                let _ = tx2.send(Msg::Show);
                wake2();
            }
        }));

        let icon = tray_icon::Icon::from_rgba(crate::icon_rgba(32), 32, 32)?;
        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_tooltip("Dynamazo")
            .with_icon(icon)
            .build()?;
        Ok(Tray { _icon: icon })
    }
}

#[cfg(not(windows))]
mod stub {
    use crate::link::Msg;
    use crossbeam_channel::Sender;

    pub struct Tray;
    pub fn set_window(_hwnd: isize) {}
    pub fn hide() {}
    pub fn reveal() {}
    pub fn create(
        _tx: Sender<Msg>,
        _wake: impl Fn() + Send + Sync + Clone + 'static,
    ) -> anyhow::Result<Tray> {
        anyhow::bail!("the notification-area icon is only available on Windows for now")
    }
}
