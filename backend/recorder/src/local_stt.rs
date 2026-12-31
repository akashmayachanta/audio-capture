//! Speech to text on this PC: tinyasr (`backend/tinyasr`) and its English model
//! are compiled into the exe. Runs in the tray process, for dictation and for
//! the job queue (`speech_api::Jobs`). The model loads on first use (about 1 s)
//! and is freed again after `IDLE`.

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use tinyasr::{lid, Event, Files, Models, Options, Session, Transcription, Word, DEFAULT_BEAM, DEFAULT_CONTEXT_SCORE};

use crate::audio::extract::{self, OUT_RATE};
use crate::config;
use crate::dictation::segmenter::{level_of, MAX_THRESHOLD, SPEECH_LEVEL};
use crate::speech_api::{label, sort_lines, to_markdown_with, took_field, write_md, Line};
use crate::web_api::files::{self, RecordingJson};

/// The model in the exe, named as tinyasr names its files: the languages it holds.
const BUILT_IN: &str = "en-ru-uk";
static BUILT_IN_MODEL: &[u8] = include_bytes!("../../tinyasr/models/en-ru-uk.tzf.gz");
static VAD: &[u8] = include_bytes!("../../tinyasr/models/silero_vad.onnx.gz");
pub const MODEL_EXT: &str = ".tzf.gz";

/// The language setting that has the engine listen for which language is spoken.
pub const AUTO: &str = "auto";
/// What `AUTO` chooses among, as far as their models are on this PC.
pub const AUTO_LANGUAGES: &[&str] = &["en", "hi", "te"];
/// tinyasr's language detector.
static DETECTOR: &[u8] = include_bytes!("../../tinyasr/models/tinylid.bin.gz");
/// A live dictation in `AUTO` picks its language after this much speech (16 kHz samples).
const DETECT_SPEECH: usize = 2 * OUT_RATE as usize;

/// An unused model is freed after this long (it takes about 120 MB).
const IDLE: Duration = Duration::from_secs(10 * 60);
/// A recording is read in pieces of this length.
const READ_SECS: f64 = 300.0;

/// Where models for other languages go (see `speech_models`).
pub fn models_dir() -> PathBuf {
    crate::config::app_dir().join("models")
}

/// Whether the model file `stem` (`fr-de`) holds `language` (`de`, `uz-Cyrl`).
fn holds(stem: &str, language: &str) -> bool {
    let base = language.split(['-', '_']).next().unwrap_or("");
    !base.is_empty() && stem.split('-').any(|code| code.eq_ignore_ascii_case(base))
}

/// The model for `language`: the built-in one, else the file made for the fewest languages.
pub fn pick<'a>(language: &str, stems: &'a [String]) -> Option<&'a str> {
    if holds(BUILT_IN, language) {
        return Some(BUILT_IN);
    }
    stems.iter().filter(|s| holds(s, language)).min_by_key(|s| (s.matches('-').count(), s.as_str())).map(String::as_str)
}

fn auto_candidates(stems: &[String]) -> Vec<&'static str> {
    AUTO_LANGUAGES.iter().copied().filter(|l| pick(l, stems).is_some()).collect()
}

/// Loaded for each use: it takes a moment, and about 30 MB.
fn detector() -> Result<lid::Model, String> {
    let mut d = lid::Model::from_bytes(&gunzip(DETECTOR)?).map_err(|e| format!("Could not load the language detector: {e}"))?;
    d.set_vad(&gunzip(VAD)?).map_err(|e| format!("Could not load the language detector: {e}"))?;
    d.set_threads(threads());
    Ok(d)
}

/// The language of `samples`, of those `AUTO` chooses among; English when there is no speech.
fn detect(detector: &lid::Model, samples: &[f32]) -> String {
    let candidates = auto_candidates(&stems(&models_dir()));
    // `detect` takes the whole clip when it hears no speech in it, and would guess from noise.
    let heard = detector.speech(samples).filter(|s| !s.is_empty()).and_then(|_| detector.detect(samples, &candidates));
    let (language, p) = heard.unwrap_or_else(|| ("en".into(), 0.0));
    tracing::info!("language detected: {language} ({p:.2})");
    language
}

fn gunzip(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(bytes).read_to_end(&mut out).map_err(|e| format!("The speech model is damaged: {e}"))?;
    Ok(out)
}

/// Two cores: live recognition was no faster with 4 on a Core Ultra 7 155U, recordings about a fifth.
fn threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get()).min(2)
}

/// Windows runs a program without a window on its slow, power-saving cores. Recognition has to
/// keep up with the voice: this asks for full speed (measured: 1.3 to 1.9 times faster).
fn ask_for_full_speed() {
    use windows::Win32::System::Threading::{
        GetCurrentProcess, ProcessPowerThrottling, SetProcessInformation, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE,
    };
    let state = PROCESS_POWER_THROTTLING_STATE { Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION, ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED, StateMask: 0 };
    if let Err(e) = unsafe { SetProcessInformation(GetCurrentProcess(), ProcessPowerThrottling, (&raw const state).cast(), std::mem::size_of_val(&state) as u32) } {
        tracing::warn!("could not ask Windows for full speed: {e}");
    }
}

/// The model files in `dir`, without their ending.
pub fn stems(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .map(|d| d.flatten().filter_map(|e| e.file_name().to_str()?.strip_suffix(MODEL_EXT).map(str::to_string)).collect())
        .unwrap_or_default()
}

pub(crate) fn load(language: &str, dir: &Path) -> Result<Models, String> {
    let stems = stems(dir);
    let stem = pick(language, &stems).ok_or_else(|| {
        format!("There is no speech model for the language “{language}” on this PC. Download it in Settings → Transcription, or put its {MODEL_EXT} file from github.com/dkaraush/tinyasr/tree/main/models into {}.", dir.display())
    })?;
    let started = Instant::now();
    let asr = if stem == BUILT_IN {
        gunzip(BUILT_IN_MODEL)?
    } else {
        let path = dir.join(format!("{stem}{MODEL_EXT}"));
        gunzip(&std::fs::read(&path).map_err(|e| format!("Could not read {}: {e}", path.display()))?)?
    };
    let mut models = Models::load(Files { asr: &asr, vad: &gunzip(VAD)? }).map_err(|e| format!("Could not load the speech model: {e}"))?;
    models.set_threads(threads());
    ask_for_full_speed();
    // Fails now, not in the middle of a dictation, when the model lacks this variant.
    Transcription::new(&models, language, 1)?;
    tracing::info!("speech model {stem} loaded for {language} in {} ms", started.elapsed().as_millis());
    Ok(models)
}

/// The words of a piece as text; `join` = written without a space before it.
fn text_of(words: &[Word]) -> String {
    let mut out = String::new();
    for w in words {
        if !w.join && !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&w.text);
    }
    out.trim().to_string()
}

/// A recognition in the language of `speech`, leaning towards its custom words. The engine uses
/// the first 64 of them, and none that its vocabulary already holds as a single piece ("the").
fn start<'m>(models: &'m Models, speech: &config::Transcription, beam: usize) -> Result<Transcription<'m>, String> {
    let mut t = Transcription::new(models, &speech.language, beam)?;
    let words: Vec<&str> = speech.words.iter().map(String::as_str).collect();
    t.set_context_phrases(&words, DEFAULT_CONTEXT_SCORE);
    Ok(t)
}

/// One channel of a recording, from `from` to `until` (s).
#[derive(Clone, Copy)]
struct Part<'a> {
    path: &'a Path,
    ch: usize,
    from: f64,
    until: f64,
}

struct PartRead {
    /// Of the whole recording.
    total_secs: f64,
    /// `level_of` each `LEVEL_SECS` of the part.
    levels: Vec<f32>,
}

const LEVEL_SECS: f64 = 0.1;
const LEVEL_SAMPLES: usize = 1600;
/// This much speech without a word is worth a second look.
const MISSED_SECS: f64 = 1.5;

/// Stretches (s) with speech but no text. `words` = the start and end of each word, in order.
fn missed(levels: &[f32], words: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut sorted = levels.to_vec();
    sorted.sort_by(f32::total_cmp);
    let Some(floor) = sorted.get(sorted.len() / 10) else { return Vec::new() };
    let speech = (floor + 0.2).clamp(SPEECH_LEVEL, MAX_THRESHOLD); // 10 dB above the room
    let end = levels.len() as f64 * LEVEL_SECS;
    let starts = std::iter::once(0.0).chain(words.iter().map(|w| w.1));
    let ends = words.iter().map(|w| w.0).chain([end]);
    starts
        .zip(ends)
        .filter(|(from, until)| {
            let slot = |t: f64| ((t / LEVEL_SECS).round() as usize).min(levels.len());
            let loud = levels[slot(*from).min(slot(*until))..slot(*until)].iter().filter(|l| **l > speech).count();
            loud as f64 * LEVEL_SECS >= MISSED_SECS
        })
        .collect()
}

/// What live recognition reports.
#[derive(Clone, Debug, PartialEq)]
pub enum Heard {
    /// A finished sentence: it never changes again.
    Final(String),
    /// Everything after the last finished sentence, replacing the previous draft. `settled` was
    /// read again with its whole sentence; `fresh` is the newest guess and changes most.
    Draft { settled: String, fresh: String },
}

/// What a live dictation hands to `Engine::listen`.
pub enum Next {
    /// 16 kHz speech.
    Audio(Vec<i16>),
    Nothing,
    End,
    Cancelled,
}

/// The end of a dictation without the "..." the engine puts after speech that stops mid-sentence.
fn without_dots(text: &str) -> &str {
    text.trim_end_matches(['.', '…']).trim_end()
}

fn heard(events: Vec<Event>, last: bool) -> Vec<Heard> {
    let mut out: Vec<Heard> = events
        .into_iter()
        .filter_map(|e| match e {
            Event::Commit(w) => Some(Heard::Final(text_of(&w))).filter(|h| *h != Heard::Final(String::new())),
            Event::Partial { open, tail } => Some(Heard::Draft { settled: text_of(&open), fresh: text_of(&tail) }),
            Event::Replace(_) | Event::Eou { .. } => None, // paragraphs (not loaded), diagnostics
        })
        .collect();
    if last && let Some(Heard::Final(t)) = out.iter_mut().rfind(|h| matches!(h, Heard::Final(_))) && t.ends_with("...") {
        *t = without_dots(t).to_string();
    }
    out
}

fn to_f32(samples: &[i16]) -> Vec<f32> {
    samples.iter().map(|&s| s as f32 / 32768.0).collect()
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Loaded {
    language: String,
    models: Arc<Models>,
    used: Instant,
}

/// The one loaded model, and whose turn it is: recordings wait between
/// sentences while a dictation is being transcribed.
pub struct Engine {
    loaded: Mutex<Option<Loaded>>,
    dictating: Mutex<usize>,
    dictation_done: Condvar,
}

pub static ENGINE: Engine = Engine { loaded: Mutex::new(None), dictating: Mutex::new(0), dictation_done: Condvar::new() };

/// Held while a dictation is transcribed.
struct Dictating<'a>(&'a Engine);

impl Drop for Dictating<'_> {
    fn drop(&mut self) {
        *lock(&self.0.dictating) -= 1;
        self.0.dictation_done.notify_all();
    }
}

impl Engine {
    /// The model for `language`, loading it when needed (a second caller waits for the load).
    fn models(&self, language: &str) -> Result<Arc<Models>, String> {
        let mut slot = lock(&self.loaded);
        if let Some(l) = slot.as_mut().filter(|l| l.language == language) {
            l.used = Instant::now();
            return Ok(Arc::clone(&l.models));
        }
        *slot = None; // free the old one before loading the next
        let models = Arc::new(load(language, &models_dir())?);
        *slot = Some(Loaded { language: language.into(), models: Arc::clone(&models), used: Instant::now() });
        Ok(models)
    }

    /// Loaded and usable without a wait (`AUTO`: whichever language was last).
    pub fn ready(&self, language: &str) -> bool {
        self.loaded.try_lock().is_ok_and(|s| s.as_ref().is_some_and(|l| language == AUTO || l.language == language))
    }

    /// `speech` with its language filled in: `AUTO` becomes the one heard in `samples`.
    fn resolve(&self, speech: &config::Transcription, samples: &[i16]) -> Result<config::Transcription, String> {
        let mut speech = speech.clone();
        if speech.language == AUTO {
            speech.language = detect(&detector()?, &to_f32(samples));
        }
        Ok(speech)
    }

    /// Loads the model in the background, so it is there when the user stops talking.
    /// An error shows up again when it is used.
    pub fn preload(&'static self, language: &str) {
        let language = language.to_string();
        std::thread::spawn(move || {
            if let Err(e) = self.prepare(&language) {
                tracing::warn!("{e}");
            }
        });
    }

    /// Loads the model and waits for it. It is freed after `IDLE` without use.
    pub fn prepare(&'static self, language: &str) -> Result<(), String> {
        static REAPER: std::sync::Once = std::sync::Once::new();
        REAPER.call_once(|| {
            std::thread::spawn(|| loop {
                std::thread::sleep(Duration::from_secs(60));
                ENGINE.free_unused(Instant::now());
            });
        });
        // `AUTO`: the model follows once the language is heard.
        if language == AUTO {
            return Ok(());
        }
        self.models(language).map(drop)
    }

    fn free_unused(&self, now: Instant) {
        let mut slot = lock(&self.loaded);
        // A recording in progress holds another reference.
        if slot.as_ref().is_some_and(|l| Arc::strong_count(&l.models) == 1 && now.saturating_duration_since(l.used) >= IDLE) {
            *slot = None;
            tracing::info!("speech model freed");
        }
    }

    /// 16 kHz mono speech → its text ("" when there is none), ahead of a recording in progress.
    pub fn dictate(&self, speech: &config::Transcription, samples: &[i16]) -> Result<String, String> {
        *lock(&self.dictating) += 1;
        let _turn = Dictating(self);
        let speech = &self.resolve(speech, samples)?;
        let models = self.models(&speech.language)?;
        let mut t = start(&models, speech, DEFAULT_BEAM)?;
        t.push(&to_f32(samples));
        t.finish();
        let pieces: Vec<String> = std::iter::from_fn(|| t.next()).map(|w| text_of(&w)).filter(|s| !s.is_empty()).collect();
        Ok(pieces.join(" "))
    }

    /// A dictation while it is spoken: the open sentence is read again at every pause, so its
    /// words correct themselves until the speaker has finished it. (`low_cpu`: with the engine's
    /// normal pace this PC fell behind real speech with many pauses.) Returns the number of finished
    /// sentences. Recordings wait meanwhile.
    pub fn listen(&self, speech: &config::Transcription, mut next: impl FnMut() -> Next, mut out: impl FnMut(Heard)) -> Result<usize, String> {
        *lock(&self.dictating) += 1;
        let _turn = Dictating(self);
        // `AUTO`: hold the audio back until there is enough speech to tell the language.
        let (mut held, mut ended) = (Vec::new(), false);
        if speech.language == AUTO {
            let detector = detector()?;
            let mut checked = 0;
            while !ended {
                match next() {
                    Next::Audio(samples) => held.extend(samples),
                    Next::Nothing => continue,
                    Next::End => ended = true,
                    Next::Cancelled => return Ok(0),
                }
                if held.len() >= checked + OUT_RATE as usize {
                    checked = held.len();
                    if detector.speech(&to_f32(&held)).is_some_and(|s| s.len() >= DETECT_SPEECH) {
                        break;
                    }
                }
            }
        }
        let speech = &self.resolve(speech, &held)?;
        let mut held = Some(held).filter(|h| !h.is_empty());
        let mut next = move || match held.take() {
            Some(samples) => Next::Audio(samples),
            None if ended => Next::End,
            None => next(),
        };
        let models = self.models(&speech.language)?;
        let mut s = Session::new(&models, &speech.language, Options { low_cpu: true, ..Options::default() })?;
        let words: Vec<&str> = speech.words.iter().map(String::as_str).collect();
        s.set_context_phrases(&words, DEFAULT_CONTEXT_SCORE);
        let mut sentences = 0;
        loop {
            let (events, last) = match next() {
                Next::Audio(samples) => (s.push(&to_f32(&samples)), false),
                Next::Nothing => continue,
                Next::End => (s.finish(), true),
                Next::Cancelled => return Ok(sentences),
            };
            for h in heard(events, last) {
                sentences += usize::from(matches!(h, Heard::Final(_)));
                out(h);
            }
            if last {
                return Ok(sentences);
            }
        }
    }

    fn wait_for_dictation(&self) {
        let mut n = lock(&self.dictating);
        while *n > 0 {
            n = self.dictation_done.wait(n).unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Transcribes one part of a recording; `out` gets each sentence, where the part starts, and
    /// how far into it the engine is (s). Lets a dictation go first between sentences.
    fn read(&self, models: &Models, speech: &config::Transcription, beam: usize, part: &Part, cancel: &AtomicBool, out: &mut dyn FnMut(&[Word], f64, f64)) -> Result<PartRead, String> {
        let mut t = start(models, speech, beam)?;
        let mut read = PartRead { total_secs: 0.0, levels: Vec::new() };
        let mut at = part.from;
        let mut more = true;
        while more {
            let file = File::open(part.path).map_err(|e| format!("could not open the recording: {e}"))?;
            let piece = extract::extract(BufReader::new(file), part.ch, at, READ_SECS.min(part.until - at)).map_err(|e| format!("{e:#}"))?;
            read.total_secs = piece.total_secs;
            let samples = to_f32(&piece.samples);
            read.levels.extend(samples.chunks(LEVEL_SAMPLES).map(level_of));
            t.push(&samples);
            at += READ_SECS;
            more = !samples.is_empty() && at < piece.total_secs.min(part.until);
            if !more {
                t.finish();
            }
            loop {
                if cancel.load(Ordering::Relaxed) {
                    return Err("cancelled".into());
                }
                self.wait_for_dictation();
                // `None` = needs more audio, or the end.
                let Some(words) = t.next() else { break };
                out(&words, part.from, t.position() as f64);
            }
        }
        Ok(read)
    }

    /// Transcribes one recording and writes its `.md`: one line per sentence.
    pub fn run(&'static self, root: &Path, rec_id: &str, speech: &config::Transcription, cancel: &AtomicBool, update: &dyn Fn(&str, Option<f64>)) -> Result<(), String> {
        let t0 = Instant::now();
        let (path, rec) = files::find_recording(root, rec_id).ok_or("The recording is gone.")?;
        update("Loading the speech model", None);
        self.prepare(&speech.language)?;
        let speakers = if rec.speakers.is_empty() { vec!["me", "others"] } else { rec.speakers.clone() };
        let mut total = rec.duration_secs.unwrap_or(0.0);
        let mut lines: Vec<Line> = Vec::new();
        for (ch, &speaker) in speakers.iter().enumerate() {
            let who = label(speaker);
            let phase = format!("{who}: transcribing");
            update(&phase, None);
            let part = Part { path: &path, ch, from: 0.0, until: f64::INFINITY };
            // Each side can speak its own language.
            let mut speech = speech.clone();
            if speech.language == AUTO {
                speech.language = self.language_of(&part, cancel)?;
            }
            let speech = &speech;
            let models = self.models(&speech.language)?;
            let mut heard: Vec<(f64, f64)> = Vec::new();
            let mut add = |words: &[Word], from: f64, position: f64| {
                let text = text_of(words);
                if let Some(first) = words.first().filter(|_| !text.is_empty()) {
                    lines.push((from + first.start as f64, who.to_string(), text));
                }
                heard.extend(words.iter().map(|w| (from + w.start as f64, from + w.end as f64)));
                let done = ((from + position) / total.max(1.0)).min(1.0);
                update(&phase, Some(((ch as f64 + done) / speakers.len() as f64).min(0.99)));
            };
            let read = self.read(&models, speech, DEFAULT_BEAM, &part, cancel, &mut add)?;
            // The beam search sometimes writes nothing for a stretch of plain speech; greedy decoding does.
            for (from, until) in missed(&read.levels, &heard) {
                tracing::info!("{who}: speech without text at {from:.1}-{until:.1} s, reading it again");
                let mut add = |words: &[Word], from: f64, _| {
                    let text = text_of(words);
                    if let Some(first) = words.first().filter(|_| !text.is_empty()) {
                        lines.push((from + first.start as f64, who.to_string(), text));
                    }
                };
                self.read(&models, speech, 1, &Part { from, until, ..part }, cancel, &mut add)?;
            }
            total = read.total_secs.max(total);
        }
        update("Saving", Some(0.99));
        sort_lines(&mut lines);
        write_md(&path, transcript(&rec, total, t0.elapsed(), &lines))?;
        // The idle time starts now, not when the job did.
        if let Some(l) = lock(&self.loaded).as_mut() {
            l.used = Instant::now();
        }
        Ok(())
    }

    /// The language of one channel, heard in the first piece of it that has enough speech.
    fn language_of(&self, part: &Part, cancel: &AtomicBool) -> Result<String, String> {
        let detector = detector()?;
        let mut at = part.from;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err("cancelled".into());
            }
            self.wait_for_dictation();
            let file = File::open(part.path).map_err(|e| format!("could not open the recording: {e}"))?;
            let piece = extract::extract(BufReader::new(file), part.ch, at, READ_SECS).map_err(|e| format!("{e:#}"))?;
            let samples = to_f32(&piece.samples);
            at += READ_SECS;
            let enough = detector.speech(&samples).is_some_and(|s| s.len() >= DETECT_SPEECH);
            if enough || samples.is_empty() || at >= piece.total_secs {
                return Ok(detect(&detector, &samples));
            }
        }
    }
}

fn transcript(rec: &RecordingJson, total_secs: f64, took: Duration, lines: &[Line]) -> String {
    to_markdown_with(rec, total_secs, "TinyASR on this PC", &[took_field(took)], lines)
}

/// A mono Ogg Opus dictation clip → 16 kHz.
pub fn clip_16k(opus: &[u8]) -> Result<Vec<i16>, String> {
    extract::extract(std::io::Cursor::new(opus), 0, 0.0, f64::from(OUT_RATE)).map(|p| p.samples).map_err(|e| format!("Could not read the dictation: {e:#}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stems(s: &[&str]) -> Vec<String> {
        s.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_language_picks_the_model() {
        let files = stems(&["gu-bn-pa", "bn", "fr-de", "en-fa", "uz"]);
        for (language, want) in [
            ("en", Some("en-ru-uk")),
            ("EN", Some("en-ru-uk")),
            ("uk", Some("en-ru-uk")),
            ("de", Some("fr-de")),
            ("bn", Some("bn")), // its own model rather than a shared one
            ("uz-Cyrl", Some("uz")),
            ("te", None),
            ("auto", None),
            ("", None),
        ] {
            assert_eq!(pick(language, &files), want, "{language}");
        }
    }

    #[test]
    fn auto_chooses_among_english_and_the_downloaded_hindi_and_telugu() {
        assert_eq!(auto_candidates(&stems(&[])), ["en"]);
        assert_eq!(auto_candidates(&stems(&["ta-te-kn-ml", "fr-de"])), ["en", "te"]);
        assert_eq!(auto_candidates(&stems(&["ta-te-kn-ml", "hi-mr-ur"])), ["en", "hi", "te"]);
    }

    #[test]
    fn auto_without_speech_is_english_and_a_set_language_stays() {
        static E: Engine = Engine { loaded: Mutex::new(None), dictating: Mutex::new(0), dictation_done: Condvar::new() };
        let auto = config::Transcription { language: "auto".into(), ..Default::default() };
        let silence = vec![0; 32_000];
        assert_eq!(E.resolve(&auto, &silence).unwrap().language, "en");
        let set = config::Transcription { language: "te".into(), ..Default::default() };
        assert_eq!(E.resolve(&set, &silence).unwrap().language, "te");
        assert_eq!(E.dictate(&auto, &silence).unwrap(), "");
        let mut feed = vec![Next::End, Next::Nothing, Next::Audio(silence)];
        assert_eq!(E.listen(&auto, || feed.pop().unwrap(), |h| assert!(!matches!(h, Heard::Final(_)))), Ok(0));
        assert_eq!(E.listen(&auto, || Next::Cancelled, |_| panic!("nothing was heard")), Ok(0));
    }

    #[test]
    fn a_language_without_a_model_says_where_to_put_one() {
        let dir = tempfile::tempdir().unwrap();
        let e = load("te", dir.path()).err().unwrap();
        assert!(e.contains("“te”") && e.contains(&dir.path().display().to_string()), "{e}");
    }

    #[test]
    fn words_are_joined_as_the_language_writes_them() {
        let w = |text: &str, join| Word { text: text.into(), start: 0.0, end: 0.0, join };
        assert_eq!(text_of(&[w("Hello,", false), w("world.", false)]), "Hello, world.");
        assert_eq!(text_of(&[w("你", false), w("好", true)]), "你好");
        assert_eq!(text_of(&[]), "");
    }

    #[test]
    fn the_built_in_model_loads_hears_nothing_in_silence_and_is_freed_when_idle() {
        static E: Engine = Engine { loaded: Mutex::new(None), dictating: Mutex::new(0), dictation_done: Condvar::new() };
        assert!(!E.ready("en"));
        assert_eq!(E.dictate(&config::Transcription::default(), &vec![0; 32_000]).unwrap(), "");
        assert_eq!(E.dictate(&config::Transcription::default(), &[]).unwrap(), "");
        assert_eq!(*lock(&E.dictating), 0);
        assert!(E.ready("en") && !E.ready("ru"));
        E.free_unused(Instant::now());
        assert!(E.ready("en"), "just used");
        let in_use = E.models("en").unwrap();
        E.free_unused(Instant::now() + IDLE * 2);
        assert!(E.ready("en"), "a job still uses it");
        drop(in_use);
        E.free_unused(Instant::now() + IDLE * 2);
        assert!(!E.ready("en"));
    }

    #[test]
    fn a_recording_waits_while_a_dictation_runs() {
        static E: Engine = Engine { loaded: Mutex::new(None), dictating: Mutex::new(1), dictation_done: Condvar::new() };
        let turn = Dictating(&E);
        let waiting = std::thread::spawn(|| E.wait_for_dictation());
        std::thread::sleep(Duration::from_millis(30));
        assert!(!waiting.is_finished());
        drop(turn);
        waiting.join().unwrap();
    }

    #[test]
    fn a_silent_recording_gets_a_transcript_without_lines() {
        let dir = tempfile::tempdir().unwrap();
        let mut w = crate::encode::opus_ogg::OggOpusWriter::new(Vec::new(), 2, 24_000, &[]).unwrap();
        for _ in 0..100 {
            w.write_frame(&[0.0; 1920]).unwrap();
        }
        std::fs::write(dir.path().join("a.opus"), w.finish().unwrap()).unwrap();
        ENGINE.run(dir.path(), "a.opus", &config::Transcription::default(), &AtomicBool::new(false), &|_, _| {}).unwrap();
        let md = std::fs::read_to_string(dir.path().join("a.md")).unwrap();
        assert!(md.contains("- **Transcribed with:** TinyASR on this PC\n"), "{md}");
        assert!(md.contains("_No speech detected._"), "{md}");
        let cancelled = ENGINE.run(dir.path(), "a.opus", &config::Transcription::default(), &AtomicBool::new(true), &|_, _| {});
        assert_eq!(cancelled, Err("cancelled".into()));
    }

    #[test]
    fn speech_without_text_is_found() {
        // 0-1 s quiet, 1-5 s speech, 5-6 s quiet, 6-10 s speech, 10-12 s quiet.
        let levels: Vec<f32> = [(10, 0.05), (40, 0.5), (10, 0.05), (40, 0.5), (20, 0.05)].iter().flat_map(|(n, l)| vec![*l; *n]).collect();
        let early = [(1.0, 2.8), (2.9, 5.0)];
        assert_eq!(missed(&levels, &early), [(5.0, 12.0)]);
        assert_eq!(missed(&levels, &[early[0], early[1], (6.0, 9.0)]), [], "a second of speech after the last word is normal");
        assert_eq!(missed(&levels, &[(6.0, 10.0)]), [(0.0, 6.0)]);
        assert_eq!(missed(&levels, &[]), [(0.0, 12.0)]);
        assert_eq!(missed(&vec![0.4; 100], &[]), [], "a steady hum is not speech");
        assert_eq!(missed(&[], &[]), []);
    }

    #[test]
    fn live_events_become_final_sentences_and_drafts() {
        let w = |t: &str| Word { text: t.into(), start: 0.0, end: 0.0, join: false };
        let events = || vec![
            Event::Commit(vec![w("It"), w("works.")]),
            Event::Eou { at: 1.0, p: 0.9 },
            Event::Partial { open: vec![w("So"), w("we")], tail: vec![w("walk")] },
            Event::Commit(vec![w("The"), w("red...")]),
            Event::Commit(vec![]),
        ];
        let finals = |last| heard(events(), last).into_iter().filter_map(|h| match h { Heard::Final(t) => Some(t), _ => None }).collect::<Vec<_>>();
        assert_eq!(finals(false), ["It works.", "The red..."]);
        assert_eq!(finals(true), ["It works.", "The red"], "a dictation that stops mid-sentence gets no dots");
        assert_eq!(heard(vec![Event::Commit(vec![w("Done.")])], true), [Heard::Final("Done.".into())]);
        assert!(heard(events(), false).contains(&Heard::Draft { settled: "So we".into(), fresh: "walk".into() }));
    }

    #[test]
    fn listening_to_silence_finds_nothing_and_a_cancel_stops_it() {
        static E: Engine = Engine { loaded: Mutex::new(None), dictating: Mutex::new(0), dictation_done: Condvar::new() };
        let speech = config::Transcription::default();
        let mut feed = vec![Next::End, Next::Audio(vec![0; 16_000]), Next::Nothing, Next::Audio(vec![0; 700])];
        assert_eq!(E.listen(&speech, || feed.pop().unwrap(), |h| assert!(!matches!(h, Heard::Final(_)))), Ok(0));
        assert_eq!(E.listen(&speech, || Next::Cancelled, |_| panic!("nothing was heard")), Ok(0));
        assert_eq!(*lock(&E.dictating), 0);
    }

    #[test]
    fn custom_words_do_not_make_silence_speak() {
        static E: Engine = Engine { loaded: Mutex::new(None), dictating: Mutex::new(0), dictation_done: Condvar::new() };
        let speech = config::Transcription { words: vec!["Kubernetes".into(), "the".into(), "x".repeat(500)], ..Default::default() };
        assert_eq!(E.dictate(&speech, &vec![0; 32_000]).unwrap(), "");
    }

    /// Prints a 16 kHz mono 16-bit WAV as text, without and with `AUDCAP_TEST_WORDS` (comma-separated).
    #[test]
    #[ignore = "needs AUDCAP_TEST_WAV16 and AUDCAP_TEST_WORDS"]
    fn custom_words_change_what_is_heard() {
        let wav = std::fs::read(std::env::var("AUDCAP_TEST_WAV16").expect("AUDCAP_TEST_WAV16")).unwrap();
        let data = wav.windows(4).position(|w| w == b"data").expect("a data chunk") + 8;
        let samples: Vec<i16> = wav[data..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
        let words = std::env::var("AUDCAP_TEST_WORDS").expect("AUDCAP_TEST_WORDS").split(',').map(str::to_string).collect();
        ENGINE.prepare("en").unwrap();
        for speech in [config::Transcription::default(), config::Transcription { words, ..Default::default() }] {
            let t = Instant::now();
            let text = ENGINE.dictate(&speech, &samples).unwrap();
            println!("{} words [{:.2} s]: {text}", speech.words.len(), t.elapsed().as_secs_f32());
        }
    }

    /// Prints the transcript of `AUDCAP_TEST_OPUS` (copied to a scratch folder) and how long it took.
    #[test]
    #[ignore = "needs AUDCAP_TEST_OPUS, a recording with speech"]
    fn transcribe_a_real_recording() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::copy(std::env::var("AUDCAP_TEST_OPUS").expect("AUDCAP_TEST_OPUS"), dir.path().join("a.opus")).unwrap();
        for _ in 0..2 {
            let t = Instant::now();
            ENGINE.run(dir.path(), "a.opus", &config::Transcription::default(), &AtomicBool::new(false), &|_, _| {}).unwrap();
            println!("took {:.2} s", t.elapsed().as_secs_f32());
        }
        let md = std::fs::read_to_string(dir.path().join("a.md")).unwrap();
        println!("{md}");
        assert!(!md.contains("_No speech detected._"));
    }
}
