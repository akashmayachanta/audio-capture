//! The settings/recordings window's local API, served over the WebView's
//! custom protocol. Pure request -> response so it is testable without a window.

pub mod assets;
pub mod files;
pub mod server;

use std::path::{Path, PathBuf};
use std::time::Duration;

use http::{header, Method, Request, Response, StatusCode};
use serde::Deserialize;
use serde_json::json;

use crate::audio::device::DeviceInfo;
use crate::config::{Config, KNOWN_APPS};
use crate::connections::{recordings_route, speech_connection, summary_connection, Connection, Kind, RecordingsRoute};
pub use crate::transcriber::LaunchStatus;

/// What the API needs from the window process (devices, dialogs, Explorer,
/// starting the transcriber).
pub trait Host {
    fn config_path(&self) -> PathBuf;
    /// (microphones, speakers)
    fn devices(&self) -> (Vec<DeviceInfo>, Vec<DeviceInfo>);
    fn pick_folder(&self, start: &Path) -> Option<PathBuf>;
    fn open_folder(&self, dir: &Path);
    fn exe_path(&self) -> PathBuf;
    /// Starts `uv run python -m app` in `dir`.
    fn start_transcriber(&self, dir: &Path) -> Result<(), String>;
    fn transcriber_status(&self) -> LaunchStatus;
    /// Waits for the next key press: (`KeyId` name, display name). `None` when
    /// nothing was pressed in time.
    fn detect_key(&self, timeout: Duration) -> Option<(String, String)>;
    /// The speech-API job queue, when it lives in this process (the tray).
    fn speech_jobs(&self) -> Option<&crate::speech_api::Jobs> {
        None
    }
    /// Answers a `/api/speech/*` job request elsewhere (the window: the tray's
    /// loopback server), when `speech_jobs` is `None`.
    fn forward_speech(&self, _req: &Request<Vec<u8>>) -> Resp {
        error(StatusCode::SERVICE_UNAVAILABLE, "speech-API jobs are not available here")
    }
    /// Settings' mic test (the window only): opens `device` (`None` = default),
    /// replacing a running test.
    fn mic_test_start(&self, _device: Option<String>, _margin_db: f32) -> Result<(), String> {
        Err("The microphone test runs in the AudCap window.".into())
    }
    /// The running test's latest numbers; `None` when none runs.
    fn mic_test_view(&self) -> Option<crate::dictation::mic_test::MicView> {
        None
    }
    fn mic_test_stop(&self) {}
}

/// How long Settings' "Detect" waits for a key.
const DETECT_KEY_TIMEOUT: Duration = Duration::from_secs(5);

type Resp = Response<Vec<u8>>;

pub fn handle(host: &dyn Host, req: &Request<Vec<u8>>) -> Resp {
    let path = req.uri().path();
    let Some(route) = path.strip_prefix("/api/") else {
        return assets::serve(path);
    };
    let m = req.method();
    let allowed = |ok: &Method| if m == ok { None } else { Some(error(StatusCode::METHOD_NOT_ALLOWED, "method not allowed")) };
    let only = |ok: Method, f: &dyn Fn() -> Resp| allowed(&ok).unwrap_or_else(f);
    match route {
        "config" => match *m {
            Method::GET => config_response(&Config::load_or_create(&host.config_path())),
            Method::PUT => put_config(host, req.body()),
            _ => error(StatusCode::METHOD_NOT_ALLOWED, "method not allowed"),
        },
        "devices" => only(Method::GET, &|| {
            let (mics, speakers) = host.devices();
            ok_json(json!({ "mics": mics, "speakers": speakers }))
        }),
        "recordings" => only(Method::GET, &|| {
            let out = output_dir(host);
            let list: Vec<_> = crate::recordings::list(&out).iter().map(|r| files::recording_json(&out, r)).collect();
            ok_json(json!({ "output_dir": out, "recordings": list }))
        }),
        "transcript" => match *m {
            Method::GET => transcript(host, req),
            Method::PUT => put_transcript(host, req),
            Method::DELETE => delete_transcript(host, req),
            _ => error(StatusCode::METHOD_NOT_ALLOWED, "method not allowed"),
        },
        "summary" => match *m {
            Method::GET => summary(host, req),
            Method::POST => summarize(host, req.body()),
            _ => error(StatusCode::METHOD_NOT_ALLOWED, "method not allowed"),
        },
        "prompts" => match *m {
            Method::GET => prompts(host, req),
            Method::PUT => put_prompt(host, req.body()),
            Method::DELETE => delete_prompt(host, req),
            _ => error(StatusCode::METHOD_NOT_ALLOWED, "method not allowed"),
        },
        "recording" => only(Method::DELETE, &|| delete_recording(host, req)),
        "trim" => only(Method::POST, &|| trim(host, req.body())),
        "audio" => only(Method::GET, &|| audio(host, req)),
        "pcm" => only(Method::GET, &|| pcm(host, req)),
        "peaks" => only(Method::GET, &|| peaks(host, req)),
        "open-folder" => only(Method::POST, &|| open_folder(host, req.body())),
        "pick-folder" => only(Method::POST, &|| {
            let picked = host.pick_folder(&output_dir(host));
            ok_json(json!({ "path": picked }))
        }),
        "transcriber" => only(Method::GET, &|| {
            let mut v = serde_json::to_value(host.transcriber_status()).unwrap();
            v["dir"] = json!(transcriber_dir(host));
            ok_json(v)
        }),
        "transcriber/start" => only(Method::POST, &|| match transcriber_dir(host) {
            None => error(
                StatusCode::NOT_FOUND,
                "The transcriber folder was not found next to audcap.exe. Set transcriber_dir in config.toml.",
            ),
            Some(dir) => match host.start_transcriber(&dir) {
                Ok(()) => ok_json(json!({ "dir": dir })),
                Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, &e),
            },
        }),
        "speech/settings" => match *m {
            Method::GET => speech_settings(&Config::load_or_create(&host.config_path())),
            Method::PUT => put_speech_settings(host, req.body()),
            _ => error(StatusCode::METHOD_NOT_ALLOWED, "method not allowed"),
        },
        "speech/test" => only(Method::POST, &|| match serde_json::from_slice::<Connection>(req.body()) {
            Ok(c) => speech_test(&c.sanitized()),
            Err(e) => error(StatusCode::BAD_REQUEST, &format!("invalid settings: {e}")),
        }),
        "speech/jobs" | "speech/transcribe" | "speech/cancel" => {
            let want = if route == "speech/jobs" { Method::GET } else { Method::POST };
            if *m != want {
                return error(StatusCode::METHOD_NOT_ALLOWED, "method not allowed");
            }
            match host.speech_jobs() {
                Some(jobs) => speech_jobs(host, jobs, route, req.body()),
                None => host.forward_speech(req),
            }
        }
        "mic-test" => match *m {
            Method::GET => ok_json(json!({ "test": host.mic_test_view() })),
            Method::POST => {
                #[derive(serde::Deserialize, Default)]
                #[serde(default)]
                struct Start {
                    device: String,
                    noise_margin_db: Option<u32>,
                }
                let Ok(b) = serde_json::from_slice::<Start>(req.body()) else {
                    return error(StatusCode::BAD_REQUEST, "bad mic test request");
                };
                let margin = b.noise_margin_db.unwrap_or(Config::default().dictation.noise_margin_db).clamp(3, 30);
                match host.mic_test_start(Some(b.device).filter(|d| !d.is_empty()), margin as f32) {
                    Ok(()) => ok_json(json!({ "ok": true })),
                    Err(e) => error(StatusCode::SERVICE_UNAVAILABLE, &e),
                }
            }
            Method::DELETE => {
                host.mic_test_stop();
                ok_json(json!({ "ok": true }))
            }
            _ => error(StatusCode::METHOD_NOT_ALLOWED, "method not allowed"),
        },
        "detect-key" => only(Method::POST, &|| {
            // Esc cancels a dictation, so it cannot be a dictation key: pressing it cancels Detect.
            let key = host.detect_key(DETECT_KEY_TIMEOUT).filter(|(id, _)| id.as_str() != "Escape");
            ok_json(json!({ "key": key.map(|(id, name)| json!({ "id": id, "name": name })) }))
        }),
        _ => not_found(),
    }
}

fn transcriber_dir(host: &dyn Host) -> Option<PathBuf> {
    let c = Config::load_or_create(&host.config_path());
    crate::transcriber::find_dir(&c.transcriber_dir, &host.exe_path())
}

fn output_dir(host: &dyn Host) -> PathBuf {
    Config::load_or_create(&host.config_path()).output_dir
}

fn config_response(c: &Config) -> Resp {
    ok_json(json!({ "config": c, "known_apps": KNOWN_APPS }))
}

fn put_config(host: &dyn Host, body: &[u8]) -> Resp {
    let config = match serde_json::from_slice::<Config>(body) {
        Ok(c) => c.sanitized(),
        Err(e) => return error(StatusCode::BAD_REQUEST, &format!("invalid settings: {e}")),
    };
    match config.save(&host.config_path()) {
        Ok(()) => config_response(&config),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, &format!("could not save: {e}")),
    }
}

/// Any kind of connection, tried with the values sent (saved or not):
/// `{ok, message, latency_ms, text}` (`message`/`latency_ms` as daily-driver reads them).
fn speech_test(c: &Connection) -> Resp {
    // What's missing first (e.g. no address), in the Services tab's words, for every kind.
    // An http one without a URL keeps `speech_api::test`'s own text, which daily-driver shows.
    let missing = c.problem().filter(|_| c.kind() != Kind::Http);
    let (ok, message, latency_ms) = match c.kind() {
        _ if missing.is_some() => (false, missing.unwrap(), 0),
        Kind::Http => {
            let t = crate::speech_api::test(&c.speech_api());
            (t.ok, t.message, t.latency_ms)
        }
        Kind::Ws => {
            let t = crate::dictation::ws_stt::test(&c.speech_api());
            (t.ok, t.text, 0)
        }
        Kind::Claude => {
            let t = crate::dictation::claude_stt::test(&crate::claude_auth::resolve_dir(&c.claude_voice()));
            (t.ok, t.text, 0)
        }
        Kind::Llm => {
            let (ok, text) = crate::summary::test(c);
            (ok, text, 0)
        }
        Kind::Unknown => (false, c.problem().unwrap_or_default(), 0),
    };
    let text = if ok && c.kind() == Kind::Http { format!("{message} ({latency_ms} ms)") } else { message.clone() };
    ok_json(json!({ "ok": ok, "message": message, "latency_ms": latency_ms, "text": text }))
}

/// The recordings http connection (see `speech_connection`) as `{base_url, api_key, model,
/// language, configured}`; the defaults with `configured: false` when there is none.
fn speech_settings(c: &Config) -> Resp {
    let conn = speech_connection(&c.connections, &c.transcription.service);
    let api = conn.map(Connection::speech_api).unwrap_or_default();
    let mut v = serde_json::to_value(&api).unwrap();
    v["configured"] = json!(conn.is_some_and(|c| c.problem().is_none()));
    ok_json(v)
}

/// Updates the recordings http connection in place (or adds "Speech API" when there is
/// none); which service Dictation and Transcription use never changes here.
fn put_speech_settings(host: &dyn Host, body: &[u8]) -> Resp {
    let api = match serde_json::from_slice::<crate::config::SpeechApi>(body) {
        Ok(a) => a.sanitized(),
        Err(e) => return error(StatusCode::BAD_REQUEST, &format!("invalid settings: {e}")),
    };
    let mut c = Config::load_or_create(&host.config_path());
    let id = speech_connection(&c.connections, &c.transcription.service).map(|x| x.id.clone());
    let index = match id.and_then(|id| c.connections.iter().position(|x| x.id == id)) {
        Some(i) => i,
        None => {
            let taken = |id: &str| c.connections.iter().any(|x| x.id == id);
            let id = std::iter::once("speech-api".to_string()).chain((2..).map(|n| format!("speech-api-{n}"))).find(|id| !taken(id)).unwrap();
            c.connections.push(Connection { id, name: "Speech API".into(), kind: "http".into(), ..Connection::default() });
            c.connections.len() - 1
        }
    };
    let conn = &mut c.connections[index];
    conn.base_url = api.base_url;
    conn.api_key = api.api_key;
    conn.model = api.model;
    conn.language = api.language;
    match c.save(&host.config_path()) {
        Ok(()) => speech_settings(&c),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, &format!("could not save: {e}")),
    }
}

/// `speech/jobs` -> `{jobs, configured, model}`; `speech/transcribe` `{id}` -> the job;
/// `speech/cancel` `{job_id}` -> `{cancelled}`.
fn speech_jobs(host: &dyn Host, jobs: &crate::speech_api::Jobs, route: &str, body: &[u8]) -> Resp {
    #[derive(Deserialize)]
    struct Transcribe {
        id: String,
    }
    #[derive(Deserialize)]
    struct Cancel {
        job_id: u64,
    }
    let c = Config::load_or_create(&host.config_path());
    let conn = speech_connection(&c.connections, &c.transcription.service);
    match route {
        "speech/jobs" => {
            // `configured`/`model`: the server `/api/speech/transcribe` uses (daily-driver);
            // `uses`/`name`/`problem`: what Transcribe on the Recordings page does.
            let (uses, name, problem) = match recordings_route(&c.connections, &c.transcription.service) {
                Ok(RecordingsRoute::Local) => ("local", String::new(), String::new()),
                Ok(RecordingsRoute::Api(x)) => ("api", x.name.clone(), x.problem().unwrap_or_default()),
                Err(e) => ("api", String::new(), e),
            };
            ok_json(json!({
                "jobs": jobs.list(),
                "configured": conn.is_some_and(|x| x.problem().is_none()),
                "model": conn.map(|x| x.model.clone()).unwrap_or_default(),
                "uses": uses,
                "name": name,
                "problem": problem,
            }))
        }
        "speech/transcribe" => match serde_json::from_slice::<Transcribe>(body) {
            Ok(_) if conn.is_none() => error(StatusCode::CONFLICT, "No speech server is set up. Add one in Settings → Services."),
            Ok(t) => match jobs.submit(&c.output_dir, &t.id, &conn.unwrap().speech_api()) {
                Ok(job) => ok_json(serde_json::to_value(job).unwrap()),
                Err(e) if e == "no such recording" => error(StatusCode::NOT_FOUND, &e),
                Err(e) => error(StatusCode::CONFLICT, &e),
            },
            Err(e) => error(StatusCode::BAD_REQUEST, &format!("invalid request: {e}")),
        },
        _ => match serde_json::from_slice::<Cancel>(body) {
            Ok(b) => ok_json(json!({ "cancelled": jobs.cancel(b.job_id) })),
            Err(e) => error(StatusCode::BAD_REQUEST, &format!("invalid request: {e}")),
        },
    }
}

/// The recording `?id=` names, if it resolves inside `output_dir`.
fn recording(host: &dyn Host, req: &Request<Vec<u8>>) -> Option<PathBuf> {
    let id = query_param(req.uri().query().unwrap_or(""), "id")?;
    files::resolve_recording(&output_dir(host), &id)
}

fn transcript(host: &dyn Host, req: &Request<Vec<u8>>) -> Resp {
    let Some(opus) = recording(host, req) else { return not_found() };
    match std::fs::read(files::sibling(&opus, "md")) {
        Ok(bytes) => response(StatusCode::OK, "text/markdown; charset=utf-8", bytes),
        Err(_) => error(StatusCode::NOT_FOUND, "not transcribed yet"),
    }
}

/// The summary prompts. With `?id=`, `made` says which of them that recording has a
/// summary from. Window only, like the summaries.
fn prompts(host: &dyn Host, req: &Request<Vec<u8>>) -> Resp {
    let opus = recording(host, req);
    let made = |id: &str| opus.as_ref().zip(crate::prompts::summary_ext(id)).is_some_and(|(o, ext)| files::sibling(o, &ext).is_file());
    let list: Vec<_> = crate::prompts::list(&output_dir(host))
        .iter()
        .map(|p| {
            let mut v = serde_json::to_value(p).unwrap();
            v["made"] = json!(made(&p.id));
            v
        })
        .collect();
    ok_json(json!({ "prompts": list }))
}

/// `{id?, name, text}`: changes a prompt, or adds one (no `id`). Answers `{id}`.
fn put_prompt(host: &dyn Host, body: &[u8]) -> Resp {
    #[derive(Deserialize)]
    struct Body {
        #[serde(default)]
        id: String,
        name: String,
        text: String,
    }
    let b: Body = match serde_json::from_slice(body) {
        Ok(b) => b,
        Err(e) => return error(StatusCode::BAD_REQUEST, &format!("invalid request: {e}")),
    };
    match crate::prompts::save(&output_dir(host), &b.id, &b.name, &b.text) {
        Ok(id) => ok_json(json!({ "id": id })),
        Err(e) => error(StatusCode::CONFLICT, &e),
    }
}

/// `?prompt=`: deletes that prompt; with `&reset=1` a default one goes back to how it came.
fn delete_prompt(host: &dyn Host, req: &Request<Vec<u8>>) -> Resp {
    let id = query_param(req.uri().query().unwrap_or(""), "prompt").unwrap_or_default();
    let reset = query_param(req.uri().query().unwrap_or(""), "reset").is_some();
    let done = if reset { crate::prompts::reset(&output_dir(host), &id) } else { crate::prompts::delete(&output_dir(host), &id) };
    match done {
        Ok(()) => ok_json(json!({})),
        Err(e) => error(StatusCode::CONFLICT, &e),
    }
}

/// The recording's summary (Markdown) from `?prompt=` (none = the follow-up email), when
/// one was made. With `&partial=1`, what a streamed one holds so far.
fn summary(host: &dyn Host, req: &Request<Vec<u8>>) -> Resp {
    let Some(opus) = recording(host, req) else { return not_found() };
    let prompt = query_param(req.uri().query().unwrap_or(""), "prompt");
    let Some(ext) = crate::prompts::summary_ext(prompt.as_deref().unwrap_or(crate::prompts::DEFAULT)) else { return not_found() };
    let partial = query_param(req.uri().query().unwrap_or(""), "partial").is_some();
    let path = if partial { crate::summary::partial_file(&opus, &ext) } else { files::sibling(&opus, &ext) };
    match std::fs::read(path) {
        Ok(bytes) => response(StatusCode::OK, "text/markdown; charset=utf-8", bytes),
        Err(_) => error(StatusCode::NOT_FOUND, "no summary yet"),
    }
}

/// `{id, prompt?, subject?, attendees?, absent?}`: sends the transcript to the LLM picked for
/// summaries and answers `{markdown}` when it is done (minutes, for a slow model). Window
/// only: other local apps can't send transcripts out.
fn summarize(host: &dyn Host, body: &[u8]) -> Resp {
    #[derive(Deserialize)]
    struct Body {
        id: String,
        prompt: Option<String>,
        #[serde(flatten)]
        details: crate::summary::Details,
    }
    let b: Body = match serde_json::from_slice(body) {
        Ok(b) => b,
        Err(e) => return error(StatusCode::BAD_REQUEST, &format!("invalid request: {e}")),
    };
    let c = Config::load_or_create(&host.config_path());
    let Some(opus) = files::resolve_recording(&c.output_dir, &b.id) else { return not_found() };
    let Some(rec) = crate::recordings::list(&c.output_dir).iter().map(|r| files::recording_json(&c.output_dir, r)).find(|r| r.id == b.id) else {
        return not_found();
    };
    let Ok(md) = std::fs::read_to_string(files::sibling(&opus, "md")) else {
        return error(StatusCode::CONFLICT, "Transcribe the recording first.");
    };
    let llm = match summary_connection(&c.connections, &c.summary.service) {
        Ok(llm) => llm,
        Err(e) => return error(StatusCode::CONFLICT, &e),
    };
    let prompt = b.prompt.as_deref().unwrap_or(crate::prompts::DEFAULT);
    match crate::summary::summarize(&c.output_dir, &opus, &rec, &md, llm, prompt, &b.details) {
        Ok(markdown) => ok_json(json!({ "markdown": markdown })),
        Err(e) => error(StatusCode::BAD_GATEWAY, &e),
    }
}

/// Writes the recording's `.md` (a transcript made elsewhere, e.g. by a speech
/// API): UTF-8 Markdown in the body, written as temp + rename.
fn put_transcript(host: &dyn Host, req: &Request<Vec<u8>>) -> Resp {
    let Some(opus) = recording(host, req) else { return not_found() };
    if std::str::from_utf8(req.body()).is_err() {
        return error(StatusCode::BAD_REQUEST, "the transcript must be UTF-8 text");
    }
    let md = files::sibling(&opus, "md");
    let tmp = files::sibling(&opus, "md.tmp");
    let written = std::fs::write(&tmp, req.body()).and_then(|()| std::fs::rename(&tmp, &md));
    match written {
        Ok(()) => ok_json(json!({})),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            error(StatusCode::INTERNAL_SERVER_ERROR, &format!("could not write the transcript: {e}"))
        }
    }
}

/// Longest piece `GET /api/pcm` returns (16 kHz 16-bit: 15 min = 29 MB).
const MAX_PCM_SECS: f64 = 900.0;

/// `?id=&ch=&start=&secs=`: channel `ch` of the recording from `start` for
/// `secs` seconds as 16 kHz mono WAV; `X-Audio-Secs` = the whole recording's
/// length, `X-Audio-Channels` = its channel count. Past the end: an empty WAV.
fn pcm(host: &dyn Host, req: &Request<Vec<u8>>) -> Resp {
    let Some(opus) = recording(host, req) else { return not_found() };
    let q = req.uri().query().unwrap_or("");
    let num = |name: &str, default: f64| query_param(q, name).and_then(|v| v.parse::<f64>().ok()).filter(|v| v.is_finite()).unwrap_or(default);
    let ch = num("ch", 0.0).max(0.0) as usize;
    let (start, secs) = (num("start", 0.0).max(0.0), num("secs", MAX_PCM_SECS).clamp(0.0, MAX_PCM_SECS));
    let file = match std::fs::File::open(&opus) {
        Ok(f) => std::io::BufReader::new(f),
        Err(e) => return error(StatusCode::INTERNAL_SERVER_ERROR, &format!("could not open the recording: {e}")),
    };
    match crate::audio::extract::extract(file, ch, start, secs) {
        Ok(piece) => {
            let mut r = response(StatusCode::OK, "audio/wav", crate::audio::extract::wav(&piece.samples, crate::audio::extract::OUT_RATE));
            r.headers_mut().insert("x-audio-secs", format!("{:.3}", piece.total_secs).parse().unwrap());
            r.headers_mut().insert("x-audio-channels", piece.channels.to_string().parse().unwrap());
            r
        }
        Err(e) => error(StatusCode::BAD_REQUEST, &format!("{e:#}")),
    }
}

/// Deletes the recording's `.md`; the recording and its sidecar stay.
fn delete_transcript(host: &dyn Host, req: &Request<Vec<u8>>) -> Resp {
    let Some(opus) = recording(host, req) else { return not_found() };
    match std::fs::remove_file(files::sibling(&opus, "md")) {
        Ok(()) => ok_json(json!({})),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => error(StatusCode::NOT_FOUND, "not transcribed yet"),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, &format!("could not delete the transcript: {e}")),
    }
}

/// Deletes the recording with its sidecar, transcript and summaries. The `.opus` goes
/// first: if it is in use nothing is removed.
fn delete_recording(host: &dyn Host, req: &Request<Vec<u8>>) -> Resp {
    let Some(opus) = recording(host, req) else { return not_found() };
    if let Err(e) = std::fs::remove_file(&opus) {
        return error(StatusCode::INTERNAL_SERVER_ERROR, &format!("could not delete the recording: {e}"));
    }
    for ext in ["json", "md"] {
        let _ = std::fs::remove_file(files::sibling(&opus, ext));
    }
    for summary in files::summaries(&opus) {
        let _ = std::fs::remove_file(summary);
    }
    ok_json(json!({}))
}

/// Trims a recording to `[start, end)` seconds (with its sidecar and
/// transcript); the cut audio is gone. With `speaker` (`me` / `others`) only
/// that speaker's audio outside the range is silenced and the length stays.
/// Answers the new length.
fn trim(host: &dyn Host, body: &[u8]) -> Resp {
    #[derive(serde::Deserialize)]
    struct Body {
        id: String,
        start: f64,
        end: f64,
        #[serde(default)]
        speaker: Option<String>,
    }
    let b: Body = match serde_json::from_slice(body) {
        Ok(b) => b,
        Err(e) => return error(StatusCode::BAD_REQUEST, &format!("invalid request: {e}")),
    };
    let ch = match b.speaker.as_deref() {
        None => None,
        Some("me") => Some(0),
        Some("others") => Some(1),
        Some(other) => return error(StatusCode::BAD_REQUEST, &format!("unknown speaker {other:?}")),
    };
    let Some(opus) = files::resolve_recording(&output_dir(host), &b.id) else { return not_found() };
    let result = match ch {
        None => crate::trim::trim_files(&opus, b.start, b.end),
        Some(ch) => crate::trim::trim_speaker_files(&opus, ch, b.start, b.end),
    };
    match result {
        Ok(secs) => ok_json(json!({ "duration_secs": secs })),
        // File trouble is ours; anything else is about the range or the file's contents.
        Err(e) if e.root_cause().downcast_ref::<std::io::Error>().is_some() => {
            error(StatusCode::INTERNAL_SERVER_ERROR, &format!("could not trim the recording: {e:#}"))
        }
        Err(e) => error(StatusCode::BAD_REQUEST, &format!("{e:#}")),
    }
}

/// Most buckets `GET /api/peaks` returns per channel.
const MAX_PEAKS: usize = 4000;

/// `?id=&n=`: the waveform, `{secs, channels: [[peak 0..1; n]; channels]}` (n default 1000).
fn peaks(host: &dyn Host, req: &Request<Vec<u8>>) -> Resp {
    let Some(opus) = recording(host, req) else { return not_found() };
    let n = query_param(req.uri().query().unwrap_or(""), "n").and_then(|v| v.parse::<usize>().ok()).unwrap_or(1000).clamp(1, MAX_PEAKS);
    let file = match std::fs::File::open(&opus) {
        Ok(f) => std::io::BufReader::new(f),
        Err(e) => return error(StatusCode::INTERNAL_SERVER_ERROR, &format!("could not open the recording: {e}")),
    };
    match crate::audio::peaks::peaks(file, n) {
        Ok(p) => ok_json(json!(p)),
        Err(e) => error(StatusCode::BAD_REQUEST, &format!("{e:#}")),
    }
}

fn audio(host: &dyn Host, req: &Request<Vec<u8>>) -> Resp {
    let Some(opus) = recording(host, req) else { return not_found() };
    let Ok(len) = std::fs::metadata(&opus).map(|m| m.len()) else { return not_found() };
    let range = req.headers().get(header::RANGE).and_then(|v| v.to_str().ok());
    let (status, start, end) = match range {
        None => (StatusCode::OK, 0, len.saturating_sub(1)),
        Some(h) => match files::parse_range(h, len) {
            Ok((s, e)) => {
                let open_ended = h.trim().ends_with('-');
                let e = if open_ended { e.min(s + files::MAX_CHUNK - 1) } else { e };
                (StatusCode::PARTIAL_CONTENT, s, e)
            }
            Err(()) => {
                let mut r = error(StatusCode::RANGE_NOT_SATISFIABLE, "range not satisfiable");
                r.headers_mut().insert(header::CONTENT_RANGE, format!("bytes */{len}").parse().unwrap());
                return r;
            }
        },
    };
    let body = if len == 0 { Ok(Vec::new()) } else { files::read_range(&opus, start, end) };
    let Ok(body) = body else { return error(StatusCode::INTERNAL_SERVER_ERROR, "could not read the recording") };
    let mut r = response(status, "audio/ogg", body);
    r.headers_mut().insert(header::ACCEPT_RANGES, "bytes".parse().unwrap());
    if status == StatusCode::PARTIAL_CONTENT {
        r.headers_mut().insert(header::CONTENT_RANGE, format!("bytes {start}-{end}/{len}").parse().unwrap());
    }
    r
}

fn open_folder(host: &dyn Host, body: &[u8]) -> Resp {
    #[derive(Deserialize, Default)]
    struct Body {
        id: Option<String>,
        /// The summary prompts' folder.
        #[serde(default)]
        prompts: bool,
    }
    let b: Body = serde_json::from_slice(body).unwrap_or_default();
    let out = output_dir(host);
    if b.prompts {
        crate::prompts::seed(&out);
        host.open_folder(&crate::prompts::folder(&out));
        return ok_json(json!({}));
    }
    let dir = b
        .id
        .and_then(|id| files::resolve_recording(&out, &id))
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or(out);
    host.open_folder(&dir);
    ok_json(json!({}))
}

/// Percent-decoded value of `name` in a query string (`+` is a space).
fn query_param(query: &str, name: &str) -> Option<String> {
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        (k == name).then(|| percent_decode(v))
    })
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok());
                match hex {
                    Some(b) => {
                        out.push(b);
                        i += 3;
                        continue;
                    }
                    None => out.push(b'%'),
                }
            }
            b'+' => out.push(b' '),
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn response(status: StatusCode, content_type: &str, body: Vec<u8>) -> Resp {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CACHE_CONTROL, "no-store")
        .body(body)
        .unwrap()
}

fn ok_json(v: serde_json::Value) -> Resp {
    response(StatusCode::OK, "application/json", v.to_string().into_bytes())
}

fn error(status: StatusCode, message: &str) -> Resp {
    response(status, "application/json", json!({ "error": message }).to_string().into_bytes())
}

fn not_found() -> Resp {
    error(StatusCode::NOT_FOUND, "not found")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::device::DeviceInfo;
    use crate::config::Config;
    use std::cell::RefCell;
    use std::path::{Path, PathBuf};

    struct FakeHost {
        dir: tempfile::TempDir,
        opened: RefCell<Vec<PathBuf>>,
        picked: Option<PathBuf>,
        started: RefCell<Vec<PathBuf>>,
        start_error: Option<String>,
        detected: Option<(String, String)>,
        detect_timeouts: RefCell<Vec<Duration>>,
        mic_tests: RefCell<Vec<(Option<String>, f32)>>,
    }

    impl FakeHost {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let host = Self {
                dir,
                opened: RefCell::new(Vec::new()),
                picked: None,
                started: RefCell::new(Vec::new()),
                start_error: None,
                detected: None,
                detect_timeouts: RefCell::new(Vec::new()),
                mic_tests: RefCell::new(Vec::new()),
            };
            // Never point a test at the real recordings folder.
            let mut c = Config::default();
            c.output_dir = host.out();
            c.save(&host.config_path()).unwrap();
            host
        }
        fn out(&self) -> PathBuf {
            self.dir.path().join("rec")
        }
        /// Changes the saved config.
        fn edit(&self, f: impl FnOnce(&mut Config)) {
            let mut c = Config::load_or_create(&self.config_path());
            f(&mut c);
            c.save(&self.config_path()).unwrap();
        }
        fn recording(&self, rel: &str, bytes: &[u8]) -> PathBuf {
            let p = self.out().join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, bytes).unwrap();
            p
        }
    }

    impl Host for FakeHost {
        fn config_path(&self) -> PathBuf {
            self.dir.path().join("config.toml")
        }
        fn devices(&self) -> (Vec<DeviceInfo>, Vec<DeviceInfo>) {
            (
                vec![DeviceInfo { id: "{mic-1}".into(), name: "Headset Mic".into() }],
                vec![DeviceInfo { id: "{out-1}".into(), name: "Headset Earphone".into() }],
            )
        }
        fn pick_folder(&self, _start: &Path) -> Option<PathBuf> {
            self.picked.clone()
        }
        fn open_folder(&self, dir: &Path) {
            self.opened.borrow_mut().push(dir.to_path_buf());
        }
        fn exe_path(&self) -> PathBuf {
            self.dir.path().join("app").join("audcap.exe")
        }
        fn start_transcriber(&self, dir: &Path) -> Result<(), String> {
            self.started.borrow_mut().push(dir.to_path_buf());
            self.start_error.clone().map_or(Ok(()), Err)
        }
        fn transcriber_status(&self) -> LaunchStatus {
            LaunchStatus { running: !self.started.borrow().is_empty(), ..Default::default() }
        }
        fn detect_key(&self, timeout: Duration) -> Option<(String, String)> {
            self.detect_timeouts.borrow_mut().push(timeout);
            self.detected.clone()
        }
        fn mic_test_start(&self, device: Option<String>, margin_db: f32) -> Result<(), String> {
            self.mic_tests.borrow_mut().push((device, margin_db));
            Ok(())
        }
        fn mic_test_view(&self) -> Option<crate::dictation::mic_test::MicView> {
            let running = self.mic_tests.borrow().last().is_some_and(|(d, _)| d.as_deref() != Some("stopped"));
            running.then(|| crate::dictation::mic_test::MicView { level: 0.5, threshold: 0.3, speech: true, ..Default::default() })
        }
        fn mic_test_stop(&self) {
            self.mic_tests.borrow_mut().push((Some("stopped".into()), 0.0));
        }
    }

    fn transcriber_project(host: &FakeHost) -> PathBuf {
        let d = host.dir.path().join("app").join("transcriber");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("pyproject.toml"), "").unwrap();
        d
    }

    fn req(method: &str, uri: &str, body: &str) -> http::Request<Vec<u8>> {
        http::Request::builder().method(method).uri(uri).body(body.as_bytes().to_vec()).unwrap()
    }

    fn json(r: &http::Response<Vec<u8>>) -> serde_json::Value {
        serde_json::from_slice(r.body()).unwrap()
    }

    fn header<'a>(r: &'a http::Response<Vec<u8>>, name: &str) -> &'a str {
        r.headers().get(name).map(|v| v.to_str().unwrap()).unwrap_or("")
    }

    const BASE: &str = "http://audcap.localhost";

    #[test]
    fn get_config_creates_defaults_and_lists_known_apps() {
        let host = FakeHost::new();
        std::fs::remove_file(host.config_path()).unwrap();
        let r = handle(&host, &req("GET", &format!("{BASE}/api/config"), ""));
        assert_eq!(r.status(), 200);
        assert_eq!(header(&r, "content-type"), "application/json");
        let v = json(&r);
        assert_eq!(v["config"]["bitrate_kbps"], 24);
        assert_eq!(v["known_apps"][0], "Teams");
        assert!(host.config_path().is_file());
    }

    #[test]
    fn put_config_saves_sanitized_values() {
        let host = FakeHost::new();
        let mut c = serde_json::to_value(Config::load_or_create(&host.config_path())).unwrap();
        c["bitrate_kbps"] = 999.into();
        c["release_grace_secs"] = 0.into();
        let r = handle(&host, &req("PUT", &format!("{BASE}/api/config"), &c.to_string()));
        assert_eq!(r.status(), 200);
        assert_eq!(json(&r)["config"]["bitrate_kbps"], 128);
        assert_eq!(json(&r)["config"]["release_grace_secs"], 1);
        let saved = Config::load_or_create(&host.config_path());
        assert_eq!((saved.bitrate_kbps, saved.release_grace_secs), (128, 1));
    }

    #[test]
    fn put_config_rejects_bad_json() {
        let host = FakeHost::new();
        let r = handle(&host, &req("PUT", &format!("{BASE}/api/config"), "{nope"));
        assert_eq!(r.status(), 400);
        assert!(json(&r)["error"].as_str().unwrap().len() > 0);
    }

    #[test]
    fn devices_are_listed() {
        let host = FakeHost::new();
        let v = json(&handle(&host, &req("GET", &format!("{BASE}/api/devices"), "")));
        assert_eq!(v["mics"][0]["name"], "Headset Mic");
        assert_eq!(v["speakers"][0]["id"], "{out-1}");
    }

    #[test]
    fn recordings_listing_uses_the_configured_output_dir() {
        let host = FakeHost::new();
        host.recording("2026/10/2026-10-19_1015_Zoom.opus", b"OggS");
        let v = json(&handle(&host, &req("GET", &format!("{BASE}/api/recordings"), "")));
        assert_eq!(v["output_dir"], host.out().to_string_lossy().as_ref());
        assert_eq!(v["recordings"][0]["id"], "2026/10/2026-10-19_1015_Zoom.opus");
    }

    #[test]
    fn audio_without_range_is_whole_file() {
        let host = FakeHost::new();
        host.recording("2026/10/a.opus", b"0123456789");
        let r = handle(&host, &req("GET", &format!("{BASE}/api/audio?id=2026%2F10%2Fa.opus"), ""));
        assert_eq!(r.status(), 200);
        assert_eq!(r.body().len(), 10);
        assert_eq!(header(&r, "accept-ranges"), "bytes");
        assert_eq!(header(&r, "content-type"), "audio/ogg");
    }

    #[test]
    fn audio_range_is_partial() {
        let host = FakeHost::new();
        host.recording("2026/10/a.opus", b"0123456789");
        let r = http::Request::builder()
            .uri(format!("{BASE}/api/audio?id=2026/10/a.opus"))
            .header("Range", "bytes=2-5")
            .body(Vec::new())
            .unwrap();
        let r = handle(&host, &r);
        assert_eq!(r.status(), 206);
        assert_eq!(header(&r, "content-range"), "bytes 2-5/10");
        assert_eq!(r.body(), b"2345");
    }

    #[test]
    fn audio_open_range_is_capped() {
        let host = FakeHost::new();
        host.recording("a.opus", &vec![7u8; 3 * 1024 * 1024]);
        let r = http::Request::builder()
            .uri(format!("{BASE}/api/audio?id=a.opus"))
            .header("Range", "bytes=0-")
            .body(Vec::new())
            .unwrap();
        let r = handle(&host, &r);
        assert_eq!(r.status(), 206);
        assert_eq!(r.body().len() as u64, files::MAX_CHUNK);
        assert_eq!(header(&r, "content-range"), "bytes 0-2097151/3145728");
    }

    #[test]
    fn audio_bad_range_is_416() {
        let host = FakeHost::new();
        host.recording("a.opus", b"0123456789");
        let r = http::Request::builder()
            .uri(format!("{BASE}/api/audio?id=a.opus"))
            .header("Range", "bytes=50-")
            .body(Vec::new())
            .unwrap();
        let r = handle(&host, &r);
        assert_eq!(r.status(), 416);
        assert_eq!(header(&r, "content-range"), "bytes */10");
    }

    #[test]
    fn audio_and_transcript_reject_escaping_ids() {
        let host = FakeHost::new();
        std::fs::write(host.dir.path().join("secret.opus"), b"x").unwrap();
        std::fs::write(host.dir.path().join("secret.md"), b"x").unwrap();
        for route in ["audio", "transcript"] {
            let r = handle(&host, &req("GET", &format!("{BASE}/api/{route}?id=..%2Fsecret.opus"), ""));
            assert_eq!(r.status(), 404, "{route}");
        }
    }

    #[test]
    fn transcript_is_served_or_404() {
        let host = FakeHost::new();
        let done = host.recording("2026/10/done.opus", b"OggS");
        host.recording("2026/10/todo.opus", b"OggS");
        std::fs::write(done.with_extension("md"), "# Transcript: x\n").unwrap();
        let r = handle(&host, &req("GET", &format!("{BASE}/api/transcript?id=2026/10/done.opus"), ""));
        assert_eq!(r.status(), 200);
        assert_eq!(header(&r, "content-type"), "text/markdown; charset=utf-8");
        assert_eq!(r.body(), b"# Transcript: x\n");
        let r = handle(&host, &req("GET", &format!("{BASE}/api/transcript?id=2026/10/todo.opus"), ""));
        assert_eq!(r.status(), 404);
    }

    /// Answers one request with `body`; the thread gives back the request's body.
    fn fake_llm(status: u16, body: &'static str) -> (String, std::thread::JoinHandle<String>) {
        use std::io::Write;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}/v1", listener.local_addr().unwrap().port());
        let seen = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let req = server::read_request(&mut std::io::BufReader::new(s.try_clone().unwrap())).unwrap();
            let _ = write!(s, "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            assert_eq!(req.uri().path(), "/v1/chat/completions");
            String::from_utf8(req.into_body()).unwrap()
        });
        (url, seen)
    }

    #[test]
    fn a_summary_is_made_from_the_transcript_and_kept() {
        let host = FakeHost::new();
        let opus = host.recording("a.opus", b"OggS");
        std::fs::write(opus.with_extension("md"), "# Transcript: a\n\n- **Date:** x\n\n---\n\n**[00:00:01] Me:** hello there\n").unwrap();
        std::fs::create_dir_all(host.out().join("summary-prompts")).unwrap();
        std::fs::write(host.out().join("summary-prompts/minutes.md"), "MY PROMPT").unwrap();
        let (url, seen) = fake_llm(200, r#"{"choices":[{"message":{"content":" Hi Ann, "}}]}"#);
        host.edit(|c| {
            c.connections = vec![service("l", "llm", &url)];
            c.summary.service = "l".into();
        });
        let get = format!("{BASE}/api/summary?id=a.opus");
        assert_eq!(handle(&host, &req("GET", &get, "")).status(), 404, "none yet");
        let r = handle(&host, &req("POST", &format!("{BASE}/api/summary"), r#"{"id":"a.opus","attendees":"Ann"}"#));
        assert_eq!((r.status().as_u16(), json(&r)["markdown"].as_str()), (200, Some("Hi Ann,")));
        let sent: serde_json::Value = serde_json::from_str(&seen.join().unwrap()).unwrap();
        assert_eq!(sent["model"], "m");
        assert!(sent["messages"][0]["content"].as_str().unwrap().ends_with("\n\nMY PROMPT"));
        let user = sent["messages"][1]["content"].as_str().unwrap();
        assert!(user.contains("Attendees: Ann") && user.contains("hello there"), "{user}");
        assert_eq!(handle(&host, &req("GET", &get, "")).body(), b"Hi Ann,");
        // It goes with the recording.
        assert!(host.out().join("a.summary.minutes.md").is_file());
        assert_eq!(handle(&host, &req("DELETE", &format!("{BASE}/api/recording?id=a.opus"), "")).status(), 200);
        assert!(!host.out().join("a.summary.minutes.md").exists());
        assert!(host.out().join("summary-prompts/minutes.md").is_file());
    }

    #[test]
    fn a_streamed_summary_is_kept_like_any_other() {
        let host = FakeHost::new();
        let opus = host.recording("a.opus", b"OggS");
        std::fs::write(opus.with_extension("md"), "**[00:00:01] Me:** hi\n").unwrap();
        // The fake says application/json: the reply is read by what it holds.
        let (url, seen) = fake_llm(200, "data: {\"choices\":[{\"delta\":{\"content\":\"Hi\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n");
        host.edit(|c| {
            c.connections = vec![Connection { stream: true, ..service("l", "llm", &url) }];
            c.summary.service = "l".into();
        });
        let r = handle(&host, &req("POST", &format!("{BASE}/api/summary"), r#"{"id":"a.opus"}"#));
        assert_eq!(json(&r)["markdown"], "Hi");
        assert!(seen.join().unwrap().contains(r#""stream":true"#));
        let partial = format!("{BASE}/api/summary?id=a.opus&partial=1");
        assert_eq!(handle(&host, &req("GET", &partial, "")).status(), 404, "nothing is left of the run");
        std::fs::write(host.out().join("a.summary.minutes.md.tmp"), "Hal").unwrap();
        assert_eq!(handle(&host, &req("GET", &partial, "")).body(), b"Hal");
    }

    #[test]
    fn a_default_prompt_can_be_reset_and_its_folder_opened() {
        let host = FakeHost::new();
        let url = format!("{BASE}/api/prompts");
        assert_eq!(handle(&host, &req("GET", &url, "")).status(), 200);
        std::fs::write(host.out().join("summary-prompts/client.md"), "mine").unwrap();
        assert_eq!(handle(&host, &req("DELETE", &format!("{url}?prompt=client&reset=1"), "")).status(), 200);
        assert!(std::fs::read_to_string(host.out().join("summary-prompts/client.md")).unwrap().starts_with("# Client requirements"));
        assert_eq!(handle(&host, &req("POST", &format!("{BASE}/api/open-folder"), r#"{"prompts":true}"#)).status(), 200);
    }

    #[test]
    fn each_prompt_makes_its_own_summary() {
        let host = FakeHost::new();
        let opus = host.recording("a.opus", b"OggS");
        host.recording("a.b.opus", b"OggS");
        std::fs::write(opus.with_extension("md"), "**[00:00:01] Me:** hi\n").unwrap();
        std::fs::write(host.out().join("a.summary.md"), "the email").unwrap();
        std::fs::write(host.out().join("a.b.summary.md"), "another recording's").unwrap();
        let prompts = format!("{BASE}/api/prompts?id=a.opus");
        let r = handle(&host, &req("PUT", &prompts, r#"{"name":"Mine","text":"MY TEXT"}"#));
        assert_eq!(json(&r)["id"], "my-mine");
        let (url, seen) = fake_llm(200, r#"{"choices":[{"message":{"content":"mine"}}]}"#);
        host.edit(|c| {
            c.connections = vec![service("l", "llm", &url)];
            c.summary.service = "l".into();
        });
        let r = handle(&host, &req("POST", &format!("{BASE}/api/summary"), r#"{"id":"a.opus","prompt":"my-mine"}"#));
        assert_eq!(json(&r)["markdown"], "mine");
        assert!(seen.join().unwrap().contains("MY TEXT"));
        let get = |p: &str| handle(&host, &req("GET", &format!("{BASE}/api/summary?id=a.opus{p}"), "")).body().to_vec();
        assert_eq!((get("&prompt=email"), get("&prompt=my-mine")), (b"the email".to_vec(), b"mine".to_vec()));
        assert_eq!(handle(&host, &req("GET", &format!("{BASE}/api/summary?id=a.opus&prompt=../x"), "")).status(), 404);
        let list = json(&handle(&host, &req("GET", &prompts, "")));
        let made: Vec<_> = list["prompts"].as_array().unwrap().iter().filter(|p| p["made"] == true).map(|p| p["id"].as_str().unwrap()).collect();
        assert_eq!(made, ["my-mine"]);
        // A deleted prompt goes from the list; its summary goes with the recording.
        assert_eq!(handle(&host, &req("DELETE", &format!("{BASE}/api/prompts?prompt=my-mine"), "")).status(), 200);
        assert_eq!(handle(&host, &req("DELETE", &format!("{BASE}/api/recording?id=a.opus"), "")).status(), 200);
        assert!(!host.out().join("a.summary.md").exists() && !host.out().join("a.summary.my-mine.md").exists());
        assert!(host.out().join("a.b.summary.md").is_file());
    }

    #[test]
    fn a_prompt_without_a_text_is_refused() {
        let host = FakeHost::new();
        let put = |body: &str| handle(&host, &req("PUT", &format!("{BASE}/api/prompts"), body)).status().as_u16();
        assert_eq!((put(r#"{"name":"a","text":" "}"#), put(r#"{"id":"../a","name":"a","text":"x"}"#), put("{}")), (409, 409, 400));
    }

    #[test]
    fn a_summary_says_what_is_missing() {
        let host = FakeHost::new();
        let opus = host.recording("a.opus", b"OggS");
        let post = |id: &str| {
            let r = handle(&host, &req("POST", &format!("{BASE}/api/summary"), &format!(r#"{{"id":"{id}"}}"#)));
            (r.status().as_u16(), json(&r)["error"].as_str().unwrap().to_string())
        };
        assert_eq!(post("../a.opus").0, 404);
        assert_eq!(post("a.opus"), (409, "Transcribe the recording first.".into()));
        std::fs::write(opus.with_extension("md"), "**[00:00:01] Me:** hi\n").unwrap();
        assert_eq!(post("a.opus"), (409, "Add an LLM in Settings → Services, then pick it in Settings → Summaries.".into()));
        let (url, _seen) = fake_llm(401, r#"{"error":{"message":"bad key"}}"#);
        host.edit(|c| {
            c.connections = vec![service("l", "llm", &url)];
            c.summary.service = "l".into();
        });
        assert_eq!(post("a.opus"), (502, "bad key".into()));
        assert!(!opus.with_extension("summary.md").exists());
    }

    #[test]
    fn other_apps_can_not_ask_for_a_summary() {
        assert!(!server::ROUTES.contains(&"summary") && !server::ROUTES.contains(&"prompts"));
    }

    #[test]
    fn an_llm_service_is_tested_with_a_chat_request() {
        let host = FakeHost::new();
        let (url, _seen) = fake_llm(200, r#"{"choices":[{"message":{"content":"OK"}}]}"#);
        let body = serde_json::to_string(&service("l", "llm", &url)).unwrap();
        let v = json(&handle(&host, &req("POST", &format!("{BASE}/api/speech/test"), &body)));
        assert_eq!((v["ok"].as_bool(), v["text"].as_str()), (Some(true), Some("Connected to m")), "{v}");
    }

    #[test]
    fn delete_transcript_removes_only_the_md() {
        let host = FakeHost::new();
        let opus = host.recording("2026/10/done.opus", b"OggS");
        let md = opus.with_extension("md");
        std::fs::write(&md, "# Transcript: x\n").unwrap();
        std::fs::write(opus.with_extension("json"), "{}").unwrap();
        let uri = format!("{BASE}/api/transcript?id=2026/10/done.opus");
        assert_eq!(handle(&host, &req("DELETE", &uri, "")).status(), 200);
        assert!(!md.exists());
        assert!(opus.is_file() && opus.with_extension("json").is_file(), "the recording stays");
        assert_eq!(handle(&host, &req("DELETE", &uri, "")).status(), 404, "nothing left to delete");
        assert_eq!(handle(&host, &req("POST", &uri, "")).status(), 405);
    }

    fn service(id: &str, kind: &str, url: &str) -> crate::connections::Connection {
        crate::connections::Connection { id: id.into(), name: id.to_uppercase(), kind: kind.into(), base_url: url.into(), model: "m".into(), language: "en".into(), ..Default::default() }
    }

    #[test]
    fn speech_settings_round_trip_without_touching_the_rest() {
        let host = FakeHost::new();
        let uri = format!("{BASE}/api/speech/settings");
        assert_eq!(json(&handle(&host, &req("GET", &uri, "")))["configured"], false);
        let r = handle(&host, &req("PUT", &uri, r#"{"base_url":" https://api.openai.com/v1/ ","api_key":"k","model":"whisper-1"}"#));
        assert_eq!(r.status(), 200);
        let v = json(&r);
        assert_eq!((v["base_url"].as_str(), v["configured"].as_bool()), (Some("https://api.openai.com/v1"), Some(true)));
        let saved = Config::load_or_create(&host.config_path());
        assert_eq!(saved.output_dir, host.out(), "the rest is kept");
        assert_eq!(handle(&host, &req("PUT", &uri, "{nope")).status(), 400);
    }

    #[test]
    fn speech_settings_get_uses_transcription_connection() {
        let host = FakeHost::new();
        host.edit(|c| {
            c.connections = vec![service("w", "ws", "http://w/v1"), service("a", "http", "http://a/v1"), service("b", "http", "http://b/v1")];
            c.transcription.service = "b".into();
        });
        let uri = format!("{BASE}/api/speech/settings");
        assert_eq!(json(&handle(&host, &req("GET", &uri, "")))["base_url"], "http://b/v1");
        host.edit(|c| c.transcription.service = "local".into());
        let v = json(&handle(&host, &req("GET", &uri, "")));
        assert_eq!((v["base_url"].as_str(), v["configured"].as_bool()), (Some("http://a/v1"), Some(true)));
    }

    #[test]
    fn speech_settings_put_updates_in_place_and_keeps_services() {
        let host = FakeHost::new();
        host.edit(|c| {
            c.connections = vec![service("a", "http", "http://a/v1")];
            c.transcription.service = "local".into();
            c.dictation.service = "a".into();
        });
        let r = handle(&host, &req("PUT", &format!("{BASE}/api/speech/settings"), r#"{"base_url":"http://a/v1","model":"turbo","language":"de"}"#));
        assert_eq!(r.status(), 200);
        let c = Config::load_or_create(&host.config_path());
        assert_eq!(c.connections.len(), 1, "no connection added");
        assert_eq!((c.connections[0].id.as_str(), c.connections[0].model.as_str(), c.connections[0].language.as_str()), ("a", "turbo", "de"));
        assert_eq!((c.transcription.service.as_str(), c.dictation.service.as_str()), ("local", "a"));
    }

    #[test]
    fn speech_settings_put_creates_when_none() {
        let host = FakeHost::new();
        host.edit(|c| c.connections = vec![service("speech-api", "ws", "http://w/v1")]);
        let r = handle(&host, &req("PUT", &format!("{BASE}/api/speech/settings"), r#"{"base_url":"http://n/v1","model":"m"}"#));
        assert_eq!(r.status(), 200);
        let c = Config::load_or_create(&host.config_path());
        let added = &c.connections[1];
        assert_eq!((added.id.as_str(), added.name.as_str(), added.kind.as_str(), added.base_url.as_str()), ("speech-api-2", "Speech API", "http", "http://n/v1"));
        assert_eq!((c.transcription.service.as_str(), c.dictation.service.as_str()), ("local", "local"));
    }

    #[test]
    fn speech_test_without_kind_is_http() {
        let host = FakeHost::new();
        let v = json(&handle(&host, &req("POST", &format!("{BASE}/api/speech/test"), r#"{"base_url":"","model":""}"#)));
        assert_eq!(v["ok"], false);
        assert_eq!(v["message"], "Fill in the base URL and the model name.");
        assert_eq!(v["text"], "Fill in the base URL and the model name.");
        assert_eq!(v["latency_ms"], 0);
    }

    #[test]
    fn speech_test_shows_the_problem_first() {
        let host = FakeHost::new();
        let v = json(&handle(&host, &req("POST", &format!("{BASE}/api/speech/test"), r#"{"name":"W","kind":"ws","base_url":""}"#)));
        assert_eq!((v["ok"].as_bool(), v["text"].as_str()), (Some(false), Some("Set the address of “W” in Settings → Services.")));
    }

    #[test]
    fn speech_test_of_an_unknown_kind_says_so() {
        let host = FakeHost::new();
        let v = json(&handle(&host, &req("POST", &format!("{BASE}/api/speech/test"), r#"{"name":"DG","kind":"deepgram"}"#)));
        assert_eq!((v["ok"].as_bool(), v["text"].as_str()), (Some(false), Some("“DG” needs a newer version of AudCap.")));
    }

    #[test]
    fn claude_test_without_a_sign_in_fails_without_a_token_in_the_reply() {
        let host = FakeHost::new();
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(".credentials.json"), r#"{"claudeAiOauth":{"accessToken":"sk-ant-secret","expiresAt":1}}"#).unwrap();
        let body = format!(r#"{{"kind":"claude","config_dir":{}}}"#, serde_json::to_string(dir.path()).unwrap());
        let r = handle(&host, &req("POST", &format!("{BASE}/api/speech/test"), &body));
        assert_eq!(r.status(), 200);
        let text = String::from_utf8_lossy(r.body()).to_string();
        assert!(!text.contains("sk-ant-secret"), "{text}");
        assert_eq!(json(&r)["ok"], false);
    }

    #[test]
    fn claude_test_trims_a_pasted_folder() {
        let host = FakeHost::new();
        let r = handle(&host, &req("POST", &format!("{BASE}/api/speech/test"), r#"{"kind":"claude","config_dir":" \"C:\\nope-audcap\\\" "}"#));
        let v = json(&r);
        assert_eq!(v["ok"], false);
        assert!(v["text"].as_str().unwrap().contains(r"C:\nope-audcap."), "{v}");
    }

    #[test]
    fn dictation_test_route_is_gone() {
        let host = FakeHost::new();
        let body = serde_json::to_string(&Config::default()).unwrap();
        assert_eq!(handle(&host, &req("POST", &format!("{BASE}/api/dictation/test"), &body)).status(), 404);
    }

    #[test]
    fn the_tray_server_does_not_route_dictation_test() {
        assert!(!crate::web_api::server::ROUTES.iter().any(|r| r.starts_with("dictation")));
    }

    #[test]
    fn the_tray_server_does_not_route_claude() {
        assert!(!crate::web_api::server::ROUTES.iter().any(|r| r.starts_with("claude")));
    }

    #[test]
    fn speech_jobs_use_the_hosts_queue_or_are_forwarded() {
        struct JobHost(FakeHost, crate::speech_api::Jobs);
        impl Host for JobHost {
            fn config_path(&self) -> PathBuf {
                self.0.config_path()
            }
            fn devices(&self) -> (Vec<DeviceInfo>, Vec<DeviceInfo>) {
                self.0.devices()
            }
            fn pick_folder(&self, s: &Path) -> Option<PathBuf> {
                self.0.pick_folder(s)
            }
            fn open_folder(&self, d: &Path) {
                self.0.open_folder(d)
            }
            fn exe_path(&self) -> PathBuf {
                self.0.exe_path()
            }
            fn start_transcriber(&self, d: &Path) -> Result<(), String> {
                self.0.start_transcriber(d)
            }
            fn transcriber_status(&self) -> LaunchStatus {
                self.0.transcriber_status()
            }
            fn detect_key(&self, t: Duration) -> Option<(String, String)> {
                self.0.detect_key(t)
            }
            fn speech_jobs(&self) -> Option<&crate::speech_api::Jobs> {
                Some(&self.1)
            }
        }
        let host = JobHost(FakeHost::new(), crate::speech_api::Jobs::new());
        host.0.recording("a.opus", b"OggS");
        let v = json(&handle(&host, &req("GET", &format!("{BASE}/api/speech/jobs"), "")));
        assert_eq!((v["jobs"].as_array().unwrap().len(), v["configured"].as_bool()), (0, Some(false)));
        let r = handle(&host, &req("POST", &format!("{BASE}/api/speech/transcribe"), r#"{"id":"a.opus"}"#));
        assert_eq!(r.status(), 409, "not set up");
        assert_eq!(handle(&host, &req("GET", &format!("{BASE}/api/speech/transcribe"), "")).status(), 405);
        assert_eq!(json(&r)["error"], "No speech server is set up. Add one in Settings → Services.");
        let v = json(&handle(&host, &req("POST", &format!("{BASE}/api/speech/cancel"), r#"{"job_id":7}"#)));
        assert_eq!(v["cancelled"], false);
        // `uses` says what Transcribe on the Recordings page does.
        let jobs = |host: &JobHost| json(&handle(host, &req("GET", &format!("{BASE}/api/speech/jobs"), "")));
        let v = jobs(&host);
        assert_eq!((v["uses"].as_str(), v["name"].as_str(), v["problem"].as_str()), (Some("local"), Some(""), Some("")));
        host.0.edit(|c| {
            c.connections = vec![service("h", "http", "http://h/v1"), service("w", "ws", "http://w/v1")];
            c.transcription.service = "h".into();
        });
        let v = jobs(&host);
        assert_eq!((v["uses"].as_str(), v["name"].as_str(), v["configured"].as_bool(), v["model"].as_str()), (Some("api"), Some("H"), Some(true), Some("m")));
        host.0.edit(|c| c.transcription.service = "w".into());
        let v = jobs(&host);
        assert_eq!((v["uses"].as_str(), v["problem"].as_str()), (Some("api"), Some("“W” can't transcribe recordings. Pick another in Settings → Transcription.")));
        // Without a queue (the window), job requests go to forward_speech.
        let plain = FakeHost::new();
        assert_eq!(handle(&plain, &req("GET", &format!("{BASE}/api/speech/jobs"), "")).status(), 503);
    }

    #[test]
    fn put_transcript_writes_the_md() {
        let host = FakeHost::new();
        let opus = host.recording("2026/10/a.opus", b"OggS");
        let uri = format!("{BASE}/api/transcript?id=2026/10/a.opus");
        let r = handle(&host, &req("PUT", &uri, "# Transcript: a
"));
        assert_eq!(r.status(), 200);
        assert_eq!(std::fs::read_to_string(opus.with_extension("md")).unwrap(), "# Transcript: a
");
        assert!(!opus.with_extension("md.tmp").exists());
        let bad = http::Request::builder().method("PUT").uri(&uri).body(vec![0xff, 0xfe]).unwrap();
        assert_eq!(handle(&host, &bad).status(), 400);
        let r = handle(&host, &req("PUT", &format!("{BASE}/api/transcript?id=2026/10/missing.opus"), "x"));
        assert_eq!(r.status(), 404);
    }

    #[test]
    fn pcm_serves_a_wav_piece_or_an_error() {
        let host = FakeHost::new();
        let mut w = crate::encode::opus_ogg::OggOpusWriter::new(Vec::new(), 2, 24_000, &[]).unwrap();
        for _ in 0..50 {
            w.write_frame(&[0.0; 1920]).unwrap();
        }
        host.recording("2026/10/a.opus", &w.finish().unwrap());
        let r = handle(&host, &req("GET", &format!("{BASE}/api/pcm?id=2026/10/a.opus&ch=1&start=0&secs=0.5"), ""));
        assert_eq!(r.status(), 200);
        assert_eq!(header(&r, "content-type"), "audio/wav");
        assert_eq!(header(&r, "x-audio-channels"), "2");
        assert_eq!(r.body().len(), 44 + 8000 * 2);
        let secs: f64 = header(&r, "x-audio-secs").parse().unwrap();
        assert!((secs - 1.0).abs() < 0.05, "{secs}");
        let r = handle(&host, &req("GET", &format!("{BASE}/api/pcm?id=2026/10/a.opus&ch=5"), ""));
        assert_eq!(r.status(), 400);
        host.recording("2026/10/junk.opus", b"OggS");
        assert_eq!(handle(&host, &req("GET", &format!("{BASE}/api/pcm?id=2026/10/junk.opus"), "")).status(), 400);
    }

    #[test]
    fn delete_recording_removes_it_with_its_sidecar_and_transcript() {
        let host = FakeHost::new();
        let opus = host.recording("2026/10/gone.opus", b"OggS");
        std::fs::write(opus.with_extension("json"), "{}").unwrap();
        std::fs::write(opus.with_extension("md"), "# Transcript: x\n").unwrap();
        let other = host.recording("2026/10/kept.opus", b"OggS");
        std::fs::write(other.with_extension("md"), "# Transcript: y\n").unwrap();
        let uri = format!("{BASE}/api/recording?id=2026/10/gone.opus");
        assert_eq!(handle(&host, &req("GET", &uri, "")).status(), 405);
        assert_eq!(handle(&host, &req("DELETE", &uri, "")).status(), 200);
        for ext in ["opus", "json", "md"] {
            assert!(!opus.with_extension(ext).exists(), "{ext}");
        }
        assert!(other.is_file() && other.with_extension("md").is_file(), "other recordings stay");
        assert_eq!(handle(&host, &req("DELETE", &uri, "")).status(), 404, "nothing left to delete");
    }

    #[test]
    fn delete_recording_without_sidecar_or_transcript() {
        let host = FakeHost::new();
        let opus = host.recording("bare.opus", b"OggS");
        assert_eq!(handle(&host, &req("DELETE", &format!("{BASE}/api/recording?id=bare.opus"), "")).status(), 200);
        assert!(!opus.exists());
    }

    /// A real 3 s Ogg Opus file of silence.
    fn opus_bytes() -> Vec<u8> {
        let mut w = crate::encode::opus_ogg::OggOpusWriter::new(Vec::new(), 2, 32_000, &[]).unwrap();
        for _ in 0..150 {
            w.write_frame(&[0.0; crate::audio::FRAME * 2]).unwrap();
        }
        w.finish().unwrap()
    }

    #[test]
    fn trim_route_cuts_audio_sidecar_and_transcript() {
        let host = FakeHost::new();
        let opus = host.recording("2026/12/t.opus", &opus_bytes());
        let mut meta: serde_json::Value = json!({
            "id": "t", "file": "t.opus", "start": "2026-12-16T10:00:00+00:00", "end": "2026-12-16T10:00:03+00:00",
            "duration_secs": 3.0, "trigger": "manual", "apps": [], "devices": {"mic": null, "system": null},
            "channels": {}, "pauses": [], "markers": [], "status": "complete"
        });
        std::fs::write(opus.with_extension("json"), meta.to_string()).unwrap();
        std::fs::write(opus.with_extension("md"), "# T\n\n- **Duration:** 0:03\n\n**[00:00:02] Me:** hi\n").unwrap();
        let before = std::fs::metadata(&opus).unwrap().len();
        let r = handle(&host, &req("POST", &format!("{BASE}/api/trim"), r#"{"id":"2026/12/t.opus","start":0.5,"end":2.5}"#));
        assert_eq!(r.status(), 200, "{}", String::from_utf8_lossy(r.body()));
        assert!((json(&r)["duration_secs"].as_f64().unwrap() - 2.0).abs() < 0.001);
        assert!(std::fs::metadata(&opus).unwrap().len() < before);
        meta = serde_json::from_slice(&std::fs::read(opus.with_extension("json")).unwrap()).unwrap();
        assert!((meta["duration_secs"].as_f64().unwrap() - 2.0).abs() < 0.001);
        let md = std::fs::read_to_string(opus.with_extension("md")).unwrap();
        assert!(md.contains("**[00:00:01] Me:** hi") && md.contains("- **Duration:** 0:02"), "{md}");
    }

    #[test]
    fn trim_route_for_one_speaker_keeps_the_length() {
        let host = FakeHost::new();
        let opus = host.recording("t.opus", &opus_bytes());
        std::fs::write(opus.with_extension("md"), "**[00:00:02] Me:** hi\n\n**[00:00:02] Others:** yo\n").unwrap();
        let r = handle(&host, &req("POST", &format!("{BASE}/api/trim"), r#"{"id":"t.opus","start":0,"end":1,"speaker":"me"}"#));
        assert_eq!(r.status(), 200, "{}", String::from_utf8_lossy(r.body()));
        assert!((json(&r)["duration_secs"].as_f64().unwrap() - 3.0).abs() < 0.001);
        let md = std::fs::read_to_string(opus.with_extension("md")).unwrap();
        assert!(!md.contains("hi") && md.contains("yo"), "{md}");
        let r = handle(&host, &req("POST", &format!("{BASE}/api/trim"), r#"{"id":"t.opus","start":0,"end":1,"speaker":"bob"}"#));
        assert_eq!(r.status(), 400);
    }

    #[test]
    fn peaks_route_serves_both_channels() {
        let host = FakeHost::new();
        host.recording("p.opus", &opus_bytes());
        let r = handle(&host, &req("GET", &format!("{BASE}/api/peaks?id=p.opus&n=12"), ""));
        assert_eq!(r.status(), 200, "{}", String::from_utf8_lossy(r.body()));
        let v = json(&r);
        assert!((v["secs"].as_f64().unwrap() - 3.0).abs() < 0.001);
        let ch = v["channels"].as_array().unwrap();
        assert_eq!(ch.len(), 2);
        assert_eq!(ch[0].as_array().unwrap().len(), 12);
        // Default and clamped bucket counts.
        let r = handle(&host, &req("GET", &format!("{BASE}/api/peaks?id=p.opus&n=999999"), ""));
        assert_eq!(json(&r)["channels"][0].as_array().unwrap().len(), MAX_PEAKS);
        assert_eq!(handle(&host, &req("GET", &format!("{BASE}/api/peaks?id=nope.opus"), "")).status(), 404);
        host.recording("junk.opus", b"OggS");
        assert_eq!(handle(&host, &req("GET", &format!("{BASE}/api/peaks?id=junk.opus"), "")).status(), 400);
    }

    #[test]
    fn trim_route_rejects_bad_range() {
        let host = FakeHost::new();
        let opus = host.recording("t.opus", &opus_bytes());
        let before = std::fs::read(&opus).unwrap();
        for body in [r#"{"id":"t.opus","start":2,"end":1}"#, r#"{"id":"t.opus","start":0,"end":0.5}"#, r#"{"id":"t.opus","start":2.5,"end":9}"#, "{nope"] {
            let r = handle(&host, &req("POST", &format!("{BASE}/api/trim"), body));
            assert_eq!(r.status(), 400, "{body}");
            assert!(json(&r)["error"].as_str().unwrap().len() > 0);
        }
        assert_eq!(std::fs::read(&opus).unwrap(), before, "a rejected trim leaves the file");
    }

    #[test]
    fn trim_route_unknown_id_is_404_and_post_only() {
        let host = FakeHost::new();
        let r = handle(&host, &req("POST", &format!("{BASE}/api/trim"), r#"{"id":"nope.opus","start":0,"end":2}"#));
        assert_eq!(r.status(), 404);
        assert_eq!(handle(&host, &req("GET", &format!("{BASE}/api/trim"), "")).status(), 405);
    }

    #[test]
    fn delete_recording_rejects_escaping_ids() {
        let host = FakeHost::new();
        let secret = host.dir.path().join("secret.opus");
        std::fs::write(&secret, b"x").unwrap();
        let r = handle(&host, &req("DELETE", &format!("{BASE}/api/recording?id=..%2Fsecret.opus"), ""));
        assert_eq!(r.status(), 404);
        assert!(secret.is_file());
    }

    #[test]
    fn delete_transcript_rejects_escaping_ids() {
        let host = FakeHost::new();
        std::fs::write(host.dir.path().join("secret.opus"), b"x").unwrap();
        let md = host.dir.path().join("secret.md");
        std::fs::write(&md, b"x").unwrap();
        let r = handle(&host, &req("DELETE", &format!("{BASE}/api/transcript?id=..%2Fsecret.opus"), ""));
        assert_eq!(r.status(), 404);
        assert!(md.is_file());
    }

    #[test]
    fn open_folder_opens_the_recordings_folder() {
        let host = FakeHost::new();
        let p = host.recording("2026/10/a.opus", b"OggS");
        let r = handle(&host, &req("POST", &format!("{BASE}/api/open-folder"), r#"{"id":"2026/10/a.opus"}"#));
        assert_eq!(r.status(), 200);
        handle(&host, &req("POST", &format!("{BASE}/api/open-folder"), r#"{"id":null}"#));
        assert_eq!(*host.opened.borrow(), vec![p.parent().unwrap().to_path_buf(), host.out()]);
    }

    #[test]
    fn pick_folder_returns_the_choice_or_null() {
        let mut host = FakeHost::new();
        let r = handle(&host, &req("POST", &format!("{BASE}/api/pick-folder"), ""));
        assert!(json(&r)["path"].is_null());
        host.picked = Some(PathBuf::from("D:/Rec"));
        let r = handle(&host, &req("POST", &format!("{BASE}/api/pick-folder"), ""));
        assert_eq!(json(&r)["path"], "D:/Rec");
    }

    #[test]
    fn transcriber_start_runs_the_found_folder() {
        let host = FakeHost::new();
        let d = transcriber_project(&host);
        let r = handle(&host, &req("POST", &format!("{BASE}/api/transcriber/start"), ""));
        assert_eq!(r.status(), 200);
        assert_eq!(*host.started.borrow(), vec![d.clone()]);
        let v = json(&handle(&host, &req("GET", &format!("{BASE}/api/transcriber"), "")));
        assert_eq!(v["dir"], d.to_string_lossy().as_ref());
        assert_eq!(v["running"], true);
    }

    #[test]
    fn transcriber_start_without_a_folder_is_an_error() {
        let host = FakeHost::new();
        let r = handle(&host, &req("POST", &format!("{BASE}/api/transcriber/start"), ""));
        assert_eq!(r.status(), 404);
        assert!(json(&r)["error"].as_str().unwrap().contains("transcriber_dir"));
        assert!(host.started.borrow().is_empty());
        let v = json(&handle(&host, &req("GET", &format!("{BASE}/api/transcriber"), "")));
        assert!(v["dir"].is_null());
        assert_eq!(v["running"], false);
    }

    #[test]
    fn transcriber_start_failure_is_reported() {
        let mut host = FakeHost::new();
        transcriber_project(&host);
        host.start_error = Some("uv was not found on PATH".into());
        let r = handle(&host, &req("POST", &format!("{BASE}/api/transcriber/start"), ""));
        assert_eq!(r.status(), 500);
        assert_eq!(json(&r)["error"], "uv was not found on PATH");
        assert_eq!(handle(&host, &req("GET", &format!("{BASE}/api/transcriber/start"), "")).status(), 405);
    }

    #[test]
    fn detect_key_returns_the_key_or_null() {
        let mut host = FakeHost::new();
        let uri = format!("{BASE}/api/detect-key");
        let r = handle(&host, &req("POST", &uri, ""));
        assert_eq!(r.status(), 200);
        assert!(json(&r)["key"].is_null(), "nothing pressed");
        host.detected = Some(("RightAlt".into(), "Right Alt".into()));
        let v = json(&handle(&host, &req("POST", &uri, "")));
        assert_eq!(v["key"]["id"], "RightAlt");
        assert_eq!(v["key"]["name"], "Right Alt");
        assert_eq!(*host.detect_timeouts.borrow(), vec![Duration::from_secs(5); 2]);
        assert_eq!(handle(&host, &req("GET", &uri, "")).status(), 405);
    }

    #[test]
    fn the_mic_test_starts_reports_and_stops() {
        let host = FakeHost::new();
        let uri = format!("{BASE}/api/mic-test");
        assert!(json(&handle(&host, &req("GET", &uri, "")))["test"].is_null(), "none running");
        let r = handle(&host, &req("POST", &uri, r#"{"device":"{mic-1}","noise_margin_db":99}"#));
        assert_eq!(r.status(), 200);
        handle(&host, &req("POST", &uri, r#"{"device":""}"#));
        assert_eq!(*host.mic_tests.borrow(), vec![(Some("{mic-1}".to_string()), 30.0), (None, 10.0)], "clamped; empty = default mic");
        let v = json(&handle(&host, &req("GET", &uri, "")));
        assert_eq!(v["test"]["speech"], true);
        assert_eq!(v["test"]["floor"], serde_json::Value::Null);
        handle(&host, &req("DELETE", &uri, ""));
        assert!(json(&handle(&host, &req("GET", &uri, "")))["test"].is_null());
        assert_eq!(handle(&host, &req("POST", &uri, "nope")).status(), 400);
    }

    #[test]
    fn detect_key_treats_escape_as_cancel() {
        let mut host = FakeHost::new();
        host.detected = Some(("Escape".into(), "Escape".into()));
        let v = json(&handle(&host, &req("POST", &format!("{BASE}/api/detect-key"), "")));
        assert!(v["key"].is_null());
    }

    #[test]
    fn non_api_paths_go_to_assets() {
        let host = FakeHost::new();
        let r = handle(&host, &req("GET", &format!("{BASE}/"), ""));
        assert_eq!(r.status(), 200);
        assert_eq!(header(&r, "content-type"), "text/html; charset=utf-8");
    }

    #[test]
    fn unknown_api_route_is_404_and_wrong_method_is_405() {
        let host = FakeHost::new();
        assert_eq!(handle(&host, &req("GET", &format!("{BASE}/api/nope"), "")).status(), 404);
        assert_eq!(handle(&host, &req("DELETE", &format!("{BASE}/api/config"), "")).status(), 405);
    }
}
