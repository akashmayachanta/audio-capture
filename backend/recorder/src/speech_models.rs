//! Speech models for more languages: which ones Settings offers, and downloading them from
//! tinyasr's Hugging Face page (one fixed version, checked by its SHA-256) into
//! `local_stt::models_dir`. Runs in the window process; the tray loads the file when it is needed.

use std::io::{Read, Write};
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::local_stt::{models_dir, pick, stems, AUTO, AUTO_LANGUAGES, MODEL_EXT};

const SOURCE: &str = "https://huggingface.co/TelegramMessenger/TinyASR/resolve/0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239/models";
/// The longest a download may take.
const TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// A model file: `stem` names the languages it holds.
struct Pack {
    stem: &'static str,
    size: u64,
    sha256: &'static str,
}

const PACKS: &[Pack] = &[
    Pack { stem: "hi-mr-ur", size: 31_845_582, sha256: "e3e961db0dfb0fc7508b70015280a1e7aae97d5a458840ca08b7d475e59a94ed" },
    Pack { stem: "ta-te-kn-ml", size: 38_749_394, sha256: "650a602c38c3472f0edc7aed79419fa059dc1b8887dc2e49e2333503add04853" },
    Pack { stem: "bn", size: 35_834_382, sha256: "acf676cdf33b97072f83224a5af7af105f1a4d86d7e448b6a4afc5d387cba791" },
    Pack { stem: "gu-bn-pa-si-or-as", size: 38_290_793, sha256: "5199fb8981ed019731d7baa1b078043607814b9c10ee76f0ef741a4583d9c83d" },
    Pack { stem: "en-es-it-pt", size: 32_201_841, sha256: "7f2dcfcf16abd076769291aff538afa48ae08697c1ec69b90c7b9896f28b2e20" },
    Pack { stem: "fr-de", size: 32_274_593, sha256: "bad824503ae2250abab9004e36e863746e540209e01200a2294314e185a6b226" },
    Pack { stem: "ar", size: 31_288_180, sha256: "ab77dcb6a17fd2b4b0d0ecf1534f6b1147ab28dbabcd6e5a4c4340bdd5eeb4e3" },
    Pack { stem: "zh", size: 37_248_428, sha256: "533cd1ccf30fc6f4e0308dfa81f80f0323bacc51a927c1850a24e7a8e176bb59" },
    Pack { stem: "ja", size: 38_764_152, sha256: "a45ae9ceefd835f445129186d305162ee40a2c7603b2c8bd762e4a51cbb303d7" },
    Pack { stem: "ko", size: 37_771_646, sha256: "90628502ceb88b0d06f7d47a0d01f2a2c5be7ff5df940050c8a58837396a24f0" },
    Pack { stem: "id-ms", size: 31_307_736, sha256: "5f4dc3a9a59b4ffbac3dfcef3cbd487c1859cb3967f38c1400e7a85230ae7eac" },
    Pack { stem: "tr-az", size: 31_313_496, sha256: "8c24de3262e4615cb0734a32be7ebf9e48eaddf60d9a9bfd4f95d16bb0691a78" },
    Pack { stem: "vi", size: 36_794_068, sha256: "57435cb0ccc03aabd571b15fe550dcb5474f7abc75d4e7f541aaa7d5cf6d25fe" },
];

/// What Settings → Transcription → Language offers. English, Russian and Ukrainian are in the exe.
const LANGUAGES: &[(&str, &str)] = &[
    (AUTO, "Auto (English, Hindi, Telugu)"),
    ("en", "English"),
    ("hi", "Hindi"),
    ("te", "Telugu"),
    ("ta", "Tamil"),
    ("kn", "Kannada"),
    ("ml", "Malayalam"),
    ("mr", "Marathi"),
    ("bn", "Bengali"),
    ("gu", "Gujarati"),
    ("pa", "Punjabi"),
    ("ur", "Urdu"),
    ("or", "Odia"),
    ("as", "Assamese"),
    ("ar", "Arabic"),
    ("zh", "Chinese"),
    ("fr", "French"),
    ("de", "German"),
    ("id", "Indonesian"),
    ("it", "Italian"),
    ("ja", "Japanese"),
    ("ko", "Korean"),
    ("ms", "Malay"),
    ("pt", "Portuguese"),
    ("ru", "Russian"),
    ("es", "Spanish"),
    ("tr", "Turkish"),
    ("uk", "Ukrainian"),
    ("vi", "Vietnamese"),
];

#[derive(Debug, PartialEq, Serialize)]
pub struct Language {
    pub code: &'static str,
    pub label: &'static str,
    /// Its model is on this PC.
    pub installed: bool,
    /// What there is to download, in MB.
    pub mb: u64,
}

/// The one download, running or finished.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Download {
    pub language: String,
    pub running: bool,
    /// 0..1
    pub progress: f64,
    pub error: String,
}

static DOWNLOAD: Mutex<Option<Download>> = Mutex::new(None);

fn download_state() -> MutexGuard<'static, Option<Download>> {
    DOWNLOAD.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn current() -> Option<Download> {
    download_state().clone()
}

fn pack_for(language: &str) -> Option<&'static Pack> {
    let all: Vec<String> = PACKS.iter().map(|p| p.stem.to_string()).collect();
    let stem = pick(language, &all)?;
    PACKS.iter().find(|p| p.stem == stem)
}

/// What there is to download for `language` when the model files `have` are on this PC.
fn packs_for(language: &str, have: &[String]) -> Vec<&'static Pack> {
    let wanted = if language == AUTO { AUTO_LANGUAGES.to_vec() } else { vec![language] };
    wanted.into_iter().filter(|l| pick(l, have).is_none()).filter_map(pack_for).collect()
}

pub fn languages(dir: &Path) -> Vec<Language> {
    let have = stems(dir);
    LANGUAGES
        .iter()
        .map(|&(code, label)| {
            let missing = packs_for(code, &have);
            let installed = if code == AUTO { missing.is_empty() } else { pick(code, &have).is_some() };
            Language { code, label, installed, mb: missing.iter().map(|p| p.size).sum::<u64>().div_ceil(1_000_000) }
        })
        .collect()
}

/// Starts downloading what `language` needs; `current` tells how it goes.
pub fn start(language: &str) -> Result<(), String> {
    let packs = packs_for(language, &stems(&models_dir()));
    if packs.is_empty() {
        return Err(format!("There is no download for the language “{language}”."));
    }
    let mut state = download_state();
    if state.as_ref().is_some_and(|d| d.running) {
        return Err("A download is already running.".into());
    }
    *state = Some(Download { language: language.into(), running: true, ..Default::default() });
    drop(state);
    std::thread::spawn(move || {
        let total: u64 = packs.iter().map(|p| p.size).sum();
        let mut before = 0;
        let result = packs.iter().try_for_each(|&pack| {
            let progress = |done: u64| {
                if let Some(d) = download_state().as_mut() {
                    d.progress = (before + done) as f64 / total as f64;
                }
            };
            let result = fetch(&format!("{SOURCE}/{}{MODEL_EXT}", pack.stem), pack, &models_dir(), progress);
            if let Err(e) = &result {
                tracing::warn!("speech model {}: {e}", pack.stem);
            }
            before += pack.size;
            result
        });
        if let Some(d) = download_state().as_mut() {
            d.running = false;
            d.error = result.err().unwrap_or_default();
        }
    });
    Ok(())
}

fn fetch(url: &str, pack: &Pack, dir: &Path, progress: impl Fn(u64)) -> Result<(), String> {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(TIMEOUT)).build().into();
    let mut answer = agent.get(url).call().map_err(|e| format!("Could not download the language: {e}"))?;
    save(answer.body_mut().as_reader(), pack, dir, progress)
}

/// Writes the model next to its final name and moves it there only when it is complete and right.
fn save(mut body: impl Read, pack: &Pack, dir: &Path, progress: impl Fn(u64)) -> Result<(), String> {
    let disk = |e: std::io::Error| format!("Could not save the language in {}: {e}", dir.display());
    std::fs::create_dir_all(dir).map_err(disk)?;
    let mut part = part_in(dir, pack.stem).map_err(disk)?;
    let mut hash = Sha256::new();
    let mut buf = vec![0; 256 * 1024];
    let mut done = 0;
    loop {
        let n = body.read(&mut buf).map_err(|e| format!("The download stopped: {e}. Try again."))?;
        if n == 0 {
            break;
        }
        done += n as u64;
        if done > pack.size {
            break; // not our file
        }
        hash.update(&buf[..n]);
        part.file.write_all(&buf[..n]).map_err(disk)?;
        progress(done);
    }
    let sum: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if done != pack.size || sum != pack.sha256 {
        return Err("The downloaded file is incomplete or changed. Try again.".into());
    }
    part.file.sync_all().map_err(disk)?;
    std::fs::rename(&part.path, dir.join(format!("{}{MODEL_EXT}", pack.stem))).map_err(disk)
}

/// A file being downloaded; removed again unless it was moved to its final name.
struct Part {
    path: std::path::PathBuf,
    file: std::fs::File,
}

fn part_in(dir: &Path, stem: &str) -> std::io::Result<Part> {
    let path = dir.join(format!("{stem}.part"));
    Ok(Part { file: std::fs::File::create(&path)?, path })
}

impl Drop for Part {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_language_is_built_in_or_has_a_download() {
        let dir = tempfile::tempdir().unwrap();
        for l in languages(dir.path()).into_iter().filter(|l| l.code != AUTO) {
            assert_eq!(l.installed, ["en", "ru", "uk"].contains(&l.code), "{l:?}");
            assert_eq!(l.mb > 0, !l.installed, "{l:?}");
        }
        assert_eq!(pack_for("te").unwrap().stem, "ta-te-kn-ml");
        assert!(start("xx").is_err() && current().is_none());
    }

    #[test]
    fn auto_downloads_what_it_still_misses() {
        let stems = |p: Vec<&Pack>| p.iter().map(|p| p.stem).collect::<Vec<_>>();
        assert_eq!(stems(packs_for("auto", &[])), ["hi-mr-ur", "ta-te-kn-ml"]);
        assert_eq!(stems(packs_for("auto", &["hi-mr-ur".to_string()])), ["ta-te-kn-ml"]);
        assert_eq!(stems(packs_for("te", &[])), ["ta-te-kn-ml"]);
        assert!(packs_for("en", &[]).is_empty() && packs_for("xx", &[]).is_empty());
        let dir = tempfile::tempdir().unwrap();
        let auto = &languages(dir.path())[0];
        assert_eq!((auto.code, auto.installed, auto.mb), ("auto", false, 71));
        for stem in ["hi-mr-ur", "ta-te-kn-ml"] {
            std::fs::write(dir.path().join(format!("{stem}.tzf.gz")), b"x").unwrap();
        }
        assert!(languages(dir.path())[0].installed);
    }

    #[test]
    fn a_downloaded_file_serves_all_its_languages() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("hi-mr-ur.tzf.gz"), b"x").unwrap();
        let on: Vec<_> = languages(dir.path()).into_iter().filter(|l| l.installed).map(|l| l.code).collect();
        assert_eq!(on, ["en", "hi", "mr", "ur", "ru", "uk"]);
    }

    #[test]
    fn only_the_right_file_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        // sha256("hello")
        let pack = Pack { stem: "hi-mr-ur", size: 5, sha256: "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824" };
        for bad in ["hell", "jello", "hello!"] {
            assert!(save(bad.as_bytes(), &pack, dir.path(), |_| {}).is_err());
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0, "nothing is left behind");
        }
        save("hello".as_bytes(), &pack, dir.path(), |n| assert_eq!(n, 5)).unwrap();
        assert_eq!(std::fs::read(dir.path().join("hi-mr-ur.tzf.gz")).unwrap(), b"hello");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    /// Downloads Telugu for real into `AUDCAP_TEST_MODELS`.
    #[test]
    #[ignore = "downloads 39 MB into AUDCAP_TEST_MODELS"]
    fn a_real_download() {
        let dir = std::path::PathBuf::from(std::env::var("AUDCAP_TEST_MODELS").expect("AUDCAP_TEST_MODELS"));
        let pack = pack_for("te").unwrap();
        let t = std::time::Instant::now();
        fetch(&format!("{SOURCE}/{}{MODEL_EXT}", pack.stem), pack, &dir, |_| {}).unwrap();
        println!("{} MB in {:.1} s", pack.size / 1_000_000, t.elapsed().as_secs_f32());
        crate::local_stt::load("te", &dir).unwrap();
    }
}
