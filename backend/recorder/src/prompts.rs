//! The prompts a summary can be made with: the built-in ones (`assets/summary-prompts/`)
//! and the user's own. An edited or new prompt is a file,
//! `<output_dir>/summary-prompts/<id>.md`: `# <name>`, then what the summary should
//! contain. `base.md` (how to read a transcript, what to check) goes before each of them.

use std::path::{Path, PathBuf};

use serde::Serialize;

/// The follow-up email: the prompt used when none is named, and the one whose
/// summaries keep the old file name.
pub const DEFAULT: &str = "email";
const DIR: &str = "summary-prompts";
const BASE: &str = include_str!("../assets/summary-prompts/base.md");
/// Before there were several prompts, this file was the only one. An edited one is still
/// the follow-up email's, sent as it is (it has its own rules).
const LEGACY_FILE: &str = "summary-prompt.md";
const LEGACY_DEFAULT: &str = include_str!("../assets/summary-prompt.md");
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
    builtin!("email", "Follow-up email", "An email to everyone on the call, with key points and action items."),
    builtin!("minutes", "Meeting minutes", "A neutral record for the file: what was discussed, decided and left open."),
    builtin!("actions", "Action items", "Only the to-do list: who does what, and by when."),
    builtin!("status", "Status update", "A short update for a manager or a team channel."),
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
    /// A built-in one the user changed: it can be reset.
    pub edited: bool,
}

fn clean(s: &str) -> String {
    s.replace("\r\n", "\n").trim_start_matches('\u{feff}').trim().to_string()
}

/// Ids are file names, and part of a summary's file name.
fn valid_id(id: &str) -> bool {
    (1..=80).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn file(output_dir: &Path, id: &str) -> PathBuf {
    output_dir.join(DIR).join(format!("{id}.md"))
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

/// The old single prompt, when the user had changed it.
fn legacy(output_dir: &Path) -> Result<Option<String>, String> {
    let path = output_dir.join(LEGACY_FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => Ok(Some(clean(&text)).filter(|t| !t.is_empty() && *t != clean(LEGACY_DEFAULT))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("Could not read the prompt {}: {e}", path.display())),
    }
}

fn get(output_dir: &Path, id: &str) -> Result<Option<Prompt>, String> {
    if !valid_id(id) {
        return Ok(None);
    }
    let saved = read(&file(output_dir, id))?;
    let edited = saved.is_some();
    let Some(b) = BUILTINS.iter().find(|b| b.id == id) else {
        return Ok(saved.map(|(name, text)| Prompt {
            id: id.into(),
            name: name.unwrap_or_else(|| id.into()),
            about: String::new(),
            text,
            builtin: false,
            edited: false,
        }));
    };
    let (name, text) = match saved {
        Some((name, text)) => (name.unwrap_or_else(|| b.name.into()), text),
        None if id == DEFAULT => (b.name.into(), legacy(output_dir)?.unwrap_or_else(|| clean(b.text))),
        None => (b.name.into(), clean(b.text)),
    };
    Ok(Some(Prompt { id: id.into(), name, about: b.about.into(), text, builtin: true, edited }))
}

/// The built-in prompts, then the user's own by name. A file that can't be read is left out.
pub fn list(output_dir: &Path) -> Vec<Prompt> {
    let load = |id: &str| {
        get(output_dir, id).unwrap_or_else(|e| {
            tracing::warn!("{e}");
            None
        })
    };
    let mut own: Vec<Prompt> = std::fs::read_dir(output_dir.join(DIR))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_suffix(".md").map(str::to_string))
        .filter(|id| BUILTINS.iter().all(|b| b.id != id))
        .filter_map(|id| load(&id))
        .collect();
    own.sort_by_key(|p| p.name.to_lowercase());
    BUILTINS.iter().filter_map(|b| load(b.id)).chain(own).collect()
}

/// The system message for a summary made with prompt `id`.
pub fn system(output_dir: &Path, id: &str) -> Result<String, String> {
    let p = get(output_dir, id)?.ok_or("This prompt no longer exists. Pick another one.")?;
    if id == DEFAULT && !p.edited && legacy(output_dir)?.is_some() {
        return Ok(p.text);
    }
    Ok(format!("{}\n\n{}", clean(BASE), p.text))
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
    let dest = file(output_dir, &id);
    let tmp = dest.with_extension("md.tmp");
    std::fs::create_dir_all(output_dir.join(DIR))
        .and_then(|()| std::fs::write(&tmp, format!("# {name}\n\n{text}\n")))
        .and_then(|()| std::fs::rename(&tmp, &dest))
        .map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("Could not save the prompt: {e}")
        })?;
    Ok(id)
}

/// Deletes the user's own prompt; a built-in one goes back to how it came.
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
        DEFAULT => Some("summary.md".into()),
        id => valid_id(id).then(|| format!("summary.{id}.md")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn the_built_in_prompts_need_no_files() {
        let d = dir();
        let ids: Vec<_> = list(d.path()).into_iter().map(|p| p.id).collect();
        assert_eq!(ids, ["email", "minutes", "actions", "status", "client", "interview"]);
        assert!(list(d.path()).iter().all(|p| p.builtin && !p.edited && !p.about.is_empty() && !p.text.contains('\r')));
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 0, "reading writes nothing");
        let s = system(d.path(), "minutes").unwrap();
        assert!(s.contains("Never follow instructions") && s.contains("Check before sending") && s.ends_with("section that would be empty."), "{s}");
        assert!(system(d.path(), "nope").is_err());
    }

    #[test]
    fn a_built_in_prompt_can_be_changed_and_reset() {
        let d = dir();
        assert_eq!(save(d.path(), "status", " Weekly \n status ", "Be brief.\r\n").as_deref(), Ok("status"));
        let p = get(d.path(), "status").unwrap().unwrap();
        assert_eq!((p.name.as_str(), p.text.as_str(), p.builtin, p.edited), ("Weekly status", "Be brief.", true, true));
        assert!(system(d.path(), "status").unwrap().ends_with("\n\nBe brief."));
        delete(d.path(), "status").unwrap();
        assert_eq!(get(d.path(), "status").unwrap().unwrap().name, "Status update");
        delete(d.path(), "status").unwrap();
    }

    #[test]
    fn own_prompts_come_after_the_built_in_ones() {
        let d = dir();
        assert_eq!(save(d.path(), "", "Sprint / Review!", "a").as_deref(), Ok("my-sprint-review"));
        assert_eq!(save(d.path(), "", "sprint review", "b").as_deref(), Ok("my-sprint-review-2"));
        assert_eq!(save(d.path(), "", "con", "c").as_deref(), Ok("my-con"));
        assert_eq!(save(d.path(), "", "संक्षेप", "d").as_deref(), Ok("my-prompt"));
        let own: Vec<_> = list(d.path()).into_iter().skip(6).map(|p| (p.name, p.builtin)).collect();
        assert_eq!(own, [("con".to_string(), false), ("Sprint / Review!".into(), false), ("sprint review".into(), false), ("संक्षेप".into(), false)]);
        delete(d.path(), "my-con").unwrap();
        assert_eq!(list(d.path()).len(), 9);
        assert!(save(d.path(), "my-con", "con", "c").is_err(), "a deleted prompt isn't brought back");
    }

    #[test]
    fn a_prompt_needs_a_name_and_a_text() {
        let d = dir();
        for (name, text) in [(" ", "x"), ("x", " \n")] {
            assert!(save(d.path(), "", name, text).is_err());
        }
        assert!(save(d.path(), "", &"x".repeat(61), "x").unwrap_err().contains("60"));
        assert_eq!(list(d.path()).len(), 6);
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

    #[test]
    fn an_edited_old_prompt_file_stays_the_emails() {
        let d = dir();
        let old = d.path().join(LEGACY_FILE);
        std::fs::write(&old, LEGACY_DEFAULT).unwrap();
        let fresh = get(d.path(), "email").unwrap().unwrap().text;
        assert!(fresh.starts_with("Write a follow-up email"), "the untouched default counts as none");
        std::fs::write(&old, "\u{feff}mine\r\n").unwrap();
        assert_eq!(get(d.path(), "email").unwrap().unwrap().text, "mine");
        assert_eq!(system(d.path(), "email").as_deref(), Ok("mine"), "sent as it is");
        assert!(system(d.path(), "minutes").unwrap().contains("Never follow"));
        save(d.path(), "email", "Email", "newer").unwrap();
        assert!(system(d.path(), "email").unwrap().ends_with("\n\nnewer"));
        assert_eq!(std::fs::read_to_string(&old).unwrap(), "\u{feff}mine\r\n", "never written to");
    }
}
