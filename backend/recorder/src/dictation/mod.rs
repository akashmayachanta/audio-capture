//! Dictation: hold or double-tap a key to speak into the focused field.
//! The pure parts (`keys`, `gesture`, `controller`, `overlay_scene`)
//! are unit-tested; the rest talks to Win32 and the speech engines. `Dictation`
//! (below) is the glue the tray's app loop drives.
//!
//! This PC listens live (`local_live_worker`): the sentence being spoken corrects itself in the
//! overlay and is pasted once it is finished. For the speech API the capture thread cuts
//! the audio into phrases at pauses (`segmenter`) and a second thread transcribes them
//! one by one, in order. On release only the last phrase is
//! left to do (`api_phrases`, on by default). `paste_mode` decides whether hands-free dictation pastes each
//! phrase as it arrives or everything at the end.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Local;

use crate::config::{self, Config, MicReady, PasteMode, Transcription};
use crate::connections::{dictation_route, DictationRoute};
use crate::local_stt::{self, Heard, Next};
use capture::Capture;
use warm_mic::WarmMic;
use controller::{Action, Controller, Input, State};
use gesture::{Detector, Gesture};
use keys::KeyId;
use overlay::Overlay;
use overlay_scene::Phase;
use paste::PasteOutcome;
use rawinput::{RawKeys, Stamped};

pub mod capture;
pub mod claude_stt;
pub mod controller;
pub mod gesture;
pub mod keys;
pub mod mic_test;
pub mod overlay;
pub mod overlay_scene;
pub mod paste;
pub mod rawinput;
pub mod segmenter;
pub mod warm_mic;
pub mod ws_stt;

/// The hold and double-tap keys the config asks for; an empty or unknown name turns that gesture off.
pub fn keys_from_config(d: &config::Dictation) -> (Option<KeyId>, Option<KeyId>) {
    if !d.enabled {
        return (None, None);
    }
    (KeyId::parse(&d.hold_key), KeyId::parse(&d.toggle_key))
}

/// Alt and Win do something when tapped alone (menu bar, Start menu); see `paste::send_menu_mask_key`.
fn masks_menu(key: &KeyId) -> bool {
    ["LeftAlt", "RightAlt", "LeftWin", "RightWin"].iter().any(|n| KeyId::parse(n).as_ref() == Some(key))
}

#[derive(Debug, PartialEq)]
enum WorkerMsg {
    Phase(Phase),
    /// This PC: what is heard of the sentence being spoken, replacing the previous draft (`Heard::Draft`).
    Draft { settled: String, fresh: String },
    /// The text of the next phrase.
    Piece(String),
    /// Nothing more is coming: how many phrases were transcribed, or why it stopped.
    Done(Result<usize, String>),
    /// The stream broke after some text arrived: keep that text, show this message.
    /// Nothing more is coming.
    Dropped(String),
}

/// The thread transcribing this dictation's phrases.
struct Work {
    cancel: Arc<AtomicBool>,
    rx: Receiver<WorkerMsg>,
}

/// `mic_ready = "recent"`: how long the mic stays open after a dictation.
const RECENT_WARM: Duration = Duration::from_secs(5 * 60);

/// True when a phrase is pasted as soon as its text arrives. Never during
/// hold-to-talk: the held key (Right Alt) would turn Ctrl+V into Ctrl+Alt+V.
fn pastes_live(mode: PasteMode, hands_free: bool) -> bool {
    mode == PasteMode::Live && hands_free
}

/// The phrases of one dictation as one text.
fn join_pieces(pieces: &[String]) -> String {
    pieces.iter().map(|p| p.trim()).filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" ")
}

/// Transcribes the phrases of one dictation as the capture hands them out, in
/// order, until the capture closes the channel (the recording ended).
fn phrase_worker(transcribe: impl Fn(&[f32]) -> Result<String, String>, phrases: Receiver<Vec<f32>>, cancel: Arc<AtomicBool>, tx: Sender<WorkerMsg>) {
    let mut sent = 0;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        match phrases.recv_timeout(Duration::from_millis(50)) {
            // A cancelled capture still hands out its last phrase as it stops (a Ctrl tap
            // flushes the warm mic's pre-roll): never transcribe that.
            Ok(_) if cancel.load(Ordering::Relaxed) => return,
            Ok(samples) => {
                let started = Instant::now();
                let result = transcribe(&samples);
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                match result {
                    Ok(text) => {
                        sent += 1;
                        tracing::info!("dictation phrase {sent}: {:.1} s of audio, transcribed in {} ms", samples.len() as f32 / 48_000.0, started.elapsed().as_millis());
                        let _ = tx.send(WorkerMsg::Piece(text));
                    }
                    Err(e) => {
                        let _ = tx.send(WorkerMsg::Done(Err(e)));
                        return;
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                let _ = tx.send(WorkerMsg::Done(Ok(sent)));
                return;
            }
        }
    }
}

/// One dictation on this PC: loads the model if needed, then transcribes (16 kHz).
fn dictate_locally(speech: &Transcription, samples: &[i16], tx: &Sender<WorkerMsg>) -> Result<String, String> {
    local_stt::ENGINE.prepare(&speech.language)?;
    let _ = tx.send(WorkerMsg::Phase(Phase::Transcribing));
    local_stt::ENGINE.dictate(speech, samples)
}

/// Until the press is `confirmed` as a dictation: only buffers. `None` = cancelled (a tap or a
/// shortcut), else the frames so far and whether they have ended (a release before the confirm tick).
fn until_confirmed(frames: &Receiver<Vec<f32>>, confirmed: &AtomicBool, cancel: &AtomicBool) -> Option<(Vec<Vec<f32>>, bool)> {
    let mut buffered = Vec::new();
    let mut ended = false;
    while !ended && !confirmed.load(Ordering::SeqCst) && !cancel.load(Ordering::SeqCst) {
        match frames.recv_timeout(Duration::from_millis(20)) {
            Ok(f) => buffered.push(f),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => ended = true,
        }
    }
    (!cancel.load(Ordering::SeqCst)).then_some((buffered, ended))
}

/// This PC, live: a draft that corrects itself while the user talks, and a `Piece` per finished sentence.
fn local_live_worker(speech: &Transcription, frames: Receiver<Vec<f32>>, confirmed: &AtomicBool, cancel: &AtomicBool, tx: &Sender<WorkerMsg>) {
    let Some((buffered, _)) = until_confirmed(&frames, confirmed, cancel) else { return };
    let loaded = local_stt::ENGINE.prepare(&speech.language);
    let _ = tx.send(WorkerMsg::Phase(Phase::Transcribing));
    let mut decimator = crate::audio::extract::Decimator::new();
    let mut waiting: Vec<f32> = buffered.concat();
    let next = || {
        if waiting.is_empty() {
            match frames.recv_timeout(Duration::from_millis(50)) {
                Ok(f) => waiting = f,
                Err(RecvTimeoutError::Timeout) => {}
                // A cancelled capture closes the channel too.
                Err(RecvTimeoutError::Disconnected) if !cancel.load(Ordering::SeqCst) => return Next::End,
                Err(RecvTimeoutError::Disconnected) => {}
            }
        }
        // Whatever else piled up while the last audio was worked on.
        waiting.extend(frames.try_iter().flatten());
        if cancel.load(Ordering::SeqCst) {
            return Next::Cancelled;
        }
        if waiting.is_empty() { Next::Nothing } else { Next::Audio(decimator.push(&std::mem::take(&mut waiting))) }
    };
    let done = loaded.and_then(|()| {
        local_stt::ENGINE.listen(speech, next, |h| {
            let _ = tx.send(match h {
                Heard::Final(text) => WorkerMsg::Piece(text),
                Heard::Draft { settled, fresh } => WorkerMsg::Draft { settled, fresh },
            });
        })
    });
    if !cancel.load(Ordering::SeqCst) {
        let _ = tx.send(WorkerMsg::Done(done));
    }
}

/// This PC, a whole saved clip in one go: the fallback when no phrase was
/// found in it while recording (very quiet speech).
fn local_clip_worker(speech: &Transcription, opus: &[u8], cancel: &AtomicBool, tx: &Sender<WorkerMsg>) {
    let result = local_stt::clip_16k(opus).and_then(|samples| dictate_locally(speech, &samples, tx));
    finish_clip(result, cancel, tx);
}

/// Reports the text of a whole clip.
fn finish_clip(result: Result<String, String>, cancel: &AtomicBool, tx: &Sender<WorkerMsg>) {
    if cancel.load(Ordering::Relaxed) {
        return;
    }
    let done = result.map(|text| {
        let _ = tx.send(WorkerMsg::Piece(text));
        1
    });
    let _ = tx.send(WorkerMsg::Done(done));
}

/// An http service with `api_phrases`: each phrase to the speech API, with one
/// id for the whole dictation.
fn api_stream_worker(api: config::SpeechApi, phrases: Receiver<Vec<f32>>, bitrate_bps: i32, cancel: Arc<AtomicBool>, tx: Sender<WorkerMsg>) {
    let session = uuid::Uuid::new_v4().simple().to_string();
    let transcribe = |samples: &[f32]| {
        let clip = capture::encode_clip(samples, bitrate_bps).map_err(|e| format!("Could not encode the dictation: {e}"))?;
        crate::speech_api::dictate_phrase(&api, &clip, &session)
    };
    phrase_worker(transcribe, phrases, cancel, tx);
}

/// `[dictation] engine = "api"`: the whole clip to the speech API in one request.
fn api_worker(api: config::SpeechApi, bytes: Vec<u8>, cancel: Arc<AtomicBool>, tx: Sender<WorkerMsg>) {
    let _ = tx.send(WorkerMsg::Phase(Phase::Transcribing));
    finish_clip(crate::speech_api::dictate(&api, &bytes), &cancel, &tx);
}

/// How the socket worker paces itself.
#[derive(Clone, Copy)]
struct SocketTimings {
    /// After closing the stream: done once the server was quiet this long.
    quiet: Duration,
    /// After closing the stream: done after this at most.
    close_max: Duration,
    /// A KeepAlive this often while streaming.
    keepalive: Duration,
    /// The longest wait for a token (refresh included) and the connection.
    token_wait: Duration,
}

impl SocketTimings {
    const REAL: SocketTimings = SocketTimings {
        quiet: Duration::from_millis(1500),
        close_max: Duration::from_secs(10),
        keepalive: Duration::from_secs(8),
        token_wait: Duration::from_secs(20),
    };
    /// The speech server: the last utterance of a Whisper large model can take
    /// over a second, so wait for the server's own close.
    const WS: SocketTimings = SocketTimings {
        quiet: Duration::from_secs(15),
        close_max: Duration::from_secs(15),
        keepalive: Duration::from_secs(8),
        token_wait: Duration::from_secs(20),
    };
}

/// Opens the speech-to-text socket: (deadline, cancel) → socket or the user's error.
type Opener = Box<dyn FnOnce(Instant, &AtomicBool) -> Result<Box<dyn claude_stt::SttSocket>, String> + Send>;

/// The socket engines (`claude`, `ws`): streams the dictation's frames to a
/// speech-to-text server while the user talks; each phrase the server ends
/// becomes a `Piece`. `proto` holds the messages of the service. Connects only
/// once the press is `confirmed` as a dictation, or when the frames end
/// without a cancel (a release before the confirm tick).
fn socket_worker(mut proto: Box<dyn claude_stt::StreamProto>, open: Opener, frames: Receiver<Vec<f32>>, confirmed: Arc<AtomicBool>, cancel: Arc<AtomicBool>, tx: Sender<WorkerMsg>, t: SocketTimings) {
    use claude_stt::{Event, Recv};
    let cancelled = || cancel.load(Ordering::SeqCst);

    // 1. Until it is a dictation: only buffer.
    let Some((buffered, ended)) = until_confirmed(&frames, &confirmed, &cancel) else { return };

    // 2. Token and connection (frames keep queueing meanwhile).
    let started = Instant::now();
    let mut sock = match open(started + t.token_wait, &cancel) {
        Ok(s) => s,
        Err(_) if cancelled() => return,
        Err(e) => {
            tracing::warn!("{} dictation: could not connect", proto.name());
            let _ = tx.send(WorkerMsg::Done(Err(e)));
            return;
        }
    };
    if cancelled() {
        sock.close();
        return;
    }
    tracing::info!("{} connect: {} ms", proto.name(), started.elapsed().as_millis());

    // 3. Stream.
    let mut decimator = crate::audio::extract::Decimator::new();
    let mut samples_sent = 0usize;
    let mut send_frame = |sock: &mut Box<dyn claude_stt::SttSocket>, f: &[f32]| -> Result<(), String> {
        let out = decimator.push(f);
        samples_sent += out.len();
        let bytes: Vec<u8> = out.iter().flat_map(|s| s.to_le_bytes()).collect();
        sock.send_audio(&bytes)
    };
    let mut pieces = 0usize;
    // The server's own words for what went wrong: they beat "the server closed the connection".
    let mut server_error: Option<String> = None;
    let mut last_keepalive = Instant::now();
    let mut failure: Option<String> = sock.send_text(&proto.hello()).err();
    for f in &buffered {
        if failure.is_some() {
            break;
        }
        failure = send_frame(&mut sock, f).err();
    }
    drop(buffered);
    let mut closed_at: Option<Instant> = None;
    let mut last_msg: Option<Instant> = None;
    let close_text = proto.close();
    let keepalive_text = proto.keepalive();
    let close_stream = |sock: &mut Box<dyn claude_stt::SttSocket>| -> Option<String> {
        let _ = tx.send(WorkerMsg::Phase(Phase::Transcribing));
        sock.send_text(&close_text).err()
    };
    if ended && failure.is_none() {
        failure = close_stream(&mut sock);
        closed_at = Some(Instant::now());
    }
    let how = loop {
        if cancelled() {
            sock.close();
            tracing::info!("{} dictation: cancelled", proto.name());
            return;
        }
        if let Some(e) = &failure {
            break Err(e.clone());
        }
        match closed_at {
            None => {
                loop {
                    match frames.try_recv() {
                        Ok(f) => {
                            if let Err(e) = send_frame(&mut sock, &f) {
                                failure = Some(e);
                                break;
                            }
                        }
                        Err(mpsc::TryRecvError::Empty) => break,
                        Err(mpsc::TryRecvError::Disconnected) => {
                            if cancelled() {
                                break; // handled at the top of the loop
                            }
                            failure = close_stream(&mut sock);
                            closed_at = Some(Instant::now());
                            break;
                        }
                    }
                }
                if failure.is_some() || cancelled() {
                    continue;
                }
                if closed_at.is_none()
                    && let Some(ka) = &keepalive_text
                    && last_keepalive.elapsed() >= t.keepalive
                {
                    last_keepalive = Instant::now();
                    if let Err(e) = sock.send_text(ka) {
                        failure = Some(e);
                        continue;
                    }
                }
            }
            Some(at) => {
                let since = last_msg.map_or(at, |m| m.max(at));
                if since.elapsed() >= t.quiet || at.elapsed() >= t.close_max {
                    break Ok("finished");
                }
            }
        }
        match sock.recv() {
            Ok(Recv::Text(m)) => {
                last_msg = Some(Instant::now());
                match proto.message(&m) {
                    Some(Event::Phrase(p)) => {
                        pieces += 1;
                        let _ = tx.send(WorkerMsg::Piece(p));
                    }
                    Some(Event::ServerError(e)) => {
                        tracing::warn!("{} speech-to-text reported an error: {e}", proto.name());
                        server_error = Some(e);
                    }
                    None => {}
                }
            }
            Ok(Recv::Nothing) => {}
            Ok(Recv::Closed) if closed_at.is_some() => match &server_error {
                Some(e) if pieces == 0 => break Err(e.clone()),
                _ => break Ok("closed by the server"),
            },
            Ok(Recv::Closed) => failure = Some(server_error.clone().unwrap_or_else(|| "the server closed the connection".into())),
            Err(_) if closed_at.is_some() => break Ok("connection ended"),
            Err(e) => failure = Some(e),
        }
    };
    if let Some(p) = proto.finish() {
        pieces += 1;
        let _ = tx.send(WorkerMsg::Piece(p));
    }
    sock.close();
    let secs = samples_sent as f32 / 16_000.0;
    let name = proto.name();
    match how {
        Ok(why) => {
            tracing::info!("{name} dictation: {secs:.1} s of audio, {pieces} phrases, {why}");
            let _ = tx.send(WorkerMsg::Done(Ok(pieces)));
        }
        Err(detail) => {
            tracing::warn!("{name} dictation: {secs:.1} s of audio, {pieces} phrases, dropped: {detail}");
            let _ = tx.send(if pieces > 0 {
                WorkerMsg::Dropped(format!("The connection to {name} dropped; the rest wasn't transcribed."))
            } else {
                WorkerMsg::Done(Err(format!("The connection to {name} dropped ({detail}).")))
            });
        }
    }
}

/// The mic is only kept open between dictations when it is what they listen to.
fn uses_warm_mic(d: &config::Dictation) -> bool {
    d.mic_ready != MicReady::Off && d.source == config::DictationSource::Mic
}

/// How a dictation ends once its text is in: the collected text to paste, or
/// nothing more when it was all pasted live.
fn ending(pieces: &[String], live_pasted: bool) -> Input {
    let text = join_pieces(pieces);
    if text.is_empty() && live_pasted { Input::Finished } else { Input::TranscriptReady(text) }
}

/// What the dictation hotkey feeds the controller.
fn shortcut_inputs(enabled: bool) -> Vec<Input> {
    if enabled { vec![Input::Gesture(Gesture::DoubleTap)] } else { Vec::new() }
}

/// Hold-to-talk and hands-free dictation: keys in, text pasted out. Driven by `poll`.
pub struct Dictation {
    cfg: Config,
    raw: Option<(RawKeys, Receiver<Stamped>)>,
    detector: Detector,
    controller: Controller,
    overlay: Option<Overlay>,
    capture: Option<Capture>,
    work: Option<Work>,
    base: Instant,
    last_second: Instant,
    queue: VecDeque<Input>,
    notices: Vec<String>,
    /// Texts for the paste thread, which pastes them one after another.
    paste_jobs: Sender<String>,
    /// Messages back from the paste thread.
    paste_rx: Receiver<String>,
    /// Phrases transcribed so far that are waiting to be pasted together at the end.
    pieces: Vec<String>,
    /// This PC: the sentence being spoken, as heard so far (settled words, newest words).
    draft: (String, String),
    /// Something of this dictation has already been pasted.
    live_pasted: bool,
    /// This dictation is (or became) hands-free: no key is held down.
    hands_free: bool,
    /// The whole clip, sent if the recording produced no phrase by itself.
    fallback: Option<Vec<u8>>,
    /// The room's noise floor from the last dictation: the next one starts with it.
    noise_floor: Option<f32>,
    /// The mic kept open between dictations (`mic_ready`), when it is.
    warm: Option<WarmMic>,
    /// When the last dictation ended (`mic_ready = "recent"`); a tap (Ctrl+C) is not one.
    last_dictation: Option<Instant>,
    /// Live engines: set once the press is a dictation, so the worker may begin.
    confirmed: Option<Arc<AtomicBool>>,
    /// Claude engine: renews the sign-in before a dictation needs it.
    refresher: crate::claude_auth::Refresher,
    /// Claude engine: the stream broke while still listening; the capture is
    /// being finished and the text so far is pasted (`ending`).
    stream_dropped: bool,
}

impl Dictation {
    pub fn new(cfg: &Config) -> Dictation {
        let (paste_tx, paste_rx) = mpsc::channel();
        let (paste_jobs, jobs) = mpsc::channel::<String>();
        // Pasting waits for the keys to come up and restores the clipboard afterwards: off the
        // UI thread, and one text at a time so phrases land in order.
        std::thread::Builder::new()
            .name("dictation-paste".into())
            .spawn(move || {
                for text in jobs {
                    let message = match paste::paste_text(&text) {
                        Ok(PasteOutcome::Pasted) => None,
                        Ok(PasteOutcome::LeftOnClipboard) => Some("The dictation is on the clipboard; press Ctrl+V to paste it.".to_string()),
                        Err(e) => Some(format!("Could not paste the dictation: {e:#}")),
                    };
                    if let Some(m) = message {
                        let _ = paste_tx.send(m);
                    }
                }
            })
            .expect("spawn the paste thread");
        let now = Instant::now();
        let mut d = Dictation {
            cfg: cfg.clone(),
            raw: None,
            detector: Detector::new(None, None),
            controller: Controller::new(cfg.dictation.max_secs),
            overlay: None,
            capture: None,
            work: None,
            base: now,
            last_second: now,
            queue: VecDeque::new(),
            notices: Vec::new(),
            paste_jobs,
            paste_rx,
            pieces: Vec::new(),
            draft: Default::default(),
            live_pasted: false,
            hands_free: false,
            fallback: None,
            noise_floor: None,
            warm: None,
            last_dictation: None,
            confirmed: None,
            refresher: crate::claude_auth::Refresher::new(),
            stream_dropped: false,
        };
        match Overlay::new() {
            Ok(o) => d.overlay = Some(o),
            Err(e) => tracing::warn!("dictation overlay unavailable: {e:#}"),
        }
        d.apply_config(cfg);
        d
    }

    /// New settings: keys, limits, where audio goes. Anything in progress is cancelled when the
    /// keys change or dictation is turned off.
    pub fn apply_config(&mut self, cfg: &Config) {
        let (hold, toggle) = keys_from_config(&cfg.dictation);
        let keys_changed = keys_from_config(&self.cfg.dictation) != (hold.clone(), toggle.clone());
        if keys_changed || (hold.is_none() && toggle.is_none()) {
            self.cancel_all();
        }
        self.cfg = cfg.clone();
        self.controller.set_max_secs(cfg.dictation.max_secs);
        self.detector.set_keys(hold.clone(), toggle.clone());
        let wanted = hold.is_some() || toggle.is_some();
        if wanted && self.raw.is_none() {
            match RawKeys::start() {
                Ok(r) => self.raw = Some(r),
                Err(e) => {
                    tracing::warn!("dictation keys unavailable: {e:#}");
                    self.notices.push(format!("Dictation is unavailable: {e}"));
                }
            }
        } else if !wanted {
            self.raw = None;
        }
        if wanted {
            self.refresh_claude_sign_in();
        }
    }

    /// Claude engine: checks the sign-in in the background, renewing it when it expires soon.
    fn refresh_claude_sign_in(&self) {
        if let Ok(DictationRoute::Claude(v)) = self.route() {
            self.refresher.poke(crate::claude_auth::resolve_dir(&v));
        }
    }

    /// Sleep/resume: a dictation in progress is dropped.
    pub fn suspend(&mut self) {
        self.queue.push_back(Input::Suspend);
    }

    /// True while something is on screen or being recorded: the app loop should wake often.
    pub fn wants_fast_loop(&self) -> bool {
        self.capture.is_some() || self.overlay.as_ref().is_some_and(Overlay::is_animating)
    }

    fn ms(&self, at: Instant) -> u64 {
        at.saturating_duration_since(self.base).as_millis() as u64
    }

    fn cancel_all(&mut self) {
        self.queue.clear();
        if let Some(c) = self.take_capture() {
            c.cancel(false);
        }
        self.cancel_work();
        self.controller = Controller::new(self.cfg.dictation.max_secs);
        if let Some(o) = &mut self.overlay {
            o.hide();
        }
    }

    /// Stops the transcription thread and forgets what it produced so far.
    fn cancel_work(&mut self) {
        if let Some(w) = self.work.take() {
            w.cancel.store(true, Ordering::Relaxed);
        }
        self.pieces.clear();
        self.draft = Default::default();
        self.show_text();
        self.fallback = None;
        self.confirmed = None;
        self.stream_dropped = false;
    }

    fn spawn_work(&mut self, name: &str, run: impl FnOnce(Arc<AtomicBool>, Sender<WorkerMsg>) + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        std::thread::Builder::new().name(name.into()).spawn(move || run(flag, tx)).expect("spawn the transcription thread");
        self.work = Some(Work { cancel, rx });
    }

    /// Reads keys, advances the state machine and carries out what it asks.
    /// Returns messages to show the user (toasts).
    pub fn poll(&mut self, now: Instant) -> Vec<String> {
        let keys: Vec<Stamped> = self.raw.as_ref().map(|(_, rx)| rx.try_iter().collect()).unwrap_or_default();
        for stamped in keys {
            let ms = self.ms(stamped.at);
            if stamped.event.down && stamped.event.key.to_string() == "Escape" {
                self.queue.push_back(Input::Esc);
            }
            for g in self.detector.key(&stamped.event, ms) {
                self.on_gesture(g);
            }
        }
        for g in self.detector.tick(self.ms(now)) {
            self.on_gesture(g);
        }

        let mut messages = Vec::new();
        if let Some(work) = &self.work {
            messages.extend(work.rx.try_iter());
        }
        for m in messages {
            match m {
                WorkerMsg::Phase(p) if self.controller.state() == State::Transcribing => {
                    if let Some(o) = &mut self.overlay {
                        o.show(p);
                    }
                }
                WorkerMsg::Phase(_) => {}
                WorkerMsg::Draft { settled, fresh } => {
                    self.draft = (settled, fresh);
                    self.show_text();
                }
                WorkerMsg::Piece(text) => {
                    let text = text.trim();
                    if text.is_empty() {
                        // A phrase of noise.
                    } else if pastes_live(self.cfg.dictation.paste_mode, self.hands_free) {
                        self.paste(format!("{text} "));
                        self.live_pasted = true;
                    } else {
                        self.pieces.push(text.to_string());
                    }
                }
                WorkerMsg::Done(Ok(0)) if self.fallback.is_some() => {
                    // No phrase was found while recording: the whole clip decides.
                    let bytes = self.fallback.take().unwrap_or_default();
                    if let Ok(DictationRoute::Http(api)) = self.route() {
                        self.spawn_work("dictation-api", move |cancel, tx| api_worker(api, bytes, cancel, tx));
                    } else {
                        let speech = self.cfg.transcription.clone();
                        self.spawn_work("dictation-local", move |cancel, tx| local_clip_worker(&speech, &bytes, &cancel, &tx));
                    }
                }
                WorkerMsg::Done(Ok(_)) => {
                    self.work = None;
                    self.fallback = None;
                    self.queue.push_back(ending(&std::mem::take(&mut self.pieces), self.live_pasted));
                }
                WorkerMsg::Dropped(message) => {
                    // The text so far is kept and pasted; the rest of the speech is lost.
                    self.notices.push(message);
                    self.work = None;
                    if self.capture.is_some() {
                        self.stream_dropped = true;
                        self.queue.push_back(Input::StreamEnded);
                    } else {
                        self.queue.push_back(ending(&std::mem::take(&mut self.pieces), self.live_pasted));
                    }
                }
                WorkerMsg::Done(Err(e)) => {
                    self.cancel_work();
                    if let Some(c) = self.take_capture() {
                        // Still listening: there is no point in going on.
                        c.cancel(self.cfg.dictation.keep_audio);
                        self.queue.push_back(Input::CaptureFailed(e));
                    } else {
                        self.queue.push_back(Input::TranscriptFailed(e));
                    }
                }
            }
        }

        if let Some(c) = &self.capture {
            if let Some(o) = &mut self.overlay {
                o.set_level(c.level());
            }
            if !c.is_alive() {
                self.queue.push_back(Input::CaptureFailed("The microphone recording stopped because of an error.".into()));
            }
            if now.duration_since(self.last_second) >= Duration::from_secs(1) {
                self.last_second = now;
                self.queue.push_back(Input::Tick { listening_secs: c.elapsed_secs() as u64 });
            }
        }

        while let Some(input) = self.queue.pop_front() {
            for action in self.controller.handle(input) {
                self.execute(action);
            }
            if self.controller.state() == State::Toggle {
                self.hands_free = true;
            }
        }
        self.notices.extend(self.paste_rx.try_iter());
        if let Some(o) = &mut self.overlay {
            o.tick();
        }
        self.sync_warm(now);
        std::mem::take(&mut self.notices)
    }

    /// Opens or closes the mic kept between dictations, as `mic_ready` asks;
    /// reopens it when another mic is chosen. Never while a dictation uses it.
    fn sync_warm(&mut self, now: Instant) {
        if self.capture.is_some() {
            return;
        }
        let wanted = self.raw.is_some()
            && uses_warm_mic(&self.cfg.dictation)
            && match self.cfg.dictation.mic_ready {
                MicReady::Off => false,
                MicReady::Always => true,
                MicReady::Recent => self.last_dictation.is_some_and(|t| now.duration_since(t) < RECENT_WARM),
            };
        let stale = self.warm.as_ref().is_some_and(|w| w.device() != self.cfg.mic_device);
        if self.warm.is_some() && (!wanted || stale) {
            self.warm = None;
        }
        if wanted && self.warm.is_none() {
            self.warm = Some(WarmMic::open(&self.cfg.mic_device));
        }
    }

    /// The default mic changed or the PC woke up: the kept-open mic reopens on the current device.
    pub fn device_changed(&self) {
        if let Some(w) = &self.warm {
            w.restart();
        }
    }

    /// The dictation hotkey: the same as a double-tap of the toggle key (start, go hands-free,
    /// or finish). Nothing when dictation is off.
    pub fn shortcut(&mut self) {
        self.queue.extend(shortcut_inputs(self.cfg.dictation.enabled));
    }

    fn on_gesture(&mut self, g: Gesture) {
        if g == Gesture::Pressed {
            self.refresh_claude_sign_in();
        }
        if g == Gesture::ShowOverlay {
            // The hold key is down and it is a hold: keep Alt/Win's release from opening a menu.
            let (hold, _) = keys_from_config(&self.cfg.dictation);
            if hold.is_some_and(|k| masks_menu(&k)) {
                paste::send_menu_mask_key();
            }
        }
        self.queue.push_back(Input::Gesture(g));
    }

    /// Where dictation sends the audio: `dictation.service` (the one place that picks it).
    fn route(&self) -> Result<DictationRoute, String> {
        dictation_route(&self.cfg.connections, &self.cfg.dictation.service)
    }

    fn load_model(&self) {
        if matches!(self.route(), Ok(DictationRoute::Local)) && !local_stt::ENGINE.ready(&self.cfg.transcription.language) {
            local_stt::ENGINE.preload(&self.cfg.transcription.language);
        }
    }

    fn execute(&mut self, action: Action) {
        tracing::debug!("dictation action {action:?}");
        let keep_audio = self.cfg.dictation.keep_audio;
        match action {
            Action::StartCapture => {
                self.cancel_work();
                self.live_pasted = false;
                self.hands_free = false;
                let route = match self.route() {
                    Ok(r) => r,
                    Err(e) => {
                        self.queue.push_back(Input::CaptureFailed(e));
                        return;
                    }
                };
                let uses_api = matches!(route, DictationRoute::Http(_));
                // Without `api_phrases` the API gets the whole clip at the end: no phrases, no stream worker.
                // Claude and WebSocket get the live frames instead of phrases (their server cuts the phrases).
                let socket = matches!(route, DictationRoute::Ws(_) | DictationRoute::Claude(_));
                // This PC listens to the live frames too.
                let live = socket || matches!(route, DictationRoute::Local);
                let (phrases_tx, phrases) = mpsc::channel();
                let phrases_tx = (uses_api && self.cfg.dictation.api_phrases).then_some(phrases_tx);
                let streaming = phrases_tx.is_some();
                let (frames_tx, frames) = mpsc::channel();
                let frames_tx = live.then_some(frames_tx);
                if uses_warm_mic(&self.cfg.dictation) && self.warm.is_none() && self.raw.is_some() {
                    // "recent" after a quiet spell: opened now (this dictation may still lose
                    // its first moment) and kept for the next ones.
                    self.warm = Some(WarmMic::open(&self.cfg.mic_device));
                }
                let started = match &self.warm {
                    // The kept-open mic is only for dictating by mic: after a switch to system
                    // audio it may still be open for a poll.
                    Some(w) if uses_warm_mic(&self.cfg.dictation) => Capture::start_warm(&self.cfg, Local::now(), w, phrases_tx, frames_tx, self.noise_floor),
                    _ => Capture::start(&self.cfg, Local::now(), phrases_tx, frames_tx, self.noise_floor),
                };
                match started {
                    Ok(c) => {
                        self.capture = Some(c);
                        if live {
                            let confirmed = Arc::new(AtomicBool::new(false));
                            self.confirmed = Some(confirmed.clone());
                            if let DictationRoute::Ws(api) = route {
                                let open: Opener = Box::new(move |_, _| ws_stt::open(&api));
                                self.spawn_work("dictation-ws", move |cancel, tx| {
                                    socket_worker(Box::new(ws_stt::Utterances), open, frames, confirmed, cancel, tx, SocketTimings::WS)
                                });
                            } else if let DictationRoute::Claude(v) = route {
                                let dir = crate::claude_auth::resolve_dir(&v);
                                let open: Opener = Box::new(move |deadline, cancel: &AtomicBool| claude_stt::open(&dir, deadline, cancel));
                                self.spawn_work("dictation-claude", move |cancel, tx| {
                                    socket_worker(Box::new(claude_stt::Transcript::new()), open, frames, confirmed, cancel, tx, SocketTimings::REAL)
                                });
                            } else {
                                let speech = self.cfg.transcription.clone();
                                self.spawn_work("dictation-local-live", move |cancel, tx| local_live_worker(&speech, frames, &confirmed, &cancel, &tx));
                            }
                        } else if streaming {
                            let bitrate_bps = self.cfg.bitrate_kbps as i32 * 1000;
                            if let DictationRoute::Http(api) = route {
                                self.spawn_work("dictation-api-stream", move |cancel, tx| api_stream_worker(api, phrases, bitrate_bps, cancel, tx));
                            }
                        }
                    }
                    Err(e) => self.queue.push_back(Input::CaptureFailed(format!("Could not start the microphone: {e}"))),
                }
            }
            Action::Confirm => {
                if let Some(c) = &self.confirmed {
                    c.store(true, Ordering::SeqCst);
                }
            }
            Action::LoadModel => self.load_model(),
            Action::ShowListening => {
                if let Some(o) = &mut self.overlay {
                    o.show(Phase::Listening);
                }
            }
            Action::HideOverlay => {
                if let Some(o) = &mut self.overlay {
                    o.hide();
                }
            }
            Action::DiscardCapture => {
                self.cancel_work();
                if let Some(c) = self.take_capture() {
                    c.cancel(false);
                }
            }
            Action::CancelCapture => {
                self.cancel_work();
                if let Some(c) = self.take_capture() {
                    c.cancel(keep_audio);
                }
            }
            Action::FinishCapture => self.finish(),
            Action::CancelTranscription => self.cancel_work(),
            Action::Paste(text) => self.paste(text),
            Action::Notify(message) => self.notices.push(message),
        }
    }

    /// Stops the mic. The phrases spoken so far are already transcribed (or on
    /// their way); the capture hands out the last one as it stops.
    fn finish(&mut self) {
        self.last_dictation = Some(Instant::now());
        let Some(capture) = self.take_capture() else {
            self.cancel_work();
            self.queue.push_back(Input::TranscriptFailed("There was no recording to transcribe.".into()));
            return;
        };
        let route = self.route();
        if matches!(route, Ok(DictationRoute::Ws(_) | DictationRoute::Claude(_))) {
            self.finish_stream(capture);
            return;
        }
        let api = match route {
            Ok(DictationRoute::Http(api)) => Some(api),
            _ => None,
        };
        let uses_api = api.is_some();
        self.load_model();
        match capture.finish(self.cfg.dictation.keep_audio) {
            Ok(Some(clip)) => {
                if self.work.is_some() {
                    // The text is on its way; the whole clip is only for when none was found.
                    self.fallback = Some(clip.bytes);
                } else if let Some(api) = api {
                    self.spawn_work("dictation-api", move |cancel, tx| api_worker(api, clip.bytes, cancel, tx));
                } else {
                    let speech = self.cfg.transcription.clone();
                    self.spawn_work("dictation-local", move |cancel, tx| local_clip_worker(&speech, &clip.bytes, &cancel, &tx));
                }
                let phase = if uses_api || local_stt::ENGINE.ready(&self.cfg.transcription.language) { Phase::Transcribing } else { Phase::Starting };
                if let Some(o) = &mut self.overlay {
                    o.show(phase);
                }
            }
            Ok(None) => {
                self.cancel_work();
                self.queue.push_back(Input::TranscriptReady(String::new()));
            }
            Err(e) => {
                self.cancel_work();
                self.queue.push_back(Input::TranscriptFailed(format!("Could not save the dictation: {e}")));
            }
        }
    }

    /// Socket engines: the server heard everything already; stopping the capture
    /// closes the frames, and the worker closes the stream and sends the rest.
    fn finish_stream(&mut self, capture: Capture) {
        let result = capture.finish(self.cfg.dictation.keep_audio);
        if self.work.is_none() {
            // The stream broke while listening (`stream_dropped`): paste what came.
            self.stream_dropped = false;
            self.confirmed = None;
            self.queue.push_back(ending(&std::mem::take(&mut self.pieces), self.live_pasted));
            return;
        }
        match result {
            Ok(Some(_)) => {
                if let Some(o) = &mut self.overlay {
                    o.show(Phase::Transcribing);
                }
            }
            Ok(None) => {
                self.cancel_work();
                self.queue.push_back(Input::TranscriptReady(String::new()));
            }
            Err(e) => {
                self.cancel_work();
                self.queue.push_back(Input::TranscriptFailed(format!("Could not save the dictation: {e}")));
            }
        }
    }

    /// Takes the capture out, remembering the noise floor it learned for the next dictation.
    fn take_capture(&mut self) -> Option<Capture> {
        let c = self.capture.take()?;
        self.noise_floor = c.noise_floor().or(self.noise_floor);
        Some(c)
    }

    /// The text not pasted yet, next to the waveform.
    fn show_text(&mut self) {
        let settled = join_pieces(&[self.pieces.join(" "), self.draft.0.clone()]);
        if let Some(o) = &mut self.overlay {
            o.set_text(&settled, &self.draft.1);
        }
    }

    /// Queues `text` for the paste thread.
    fn paste(&self, text: String) {
        let _ = self.paste_jobs.send(text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Dictation as DictationConfig;

    fn cfg(enabled: bool, hold: &str, toggle: &str) -> DictationConfig {
        DictationConfig { enabled, hold_key: hold.into(), toggle_key: toggle.into(), ..DictationConfig::default() }
    }

    #[test]
    fn the_shortcut_is_a_double_tap_only_when_dictation_is_on() {
        assert_eq!(shortcut_inputs(true), vec![Input::Gesture(Gesture::DoubleTap)]);
        assert!(shortcut_inputs(false).is_empty());
    }

    fn k(s: &str) -> Option<KeyId> {
        KeyId::parse(s)
    }

    #[test]
    fn the_default_is_right_alt_for_both() {
        assert_eq!(keys_from_config(&DictationConfig::default()), (k("RightAlt"), k("RightAlt")));
    }

    #[test]
    fn disabled_means_no_keys() {
        assert_eq!(keys_from_config(&cfg(false, "RightAlt", "RightAlt")), (None, None));
    }

    #[test]
    fn empty_and_unknown_names_turn_that_gesture_off() {
        assert_eq!(keys_from_config(&cfg(true, "", "RightAlt")), (None, k("RightAlt")));
        assert_eq!(keys_from_config(&cfg(true, "nope", "f13")), (None, k("F13")));
    }

    #[test]
    fn only_hands_free_dictation_pastes_while_speaking() {
        assert!(pastes_live(PasteMode::Live, true));
        assert!(!pastes_live(PasteMode::Live, false), "hold-to-talk: the key is still down");
        assert!(!pastes_live(PasteMode::End, true));
        assert!(!pastes_live(PasteMode::End, false));
    }

    #[test]
    fn the_api_worker_reports_a_missing_setup_as_the_error() {
        let (tx, rx) = mpsc::channel();
        api_worker(config::SpeechApi::default(), vec![1, 2, 3], Arc::new(AtomicBool::new(false)), tx);
        let msgs: Vec<WorkerMsg> = rx.try_iter().collect();
        assert!(matches!(&msgs[0], WorkerMsg::Phase(Phase::Transcribing)));
        assert!(matches!(&msgs[1], WorkerMsg::Done(Err(e)) if e.contains("Settings")), "{}", msgs.len());
    }

    /// A speech API that counts the requests it gets (and answers each with "hi").
    fn counting_api() -> (config::SpeechApi, Arc<std::sync::atomic::AtomicUsize>) {
        use std::io::{BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let h = hits.clone();
        std::thread::spawn(move || {
            for mut s in listener.incoming().flatten() {
                h.fetch_add(1, Ordering::SeqCst);
                let _ = crate::web_api::server::read_request(&mut BufReader::new(s.try_clone().unwrap()));
                let body = r#"{"text":"hi"}"#;
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        let api = config::SpeechApi { base_url: format!("http://127.0.0.1:{port}/v1"), api_key: String::new(), model: "m".into(), language: String::new() };
        (api, hits)
    }

    #[test]
    fn the_warm_mic_is_only_for_the_mic() {
        let mut d = DictationConfig { mic_ready: MicReady::Always, ..Default::default() };
        assert!(uses_warm_mic(&d));
        d.source = config::DictationSource::System;
        assert!(!uses_warm_mic(&d));
        d.source = config::DictationSource::Mic;
        d.mic_ready = MicReady::Off;
        assert!(!uses_warm_mic(&d));
    }

    #[test]
    fn the_api_worker_uses_the_chosen_service() {
        let (counting, hits) = counting_api();
        let conn = |id: &str, url: &str| crate::connections::Connection { id: id.into(), name: id.into(), base_url: url.into(), model: "m".into(), ..Default::default() };
        let list = vec![conn("other", "http://127.0.0.1:1/v1"), conn("d", &counting.base_url)];
        let Ok(DictationRoute::Http(api)) = dictation_route(&list, "d") else { panic!("an http route") };
        let (tx, rx) = mpsc::channel();
        let mut w = crate::encode::opus_ogg::OggOpusWriter::new(Vec::new(), 1, 32_000, &[]).unwrap();
        for frame in tone(0.5).chunks_exact(crate::audio::FRAME) {
            w.write_frame(frame).unwrap();
        }
        api_worker(api, w.finish().unwrap(), Arc::new(AtomicBool::new(false)), tx);
        let msgs: Vec<WorkerMsg> = rx.try_iter().collect();
        assert!(matches!(msgs.last(), Some(WorkerMsg::Done(Ok(_)))));
        assert!(msgs.iter().any(|m| matches!(m, WorkerMsg::Piece(t) if t == "hi")));
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    fn tone(secs: f32) -> Vec<f32> {
        (0..(secs * 48_000.0) as usize).map(|n| 0.5 * (n as f32 * 0.04).sin()).collect()
    }

    #[test]
    fn a_phrase_that_arrives_after_a_cancel_is_never_sent() {
        // A Ctrl tap (Ctrl+C) starts a capture and cancels it at once; stopping the capture hands
        // out its last phrase (with the warm mic: the moment before the press). It must not be
        // transcribed: it may be someone talking, and nobody asked for it.
        let (api, hits) = counting_api();
        for _ in 0..20 {
            let (phrases_tx, phrases) = mpsc::channel::<Vec<f32>>();
            let (tx, rx) = mpsc::channel();
            let cancel = Arc::new(AtomicBool::new(false));
            let c = cancel.clone();
            let a = api.clone();
            let worker = std::thread::spawn(move || api_stream_worker(a, phrases, 32_000, c, tx));
            std::thread::sleep(Duration::from_millis(15)); // the worker is waiting for a phrase
            cancel.store(true, Ordering::Relaxed); // DiscardCapture: cancel_work() first...
            let _ = phrases_tx.send(tone(0.5)); // ...then the capture stops and flushes its phrase
            drop(phrases_tx);
            worker.join().unwrap();
            assert!(rx.try_iter().next().is_none(), "a cancelled worker reports nothing");
        }
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(hits.load(Ordering::SeqCst), 0, "no request for a cancelled dictation");
    }

    #[test]
    fn phrases_of_one_dictation_are_sent_in_order_and_all_reported() {
        let (api, hits) = counting_api();
        let (phrases_tx, phrases) = mpsc::channel::<Vec<f32>>();
        let (tx, rx) = mpsc::channel();
        let worker = std::thread::spawn(move || api_stream_worker(api, phrases, 32_000, Arc::new(AtomicBool::new(false)), tx));
        for _ in 0..5 {
            phrases_tx.send(tone(0.5)).unwrap();
        }
        drop(phrases_tx);
        worker.join().unwrap();
        let msgs: Vec<WorkerMsg> = rx.try_iter().collect();
        let pieces = msgs.iter().filter(|m| matches!(m, WorkerMsg::Piece(t) if t == "hi")).count();
        assert_eq!(pieces, 5);
        assert!(matches!(msgs.last(), Some(WorkerMsg::Done(Ok(5)))));
        assert_eq!(hits.load(Ordering::SeqCst), 5);
    }

    #[test]
    fn phrases_are_joined_with_single_spaces() {
        let pieces = |p: &[&str]| join_pieces(&p.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(pieces(&["Hello there.", " How are you? ", "", "Fine."]), "Hello there. How are you? Fine.");
        assert_eq!(pieces(&[]), "");
        assert_eq!(pieces(&["  "]), "");
    }

    /// A live worker on its own frames: what it sent.
    fn live(frames: Vec<Vec<f32>>, confirmed: bool, cancel: bool) -> Vec<WorkerMsg> {
        let (frames_tx, rx) = mpsc::channel();
        frames.into_iter().for_each(|f| frames_tx.send(f).unwrap());
        drop(frames_tx);
        let (tx, out) = mpsc::channel();
        local_live_worker(&Transcription::default(), rx, &AtomicBool::new(confirmed), &AtomicBool::new(cancel), &tx);
        drop(tx);
        // The first draft may be an empty one.
        let nothing = |m: &WorkerMsg| matches!(m, WorkerMsg::Phase(_)) || *m == WorkerMsg::Draft { settled: String::new(), fresh: String::new() };
        out.iter().filter(|m| !nothing(m)).collect()
    }

    #[test]
    fn a_live_dictation_without_speech_is_done_without_text() {
        let quiet = || vec![vec![0.0; 960]; 60];
        assert_eq!(live(quiet(), true, false), [WorkerMsg::Done(Ok(0))]);
        assert_eq!(live(quiet(), false, false), [WorkerMsg::Done(Ok(0))], "released before the confirm tick");
    }

    #[test]
    fn a_cancelled_live_dictation_ends_without_a_word() {
        assert_eq!(live(vec![vec![0.5; 960]; 10], true, true), []);
        assert_eq!(live(vec![vec![0.5; 960]; 10], false, true), []);
    }

    /// Plays a mono 16-bit WAV (`AUDCAP_TEST_WAV`, 16 or 48 kHz) into the live worker at real-time
    /// speed, with `AUDCAP_TEST_WORDS` (comma-separated) if set. Prints each finished sentence, how far behind the drafts ran, and the text.
    #[test]
    #[ignore = "needs AUDCAP_TEST_WAV"]
    fn a_wav_is_heard_live() {
        let wav = std::fs::read(std::env::var("AUDCAP_TEST_WAV").expect("AUDCAP_TEST_WAV")).unwrap();
        let rate = u32::from_le_bytes(wav[24..28].try_into().unwrap());
        let data = wav.windows(4).position(|w| w == b"data").expect("a data chunk") + 8;
        let read: Vec<f32> = wav[data..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect();
        let samples: Vec<f32> = match rate {
            48_000 => read,
            16_000 => read.windows(2).flat_map(|w| [w[0], w[0] + (w[1] - w[0]) / 3.0, w[0] + (w[1] - w[0]) * 2.0 / 3.0]).collect(),
            r => panic!("{r} Hz"),
        };
        local_stt::ENGINE.prepare("en").unwrap();
        let (frames_tx, frames) = mpsc::channel();
        let (tx, rx) = mpsc::channel();
        let words = std::env::var("AUDCAP_TEST_WORDS").map(|w| w.split(',').map(str::to_string).collect()).unwrap_or_default();
        let speech = Transcription { words, ..Default::default() };
        let worker = std::thread::spawn(move || local_live_worker(&speech, frames, &AtomicBool::new(true), &AtomicBool::new(false), &tx));
        let start = Instant::now();
        let feeder = std::thread::spawn(move || {
            for (i, f) in samples.chunks(960).enumerate() {
                std::thread::sleep((start + Duration::from_millis(20 * i as u64)).saturating_duration_since(Instant::now()));
                frames_tx.send(f.to_vec()).unwrap();
            }
            println!("{:6.2}s  RELEASE", start.elapsed().as_secs_f32());
        });
        let (mut texts, mut drafts, mut last, mut changed) = (Vec::new(), 0, String::new(), 0);
        let verbose = std::env::var_os("AUDCAP_TEST_DRAFTS").is_some();
        for m in rx {
            let at = start.elapsed().as_secs_f32();
            match m {
                WorkerMsg::Draft { settled, fresh } => {
                    let now = format!("{settled} | {fresh}");
                    if verbose { println!("{at:6.2}s    {now}"); }
                    drafts += 1;
                    let words = |s: &str| s.replace('|', "").split_whitespace().map(str::to_string).collect::<Vec<_>>();
                    let (old, new) = (words(&last), words(&now));
                    changed += usize::from(old.len() > 1 && !new.is_empty() && !new.starts_with(&old));
                    last = now;
                }
                WorkerMsg::Piece(t) => { println!("{at:6.2}s  FINAL {t}"); texts.push(t); }
                WorkerMsg::Done(r) => println!("{at:6.2}s  DONE {r:?}, {drafts} drafts, {changed} corrected earlier words"),
                WorkerMsg::Phase(_) => {}
                WorkerMsg::Dropped(m) => panic!("{m}"),
            }
        }
        feeder.join().unwrap();
        worker.join().unwrap();
        println!("TEXT {}", join_pieces(&texts));
        assert!(!texts.is_empty());
    }

    mod claude {
        use super::super::*;
        use claude_stt::{Recv, SttSocket};
        use std::sync::Mutex;

        #[derive(Default)]
        struct Log {
            texts: Vec<String>,
            audio: Vec<u8>,
            closed: bool,
            /// Whether the first thing sent (text or audio) was text.
            first_is_text: Option<bool>,
        }

        /// Plays `script` (then `Nothing`, or a `Metadata` message every `every`), records what is sent.
        struct FakeSocket {
            log: Arc<Mutex<Log>>,
            script: VecDeque<Recv>,
            every: Option<Duration>,
            last: Instant,
        }

        impl SttSocket for FakeSocket {
            fn send_text(&mut self, s: &str) -> Result<(), String> {
                let mut log = self.log.lock().unwrap();
                log.first_is_text.get_or_insert(true);
                log.texts.push(s.to_string());
                Ok(())
            }
            fn send_audio(&mut self, pcm: &[u8]) -> Result<(), String> {
                let mut log = self.log.lock().unwrap();
                log.first_is_text.get_or_insert(false);
                log.audio.extend_from_slice(pcm);
                Ok(())
            }
            fn recv(&mut self) -> Result<Recv, String> {
                if let Some(r) = self.script.pop_front() {
                    return Ok(r);
                }
                std::thread::sleep(Duration::from_millis(5));
                if let Some(every) = self.every
                    && self.last.elapsed() >= every
                {
                    self.last = Instant::now();
                    return Ok(Recv::Text(r#"{"type":"Metadata"}"#.into()));
                }
                Ok(Recv::Nothing)
            }
            fn close(&mut self) {
                self.log.lock().unwrap().closed = true;
            }
        }

        const FAST: SocketTimings = SocketTimings {
            quiet: Duration::from_millis(50),
            close_max: Duration::from_millis(500),
            keepalive: Duration::from_millis(100),
            token_wait: Duration::from_secs(1),
        };

        fn text(t: &str) -> Recv {
            Recv::Text(format!(r#"{{"type":"TranscriptText","data":"{t}"}}"#))
        }

        fn endpoint() -> Recv {
            Recv::Text(r#"{"type":"TranscriptEndpoint"}"#.into())
        }

        struct Run {
            log: Arc<Mutex<Log>>,
            opened: Arc<AtomicBool>,
            frames: Option<Sender<Vec<f32>>>,
            confirmed: Arc<AtomicBool>,
            cancel: Arc<AtomicBool>,
            rx: Receiver<WorkerMsg>,
            worker: std::thread::JoinHandle<()>,
        }

        /// A proto for the generic-worker tests: hello "H", no keepalive, close "C", every text is a phrase.
        struct TestProto(&'static str);

        impl claude_stt::StreamProto for TestProto {
            fn name(&self) -> &'static str {
                self.0
            }
            fn hello(&self) -> String {
                "H".into()
            }
            fn keepalive(&self) -> Option<String> {
                None
            }
            fn close(&self) -> String {
                "C".into()
            }
            fn message(&mut self, text: &str) -> Option<claude_stt::Event> {
                Some(claude_stt::Event::Phrase(text.to_string()))
            }
            fn finish(&mut self) -> Option<String> {
                None
            }
        }

        /// Starts the worker with a Claude proto and a fake socket (or `fail` as the opener's error).
        fn start(script: Vec<Recv>, every: Option<Duration>, fail: Option<&str>, cancel_on_open: bool) -> Run {
            start_with(Box::new(claude_stt::Transcript::new()), FAST, script, every, fail, cancel_on_open)
        }

        fn start_with(proto: Box<dyn claude_stt::StreamProto>, timings: SocketTimings, script: Vec<Recv>, every: Option<Duration>, fail: Option<&str>, cancel_on_open: bool) -> Run {
            let log = Arc::new(Mutex::new(Log::default()));
            let opened = Arc::new(AtomicBool::new(false));
            let (frames_tx, frames) = mpsc::channel();
            let (tx, rx) = mpsc::channel();
            let confirmed = Arc::new(AtomicBool::new(false));
            let cancel = Arc::new(AtomicBool::new(false));
            let (l, o, f) = (log.clone(), opened.clone(), fail.map(str::to_string));
            let open: Opener = Box::new(move |_deadline, cancel: &AtomicBool| {
                o.store(true, Ordering::SeqCst);
                if cancel_on_open {
                    cancel.store(true, Ordering::SeqCst);
                }
                match f {
                    Some(e) => Err(e),
                    None => Ok(Box::new(FakeSocket { log: l, script: script.into(), every, last: Instant::now() }) as Box<dyn SttSocket>),
                }
            });
            let (c, k) = (confirmed.clone(), cancel.clone());
            let worker = std::thread::spawn(move || socket_worker(proto, open, frames, c, k, tx, timings));
            Run { log, opened, frames: Some(frames_tx), confirmed, cancel, rx, worker }
        }

        fn frame(i: usize) -> Vec<f32> {
            (0..960).map(|n| 0.3 * ((i * 960 + n) as f32 * 0.05).sin()).collect()
        }

        impl Run {
            fn send(&self, n: std::ops::Range<usize>) {
                for i in n {
                    self.frames.as_ref().unwrap().send(frame(i)).unwrap();
                }
            }
            fn release(&mut self) {
                self.frames = None;
            }
            fn msgs(self) -> (Vec<WorkerMsg>, Arc<Mutex<Log>>, bool) {
                self.worker.join().unwrap();
                (self.rx.try_iter().collect(), self.log, self.opened.load(Ordering::SeqCst))
            }
        }

        fn pieces(msgs: &[WorkerMsg]) -> Vec<String> {
            msgs.iter().filter_map(|m| if let WorkerMsg::Piece(p) = m { Some(p.clone()) } else { None }).collect()
        }

        #[test]
        fn a_tap_never_connects() {
            let mut r = start(vec![], None, None, false);
            r.send(0..5);
            r.cancel.store(true, Ordering::SeqCst); // DiscardCapture: cancel_work first...
            r.release(); // ...then the capture stops
            let (msgs, log, opened) = r.msgs();
            assert!(!opened);
            assert!(msgs.is_empty());
            assert!(log.lock().unwrap().texts.is_empty());
        }

        #[test]
        fn finishing_without_confirm_still_connects() {
            let mut r = start(vec![], None, None, false);
            r.send(0..5);
            r.release();
            let (msgs, log, opened) = r.msgs();
            assert!(opened);
            let log = log.lock().unwrap();
            assert!(!log.audio.is_empty());
            assert!(log.texts.iter().any(|t| t.contains("CloseStream")));
            assert!(log.closed);
            assert!(matches!(msgs.last(), Some(WorkerMsg::Done(Ok(_)))));
        }

        #[test]
        fn audio_buffered_before_confirm_is_sent_first_in_order() {
            let mut r = start(vec![], None, None, false);
            r.send(0..5);
            std::thread::sleep(Duration::from_millis(60));
            r.confirmed.store(true, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(60));
            r.send(5..10);
            r.release();
            let (_, log, _) = r.msgs();
            let all: Vec<f32> = (0..10).flat_map(frame).collect();
            let want: Vec<u8> = crate::audio::extract::Decimator::new().push(&all).iter().flat_map(|s| s.to_le_bytes()).collect();
            let log = log.lock().unwrap();
            assert_eq!(log.audio, want);
            assert_eq!(log.texts[0], r#"{"type":"KeepAlive"}"#);
        }

        #[test]
        fn endpoints_become_pieces_in_order() {
            let mut r = start(vec![text("one"), endpoint(), text("two"), endpoint(), text("three")], None, None, false);
            r.confirmed.store(true, Ordering::SeqCst);
            r.send(0..3);
            r.release();
            let (msgs, _, _) = r.msgs();
            assert_eq!(pieces(&msgs), ["one", "two", "three"]);
            assert_eq!(msgs.last(), Some(&WorkerMsg::Done(Ok(3))));
        }

        fn ws_error() -> Recv {
            Recv::Text(r#"{"type":"error","detail":"Model 'x' not registered."}"#.into())
        }

        #[test]
        fn the_servers_error_text_reaches_the_user_when_it_hangs_up_while_listening() {
            let r = start_with(Box::new(ws_stt::Utterances), FAST, vec![ws_error(), Recv::Closed], None, None, false);
            r.confirmed.store(true, Ordering::SeqCst);
            r.send(0..3);
            let (msgs, _, _) = r.msgs();
            assert!(matches!(msgs.last(), Some(WorkerMsg::Done(Err(e))) if e.contains("Model 'x' not registered.")), "{msgs:?}");
        }

        #[test]
        fn the_servers_error_text_reaches_the_user_when_it_hangs_up_after_the_release() {
            let mut r = start_with(Box::new(ws_stt::Utterances), FAST, vec![ws_error(), Recv::Closed], None, None, false);
            r.confirmed.store(true, Ordering::SeqCst);
            r.send(0..3);
            r.release();
            let (msgs, _, _) = r.msgs();
            assert!(matches!(msgs.last(), Some(WorkerMsg::Done(Err(e))) if e.contains("Model 'x' not registered.")), "{msgs:?}");
        }

        #[test]
        fn server_error_messages_do_not_end_the_stream() {
            let err = Recv::Text(r#"{"type":"TranscriptError","description":"x"}"#.into());
            let mut r = start(vec![err, text("one"), endpoint()], None, None, false);
            r.confirmed.store(true, Ordering::SeqCst);
            r.send(0..3);
            std::thread::sleep(Duration::from_millis(50));
            r.release();
            let (msgs, _, _) = r.msgs();
            assert_eq!(pieces(&msgs), ["one"]);
            assert_eq!(msgs.last(), Some(&WorkerMsg::Done(Ok(1))));
        }

        #[test]
        fn a_drop_after_text_reports_dropped_not_error() {
            let r = start(vec![text("one"), endpoint(), Recv::Closed], None, None, false);
            r.confirmed.store(true, Ordering::SeqCst);
            r.send(0..3);
            // The key is still held: the frames channel stays open.
            let (msgs, _, _) = {
                let Run { log, opened, frames, rx, worker, .. } = r;
                worker.join().unwrap();
                drop(frames);
                (rx.try_iter().collect::<Vec<_>>(), log, opened)
            };
            assert_eq!(pieces(&msgs), ["one"]);
            assert!(matches!(msgs.last(), Some(WorkerMsg::Dropped(m)) if m.contains("rest wasn't transcribed")), "{msgs:?}");
            assert!(!msgs.iter().any(|m| matches!(m, WorkerMsg::Done(_))));
        }

        #[test]
        fn a_drop_before_any_text_is_an_error() {
            let r = start(vec![Recv::Closed], None, None, false);
            r.confirmed.store(true, Ordering::SeqCst);
            let Run { frames, rx, worker, .. } = r;
            worker.join().unwrap();
            drop(frames);
            let msgs: Vec<_> = rx.try_iter().collect();
            assert!(matches!(msgs.last(), Some(WorkerMsg::Done(Err(e))) if e.contains("dropped")), "{msgs:?}");
            assert!(!msgs.iter().any(|m| matches!(m, WorkerMsg::Dropped(_))));
        }

        #[test]
        fn open_failure_is_the_error() {
            let mut r = start(vec![], None, Some("Not signed in to Claude Code in C:\\x."), false);
            r.confirmed.store(true, Ordering::SeqCst);
            r.release();
            let (msgs, _, _) = r.msgs();
            assert_eq!(msgs, vec![WorkerMsg::Done(Err("Not signed in to Claude Code in C:\\x.".into()))]);
        }

        #[test]
        fn cancel_during_connect_sends_nothing() {
            let mut r = start(vec![text("one"), endpoint()], None, None, true);
            r.send(0..5);
            r.confirmed.store(true, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(50));
            r.release();
            let (msgs, log, opened) = r.msgs();
            assert!(opened);
            let log = log.lock().unwrap();
            assert!(log.texts.is_empty() && log.audio.is_empty(), "{:?}", log.texts);
            assert!(log.closed);
            assert!(msgs.is_empty(), "{msgs:?}");
        }

        #[test]
        fn finishes_when_the_server_goes_quiet_or_at_close_max() {
            let mut r = start(vec![], None, None, false);
            r.confirmed.store(true, Ordering::SeqCst);
            r.send(0..3);
            let t = Instant::now();
            r.release();
            let (msgs, _, _) = r.msgs();
            assert!(t.elapsed() < Duration::from_millis(400), "quiet: {:?}", t.elapsed());
            assert_eq!(msgs.last(), Some(&WorkerMsg::Done(Ok(0))));

            let mut r = start(vec![], Some(Duration::from_millis(30)), None, false);
            r.confirmed.store(true, Ordering::SeqCst);
            r.send(0..3);
            let t = Instant::now();
            r.release();
            let (msgs, _, _) = r.msgs();
            let took = t.elapsed();
            assert!(took >= Duration::from_millis(480) && took < Duration::from_millis(900), "close_max: {took:?}");
            assert_eq!(msgs.last(), Some(&WorkerMsg::Done(Ok(0))));
        }

        #[test]
        fn keepalive_is_sent_while_streaming() {
            let mut r = start(vec![], None, None, false);
            r.confirmed.store(true, Ordering::SeqCst);
            r.send(0..1);
            std::thread::sleep(Duration::from_millis(350));
            r.release();
            let (_, log, _) = r.msgs();
            let n = log.lock().unwrap().texts.iter().filter(|t| t.contains("KeepAlive")).count();
            assert!(n >= 3, "{n}");
        }

        #[test]
        fn hello_goes_first_and_close_message_last_with_no_keepalive() {
            let mut r = start_with(Box::new(TestProto("the speech server")), FAST, vec![], None, None, false);
            r.confirmed.store(true, Ordering::SeqCst);
            r.send(0..1);
            std::thread::sleep(Duration::from_millis(350)); // well past FAST.keepalive
            r.release();
            let (_, log, _) = r.msgs();
            let log = log.lock().unwrap();
            assert_eq!(log.texts, ["H", "C"]);
            assert!(!log.audio.is_empty());
            assert_eq!(log.first_is_text, Some(true), "hello before any audio");
        }

        #[test]
        fn ws_waits_for_the_server_close() {
            let timings = SocketTimings { quiet: Duration::from_secs(15), close_max: Duration::from_secs(15), keepalive: Duration::from_secs(8), token_wait: Duration::from_secs(1) };
            let log = Arc::new(Mutex::new(Log::default()));
            let (frames_tx, frames) = mpsc::channel();
            let (tx, rx) = mpsc::channel();
            let (confirmed, cancel) = (Arc::new(AtomicBool::new(true)), Arc::new(AtomicBool::new(false)));
            let l = log.clone();
            let open: Opener = Box::new(move |_, _| Ok(Box::new(LateSocket { log: l, closed_sent_at: None, state: 0 }) as Box<dyn SttSocket>));
            let worker = std::thread::spawn(move || socket_worker(Box::new(TestProto("the speech server")), open, frames, confirmed, cancel, tx, timings));
            frames_tx.send(frame(0)).unwrap();
            let t = Instant::now();
            drop(frames_tx);
            worker.join().unwrap();
            let msgs: Vec<_> = rx.try_iter().collect();
            assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
            assert_eq!(pieces(&msgs), ["late"]);
            assert_eq!(msgs.last(), Some(&WorkerMsg::Done(Ok(1))));
        }

        /// Answers "late" 300 ms after the close message, then reports the close.
        struct LateSocket {
            log: Arc<Mutex<Log>>,
            closed_sent_at: Option<Instant>,
            state: u8,
        }

        impl SttSocket for LateSocket {
            fn send_text(&mut self, s: &str) -> Result<(), String> {
                if s == "C" {
                    self.closed_sent_at = Some(Instant::now());
                }
                self.log.lock().unwrap().texts.push(s.to_string());
                Ok(())
            }
            fn send_audio(&mut self, _: &[u8]) -> Result<(), String> {
                Ok(())
            }
            fn recv(&mut self) -> Result<Recv, String> {
                std::thread::sleep(Duration::from_millis(5));
                match self.closed_sent_at {
                    Some(at) if at.elapsed() >= Duration::from_millis(300) => {
                        self.state += 1;
                        Ok(if self.state == 1 { Recv::Text("late".into()) } else { Recv::Closed })
                    }
                    _ => Ok(Recv::Nothing),
                }
            }
            fn close(&mut self) {}
        }

        #[test]
        fn drop_toast_names_the_service() {
            let r = start_with(Box::new(TestProto("the speech server")), FAST, vec![Recv::Text("one".into()), Recv::Closed], None, None, false);
            r.confirmed.store(true, Ordering::SeqCst);
            let Run { frames, rx, worker, .. } = r;
            worker.join().unwrap();
            drop(frames);
            let msgs: Vec<_> = rx.try_iter().collect();
            assert_eq!(msgs.last(), Some(&WorkerMsg::Dropped("The connection to the speech server dropped; the rest wasn't transcribed.".into())), "{msgs:?}");

            let r = start_with(Box::new(TestProto("the speech server")), FAST, vec![Recv::Closed], None, None, false);
            r.confirmed.store(true, Ordering::SeqCst);
            let Run { frames, rx, worker, .. } = r;
            worker.join().unwrap();
            drop(frames);
            let msgs: Vec<_> = rx.try_iter().collect();
            assert_eq!(msgs.last(), Some(&WorkerMsg::Done(Err("The connection to the speech server dropped (the server closed the connection).".into()))), "{msgs:?}");
        }

        #[test]
        fn closing_shows_transcribing() {
            let mut r = start(vec![], None, None, false);
            r.confirmed.store(true, Ordering::SeqCst);
            r.send(0..2);
            r.release();
            let (msgs, _, _) = r.msgs();
            assert!(msgs.contains(&WorkerMsg::Phase(Phase::Transcribing)));
        }
    }

    #[test]
    fn after_a_drop_the_collected_text_is_kept() {
        assert_eq!(ending(&["a".into(), "b".into()], false), Input::TranscriptReady("a b".into()));
        assert_eq!(ending(&[], true), Input::Finished);
        assert_eq!(ending(&[], false), Input::TranscriptReady(String::new()));
    }

    #[test]
    fn menu_masking_applies_to_alt_and_win_only() {
        for key in ["LeftAlt", "RightAlt", "LeftWin", "RightWin"] {
            assert!(masks_menu(&KeyId::parse(key).unwrap()), "{key}");
        }
        for key in ["RightCtrl", "F13", "CapsLock", "vk:0x45"] {
            assert!(!masks_menu(&KeyId::parse(key).unwrap()), "{key}");
        }
    }
}
