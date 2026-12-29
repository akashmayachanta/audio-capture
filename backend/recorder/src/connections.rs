//! Speech services set up once on the Services tab (`[[connections]]` in config.toml),
//! and how a feature's choice (`"local"` or a connection id) turns into a route.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::config::{ClaudeVoice, SpeechApi};

/// The service value for the transcriber on this PC. Never a connection id.
pub const LOCAL: &str = "local";

/// One speech service. `kind` stays a string, and fields this build doesn't know
/// are kept in `extra`, so a connection made by a newer AudCap survives a save.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Connection {
    /// Stable; services refer to it. A rename doesn't change it.
    pub id: String,
    pub name: String,
    /// `http` (OpenAI-compatible), `ws` (office speech service WebSocket), `claude`,
    /// `llm` (OpenAI-compatible chat, for summaries only).
    pub kind: String,
    pub base_url: String,
    /// Empty = none.
    pub api_key: String,
    pub model: String,
    /// Empty = the server detects it.
    pub language: String,
    /// `claude` only: the Claude Code folder; empty = the default sign-in.
    pub config_dir: String,
    /// `llm` only: `on`, `off`, or empty = the server decides.
    pub thinking: String,
    /// `llm` only: show the answer while it is written.
    pub stream: bool,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl Default for Connection {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            kind: "http".into(),
            base_url: String::new(),
            api_key: String::new(),
            model: String::new(),
            language: String::new(),
            config_dir: String::new(),
            thinking: String::new(),
            stream: false,
            extra: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Http,
    Ws,
    Claude,
    /// Writes summaries; no speech to text, so not in `Caps`.
    Llm,
    /// Made by a newer AudCap: kept, never used.
    Unknown,
}

/// What a kind can be used for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Caps {
    pub recordings: bool,
    pub dictation: bool,
}

impl Kind {
    pub fn caps(self) -> Caps {
        match self {
            Kind::Http => Caps { recordings: true, dictation: true },
            Kind::Ws | Kind::Claude => Caps { recordings: false, dictation: true },
            Kind::Llm | Kind::Unknown => Caps { recordings: false, dictation: false },
        }
    }
}

impl Connection {
    pub fn kind(&self) -> Kind {
        match self.kind.as_str() {
            "http" => Kind::Http,
            "ws" => Kind::Ws,
            "claude" => Kind::Claude,
            "llm" => Kind::Llm,
            _ => Kind::Unknown,
        }
    }

    pub fn sanitized(mut self) -> Self {
        let api = self.speech_api();
        self.base_url = api.base_url;
        self.api_key = api.api_key;
        self.model = api.model;
        self.language = api.language;
        self.config_dir = self.claude_voice().config_dir;
        self.kind = self.kind.trim().to_ascii_lowercase();
        self.thinking = self.thinking.trim().to_ascii_lowercase();
        if !matches!(self.thinking.as_str(), "on" | "off") {
            self.thinking.clear();
        }
        self.id = self.id.trim().to_string();
        self.name = self.name.trim().to_string();
        // TOML has no null.
        self.extra.retain(|_, v| !v.is_null());
        self
    }

    pub fn speech_api(&self) -> SpeechApi {
        SpeechApi { base_url: self.base_url.clone(), api_key: self.api_key.clone(), model: self.model.clone(), language: self.language.clone() }.sanitized()
    }

    pub fn claude_voice(&self) -> ClaudeVoice {
        ClaudeVoice { config_dir: self.config_dir.clone() }.sanitized()
    }

    /// Why it can't be used yet, in the user's words; None = ready.
    pub fn problem(&self) -> Option<String> {
        let api = self.speech_api();
        let name = &self.name;
        match self.kind() {
            Kind::Unknown => Some(format!("“{name}” needs a newer version of AudCap.")),
            Kind::Http | Kind::Ws | Kind::Llm if api.base_url.is_empty() => Some(format!("Set the address of “{name}” in Settings → Services.")),
            Kind::Http | Kind::Llm if api.model.is_empty() => Some(format!("Set the model name of “{name}” in Settings → Services.")),
            _ => None,
        }
    }
}

/// Where dictation sends the audio.
#[derive(Clone, Debug, PartialEq)]
pub enum DictationRoute {
    Local,
    Http(SpeechApi),
    Ws(SpeechApi),
    Claude(ClaudeVoice),
}

/// Where Transcribe on the Recordings page sends a recording.
#[derive(Clone, Debug, PartialEq)]
pub enum RecordingsRoute {
    Local,
    Api(Connection),
}

fn find<'a>(conns: &'a [Connection], service: &str, tab: &str) -> Result<&'a Connection, String> {
    conns.iter().find(|c| c.id == service).ok_or_else(|| format!("The service “{service}” no longer exists. Pick another in Settings → {tab}."))
}

pub fn dictation_route(conns: &[Connection], service: &str) -> Result<DictationRoute, String> {
    if service == LOCAL {
        return Ok(DictationRoute::Local);
    }
    let c = find(conns, service, "Dictation")?;
    if c.kind() == Kind::Llm {
        return Err(format!("“{}” can't be used for dictation. Pick another in Settings → Dictation.", c.name));
    }
    if let Some(p) = c.problem() {
        return Err(p);
    }
    Ok(match c.kind() {
        Kind::Http => DictationRoute::Http(c.speech_api()),
        Kind::Ws => DictationRoute::Ws(c.speech_api()),
        Kind::Claude => DictationRoute::Claude(c.claude_voice()),
        Kind::Llm | Kind::Unknown => unreachable!("refused above"),
    })
}

/// What a service is picked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Feature {
    Dictation,
    Recordings,
}

/// One item of a tray service submenu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    /// `LOCAL` or a connection id.
    pub value: String,
    pub label: String,
    pub checked: bool,
}

/// The tray's Dictation / Transcription service submenu: This PC, then each service
/// that can do `feature`, and "Deleted service" when `current` is gone. As `choices`
/// in `frontend/src/lib/connections.ts`.
pub fn tray_choices(conns: &[Connection], feature: Feature, current: &str) -> Vec<Choice> {
    let item = |value: &str, label: String| Choice { value: value.into(), checked: value == current, label };
    let mut out = vec![item(LOCAL, "This PC".into())];
    for c in conns {
        let caps = c.kind().caps();
        if !(match feature { Feature::Dictation => caps.dictation, Feature::Recordings => caps.recordings }) {
            continue;
        }
        let kind = match c.kind() {
            Kind::Http => "HTTP",
            Kind::Ws => "WebSocket",
            Kind::Claude => "Claude",
            Kind::Llm | Kind::Unknown => unreachable!("neither turns speech into text"),
        };
        let name = if c.name.trim().is_empty() { "Unnamed service" } else { c.name.trim() };
        // Windows menus read a single & as the shortcut-key marker.
        out.push(item(&c.id, format!("{} ({kind})", name.replace('&', "&&"))));
    }
    if current != LOCAL && !conns.iter().any(|c| c.id == current) {
        out.push(item(current, "Deleted service".into()));
    }
    out
}

pub fn recordings_route(conns: &[Connection], service: &str) -> Result<RecordingsRoute, String> {
    if service == LOCAL {
        return Ok(RecordingsRoute::Local);
    }
    let c = find(conns, service, "Transcription")?;
    if !c.kind().caps().recordings {
        return Err(format!("“{}” can't transcribe recordings. Pick another in Settings → Transcription.", c.name));
    }
    Ok(RecordingsRoute::Api(c.clone()))
}

/// The LLM that writes summaries, or why there is none (`service` empty = none picked).
pub fn summary_connection<'a>(conns: &'a [Connection], service: &str) -> Result<&'a Connection, String> {
    if service.is_empty() {
        return Err("Add an LLM in Settings → Services, then pick it in Settings → Summaries.".into());
    }
    let c = find(conns, service, "Summaries")?;
    if c.kind() != Kind::Llm {
        return Err(format!("“{}” can't write summaries. Pick another in Settings → Summaries.", c.name));
    }
    c.problem().map_or(Ok(c), Err)
}

/// The http connection the `/api/speech/*` routes use: `service` when it is http,
/// else the first http one.
pub fn speech_connection<'a>(conns: &'a [Connection], service: &str) -> Option<&'a Connection> {
    let http = |c: &&Connection| c.kind() == Kind::Http;
    conns.iter().filter(http).find(|c| c.id == service).or_else(|| conns.iter().find(http))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conn(id: &str, kind: &str, url: &str, model: &str) -> Connection {
        Connection { id: id.into(), name: id.to_uppercase(), kind: kind.into(), base_url: url.into(), model: model.into(), language: "en".into(), ..Connection::default() }
    }

    #[test]
    fn kinds_and_caps() {
        assert_eq!(Connection::default().kind, "http");
        let k = |s: &str| conn("a", s, "", "").kind();
        assert_eq!(k("http"), Kind::Http);
        assert_eq!(k("ws"), Kind::Ws);
        assert_eq!(k("claude"), Kind::Claude);
        assert_eq!(k("llm"), Kind::Llm);
        assert_eq!(k("deepgram"), Kind::Unknown);
        let caps = |kind: Kind| (kind.caps().recordings, kind.caps().dictation);
        assert_eq!(caps(Kind::Http), (true, true));
        assert_eq!(caps(Kind::Ws), (false, true));
        assert_eq!(caps(Kind::Claude), (false, true));
        assert_eq!(caps(Kind::Unknown), (false, false));
        assert_eq!(caps(Kind::Llm), (false, false), "an LLM is for summaries only");
    }

    #[test]
    fn sanitized_trims() {
        let mut c = conn("a", " WS ", " http://x/v1/ ", " m ");
        c.language = "Auto".into();
        c.config_dir = "\"C:\\x\\\"".into();
        c.extra.insert("gone".into(), serde_json::Value::Null);
        c.extra.insert("region".into(), serde_json::json!("eu"));
        let c = c.sanitized();
        assert_eq!(c.kind, "ws");
        assert_eq!(c.base_url, "http://x/v1");
        assert_eq!(c.model, "m");
        assert_eq!(c.language, "");
        assert_eq!(c.config_dir, "C:\\x");
        assert_eq!(c.extra.len(), 1);
        assert_eq!(c.extra["region"], "eu");
    }

    #[test]
    fn thinking_is_on_off_or_up_to_the_server() {
        let t = |s: &str| Connection { thinking: s.into(), ..Connection::default() }.sanitized().thinking;
        assert_eq!((t(" Off "), t("ON"), t(""), t("maybe")), ("off".into(), "on".into(), String::new(), String::new()));
        let old: Connection = serde_json::from_str(r#"{"id":"l","kind":"llm"}"#).unwrap();
        assert_eq!(old.thinking, "", "a config from before this setting");
    }

    #[test]
    fn problem_by_kind() {
        let named = |mut c: Connection| {
            c.name = "A".into();
            c.problem()
        };
        assert_eq!(named(conn("a", "http", "", "m")).as_deref(), Some("Set the address of “A” in Settings → Services."));
        assert_eq!(named(conn("a", "http", "http://x/v1", "")).as_deref(), Some("Set the model name of “A” in Settings → Services."));
        assert_eq!(named(conn("a", "http", "http://x/v1", "m")), None);
        assert_eq!(named(conn("a", "ws", "", "")).as_deref(), Some("Set the address of “A” in Settings → Services."));
        assert_eq!(named(conn("a", "ws", "http://x/v1", "")), None);
        assert_eq!(named(conn("a", "claude", "", "")), None);
        assert_eq!(named(conn("a", "llm", "", "m")).as_deref(), Some("Set the address of “A” in Settings → Services."));
        assert_eq!(named(conn("a", "llm", "http://x/v1", "")).as_deref(), Some("Set the model name of “A” in Settings → Services."));
        assert_eq!(named(conn("a", "llm", "http://x/v1", "m")), None);
        assert_eq!(named(conn("a", "deepgram", "http://x", "m")).as_deref(), Some("“A” needs a newer version of AudCap."));
    }

    #[test]
    fn dictation_routes() {
        let mut claude = conn("c", "claude", "", "");
        claude.config_dir = "C:\\cl".into();
        let list = vec![conn("h", "http", "http://h/v1", "m"), conn("w", "ws", "http://w/v1", ""), claude, conn("bad", "http", "", "m")];
        assert!(matches!(dictation_route(&list, LOCAL), Ok(DictationRoute::Local)));
        assert!(matches!(dictation_route(&list, "h"), Ok(DictationRoute::Http(a)) if a.base_url == "http://h/v1" && a.model == "m"));
        assert!(matches!(dictation_route(&list, "w"), Ok(DictationRoute::Ws(a)) if a.base_url == "http://w/v1"));
        assert!(matches!(dictation_route(&list, "c"), Ok(DictationRoute::Claude(v)) if v.config_dir == "C:\\cl"));
        assert_eq!(dictation_route(&list, "gone").err().as_deref(), Some("The service “gone” no longer exists. Pick another in Settings → Dictation."));
        assert_eq!(dictation_route(&list, "bad").err().as_deref(), Some("Set the address of “BAD” in Settings → Services."));
    }

    #[test]
    fn tray_choices_list_this_pc_and_capable_services() {
        let mut unnamed = conn("u", "http", "http://u/v1", "m");
        unnamed.name = " ".into();
        let mut amp = conn("a", "claude", "", "");
        amp.name = "Q&A".into();
        let list = vec![conn("h", "http", "http://h/v1", "m"), conn("w", "ws", "http://w/v1", ""), amp, unnamed, conn("x", "deepgram", "", "")];
        let show = |feature, current: &str| -> Vec<(String, String, bool)> {
            tray_choices(&list, feature, current).into_iter().map(|c| (c.value, c.label, c.checked)).collect()
        };
        let t = |v: &str, l: &str, c: bool| (v.to_string(), l.to_string(), c);
        assert_eq!(
            show(Feature::Dictation, "w"),
            vec![t(LOCAL, "This PC", false), t("h", "H (HTTP)", false), t("w", "W (WebSocket)", true), t("a", "Q&&A (Claude)", false), t("u", "Unnamed service (HTTP)", false)],
            "& is doubled: Windows menus read a single one as a shortcut key"
        );
        assert_eq!(show(Feature::Recordings, LOCAL), vec![t(LOCAL, "This PC", true), t("h", "H (HTTP)", false), t("u", "Unnamed service (HTTP)", false)]);
        assert_eq!(show(Feature::Recordings, "gone"), vec![t(LOCAL, "This PC", false), t("h", "H (HTTP)", false), t("u", "Unnamed service (HTTP)", false), t("gone", "Deleted service", true)]);
    }

    #[test]
    fn an_llm_is_only_for_summaries() {
        let list = vec![conn("h", "http", "http://h/v1", "m"), conn("l", "llm", "http://l/v1", "m"), conn("bad", "llm", "", "m")];
        assert_eq!(summary_connection(&list, "l").map(|c| c.id.as_str()), Ok("l"));
        let why = |service: &str| summary_connection(&list, service).unwrap_err();
        assert_eq!(why(""), "Add an LLM in Settings → Services, then pick it in Settings → Summaries.");
        assert_eq!(why("gone"), "The service “gone” no longer exists. Pick another in Settings → Summaries.");
        assert_eq!(why("h"), "“H” can't write summaries. Pick another in Settings → Summaries.");
        assert_eq!(why("bad"), "Set the address of “BAD” in Settings → Services.");
        assert_eq!(dictation_route(&list, "l").unwrap_err(), "“L” can't be used for dictation. Pick another in Settings → Dictation.");
        assert!(recordings_route(&list, "l").is_err());
        assert_eq!(speech_connection(&list[1..], "l"), None);
        for feature in [Feature::Dictation, Feature::Recordings] {
            assert!(!tray_choices(&list, feature, LOCAL).iter().any(|c| c.value == "l"));
        }
    }

    #[test]
    fn recordings_routes() {
        let list = vec![conn("h", "http", "http://h/v1", "m"), conn("w", "ws", "http://w/v1", "")];
        assert!(matches!(recordings_route(&list, LOCAL), Ok(RecordingsRoute::Local)));
        assert!(matches!(recordings_route(&list, "h"), Ok(RecordingsRoute::Api(c)) if c.id == "h"));
        assert_eq!(recordings_route(&list, "w").err().as_deref(), Some("“W” can't transcribe recordings. Pick another in Settings → Transcription."));
        assert_eq!(recordings_route(&list, "gone").err().as_deref(), Some("The service “gone” no longer exists. Pick another in Settings → Transcription."));
    }

    #[test]
    fn speech_connection_fallback() {
        let list = vec![conn("w", "ws", "http://w/v1", ""), conn("h1", "http", "http://1/v1", "m"), conn("h2", "http", "http://2/v1", "m")];
        assert_eq!(speech_connection(&list, "h2").map(|c| c.id.as_str()), Some("h2"));
        assert_eq!(speech_connection(&list, LOCAL).map(|c| c.id.as_str()), Some("h1"));
        assert_eq!(speech_connection(&list, "w").map(|c| c.id.as_str()), Some("h1"));
        assert_eq!(speech_connection(&list[..1], LOCAL), None);
    }
}
