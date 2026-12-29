//! Tray icon + context menu. The icon colour tracks the controller state:
//! grey = idle, blue = armed, red = recording, amber = paused.

use std::time::Duration;

use anyhow::Result;
use tray_icon::menu::{CheckMenuItem, Menu, MenuId, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, MouseButton, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::config::{CaptureMode, Config};
use crate::connections::{self, Choice, Feature};
use crate::controller::State;
use crate::dictation::service::{self, MenuView};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconKind {
    Idle,
    Armed,
    Recording,
    Paused,
}

impl IconKind {
    pub fn for_state(state: &State) -> Self {
        match state {
            State::Idle => IconKind::Idle,
            State::Armed => IconKind::Armed,
            State::Recording { .. } => IconKind::Recording,
            State::Paused { .. } => IconKind::Paused,
        }
    }

    fn rgb(self) -> [u8; 3] {
        match self {
            IconKind::Idle => [128, 128, 128],
            IconKind::Armed => [30, 120, 230],
            IconKind::Recording => [220, 40, 40],
            IconKind::Paused => [240, 170, 0],
        }
    }
}

pub const ICON_SIZE: u32 = 32;

/// The AudCap mark (`crate::icon`) in the state colour, RGBA.
pub fn icon_rgba(kind: IconKind) -> Vec<u8> {
    crate::icon::render(ICON_SIZE, kind.rgb())
}

/// Double-clicking the icon opens the window (Recordings); the menu is on right-click.
pub fn command_for_icon_event(event: &TrayIconEvent) -> Option<MenuCommand> {
    match event {
        TrayIconEvent::DoubleClick { button, .. } => double_click_command(*button),
        _ => None,
    }
}

fn double_click_command(button: MouseButton) -> Option<MenuCommand> {
    (button == MouseButton::Left).then_some(MenuCommand::Recordings)
}

pub fn tooltip(state: &State, elapsed: Duration) -> String {
    let clock = || {
        let s = elapsed.as_secs();
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    };
    let with_app = |verb: &str, app: &Option<String>| match app {
        Some(a) => format!("AudCap — {verb} {a} {}", clock()),
        None => format!("AudCap — {verb} {}", clock()),
    };
    match state {
        State::Idle => "AudCap — idle".into(),
        State::Armed => "AudCap — waiting for a meeting".into(),
        State::Recording { app, .. } => with_app("recording", app),
        State::Paused { app, .. } => with_app("paused", app),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuCommand {
    StartStop,
    PauseResume,
    Split,
    Marker,
    /// Start or stop hands-free dictation (hotkey only, no menu item).
    Dictate,
    ToggleAuto,
    Mode(CaptureMode),
    /// A model in the speech service submenu: start the service with it, or
    /// switch the running one to it (an id from `service::MODELS`).
    SpeechModel(&'static str),
    /// Stop the speech (transcriber) service.
    StopSpeech,
    /// Use this service for dictation: `connections::LOCAL` or a connection id.
    DictationService(String),
    /// Use this service for Transcribe on the Recordings page.
    TranscriptionService(String),
    OpenFolder,
    Recordings,
    Settings,
    Quit,
}

pub struct Tray {
    icon: TrayIcon,
    kind: Option<IconKind>,
    tooltip: String,
    start_stop: MenuItem,
    pause_resume: MenuItem,
    split: MenuItem,
    marker: MenuItem,
    auto: CheckMenuItem,
    modes: [(CaptureMode, CheckMenuItem); 3],
    speech: Submenu,
    speech_models: Vec<(&'static str, CheckMenuItem)>,
    speech_stop: MenuItem,
    /// What the speech submenu shows now; `None` = re-apply on the next `set_service`.
    speech_view: Option<MenuView>,
    dictation_service: ServicePicker,
    transcription_service: ServicePicker,
    open_folder: MenuItem,
    recordings: MenuItem,
    settings: MenuItem,
    quit: MenuItem,
}

impl Tray {
    pub fn new() -> Result<Self> {
        let start_stop = MenuItem::new("Start recording", true, None);
        let pause_resume = MenuItem::new("Pause", false, None);
        let split = MenuItem::new("Split now", false, None);
        let marker = MenuItem::new("Add marker", false, None);
        let auto = CheckMenuItem::new("Auto-record meetings", true, false, None);
        let modes = [
            (CaptureMode::Mic, CheckMenuItem::new("Microphone only", true, false, None)),
            (CaptureMode::System, CheckMenuItem::new("System audio only", true, false, None)),
            (CaptureMode::Both, CheckMenuItem::new("Microphone + system", true, false, None)),
        ];
        let capture = Submenu::with_items("Capture", true, &[&modes[0].1, &modes[1].1, &modes[2].1])?;
        let speech_models: Vec<(&'static str, CheckMenuItem)> =
            service::MODELS.iter().map(|(id, label)| (*id, CheckMenuItem::new(*label, true, false, None))).collect();
        let speech_stop = MenuItem::new("Stop speech service", false, None);
        let speech = Submenu::new("Speech service", true);
        for (_, item) in &speech_models {
            speech.append(item)?;
        }
        speech.append_items(&[&PredefinedMenuItem::separator(), &speech_stop])?;
        let dictation_service = ServicePicker::new("Dictation service");
        let transcription_service = ServicePicker::new("Transcription service");
        let open_folder = MenuItem::new("Open recordings folder", true, None);
        let recordings = MenuItem::new("Recordings…", true, None);
        let settings = MenuItem::new("Settings…", true, None);
        let quit = MenuItem::new("Quit", true, None);
        let menu = Menu::with_items(&[
            &start_stop,
            &pause_resume,
            &split,
            &marker,
            &PredefinedMenuItem::separator(),
            &auto,
            &capture,
            &PredefinedMenuItem::separator(),
            &dictation_service.menu,
            &transcription_service.menu,
            &speech,
            &PredefinedMenuItem::separator(),
            &open_folder,
            &recordings,
            &settings,
            &PredefinedMenuItem::separator(),
            &quit,
        ])?;
        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            // Left button is for double-click (open the window); a single left
            // click would otherwise pop the menu up over it.
            .with_menu_on_left_click(false)
            .with_tooltip("AudCap")
            .with_icon(make_icon(IconKind::Idle)?)
            .build()?;
        Ok(Self {
            icon,
            kind: None,
            tooltip: String::new(),
            start_stop,
            pause_resume,
            split,
            marker,
            auto,
            modes,
            speech,
            speech_models,
            speech_stop,
            speech_view: None,
            dictation_service,
            transcription_service,
            open_folder,
            recordings,
            settings,
            quit,
        })
    }

    /// Shows the speech service's state in its submenu. Cheap when unchanged.
    pub fn set_service(&mut self, view: MenuView) {
        if self.speech_view.as_ref() == Some(&view) {
            return;
        }
        self.speech.set_text(&view.title);
        for ((_, item), m) in self.speech_models.iter().zip(&view.models) {
            item.set_text(&m.text);
            item.set_enabled(m.enabled);
            item.set_checked(m.checked);
        }
        self.speech_stop.set_enabled(view.stop_enabled);
        self.speech_view = Some(view);
    }

    /// Check items toggle themselves on click: makes the next `set_service` re-apply its view.
    pub fn invalidate_service(&mut self) {
        self.speech_view = None;
    }

    pub fn command_for(&self, id: &MenuId) -> Option<MenuCommand> {
        let is = |item_id: &MenuId| item_id == id;
        if is(self.start_stop.id()) {
            Some(MenuCommand::StartStop)
        } else if is(self.pause_resume.id()) {
            Some(MenuCommand::PauseResume)
        } else if is(self.split.id()) {
            Some(MenuCommand::Split)
        } else if is(self.marker.id()) {
            Some(MenuCommand::Marker)
        } else if is(self.auto.id()) {
            Some(MenuCommand::ToggleAuto)
        } else if is(self.speech_stop.id()) {
            Some(MenuCommand::StopSpeech)
        } else if let Some((model, _)) = self.speech_models.iter().find(|(_, item)| is(item.id())) {
            Some(MenuCommand::SpeechModel(model))
        } else if let Some(v) = self.dictation_service.value_for(id) {
            Some(MenuCommand::DictationService(v))
        } else if let Some(v) = self.transcription_service.value_for(id) {
            Some(MenuCommand::TranscriptionService(v))
        } else if is(self.open_folder.id()) {
            Some(MenuCommand::OpenFolder)
        } else if is(self.recordings.id()) {
            Some(MenuCommand::Recordings)
        } else if is(self.settings.id()) {
            Some(MenuCommand::Settings)
        } else if is(self.quit.id()) {
            Some(MenuCommand::Quit)
        } else {
            self.modes.iter().find(|(_, item)| is(item.id())).map(|(m, _)| MenuCommand::Mode(*m))
        }
    }

    /// Syncs icon, tooltip and menu with the current state. Cheap when nothing changed.
    pub fn update(&mut self, state: &State, elapsed: Duration) {
        let kind = IconKind::for_state(state);
        if self.kind != Some(kind) {
            self.kind = Some(kind);
            match make_icon(kind) {
                Ok(icon) => {
                    let _ = self.icon.set_icon(Some(icon));
                }
                Err(e) => tracing::warn!("icon: {e:#}"),
            }
            let recording = matches!(kind, IconKind::Recording | IconKind::Paused);
            self.start_stop.set_text(if recording { "Stop recording" } else { "Start recording" });
            self.pause_resume.set_text(if kind == IconKind::Paused { "Resume" } else { "Pause" });
            self.pause_resume.set_enabled(recording);
            self.split.set_enabled(recording);
            self.marker.set_enabled(recording);
        }
        let tip = tooltip(state, elapsed);
        if tip != self.tooltip {
            let _ = self.icon.set_tooltip(Some(&tip));
            self.tooltip = tip;
        }
    }

    /// Check items toggle themselves on click; call after any click or config
    /// change to re-assert what the config says.
    pub fn sync_checks(&mut self, config: &Config) {
        self.auto.set_checked(config.auto_record);
        for (mode, item) in &self.modes {
            item.set_checked(*mode == config.capture_mode);
        }
        self.dictation_service.show(connections::tray_choices(&config.connections, Feature::Dictation, &config.dictation.service));
        self.transcription_service.show(connections::tray_choices(&config.connections, Feature::Recordings, &config.transcription.service));
    }
}

/// A submenu that picks one service (`connections::tray_choices`), the one in use ticked.
struct ServicePicker {
    menu: Submenu,
    /// (value, item), in menu order.
    items: Vec<(String, CheckMenuItem)>,
}

impl ServicePicker {
    fn new(title: &str) -> Self {
        Self { menu: Submenu::new(title, true), items: Vec::new() }
    }

    /// Rebuilds the items when the list changed; always re-asserts the ticks
    /// (a check item toggles itself on click).
    fn show(&mut self, choices: Vec<Choice>) {
        let same = self.items.len() == choices.len()
            && self.items.iter().zip(&choices).all(|((v, item), c)| *v == c.value && item.text() == c.label);
        if !same {
            while self.menu.remove_at(0).is_some() {}
            self.items = choices.iter().map(|c| (c.value.clone(), CheckMenuItem::new(&c.label, true, false, None))).collect();
            for (_, item) in &self.items {
                if let Err(e) = self.menu.append(item) {
                    tracing::warn!("tray service item: {e}");
                }
            }
        }
        for ((_, item), c) in self.items.iter().zip(&choices) {
            item.set_checked(c.checked);
        }
    }

    fn value_for(&self, id: &MenuId) -> Option<String> {
        self.items.iter().find(|(_, item)| item.id() == id).map(|(v, _)| v.clone())
    }
}

fn make_icon(kind: IconKind) -> Result<Icon> {
    Ok(Icon::from_rgba(icon_rgba(kind), ICON_SIZE, ICON_SIZE)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::Trigger;

    fn rec(app: Option<&str>) -> State {
        State::Recording { trigger: Trigger::Auto, app: app.map(String::from) }
    }

    #[test]
    fn icon_kind_follows_state() {
        assert_eq!(IconKind::for_state(&State::Idle), IconKind::Idle);
        assert_eq!(IconKind::for_state(&State::Armed), IconKind::Armed);
        assert_eq!(IconKind::for_state(&rec(None)), IconKind::Recording);
        assert_eq!(
            IconKind::for_state(&State::Paused { trigger: Trigger::Manual, app: None }),
            IconKind::Paused
        );
    }

    #[test]
    fn icon_is_a_white_wave_on_a_coloured_square() {
        let px = icon_rgba(IconKind::Recording);
        assert_eq!(px.len(), (ICON_SIZE * ICON_SIZE * 4) as usize);
        let at = |x: u32, y: u32| {
            let i = ((y * ICON_SIZE + x) * 4) as usize;
            [px[i], px[i + 1], px[i + 2], px[i + 3]]
        };
        assert_eq!(at(16, 16), [255, 255, 255, 255], "middle bar");
        assert_eq!(at(13, 16), [220, 40, 40, 255], "gap between bars");
        assert_eq!(at(16, 3), [220, 40, 40, 255], "above the wave");
        assert_eq!(at(0, 0)[3], 0, "corner is transparent");
    }

    #[test]
    fn left_double_click_opens_the_window() {
        assert_eq!(double_click_command(MouseButton::Left), Some(MenuCommand::Recordings));
        assert_eq!(double_click_command(MouseButton::Right), None);
    }

    #[test]
    fn tooltip_shows_state_app_and_elapsed() {
        assert_eq!(tooltip(&State::Idle, Duration::ZERO), "AudCap — idle");
        assert_eq!(tooltip(&State::Armed, Duration::ZERO), "AudCap — waiting for a meeting");
        assert_eq!(
            tooltip(&rec(Some("Teams")), Duration::from_secs(3723)),
            "AudCap — recording Teams 1:02:03"
        );
        assert_eq!(tooltip(&rec(None), Duration::from_secs(65)), "AudCap — recording 0:01:05");
        assert_eq!(
            tooltip(&State::Paused { trigger: Trigger::Manual, app: Some("Zoom".into()) }, Duration::from_secs(5)),
            "AudCap — paused Zoom 0:00:05"
        );
    }
}
