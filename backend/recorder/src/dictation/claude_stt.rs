//! Dictation through Claude Code's `/voice` speech-to-text WebSocket, with the
//! Claude Code sign-in (`claude_auth`). Not a public API: AudCap fails cleanly
//! (toast, nothing pasted) when it changes.
//!
//! Protocol: after connecting send `{"type":"KeepAlive"}`, then 16-bit LE mono
//! 16 kHz audio as binary frames, a KeepAlive every 8 s, and `{"type":"CloseStream"}`
//! at the end. The server answers with `TranscriptInterim` / `TranscriptText`
//! (the phrase so far), `TranscriptEndpoint` (the phrase is finished) and
//! `TranscriptError` / `error`.

use std::path::Path;

pub const ENDPOINT: &str = "wss://api.anthropic.com/api/ws/speech_to_text/voice_stream?encoding=linear16&sample_rate=16000&channels=1&endpointing_ms=300&utterance_end_ms=1000&use_conversation_engine=true";
pub const USER_AGENT: &str = "claude-cli/audcap (external, cli)";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// A finished phrase.
    Phrase(String),
    /// The server reported an error (the stream may still go on).
    ServerError(String),
}

/// Assembles the server's messages into finished phrases.
#[derive(Default)]
pub struct Transcript {
    pending: String,
}

impl Transcript {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn message(&mut self, text: &str) -> Option<Event> {
        let v: serde_json::Value = serde_json::from_str(text).ok()?;
        let field = |k: &str| v.get(k).and_then(|s| s.as_str()).filter(|s| !s.is_empty());
        match v.get("type")?.as_str()? {
            "TranscriptText" | "TranscriptInterim" => {
                if let Some(t) = field("data") {
                    self.pending = t.to_string();
                }
                None
            }
            "TranscriptEndpoint" => self.finish().map(Event::Phrase),
            "TranscriptError" | "error" => {
                let msg = field("description").or_else(|| field("message")).or_else(|| field("error_code")).unwrap_or("transcription error");
                Some(Event::ServerError(msg.to_string()))
            }
            _ => None,
        }
    }

    /// The text not yet ended by an endpoint, once.
    pub fn finish(&mut self) -> Option<String> {
        let t = std::mem::take(&mut self.pending);
        let t = t.trim();
        (!t.is_empty()).then(|| t.to_string())
    }
}

/// One streaming speech-to-text protocol (Claude's, the office speech server's):
/// the worker in `dictation` handles the pacing, the protocol only the messages.
pub trait StreamProto: Send {
    /// "Claude" / "the speech server": used in the dropped-connection toasts.
    fn name(&self) -> &'static str;
    /// Sent first, before any audio.
    fn hello(&self) -> String;
    /// Sent every `keepalive` while streaming; None = never.
    fn keepalive(&self) -> Option<String>;
    /// Sent when the frames end.
    fn close(&self) -> String;
    fn message(&mut self, text: &str) -> Option<Event>;
    /// Text not yet ended by the server, once.
    fn finish(&mut self) -> Option<String>;
}

impl StreamProto for Transcript {
    fn name(&self) -> &'static str {
        "Claude"
    }
    fn hello(&self) -> String {
        r#"{"type":"KeepAlive"}"#.into()
    }
    fn keepalive(&self) -> Option<String> {
        Some(r#"{"type":"KeepAlive"}"#.into())
    }
    fn close(&self) -> String {
        r#"{"type":"CloseStream"}"#.into()
    }
    fn message(&mut self, text: &str) -> Option<Event> {
        Transcript::message(self, text)
    }
    fn finish(&mut self) -> Option<String> {
        Transcript::finish(self)
    }
}

/// What a failed connection means for the user (`status` 0 = no HTTP answer).
pub fn diagnose(status: u16, dir: &Path) -> String {
    match status {
        401 | 403 => format!("Not signed in to Claude Code in {}. Run `claude` there and sign in.", dir.display()),
        429 => "Claude's speech-to-text is busy; try again in a moment.".into(),
        0 => "No connection to Claude's speech-to-text. Check your internet connection.".into(),
        s if s >= 500 => "Claude's speech-to-text isn't answering; try again later.".into(),
        s => format!("Claude's speech-to-text refused the connection (HTTP {s})."),
    }
}

/// What one `recv` gave.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Recv {
    Text(String),
    /// Nothing within ~20 ms.
    Nothing,
    /// The server closed the connection.
    Closed,
}

/// The speech-to-text connection (a trait so the worker can be tested without the network).
pub trait SttSocket: Send {
    fn send_text(&mut self, s: &str) -> Result<(), String>;
    /// 16-bit LE mono 16 kHz samples.
    fn send_audio(&mut self, pcm16le: &[u8]) -> Result<(), String>;
    /// Waits at most ~20 ms.
    fn recv(&mut self) -> Result<Recv, String>;
    fn close(&mut self);
}

type Ws = tungstenite::WebSocket<tungstenite::stream::MaybeTlsStream<std::net::TcpStream>>;

struct Socket(Ws);

fn is_timeout(e: &tungstenite::Error) -> bool {
    matches!(e, tungstenite::Error::Io(io) if matches!(io.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut))
}

impl Socket {
    fn send(&mut self, m: tungstenite::Message) -> Result<(), String> {
        match self.0.send(m) {
            Ok(()) => Ok(()),
            // A read timeout can interrupt flushing a queued pong: it is retried on the next call.
            Err(e) if is_timeout(&e) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}

impl SttSocket for Socket {
    fn send_text(&mut self, s: &str) -> Result<(), String> {
        self.send(tungstenite::Message::text(s))
    }

    fn send_audio(&mut self, pcm16le: &[u8]) -> Result<(), String> {
        self.send(tungstenite::Message::binary(pcm16le.to_vec()))
    }

    fn recv(&mut self) -> Result<Recv, String> {
        use tungstenite::{Error, Message};
        match self.0.read() {
            Ok(Message::Text(t)) => Ok(Recv::Text(t.to_string())),
            Ok(Message::Close(_)) => Ok(Recv::Closed),
            Ok(_) => Ok(Recv::Nothing), // binary, ping (answered by tungstenite), pong
            Err(e) if is_timeout(&e) => Ok(Recv::Nothing),
            Err(Error::ConnectionClosed | Error::AlreadyClosed) => Ok(Recv::Closed),
            Err(e) => Err(e.to_string()),
        }
    }

    fn close(&mut self) {
        let _ = self.0.close(None);
        let _ = self.0.flush();
    }
}

const CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Opens the socket with `token`. Err = (HTTP status, 0 when there was none; detail for the log).
/// The token is only put in the `Authorization` header, never in an error.
pub fn connect(token: &str) -> Result<Box<dyn SttSocket>, (u16, String)> {
    use tungstenite::client::IntoClientRequest;
    use tungstenite::http::HeaderValue;

    let mut request = ENDPOINT.into_client_request().map_err(|e| (0, e.to_string()))?;
    let mut auth = HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| (0, "the token is not a valid header".to_string()))?;
    auth.set_sensitive(true);
    let headers = request.headers_mut();
    headers.insert("Authorization", auth);
    headers.insert("x-app", HeaderValue::from_static("cli"));
    headers.insert("User-Agent", HeaderValue::from_static(USER_AGENT));
    handshake(request, "api.anthropic.com:443", true)
}

/// TCP connect to `host_port`, TLS when `tls`, the WebSocket handshake with `request`.
/// Err = (HTTP status, 0 when there was none; detail for the log). Reads then time out after 20 ms.
pub(crate) fn handshake(request: tungstenite::handshake::client::Request, host_port: &str, tls: bool) -> Result<Box<dyn SttSocket>, (u16, String)> {
    use std::net::{TcpStream, ToSocketAddrs};

    let addrs = host_port.to_socket_addrs().map_err(|e| (0, format!("dns: {e}")))?;
    let mut last = String::from("no address");
    let mut tcp = None;
    for a in addrs {
        match TcpStream::connect_timeout(&a, CONNECT_TIMEOUT) {
            Ok(s) => {
                tcp = Some(s);
                break;
            }
            Err(e) => last = format!("connect: {e}"),
        }
    }
    let tcp = tcp.ok_or((0, last))?;
    let _ = tcp.set_nodelay(true);
    tcp.set_read_timeout(Some(CONNECT_TIMEOUT)).map_err(|e| (0, e.to_string()))?;
    tcp.set_write_timeout(Some(CONNECT_TIMEOUT)).map_err(|e| (0, e.to_string()))?;

    let connector = if tls {
        let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let config = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(|e| (0, e.to_string()))?
            .with_root_certificates(roots)
            .with_no_client_auth();
        tungstenite::Connector::Rustls(std::sync::Arc::new(config))
    } else {
        tungstenite::Connector::Plain
    };
    let (ws, _) = tungstenite::client_tls_with_config(request, tcp, None, Some(connector)).map_err(|e| match e {
        tungstenite::HandshakeError::Failure(tungstenite::Error::Http(resp)) => (resp.status().as_u16(), format!("HTTP {}", resp.status())),
        tungstenite::HandshakeError::Failure(e) => (0, e.to_string()),
        tungstenite::HandshakeError::Interrupted(_) => (0, "handshake interrupted".to_string()),
    })?;
    let tcp = match ws.get_ref() {
        tungstenite::stream::MaybeTlsStream::Rustls(s) => s.get_ref(),
        tungstenite::stream::MaybeTlsStream::Plain(s) => s,
        _ => return Err((0, "unexpected stream".into())),
    };
    tcp.set_read_timeout(Some(std::time::Duration::from_millis(20))).map_err(|e| (0, e.to_string()))?;
    Ok(Box::new(Socket(ws)))
}

/// A token for `dir` (refreshed when needed, until `deadline`), then the socket.
/// A 401 forces one refresh and one retry. Errors are for the user's toast.
pub fn open(dir: &Path, deadline: std::time::Instant, cancel: &std::sync::atomic::AtomicBool) -> Result<Box<dyn SttSocket>, String> {
    let token = crate::claude_auth::access_token(dir, deadline, cancel)?;
    match connect(&token) {
        Ok(s) => Ok(s),
        Err((401, _)) => {
            tracing::info!("claude connect: 401, refreshing the sign-in once");
            let token = crate::claude_auth::refreshed_token(dir, deadline, cancel)?;
            connect(&token).map_err(|(status, detail)| {
                tracing::warn!("claude connect failed: {detail}");
                diagnose(status, dir)
            })
        }
        Err((status, detail)) => {
            tracing::warn!("claude connect failed: {detail}");
            Err(diagnose(status, dir))
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct TestResult {
    pub ok: bool,
    pub text: String,
}

/// Settings' Test button: is `dir` signed in, and does the speech-to-text
/// socket accept it? Never refreshes (no CLI run): an expired sign-in is reported.
pub fn test(dir: &Path) -> TestResult {
    use crate::claude_auth::{current, now_ms, plan_name, usable, DICTATION_MARGIN_MS};
    let fail = |text: String| TestResult { ok: false, text };
    let Some(creds) = current(dir) else { return fail(diagnose(401, dir)) };
    if !usable(&creds, now_ms(), DICTATION_MARGIN_MS) {
        return fail("The Claude sign-in has expired; dictation will refresh it, or run `claude` once.".into());
    }
    let start = std::time::Instant::now();
    match connect(&creds.access_token) {
        Ok(mut s) => {
            s.close();
            let ms = start.elapsed().as_millis();
            let plan = plan_name(creds.subscription_type.as_deref()).map(|p| format!(" ({p})")).unwrap_or_default();
            TestResult { ok: true, text: format!("Signed in{plan}; speech-to-text answered in {ms} ms") }
        }
        Err((status, detail)) => {
            tracing::warn!("claude test failed: {detail}");
            fail(diagnose(status, dir))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interim_text_replaces_and_the_endpoint_emits_it() {
        let mut t = Transcript::new();
        assert_eq!(t.message(r#"{"type":"TranscriptInterim","data":"hello"}"#), None);
        assert_eq!(t.message(r#"{"type":"TranscriptText","data":"hello world"}"#), None);
        assert_eq!(t.message(r#"{"type":"TranscriptEndpoint"}"#), Some(Event::Phrase("hello world".into())));
        assert_eq!(t.message(r#"{"type":"TranscriptEndpoint"}"#), None, "nothing pending");
    }

    #[test]
    fn finish_gives_the_pending_text_once() {
        let mut t = Transcript::new();
        t.message(r#"{"type":"TranscriptText","data":"tail"}"#);
        assert_eq!(t.finish().as_deref(), Some("tail"));
        assert_eq!(t.finish(), None);
    }

    #[test]
    fn errors_carry_the_best_field() {
        let mut t = Transcript::new();
        assert_eq!(t.message(r#"{"type":"TranscriptError","description":"bad audio"}"#), Some(Event::ServerError("bad audio".into())));
        assert_eq!(t.message(r#"{"type":"error","error_code":"E1"}"#), Some(Event::ServerError("E1".into())));
        assert_eq!(t.message(r#"{"type":"error","message":"m","error_code":"E1"}"#), Some(Event::ServerError("m".into())));
        assert_eq!(t.message(r#"{"type":"error"}"#), Some(Event::ServerError("transcription error".into())));
    }

    #[test]
    fn unknown_types_bad_json_and_empty_text_are_ignored() {
        let mut t = Transcript::new();
        for m in [r#"{"type":"Metadata"}"#, "{nope", r#"{"type":"TranscriptText","data":""}"#] {
            assert_eq!(t.message(m), None);
        }
        assert_eq!(t.finish(), None);
    }

    #[test]
    fn diagnosis_by_status() {
        let d = Path::new(r"C:\c");
        assert!(diagnose(401, d).contains("Not signed in to Claude Code in C:\\c"));
        assert!(diagnose(403, d).contains("Not signed in"));
        assert!(diagnose(429, d).contains("busy"));
        assert!(diagnose(503, d).contains("isn't answering"));
        assert!(diagnose(0, d).contains("No connection"));
        assert!(diagnose(418, d).contains("HTTP 418"));
    }

    #[test]
    fn test_with_a_folder_without_sign_in_fails_cleanly() {
        let r = test(Path::new(r"C:\nope-audcap-test"));
        assert!(!r.ok);
        assert!(r.text.contains("Not signed in"), "{}", r.text);
    }

    #[test]
    fn test_with_an_expired_sign_in_does_not_refresh_or_leak_it() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(".credentials.json"), r#"{"claudeAiOauth":{"accessToken":"sk-ant-secret","expiresAt":1}}"#).unwrap();
        let start = std::time::Instant::now();
        let r = test(dir.path());
        assert!(!r.ok);
        assert!(r.text.contains("expired"), "{}", r.text);
        assert!(!r.text.contains("sk-ant"));
        assert!(start.elapsed() < std::time::Duration::from_secs(1), "no CLI run");
    }

    #[test]
    #[ignore = "needs a signed-in Claude Code folder in AUDCAP_TEST_CLAUDE_DIR and the network"]
    fn live_test_reports_signed_in() {
        let dir = std::path::PathBuf::from(std::env::var("AUDCAP_TEST_CLAUDE_DIR").expect("AUDCAP_TEST_CLAUDE_DIR"));
        let r = test(&dir);
        assert!(r.ok, "{}", r.text);
        assert!(r.text.starts_with("Signed in"), "{}", r.text);
    }
}
