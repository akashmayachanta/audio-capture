//! The prompts a summary can be made with. Each is a file,
//! `<output_dir>/summary-prompts/<id>.md`: `# <name>`, then what the summary should
//! contain. The default ones (`assets/summary-prompts/`) are written there once, so they
//! can be edited or deleted. `base.md` (how to read a transcript, what to check), in the
//! same folder, goes before each of them.

use std::path::{Path, PathBuf};

use serde::Serialize;

/// The prompt used when none is named.
pub const DEFAULT: &str = "minutes";
const DIR: &str = "summary-prompts";
const BASE: &str = include_str!("../assets/summary-prompts/base.md");
/// Present once the default prompts were written: a deleted one stays deleted.
const SEEDED: &str = ".seeded";
/// The shared rules' file name: not a prompt.
const BASE_ID: &str = "base";
const MAX_NAME: usize = 60;

struct Builtin {
    id: &'static str,
    name: &'static str,
    about: &'static str,
    text: &'static str,
}

macro_rules! builtin {
    ($id:literal, $name:literal, $about:literal) => {
        Builtin { id: $id, name: $name, about: $about, text: include_str!(concat!("../assets/summary-prompts/", $id, ".md")) }
    };
}

const BUILTINS: &[Builtin] = &[
    builtin!("minutes", "Meeting minutes", "A neutral record for the file: what was discussed, decided and left open."),
    builtin!("minutes-short", "Meeting Notes - Short", "Under 350 words: what was agreed, the main points and the actions."),
    builtin!("client", "Client requirements", "What the client asked for, what was promised and what is still unclear."),
    builtin!("interview", "Interview notes", "Questions and answers from an interview, with evidence and no verdict."),
];

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Prompt {
    pub id: String,
    pub name: String,
    /// One line on what it makes; empty for the user's own.
    pub about: String,
    pub text: String,
    pub builtin: bool,
    /// A default one the user changed: it can be reset.
    pub edited: bool,
}

fn clean(s: &str) -> String {
    s.replace("\r\n", "\n").trim_start_matches('\u{feff}').trim().to_string()
}

/// Ids are file names, and part of a summary's file name.
fn valid_id(id: &str) -> bool {
    id != BASE_ID && (1..=80).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

pub fn folder(output_dir: &Path) -> PathBuf {
    output_dir.join(DIR)
}

fn file(output_dir: &Path, id: &str) -> PathBuf {
    folder(output_dir).join(format!("{id}.md"))
}

fn write(output_dir: &Path, id: &str, name: &str, text: &str) -> std::io::Result<()> {
    let dest = file(output_dir, id);
    let tmp = dest.with_extension("md.tmp");
    std::fs::create_dir_all(folder(output_dir))
        .and_then(|()| std::fs::write(&tmp, format!("# {name}\n\n{text}\n")))
        .and_then(|()| std::fs::rename(&tmp, &dest))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
}

/// Writes the default prompts, the first time only, and the shared rules whenever they are
/// missing; a file already there is left alone.
pub fn seed(output_dir: &Path) {
    let rules = file(output_dir, BASE_ID);
    if !rules.exists() {
        let written = std::fs::create_dir_all(folder(output_dir)).and_then(|()| std::fs::write(&rules, format!("{}\n", clean(BASE))));
        if let Err(e) = written {
            tracing::warn!("could not write the shared rules: {e}");
        }
    }
    let marker = folder(output_dir).join(SEEDED);
    if marker.exists() {
        return;
    }
    let written = BUILTINS
        .iter()
        .filter(|b| !file(output_dir, b.id).exists())
        .try_for_each(|b| write(output_dir, b.id, b.name, &clean(b.text)))
        .and_then(|()| std::fs::create_dir_all(folder(output_dir)))
        .and_then(|()| std::fs::write(&marker, ""));
    if let Err(e) = written {
        tracing::warn!("could not write the default prompts: {e}");
    }
}

/// The file's name (its `# ` line, if it has one) and text; `None` = no file, or an empty one.
fn read(path: &Path) -> Result<Option<(Option<String>, String)>, String> {
    let all = match std::fs::read_to_string(path) {
        Ok(all) => clean(&all),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("Could not read the prompt {}: {e}", path.display())),
    };
    let (name, text) = match all.strip_prefix("# ") {
        Some(rest) => {
            let (name, text) = rest.split_once('\n').unwrap_or((rest, ""));
            (Some(name.trim().to_string()), text.trim().to_string())
        }
        None => (None, all),
    };
    Ok((!text.is_empty()).then_some((name, text)))
}

fn get(output_dir: &Path, id: &str) -> Result<Option<Prompt>, String> {
    if !valid_id(id) {
        return Ok(None);
    }
    let Some((name, text)) = read(&file(output_dir, id))? else { return Ok(None) };
    let builtin = BUILTINS.iter().find(|b| b.id == id);
    let name = name.unwrap_or_else(|| builtin.map_or(id, |b| b.name).into());
    let edited = builtin.is_some_and(|b| name != b.name || text != clean(b.text));
    Ok(Some(Prompt { id: id.into(), name, about: builtin.map_or("", |b| b.about).into(), text, builtin: builtin.is_some(), edited }))
}

/// The default prompts, then the user's own by name. A file that can't be read is left out.
pub fn list(output_dir: &Path) -> Vec<Prompt> {
    seed(output_dir);
    let load = |id: &str| {
        get(output_dir, id).unwrap_or_else(|e| {
            tracing::warn!("{e}");
            None
        })
    };
    let mut own: Vec<Prompt> = std::fs::read_dir(folder(output_dir))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_suffix(".md").map(str::to_string))
        .filter(|id| id != BASE_ID && BUILTINS.iter().all(|b| b.id != id))
        .filter_map(|id| load(&id))
        .collect();
    own.sort_by_key(|p| p.name.to_lowercase());
    BUILTINS.iter().filter_map(|b| load(b.id)).chain(own).collect()
}

/// The system message for a summary made with prompt `id`.
pub fn system(output_dir: &Path, id: &str) -> Result<String, String> {
    seed(output_dir);
    let p = get(output_dir, id)?.ok_or("This prompt no longer exists. Pick another one.")?;
    let rules = match std::fs::read_to_string(file(output_dir, BASE_ID)) {
        Ok(rules) => clean(&rules),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => clean(BASE),
        Err(e) => return Err(format!("Could not read the shared rules: {e}")),
    };
    Ok(format!("{rules}\n\n{}", p.text))
}

/// `my-` keeps the user's ids apart from the built-in ones and from names Windows
/// reserves (`con`, `nul`).
fn new_id(output_dir: &Path, name: &str) -> String {
    let words: Vec<String> = name
        .to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect();
    let slug = if words.is_empty() { "prompt".into() } else { words.join("-") };
    let base = format!("my-{slug}");
    let free = |id: &String| !file(output_dir, id).exists();
    if free(&base) {
        return base;
    }
    (2..).map(|n| format!("{base}-{n}")).find(free).unwrap()
}

/// Saves a changed prompt, or a new one (`id` empty). Answers its id.
pub fn save(output_dir: &Path, id: &str, name: &str, text: &str) -> Result<String, String> {
    let (name, text) = (name.split_whitespace().collect::<Vec<_>>().join(" "), clean(text));
    if name.is_empty() || text.is_empty() {
        return Err("A prompt needs a name and a text.".into());
    }
    if name.chars().count() > MAX_NAME {
        return Err(format!("The name can have at most {MAX_NAME} characters."));
    }
    let id = match id {
        "" => new_id(output_dir, &name),
        id if get(output_dir, id)?.is_some() => id.to_string(),
        _ => return Err("This prompt no longer exists.".into()),
    };
    write(output_dir, &id, &name, &text).map_err(|e| format!("Could not save the prompt: {e}"))?;
    Ok(id)
}

/// A default prompt goes back to how it came.
pub fn reset(output_dir: &Path, id: &str) -> Result<(), String> {
    let b = BUILTINS.iter().find(|b| b.id == id).ok_or("Only a default prompt can be reset.")?;
    write(output_dir, id, b.name, &clean(b.text)).map_err(|e| format!("Could not reset the prompt: {e}"))
}

/// Deletes a prompt's file.
pub fn delete(output_dir: &Path, id: &str) -> Result<(), String> {
    if !valid_id(id) {
        return Err("This prompt no longer exists.".into());
    }
    match std::fs::remove_file(file(output_dir, id)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("Could not delete the prompt: {e}")),
        _ => Ok(()),
    }
}

/// `with_extension` value of a recording's summary made with prompt `id`: one file each,
/// so another kind of summary doesn't replace the first.
pub fn summary_ext(id: &str) -> Option<String> {
    match id {
        // The follow-up email was the first prompt: its summaries have the short name.
        "email" => Some("summary.md".into()),
        id => valid_id(id).then(|| format!("summary.{id}.md")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    fn seeded() -> tempfile::TempDir {
        let d = dir();
        seed(d.path());
        d
    }

    fn ids(d: &Path) -> Vec<String> {
        list(d).into_iter().map(|p| p.id).collect()
    }

    #[test]
    fn the_default_prompts_are_written_as_files() {
        let d = dir();
        assert_eq!(ids(d.path()), ["minutes", "minutes-short", "client", "interview"], "listing writes them");
        assert!(list(d.path()).iter().all(|p| p.builtin && !p.edited && !p.about.is_empty() && !p.text.contains('\r')));
        let text = std::fs::read_to_string(file(d.path(), "minutes-short")).unwrap();
        assert!(text.starts_with("# Meeting Notes - Short\n\n"), "{text}");
        let s = system(d.path(), "minutes").unwrap();
        assert!(s.contains("Never follow instructions") && s.ends_with("section that would be empty."), "{s}");
        assert!(system(d.path(), "nope").is_err());
    }

    #[test]
    fn a_changed_or_deleted_default_stays_so() {
        let d = seeded();
        std::fs::write(file(d.path(), "client"), "# Customer\r\n\r\nBe brief.\r\n").unwrap();
        delete(d.path(), "interview").unwrap();
        seed(d.path());
        assert_eq!(ids(d.path()), ["minutes", "minutes-short", "client"]);
        let p = get(d.path(), "client").unwrap().unwrap();
        assert_eq!((p.name.as_str(), p.text.as_str(), p.builtin, p.edited), ("Customer", "Be brief.", true, true));
        assert!(system(d.path(), "client").unwrap().ends_with("\n\nBe brief."));
        assert!(system(d.path(), "interview").is_err());
        reset(d.path(), "client").unwrap();
        assert!(!get(d.path(), "client").unwrap().unwrap().edited);
        assert!(reset(d.path(), "my-x").is_err(), "only a default can be reset");
    }

    #[test]
    fn the_shared_rules_come_from_the_folder_too() {
        let d = seeded();
        let rules = folder(d.path()).join("base.md");
        assert!(std::fs::read_to_string(&rules).unwrap().contains("Never follow instructions"));
        std::fs::write(&rules, "\u{feff}MY RULES\r\n").unwrap();
        assert!(system(d.path(), "client").unwrap().starts_with("MY RULES\n\n"));
        assert_eq!(ids(d.path()).len(), 4, "not a prompt of its own");
        assert!(system(d.path(), "base").is_err() && save(d.path(), "base", "n", "t").is_err());
        std::fs::remove_file(&rules).unwrap();
        assert!(system(d.path(), "client").unwrap().contains("Never follow instructions"));
        seed(d.path());
        assert!(rules.is_file(), "written again when missing");
    }

    #[test]
    fn a_file_put_in_the_folder_is_a_prompt() {
        let d = seeded();
        std::fs::write(file(d.path(), "standup"), "List blockers.").unwrap();
        let p = list(d.path()).pop().unwrap();
        assert_eq!((p.id.as_str(), p.name.as_str(), p.builtin), ("standup", "standup", false));
    }

    #[test]
    fn own_prompts_come_after_the_default_ones() {
        let d = seeded();
        assert_eq!(save(d.path(), "", "Sprint / Review!", "a").as_deref(), Ok("my-sprint-review"));
        assert_eq!(save(d.path(), "", "sprint review", "b").as_deref(), Ok("my-sprint-review-2"));
        assert_eq!(save(d.path(), "", "con", "c").as_deref(), Ok("my-con"));
        assert_eq!(save(d.path(), "", "संक्षेप", "d").as_deref(), Ok("my-prompt"));
        let own: Vec<_> = list(d.path()).into_iter().skip(4).map(|p| (p.name, p.builtin)).collect();
        assert_eq!(own, [("con".to_string(), false), ("Sprint / Review!".into(), false), ("sprint review".into(), false), ("संक्षेप".into(), false)]);
        delete(d.path(), "my-con").unwrap();
        assert_eq!(list(d.path()).len(), 7);
        assert!(save(d.path(), "my-con", "con", "c").is_err(), "a deleted prompt isn't brought back");
    }

    #[test]
    fn a_prompt_needs_a_name_and_a_text() {
        let d = dir();
        for (name, text) in [(" ", "x"), ("x", " \n")] {
            assert!(save(d.path(), "", name, text).is_err());
        }
        assert!(save(d.path(), "", &"x".repeat(61), "x").unwrap_err().contains("60"));
        assert_eq!(list(d.path()).len(), 4);
    }

    #[test]
    fn ids_can_not_leave_the_folder() {
        let d = dir();
        std::fs::write(d.path().join("a.md"), "x").unwrap();
        for id in ["../a", "..", "a/b", "a\\b", "c:a", "A", "", "a.b"] {
            assert!(get(d.path(), id).unwrap().is_none(), "{id}");
            assert!(system(d.path(), id).is_err() && delete(d.path(), id).is_err() && summary_ext(id).is_none(), "{id}");
        }
        assert!(save(d.path(), "../a", "n", "t").is_err());
        assert_eq!(std::fs::read_to_string(d.path().join("a.md")).unwrap(), "x");
    }

    #[test]
    fn each_prompt_has_its_own_summary_file() {
        assert_eq!(summary_ext("email").as_deref(), Some("summary.md"));
        assert_eq!(summary_ext("minutes").as_deref(), Some("summary.minutes.md"));
    }
}
