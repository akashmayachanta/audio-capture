//! Turns a config.toml from before `[[connections]]` (`[speech_api]`, `[claude]`,
//! `dictation.engine` / `server` / `server_url` / `api_key` / `model`) into connections
//! and the two service choices. Runs in `Config::parse` only for old files.

use crate::config::{Config, DictationEngine, DictationServer};
use crate::connections::{Connection, LOCAL};

/// A WebSocket service's address is written `ws://` / `wss://`.
fn ws_scheme(url: &str) -> String {
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("https://") {
        format!("wss://{}", &url["https://".len()..])
    } else if lower.starts_with("http://") {
        format!("ws://{}", &url["http://".len()..])
    } else {
        url.to_string()
    }
}

pub fn migrate(c: &mut Config) {
    let shared = c.speech_api.clone().sanitized();
    let d = &c.dictation;
    let mut conns: Vec<Connection> = Vec::new();
    let http = |id: &str, name: &str| Connection {
        id: id.into(),
        name: name.into(),
        kind: "http".into(),
        base_url: shared.base_url.clone(),
        api_key: shared.api_key.clone(),
        model: shared.model.clone(),
        language: shared.language.clone(),
        ..Connection::default()
    };
    let has_shared = !shared.base_url.is_empty();
    if has_shared {
        conns.push(http("speech-api", "Speech API"));
    }
    let own_model = d.model.trim().to_string();
    let model = if own_model.is_empty() { shared.model.clone() } else { own_model.clone() };
    let custom_url = d.server_url.trim().trim_end_matches('/').to_string();
    // A custom server with no URL never worked; the user's screen showed it as the shared one.
    let custom = d.server == DictationServer::Custom && !custom_url.is_empty();

    let dictation = match d.engine {
        DictationEngine::Local => LOCAL.to_string(),
        DictationEngine::Claude => "claude".to_string(),
        DictationEngine::Api | DictationEngine::Ws if custom => {
            let (kind, base_url) = if d.engine == DictationEngine::Ws { ("ws", ws_scheme(&custom_url)) } else { ("http", custom_url) };
            conns.push(Connection { kind: kind.into(), base_url, api_key: d.api_key.trim().into(), model, ..http("dictation-server", "Dictation server") });
            "dictation-server".to_string()
        }
        _ if !has_shared => LOCAL.to_string(),
        DictationEngine::Api if own_model.is_empty() => "speech-api".to_string(),
        DictationEngine::Api => {
            conns.push(Connection { model, ..http("speech-api-dictation", "Speech API (dictation)") });
            "speech-api-dictation".to_string()
        }
        DictationEngine::Ws => {
            conns.push(Connection { kind: "ws".into(), base_url: ws_scheme(&shared.base_url), model, ..http("speech-api-ws", "Speech API (WebSocket)") });
            "speech-api-ws".to_string()
        }
    };
    let claude_dir = c.claude.clone().sanitized().config_dir;
    if d.engine == DictationEngine::Claude || !claude_dir.is_empty() {
        conns.push(Connection { id: "claude".into(), name: "Claude".into(), kind: "claude".into(), config_dir: claude_dir, ..Connection::default() });
    }
    c.dictation.service = dictation;
    c.transcription.service = if has_shared { "speech-api".into() } else { LOCAL.into() };
    c.connections = conns;
}

#[cfg(test)]
mod tests {
    use crate::config::Config;
    use crate::connections::Connection;

    const SPEECH: &str = "[speech_api]\nbase_url = \" http://sa:82/v1/ \"\napi_key = \"sk\"\nmodel = \"large\"\nlanguage = \"en\"\n";

    fn ids(c: &Config) -> Vec<(&str, &str)> {
        c.connections.iter().map(|x| (x.id.as_str(), x.kind.as_str())).collect()
    }

    fn get<'a>(c: &'a Config, id: &str) -> &'a Connection {
        c.connections.iter().find(|x| x.id == id).unwrap_or_else(|| panic!("no {id} in {:?}", ids(c)))
    }

    #[test]
    fn speech_api_becomes_a_connection_for_recordings() {
        let c = Config::parse(SPEECH).unwrap();
        assert_eq!(ids(&c), [("speech-api", "http")]);
        let s = get(&c, "speech-api");
        assert_eq!((s.name.as_str(), s.base_url.as_str(), s.api_key.as_str(), s.model.as_str(), s.language.as_str()), ("Speech API", "http://sa:82/v1", "sk", "large", "en"));
        assert_eq!(c.transcription.service, "speech-api");
        assert_eq!(c.dictation.service, "local", "engine defaults to local");
    }

    #[test]
    fn no_speech_api_means_local_everywhere() {
        let c = Config::parse("[dictation]\nengine = \"local\"\n").unwrap();
        assert!(c.connections.is_empty());
        assert_eq!((c.transcription.service.as_str(), c.dictation.service.as_str()), ("local", "local"));
    }

    #[test]
    fn api_engine_on_the_shared_server_uses_it() {
        let c = Config::parse(&format!("{SPEECH}[dictation]\nengine = \"api\"\nserver = \"same\"\n")).unwrap();
        assert_eq!(ids(&c), [("speech-api", "http")]);
        assert_eq!(c.dictation.service, "speech-api");
    }

    #[test]
    fn api_engine_with_its_own_model_gets_a_copy() {
        let c = Config::parse(&format!("{SPEECH}[dictation]\nengine = \"api\"\nmodel = \"turbo\"\n")).unwrap();
        assert_eq!(ids(&c), [("speech-api", "http"), ("speech-api-dictation", "http")]);
        let d = get(&c, "speech-api-dictation");
        assert_eq!((d.name.as_str(), d.base_url.as_str(), d.api_key.as_str(), d.model.as_str()), ("Speech API (dictation)", "http://sa:82/v1", "sk", "turbo"));
        assert_eq!(get(&c, "speech-api").model, "large");
        assert_eq!(c.dictation.service, "speech-api-dictation");
        assert_eq!(c.transcription.service, "speech-api");
    }

    #[test]
    fn custom_server_becomes_dictation_server() {
        for (engine, kind) in [("api", "http"), ("ws", "ws")] {
            let c = Config::parse(&format!("{SPEECH}[dictation]\nengine = \"{engine}\"\nserver = \"custom\"\nserver_url = \"http://ds:3050/v1\"\napi_key = \"dk\"\n")).unwrap();
            let d = get(&c, "dictation-server");
            let url = if kind == "ws" { "ws://ds:3050/v1" } else { "http://ds:3050/v1" };
            assert_eq!((d.name.as_str(), d.kind.as_str(), d.base_url.as_str(), d.api_key.as_str()), ("Dictation server", kind, url, "dk"));
            assert_eq!((d.model.as_str(), d.language.as_str()), ("large", "en"), "model and language from [speech_api]");
            assert_eq!(c.dictation.service, "dictation-server");
        }
        let c = Config::parse(&format!("{SPEECH}[dictation]\nengine = \"ws\"\nserver = \"custom\"\nserver_url = \"http://ds/v1\"\nmodel = \"parakeet\"\n")).unwrap();
        assert_eq!(get(&c, "dictation-server").model, "parakeet");
    }

    #[test]
    fn ws_engine_on_the_shared_server_gets_a_websocket_copy() {
        let c = Config::parse(&format!("{SPEECH}[dictation]\nengine = \"ws\"\n")).unwrap();
        assert_eq!(ids(&c), [("speech-api", "http"), ("speech-api-ws", "ws")]);
        let w = get(&c, "speech-api-ws");
        assert_eq!((w.name.as_str(), w.base_url.as_str(), w.api_key.as_str(), w.model.as_str(), w.language.as_str()), ("Speech API (WebSocket)", "ws://sa:82/v1", "sk", "large", "en"));
        assert_eq!(c.dictation.service, "speech-api-ws");
    }

    #[test]
    fn custom_server_without_a_url_counts_as_the_shared_one() {
        let c = Config::parse(&format!("{SPEECH}[dictation]\nengine = \"api\"\nserver = \"custom\"\nserver_url = \"\"\n")).unwrap();
        assert_eq!(ids(&c), [("speech-api", "http")]);
        assert_eq!(c.dictation.service, "speech-api");
    }

    #[test]
    fn api_or_ws_engine_without_any_url_is_local() {
        for engine in ["api", "ws"] {
            let c = Config::parse(&format!("[dictation]\nengine = \"{engine}\"\nserver = \"custom\"\n")).unwrap();
            assert!(c.connections.is_empty(), "{engine}");
            assert_eq!(c.dictation.service, "local");
        }
    }

    #[test]
    fn claude_engine_becomes_a_claude_connection() {
        let c = Config::parse("[dictation]\nengine = \"claude\"\n[claude]\nconfig_dir = 'C:\\Users\\me\\.claude-x\\'\n").unwrap();
        assert_eq!(ids(&c), [("claude", "claude")]);
        let cl = get(&c, "claude");
        assert_eq!((cl.name.as_str(), cl.config_dir.as_str()), ("Claude", r"C:\Users\me\.claude-x"));
        assert_eq!(c.dictation.service, "claude");
        let c = Config::parse("[dictation]\nengine = \"claude\"\n").unwrap();
        assert_eq!((ids(&c), get(&c, "claude").config_dir.as_str()), (vec![("claude", "claude")], ""));
    }

    #[test]
    fn claude_dir_kept_without_claude_engine() {
        let c = Config::parse("[dictation]\nengine = \"local\"\n[claude]\nconfig_dir = 'C:\\cl'\n").unwrap();
        assert_eq!(get(&c, "claude").config_dir, r"C:\cl");
        assert_eq!(c.dictation.service, "local");
    }

    #[test]
    fn users_config_shape() {
        let c = Config::parse(
            "[dictation]\nengine = \"api\"\napi_phrases = true\nserver = \"custom\"\nserver_url = \"\"\nmodel = \"\"\n[speech_api]\nbase_url = \"http://10.10.64.84:82/v1\"\nmodel = \"faster-whisper-large-v3\"\nlanguage = \"en\"\n[claude]\n",
        )
        .unwrap();
        assert_eq!(ids(&c), [("speech-api", "http")]);
        assert_eq!(get(&c, "speech-api").base_url, "http://10.10.64.84:82/v1");
        assert_eq!((c.dictation.service.as_str(), c.transcription.service.as_str()), ("speech-api", "speech-api"));
        assert!(c.dictation.api_phrases);
    }

    #[test]
    fn migration_is_stable() {
        let old = format!("{SPEECH}[dictation]\nengine = \"ws\"\nmodel = \"p\"\n[claude]\nconfig_dir = 'C:\\cl'\n");
        let once = Config::parse(&old).unwrap();
        assert_eq!(Config::parse(&old).unwrap(), once);
        let saved = once.to_toml();
        for gone in ["engine", "server_url", "[speech_api]", "[claude]"] {
            assert!(!saved.contains(gone), "{gone} in\n{saved}");
        }
        let again = Config::parse(&saved).unwrap();
        assert_eq!(again.connections, once.connections);
        assert_eq!((again.dictation.service.as_str(), again.transcription.service.as_str()), (once.dictation.service.as_str(), once.transcription.service.as_str()));
    }

    #[test]
    fn new_format_is_not_migrated() {
        let c = Config::parse("[transcription]\nservice = \"local\"\n[speech_api]\nbase_url = \"http://left/v1\"\n").unwrap();
        assert!(c.connections.is_empty());
        let c = Config::parse("[[connections]]\nid = \"a\"\nbase_url = \"http://a/v1\"\n[speech_api]\nbase_url = \"http://left/v1\"\n").unwrap();
        assert_eq!(ids(&c), [("a", "http")]);
    }

    /// Shows what a real config.toml turns into: `AUDCAP_MIGRATE_CHECK=<copy of the file>`.
    /// Read-only; API keys are masked.
    #[test]
    #[ignore]
    fn migrate_file_from_env() {
        let path = std::env::var("AUDCAP_MIGRATE_CHECK").expect("set AUDCAP_MIGRATE_CHECK");
        let c = Config::parse(&std::fs::read_to_string(path).unwrap()).unwrap();
        for x in &c.connections {
            let key = if x.api_key.is_empty() { "none" } else { "set" };
            println!("{} | {} | {} | {} | model={} | lang={} | key={key}", x.id, x.name, x.kind, x.base_url, x.model, x.language);
        }
        println!("dictation.service={} transcription.service={}", c.dictation.service, c.transcription.service);
    }

    #[test]
    fn an_old_transcription_table_still_migrates() {
        // Configs from the NPU days have `[transcription] device = "npu"`.
        let c = Config::parse(&format!("{SPEECH}[transcription]\ndevice = \"npu\"\n")).unwrap();
        assert_eq!(c.transcription.service, "speech-api");
    }
}
