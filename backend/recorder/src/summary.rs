//! Summaries: a recording's transcript and the user's prompt go to an LLM
//! (`POST {base_url}/chat/completions`, OpenAI-compatible; an `llm` connection), and
//! the reply is kept beside it, one file per prompt (`prompts::summary_ext`). The prompt
//! (`prompts.rs`) is read on every request, so an edit counts at once.

use std::path::Path;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Value};

use crate::connections::Connection;
use crate::prompts;
use crate::speech_api::error_message;
use crate::web_api::files::{self, RecordingJson};

/// A long meeting on a slow local model takes minutes.
const TIMEOUT: Duration = Duration::from_secs(600);
const TEST_TIMEOUT: Duration = Duration::from_secs(60);

/// What the user filled in beside the button; all optional.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Details {
    pub subject: String,
    pub attendees: String,
    /// Not on the call, but copied on the email.
    pub absent: String,
}

/// The transcript without its header (file name, server, timing).
fn transcript_body(md: &str) -> String {
    let md = md.replace("\r\n", "\n");
    let body = md.split_once("\n---\n").map_or(md.as_str(), |(_, body)| body);
    body.trim().to_string()
}

fn user_message(d: &Details, when: &str, speakers: &[&str], transcript: &str) -> String {
    let or = |v: &str, none: &str| if v.trim().is_empty() { none.to_string() } else { v.trim().to_string() };
    let audio = match speakers {
        ["me"] => "microphone only",
        ["others"] => "system audio only",
        _ => "microphone (Me) and system audio (Others)",
    };
    format!(
        "# Meeting details\n\nSubject: {}\nMeeting date: {when}\nAttendees: {}\nAbsent, but should be copied: {}\nAudio: {audio}\n\n# Transcript\n\n{transcript}\n",
        or(&d.subject, "not given"),
        or(&d.attendees, "not given"),
        or(&d.absent, "none"),
    )
}

/// The answer in a chat-completions reply, without a reasoning model's `<think>` part.
fn parse_reply(body: &str) -> Result<String, String> {
    let v: Value = serde_json::from_str(body).map_err(|_| "The LLM's reply was not JSON. Check the address of the service.".to_string())?;
    let choice = &v["choices"][0];
    let text = choice["message"]["content"].as_str().unwrap_or("").trim();
    let text = match text.strip_prefix("<think>") {
        Some(rest) => rest.split_once("</think>").map_or("", |(_, answer)| answer).trim(),
        None => text,
    };
    let cut = choice["finish_reason"] == "length";
    match (text.is_empty(), cut) {
        (true, true) => Err("The LLM reached its output limit before it answered.".into()),
        (true, false) => Err("The LLM gave an empty answer.".into()),
        (false, true) => Ok(format!("{text}\n\n**The summary stops here: the LLM reached its output limit.**")),
        (false, false) => Ok(text.to_string()),
    }
}

/// Only what every server takes: some models refuse `temperature` or `max_tokens`, so
/// `reasoning_effort` goes along only when the user chose. Ollama ignores its own `think`
/// field on this endpoint; there `none` turns thinking off.
fn request_body(c: &Connection, messages: Value) -> Value {
    let mut body = json!({ "model": c.model, "messages": messages });
    match c.thinking.as_str() {
        "on" => body["reasoning_effort"] = json!("high"),
        "off" => body["reasoning_effort"] = json!("none"),
        _ => {}
    }
    body
}

fn chat(c: &Connection, messages: Value, timeout: Duration) -> Result<String, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(timeout)).http_status_as_error(false).build().into();
    let mut req = agent.post(format!("{}/chat/completions", c.base_url.trim_end_matches('/'))).header("Content-Type", "application/json");
    if !c.api_key.is_empty() {
        req = req.header("Authorization", format!("Bearer {}", c.api_key));
    }
    let body = request_body(c, messages).to_string();
    let mut resp = req.send(body.as_bytes()).map_err(|e| format!("Couldn't reach {}: {e}", c.base_url))?;
    let status = resp.status().as_u16();
    let text = resp.body_mut().read_to_string().map_err(|e| format!("Reading the LLM's reply: {e}"))?;
    if status >= 400 {
        return Err(error_message(status, &text));
    }
    parse_reply(&text)
}

/// Test on the Services tab: a tiny question checks the address, key and model.
pub fn test(c: &Connection) -> (bool, String) {
    match chat(c, json!([{ "role": "user", "content": "Reply with OK." }]), TEST_TIMEOUT) {
        Ok(_) => (true, format!("Connected to {}", c.model)),
        Err(e) => (false, e),
    }
}

/// Makes and saves the summary of `rec` (its file is `opus`) from the transcript `md`,
/// with the prompt `prompt` (an id).
pub fn summarize(output_dir: &Path, opus: &Path, rec: &RecordingJson, md: &str, c: &Connection, prompt: &str, d: &Details) -> Result<String, String> {
    let transcript = transcript_body(md);
    if transcript.is_empty() {
        return Err("The transcript is empty.".into());
    }
    let system = prompts::system(output_dir, prompt)?;
    let ext = prompts::summary_ext(prompt).ok_or("This prompt no longer exists.")?;
    let when = chrono::DateTime::parse_from_rfc3339(&rec.started_iso).map_or_else(|_| rec.started.clone(), |t| t.format("%A, %Y-%m-%d %H:%M").to_string());
    let messages = json!([
        { "role": "system", "content": system },
        { "role": "user", "content": user_message(d, &when, &rec.speakers, &transcript) },
    ]);
    let summary = chat(c, messages, TIMEOUT)?;
    let (dest, tmp) = (files::sibling(opus, &ext), files::sibling(opus, &format!("{ext}.tmp")));
    std::fs::write(&tmp, &summary).and_then(|()| std::fs::rename(&tmp, &dest)).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("Could not write the summary: {e}")
    })?;
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_spoken_part_of_the_transcript_is_sent() {
        assert_eq!(transcript_body("# Transcript: a\r\n\r\n- **Transcribed with:** m on host\r\n\r\n---\r\n\r\n**[00:00:01] Me:** hi\r\n"), "**[00:00:01] Me:** hi");
        assert_eq!(transcript_body("typed by hand\n"), "typed by hand");
        assert_eq!(transcript_body("# Transcript: a\n\n---\n"), "");
    }

    #[test]
    fn the_details_say_what_is_missing_and_what_was_recorded() {
        let d = Details { attendees: " Ann, Bo ".into(), ..Details::default() };
        let m = user_message(&d, "Tuesday, 2026-12-29 13:33", &["me", "others"], "T");
        assert!(m.contains("Subject: not given\nMeeting date: Tuesday, 2026-12-29 13:33\nAttendees: Ann, Bo\nAbsent, but should be copied: none\nAudio: microphone (Me) and system audio (Others)\n"), "{m}");
        assert!(m.ends_with("# Transcript\n\nT\n"));
        assert!(user_message(&d, "", &["me"], "T").contains("Audio: microphone only"));
        assert!(user_message(&d, "", &["others"], "T").contains("Audio: system audio only"));
    }

    #[test]
    fn thinking_is_only_mentioned_when_it_was_chosen() {
        let body = |thinking: &str| request_body(&Connection { model: "m".into(), thinking: thinking.into(), ..Connection::default() }, json!([]));
        assert_eq!(body(""), json!({ "model": "m", "messages": [] }), "a server that doesn't know the field may refuse it");
        assert_eq!(body("off")["reasoning_effort"], "none");
        assert_eq!(body("on")["reasoning_effort"], "high");
    }

    #[test]
    fn replies() {
        let reply = |content: &str, finish: &str| parse_reply(&json!({ "choices": [{ "message": { "content": content }, "finish_reason": finish }] }).to_string());
        assert_eq!(reply(" Hi \n", "stop").as_deref(), Ok("Hi"));
        assert_eq!(reply("<think>hm</think>\n\nHi", "stop").as_deref(), Ok("Hi"));
        assert!(reply("Hi", "length").unwrap().contains("output limit"));
        assert!(reply("<think>still thinking", "length").unwrap_err().contains("output limit"));
        assert!(reply("", "stop").is_err());
        assert!(parse_reply("<html>").unwrap_err().contains("not JSON"));
        assert!(parse_reply("{}").is_err());
    }
}
