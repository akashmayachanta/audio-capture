//! `audcap.exe --settings` / `--recordings`: a native window (tao) showing the
//! Svelte app in WebView2 (wry). The page and its API are served over the
//! `audcap` custom protocol (`http://audcap.localhost/`); see `web_api`.
//! Runs in its own short-lived process, so the tray never loads WebView2.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::WindowBuilder;
use windows::core::HSTRING;
use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
use wry::{NewWindowResponse, WebContext, WebViewBuilder};

/// The window stays hidden until the page has drawn, at most this long.
const SHOW_AT_LATEST: std::time::Duration = std::time::Duration::from_secs(3);

/// Sent to the event loop when the window may be shown.
#[derive(Debug)]
struct Show;

/// The WebView's colour before the page paints: `--bg` in `frontend/src/app.css`.
fn background(dark: bool) -> (u8, u8, u8, u8) {
    if dark { (0x11, 0x13, 0x17, 0xff) } else { (0xf4, 0xf5, 0xf7, 0xff) }
}

/// The page posts `ready` (`frontend/src/main.ts`) once it has drawn its first frame.
fn is_ready_message(body: &str) -> bool {
    body == "ready"
}

use crate::audio::device::{self, DeviceInfo};
use crate::web_api::{self, Host};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Recordings,
    Settings,
}

const APP_ORIGIN: &str = "http://audcap.localhost/";

/// Only the app itself may load in the window (not a dropped file, not a link).
pub fn is_app_url(url: &str) -> bool {
    url.starts_with(APP_ORIGIN)
}

struct WindowHost {
    config_path: PathBuf,
    transcriber: crate::transcriber::Launcher,
    /// Held while the folder dialog is open, so a second Browse doesn't open a second dialog.
    picking: Mutex<()>,
    /// Held while Detect waits for a key, so two requests don't race for the same press.
    detecting: Mutex<()>,
    /// Settings' microphone test, while it runs.
    mic_test: Mutex<Option<crate::dictation::mic_test::MicTestRun>>,
}

impl Host for WindowHost {
    fn config_path(&self) -> PathBuf {
        self.config_path.clone()
    }

    fn devices(&self) -> (Vec<DeviceInfo>, Vec<DeviceInfo>) {
        // Device enumeration needs an MTA thread.
        std::thread::spawn(|| {
            let _ = wasapi::initialize_mta();
            (
                device::list(wasapi::Direction::Capture).unwrap_or_default(),
                device::list(wasapi::Direction::Render).unwrap_or_default(),
            )
        })
        .join()
        .unwrap_or_default()
    }

    fn pick_folder(&self, start: &Path) -> Option<PathBuf> {
        let _one_at_a_time = self.picking.try_lock().ok()?;
        rfd::FileDialog::new().set_directory(start).pick_folder()
    }

    fn open_folder(&self, dir: &Path) {
        let _ = std::fs::create_dir_all(dir);
        if let Err(e) = std::process::Command::new("explorer").arg(dir).spawn() {
            tracing::warn!("open folder: {e}");
        }
    }

    fn exe_path(&self) -> PathBuf {
        std::env::current_exe().unwrap_or_default()
    }

    fn start_transcriber(&self, dir: &Path) -> Result<(), String> {
        self.transcriber.start(dir, None)
    }

    fn transcriber_status(&self) -> crate::transcriber::LaunchStatus {
        self.transcriber.status()
    }

    fn detect_key(&self, timeout: std::time::Duration) -> Option<(String, String)> {
        let _one_at_a_time = self.detecting.try_lock().ok()?;
        crate::dictation::rawinput::detect_next_key(timeout).map(|(key, name)| (key.to_string(), name))
    }

    fn mic_test_start(&self, device: Option<String>, margin_db: f32) -> Result<(), String> {
        let mut slot = self.mic_test.lock().map_err(|_| "mic test lock poisoned".to_string())?;
        slot.take(); // the old one releases the mic first
        *slot = Some(crate::dictation::mic_test::MicTestRun::start(device, margin_db));
        Ok(())
    }

    fn mic_test_view(&self) -> Option<crate::dictation::mic_test::MicView> {
        let mut slot = self.mic_test.lock().ok()?;
        let view = slot.as_ref().and_then(|t| t.view());
        if view.is_none() {
            slot.take();
        }
        view
    }

    fn mic_test_stop(&self) {
        if let Ok(mut slot) = self.mic_test.lock() {
            slot.take();
        }
    }

    /// Speech-API jobs run in the tray (they outlive this window): ask it.
    fn forward_speech(&self, req: &http::Request<Vec<u8>>) -> http::Response<Vec<u8>> {
        let port = crate::config::Config::load_or_create(&self.config_path).web_port;
        web_api::server::forward(port, req)
    }
}

fn webview_data_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("AudCap").join("webview")
}

pub fn run(config_path: PathBuf, page: Page) -> Result<()> {
    let result = open(config_path, page);
    if let Err(e) = &result {
        let text = HSTRING::from(format!("AudCap could not open its window.\n\n{e:#}\n\nIs the Microsoft Edge WebView2 runtime installed?"));
        unsafe {
            MessageBoxW(None, &text, &HSTRING::from("AudCap"), MB_OK | MB_ICONERROR);
        }
    }
    result
}

fn open(config_path: PathBuf, page: Page) -> Result<()> {
    let event_loop = EventLoopBuilder::<Show>::with_user_event().build();
    let bg = background(crate::dictation::overlay::system_uses_dark_theme());
    let window = WindowBuilder::new()
        // The first frames after showing are the window's own (WebView2 has not
        // presented yet): the page colour, not white.
        .with_background_color(bg)
        .with_title("AudCap")
        .with_inner_size(LogicalSize::new(1100.0, 720.0))
        .with_min_inner_size(LogicalSize::new(760.0, 520.0))
        // Opens maximised; the size above is what Restore goes back to. Hidden
        // until the page has drawn: shown at once, it would be blank (white)
        // while WebView2 starts.
        .with_maximized(true)
        .with_visible(false)
        .with_window_icon(tao::window::Icon::from_rgba(crate::icon::render(32, [220, 40, 40]), 32, 32).ok())
        .build(&event_loop)
        .context("create window")?;

    let log = crate::config::app_dir().join("logs").join("transcriber.log");
    let host = Arc::new(WindowHost { config_path, transcriber: crate::transcriber::Launcher::new(log), picking: Mutex::new(()), detecting: Mutex::new(()), mic_test: Mutex::new(None) });
    let fragment = match page {
        Page::Recordings => "#/recordings",
        Page::Settings => "#/settings",
    };
    let loaded = event_loop.create_proxy();
    let fallback = event_loop.create_proxy();
    // If the load event never comes, show the window anyway.
    std::thread::spawn(move || {
        std::thread::sleep(SHOW_AT_LATEST);
        let _ = fallback.send_event(Show);
    });
    let mut context = WebContext::new(Some(webview_data_dir()));
    let webview = WebViewBuilder::new_with_web_context(&mut context)
        .with_url(format!("{APP_ORIGIN}{fragment}"))
        // Page "loaded" comes before its first paint (a white window); wait for the
        // page to say it has drawn.
        .with_ipc_handler(move |request| {
            if is_ready_message(request.body()) {
                let _ = loaded.send_event(Show);
            }
        })
        .with_background_color(bg)
        .with_devtools(cfg!(debug_assertions))
        // A dropped file or a followed link must not replace the app.
        .with_drag_drop_handler(|_| true)
        .with_navigation_handler(|url| is_app_url(&url))
        .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
        .with_asynchronous_custom_protocol("audcap".into(), move |_id, request, responder| {
            // Off the UI thread: the folder picker blocks, and big audio reads take a moment.
            let host = Arc::clone(&host);
            std::thread::spawn(move || responder.respond(web_api::handle(host.as_ref(), &request)));
        })
        .build(&window)
        .context("create WebView2")?;

    let mut shown = false;
    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        let _keep_alive = (&webview, &context);
        match event {
            Event::UserEvent(Show) if !shown => {
                shown = true;
                window.set_visible(true);
                window.set_focus();
            }
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => *control_flow = ControlFlow::Exit,
            _ => {}
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_webview_background_is_the_page_background() {
        // `--bg` in frontend/src/app.css, so no white shows before the page paints.
        assert_eq!(background(false), (0xf4, 0xf5, 0xf7, 0xff));
        assert_eq!(background(true), (0x11, 0x13, 0x17, 0xff));
    }

    #[test]
    fn only_the_page_saying_ready_shows_the_window() {
        assert!(is_ready_message("ready"));
        assert!(!is_ready_message(""));
        assert!(!is_ready_message("ready now"));
    }

    #[test]
    fn only_the_app_origin_may_load_in_the_window() {
        assert!(is_app_url("http://audcap.localhost/#/settings"));
        assert!(is_app_url("http://audcap.localhost/api/audio?id=a.opus"));
        assert!(!is_app_url("file:///C:/Users/me/Documents/a.opus"));
        assert!(!is_app_url("https://example.com/"));
        assert!(!is_app_url("http://audcap.localhost.example.com/"));
        assert!(!is_app_url("http://127.0.0.1:8765/api/state"));
    }
}
