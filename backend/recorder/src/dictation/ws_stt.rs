//! Dictation through the office speech service's WebSocket
//! (`/v1/audio/transcriptions/ws`). The first client message is text
//! (`{"type":"init","chunk_ms":200}`), the server answers `ready`, then binary
//! s16le 16 kHz mono goes up and `utterance` events come back; `session_end`
//! makes the server flush the last utterances and close.

use super::claude_stt::{self, Event, Recv, StreamProto, SttSocket, TestResult};
use crate::config::SpeechApi;

/// The speech service's messages as a `StreamProto`.
pub struct Utterances;

impl StreamProto for Utterances {
    fn name(&self) -> &'static str {
        "the speech server"
    }
    fn hello(&self) -> String {
        r#"{"type":"init","chunk_ms":200}"#.into()
    }
    fn keepalive(&self) -> Option<String> {
        None
    }
    fn close(&self) -> String {
        r#"{"type":"session_end"}"#.into()
    }
    fn message(&mut self, text: &str) -> Option<Event> {
        let v: serde_json::Value = serde_json::from_str(text).ok()?;
        match v.get("type")?.as_str()? {
            "utterance" => {
                let t = v.get("text")?.as_str()?.trim();
                (!t.is_empty()).then(|| Event::Phrase(t.to_string()))
            }
            "error" => {
                let d = v.get("detail").and_then(|d| d.as_str()).filter(|d| !d.is_empty()).unwrap_or("transcription error");
                Some(Event::ServerError(d.to_string()))
            }
            _ => None,
        }
    }
    fn finish(&mut self) -> Option<String> {
        None
    }
}

fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The WebSocket URL for `api`; Err is the text for the user.
pub fn ws_url(api: &SpeechApi) -> Result<String, String> {
    let base = api.base_url.trim().trim_end_matches('/');
    if base.is_empty() {
        return Err("Set the address.".into());
    }
    // `ws://` / `wss://`; `http(s)://` from older configs still works.
    let lower = base.to_ascii_lowercase();
    let schemes = [("wss://", "wss"), ("ws://", "ws"), ("https://", "wss"), ("http://", "ws")];
    let Some((prefix, scheme)) = schemes.iter().find(|(p, _)| lower.starts_with(p)) else {
        return Err("The address must start with ws:// or wss://.".into());
    };
    let rest = &base[prefix.len()..];
    let rest = rest.trim_end_matches('/');
    let rest = rest.strip_suffix("/v1").unwrap_or(rest);
    // A blank model or language is left out: the server uses its own default.
    let query: Vec<String> = [("model", api.model.trim()), ("language", api.language.trim())]
        .into_iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(k, v)| format!("{k}={}", encode(v)))
        .collect();
    let mut url = format!("{scheme}://{rest}/v1/audio/transcriptions/ws");
    if !query.is_empty() {
        url.push('?');
        url.push_str(&query.join("&"));
    }
    Ok(url)
}

/// `host:port` of a ws/wss URI (default 80/443). The http crate keeps an IPv6
/// host's brackets, so they are not added again.
fn host_port(uri: &tungstenite::http::Uri) -> Result<String, String> {
    let host = uri.host().ok_or("The server URL is not valid.")?;
    let port = uri.port_u16().unwrap_or(if uri.scheme_str() == Some("wss") { 443 } else { 80 });
    Ok(if host.contains(':') && !host.starts_with('[') { format!("[{host}]:{port}") } else { format!("{host}:{port}") })
}

/// Connects (nothing is sent: the worker sends the hello). Errors are for the user's toast.
/// The key only goes into the handshake headers, never into an error or a log line.
pub fn open(api: &SpeechApi) -> Result<Box<dyn SttSocket>, String> {
    use tungstenite::client::IntoClientRequest;
    use tungstenite::http::HeaderValue;

    let url = ws_url(api)?;
    let tls = url.starts_with("wss://");
    let mut request = url.as_str().into_client_request().map_err(|_| "The server URL is not valid.".to_string())?;
    let host_port = host_port(request.uri())?;
    let key = api.api_key.trim();
    if !key.is_empty() {
        let bad = || "The API key has characters a header cannot carry.".to_string();
        let mut bearer = HeaderValue::from_str(&format!("Bearer {key}")).map_err(|_| bad())?;
        let mut plain = HeaderValue::from_str(key).map_err(|_| bad())?;
        bearer.set_sensitive(true);
        plain.set_sensitive(true);
        let headers = request.headers_mut();
        headers.insert("Authorization", bearer);
        headers.insert("X-API-Key", plain);
    }
    claude_stt::handshake(request, &host_port, tls).map_err(|(status, detail)| {
        tracing::warn!("speech server connect to {host_port} failed: {detail}");
        match status {
            0 => format!("No connection to {host_port}."),
            401 | 403 => "The speech server refused the API key.".into(),
            s => format!("The speech server refused the connection (HTTP {s})."),
        }
    })
}

/// The Test result line; a blank model means the server's default.
fn ready_text(model: &str, ms: u128) -> String {
    match model.trim() {
        "" => format!("Ready (the server's default model) in {ms} ms"),
        m => format!("Ready with {m} in {ms} ms"),
    }
}

/// Settings' Test button: connect, say hello, wait for `ready` (the model may load first).
pub fn test(api: &SpeechApi) -> TestResult {
    let fail = |text: String| TestResult { ok: false, text };
    let mut socket = match open(api) {
        Ok(s) => s,
        Err(e) => return fail(e),
    };
    let start = std::time::Instant::now();
    let mut proto = Utterances;
    if let Err(e) = socket.send_text(&proto.hello()) {
        tracing::warn!("speech server test: hello failed: {e}");
        return fail("The speech server dropped the connection.".into());
    }
    let result = loop {
        if start.elapsed() > std::time::Duration::from_secs(60) {
            break fail("The speech server did not get ready within 60 s.".into());
        }
        match socket.recv() {
            Ok(Recv::Text(t)) => {
                if let Some(Event::ServerError(d)) = proto.message(&t) {
                    break fail(d);
                }
                let ready = serde_json::from_str::<serde_json::Value>(&t).ok().is_some_and(|v| v.get("type").and_then(|t| t.as_str()) == Some("ready"));
                if ready {
                    break TestResult { ok: true, text: ready_text(&api.model, start.elapsed().as_millis()) };
                }
            }
            Ok(Recv::Nothing) => {}
            Ok(Recv::Closed) => break fail("The speech server closed the connection.".into()),
            Err(e) => {
                tracing::warn!("speech server test: {e}");
                break fail("The speech server dropped the connection.".into());
            }
        }
    };
    let _ = socket.send_text(&proto.close());
    socket.close();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SpeechApi;
    use crate::dictation::claude_stt::{Event, StreamProto};

    fn api(b: &str) -> SpeechApi {
        SpeechApi { base_url: b.into(), api_key: String::new(), model: "parakeet".into(), language: "en".into() }
    }

    #[test]
    fn url_from_a_v1_base_or_a_bare_host() {
        assert_eq!(ws_url(&api("http://10.10.64.23:3050/v1")).unwrap(), "ws://10.10.64.23:3050/v1/audio/transcriptions/ws?model=parakeet&language=en");
        assert_eq!(ws_url(&api("http://10.10.64.23:3050")).unwrap(), "ws://10.10.64.23:3050/v1/audio/transcriptions/ws?model=parakeet&language=en");
        assert!(ws_url(&api("https://x.example/v1")).unwrap().starts_with("wss://x.example/v1/"));
    }

    #[test]
    fn url_errors_are_for_the_user() {
        assert_eq!(ws_url(&api("")).unwrap_err(), "Set the address.");
        assert_eq!(ws_url(&api("ftp://x")).unwrap_err(), "The address must start with ws:// or wss://.");
        let mut a = api("http://h");
        a.language.clear();
        assert!(!ws_url(&a).unwrap().contains("language="));
        a.model = "a b".into();
        assert!(ws_url(&a).unwrap().contains("model=a%20b"));
    }

    #[test]
    fn ws_and_wss_addresses_are_used_as_they_are() {
        assert_eq!(ws_url(&api("ws://10.10.64.84:82/v1")).unwrap(), "ws://10.10.64.84:82/v1/audio/transcriptions/ws?model=parakeet&language=en");
        assert_eq!(ws_url(&api("WSS://x.example")).unwrap(), "wss://x.example/v1/audio/transcriptions/ws?model=parakeet&language=en");
    }

    #[test]
    fn ready_text_names_the_model_or_the_default() {
        assert_eq!(ready_text("parakeet", 42), "Ready with parakeet in 42 ms");
        assert_eq!(ready_text(" ", 42), "Ready (the server's default model) in 42 ms");
    }

    #[test]
    fn ws_url_without_model() {
        let mut a = api("http://10.10.64.23:3050/v1");
        a.model.clear();
        assert_eq!(ws_url(&a).unwrap(), "ws://10.10.64.23:3050/v1/audio/transcriptions/ws?language=en");
        a.language.clear();
        assert_eq!(ws_url(&a).unwrap(), "ws://10.10.64.23:3050/v1/audio/transcriptions/ws");
    }

    #[test]
    fn host_port_handles_ipv6_and_default_ports() {
        let hp = |u: &str| host_port(&u.parse::<tungstenite::http::Uri>().unwrap());
        assert_eq!(hp("ws://[::1]:3050/v1/x").unwrap(), "[::1]:3050");
        assert_eq!(hp("ws://[::1]/v1/x").unwrap(), "[::1]:80");
        assert_eq!(hp("ws://10.10.64.23:3050/v1/x").unwrap(), "10.10.64.23:3050");
        assert_eq!(hp("wss://x.example/v1/x").unwrap(), "x.example:443");
        assert_eq!(hp("ws://h/v1/x").unwrap(), "h:80");
    }

    #[test]
    fn utterances_become_phrases_and_errors_are_reported() {
        let mut u = Utterances;
        assert_eq!(u.name(), "the speech server");
        assert_eq!(u.hello(), r#"{"type":"init","chunk_ms":200}"#);
        assert_eq!(u.close(), r#"{"type":"session_end"}"#);
        assert_eq!(u.keepalive(), None);
        assert_eq!(u.message(r#"{"type":"ready","request_id":"r"}"#), None);
        assert_eq!(u.message(r#"{"type":"utterance","text":" hi there ","inference_ms":90}"#), Some(Event::Phrase("hi there".into())));
        assert_eq!(u.message(r#"{"type":"utterance","text":"  "}"#), None);
        assert_eq!(u.message(r#"{"type":"error","detail":"Model 'x' not registered."}"#), Some(Event::ServerError("Model 'x' not registered.".into())));
        assert_eq!(u.finish(), None);
    }

    #[test]
    fn a_refused_key_is_reported_without_the_key() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = Vec::new();
            let mut b = [0u8; 512];
            while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = s.read(&mut b).unwrap();
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&b[..n]);
            }
            s.write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n").unwrap();
            String::from_utf8_lossy(&buf).to_ascii_lowercase()
        });
        let mut a = api(&format!("http://127.0.0.1:{port}/v1"));
        a.api_key = "sk-x".into();
        let r = test(&a);
        let req = server.join().unwrap();
        assert!(req.contains("authorization: bearer sk-x"), "{req}");
        assert!(req.contains("x-api-key: sk-x"), "{req}");
        assert!(!r.ok);
        assert_eq!(r.text, "The speech server refused the API key.");
        assert!(!r.text.contains("sk-x"));
    }

    #[test]
    fn test_without_a_server_fails_fast() {
        let start = std::time::Instant::now();
        let r = test(&api("http://127.0.0.1:1/v1"));
        assert!(!r.ok);
        assert!(r.text.starts_with("No connection"), "{}", r.text);
        // Windows itself takes ~2.1 s to refuse a loopback connection.
        assert!(start.elapsed() < std::time::Duration::from_secs(5));
    }

    #[test]
    fn test_with_no_url_reports_it() {
        let r = test(&api(""));
        assert!(!r.ok);
        assert_eq!(r.text, "Set the address.");
    }

    #[test]
    #[ignore = "needs the office speech service: AUDCAP_TEST_WS_BASE=http://10.10.64.23:3050/v1"]
    fn live_test_gets_ready() {
        let base = std::env::var("AUDCAP_TEST_WS_BASE").expect("AUDCAP_TEST_WS_BASE");
        let r = test(&api(&base));
        assert!(r.ok, "{}", r.text);
        assert!(r.text.starts_with("Ready with parakeet"), "{}", r.text);
    }
}
