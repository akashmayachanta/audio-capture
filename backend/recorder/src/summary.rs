//! Summaries: a recording's transcript and the user's prompt go to an LLM
//! (`POST {base_url}/chat/completions`, OpenAI-compatible; an `llm` connection), and
//! the reply is kept beside it, one file per prompt (`prompts::summary_ext`). The prompt
//! (`prompts.rs`) is read on every request, so an edit counts at once.

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{json, Value};

use crate::connections::Connection;
use crate::prompts;
use crate::speech_api::error_message;
use crate::web_api::files::{self, RecordingJson};

/// A long meeting on a slow local model takes minutes.
const TIMEOUT: Duration = Duration::from_secs(600);
const TEST_TIMEOUT: Duration = Duration::from_secs(60);
/// How often a streamed answer is written out.
const PARTIAL_EVERY: Duration = Duration::from_millis(250);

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

/// The answer without a reasoning model's `<think>` part; empty while it is still thinking.
fn visible(content: &str) -> &str {
    let text = content.trim();
    if "<think>".starts_with(text) {
        return "";
    }
    match text.strip_prefix("<think>") {
        Some(rest) => rest.split_once("</think>").map_or("", |(_, answer)| answer).trim(),
        None => text,
    }
}

fn answer(content: &str, finish_reason: &str) -> Result<String, String> {
    let text = visible(content);
    match (text.is_empty(), finish_reason == "length") {
        (true, true) => Err("The LLM reached its output limit before it answered.".into()),
        (true, false) => Err("The LLM gave an empty answer.".into()),
        (false, true) => Ok(format!("{text}\n\n**The summary stops here: the LLM reached its output limit.**")),
        (false, false) => Ok(text.to_string()),
    }
}

/// The answer in a chat-completions reply.
fn parse_reply(body: &str) -> Result<String, String> {
    let v: Value = serde_json::from_str(body).map_err(|_| "The LLM's reply was not JSON. Check the address of the service.".to_string())?;
    let choice = &v["choices"][0];
    answer(choice["message"]["content"].as_str().unwrap_or(""), choice["finish_reason"].as_str().unwrap_or(""))
}

/// A streamed reply (server-sent events). `on_text` gets the answer so far each time it grows.
fn read_stream(reply: impl BufRead, on_text: &mut dyn FnMut(&str)) -> Result<String, String> {
    let (mut content, mut finish, mut shown, mut done) = (String::new(), String::new(), 0, false);
    for line in reply.lines() {
        let line = line.map_err(|e| format!("Reading the LLM's reply: {e}"))?;
        let Some(data) = line.strip_prefix("data:").map(str::trim) else { continue };
        if data == "[DONE]" {
            done = true;
            break;
        }
        let v: Value = serde_json::from_str(data).map_err(|_| "The LLM's reply was not JSON. Check the address of the service.".to_string())?;
        if !v["error"].is_null() {
            return Err(v["error"]["message"].as_str().or(v["error"].as_str()).unwrap_or("The LLM reported an error.").to_string());
        }
        let choice = &v["choices"][0];
        if let Some(reason) = choice["finish_reason"].as_str() {
            finish = reason.to_string();
        }
        content.push_str(choice["delta"]["content"].as_str().unwrap_or(""));
        let text = visible(&content);
        if text.len() > shown {
            shown = text.len();
            on_text(text);
        }
    }
    if !done && finish.is_empty() {
        return Err("The LLM's reply stopped early.".into());
    }
    answer(&content, &finish)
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
    if c.stream {
        body["stream"] = json!(true);
    }
    body
}

fn chat(c: &Connection, messages: Value, timeout: Duration, on_text: &mut dyn FnMut(&str)) -> Result<String, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(timeout)).http_status_as_error(false).build().into();
    let mut req = agent.post(format!("{}/chat/completions", c.base_url.trim_end_matches('/'))).header("Content-Type", "application/json");
    if !c.api_key.is_empty() {
        req = req.header("Authorization", format!("Bearer {}", c.api_key));
    }
    let body = request_body(c, messages).to_string();
    let mut resp = req.send(body.as_bytes()).map_err(|e| format!("Couldn't reach {}: {e}", c.base_url))?;
    let status = resp.status().as_u16();
    if c.stream && status < 400 {
        let mut reply = BufReader::new(resp.body_mut().as_reader());
        // A server that ignores `stream` answers with one JSON object.
        let start = reply.fill_buf().map_err(|e| format!("Reading the LLM's reply: {e}"))?;
        if start.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
            return read_stream(reply, on_text);
        }
        let text = std::io::read_to_string(reply).map_err(|e| format!("Reading the LLM's reply: {e}"))?;
        return parse_reply(&text);
    }
    let text = resp.body_mut().read_to_string().map_err(|e| format!("Reading the LLM's reply: {e}"))?;
    if status >= 400 {
        return Err(error_message(status, &text));
    }
    parse_reply(&text)
}

/// Test on the Services tab: a tiny question checks the address, key and model.
pub fn test(c: &Connection) -> (bool, String) {
    match chat(c, json!([{ "role": "user", "content": "Reply with OK." }]), TEST_TIMEOUT, &mut |_| {}) {
        Ok(_) => (true, format!("Connected to {}", c.model)),
        Err(e) => (false, e),
    }
}

/// Where a summary with file extension `ext` is while it is being made.
pub fn partial_file(opus: &Path, ext: &str) -> std::path::PathBuf {
    files::sibling(opus, &format!("{ext}.tmp"))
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
    let (dest, tmp) = (files::sibling(opus, &ext), partial_file(opus, &ext));
    // While it streams, the temporary file holds the answer so far; the window reads it.
    if c.stream {
        let _ = std::fs::write(&tmp, "");
    }
    let mut written: Option<Instant> = None;
    let summary = chat(c, messages, TIMEOUT, &mut |text| {
        if written.is_none_or(|t| t.elapsed() >= PARTIAL_EVERY) {
            written = Some(Instant::now());
            let _ = std::fs::write(&tmp, text);
        }
    })
    .inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })?;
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
    fn a_streamed_reply_grows_and_leaves_out_the_thinking() {
        let data = |content: &str| format!("data: {}\n\n", json!({ "choices": [{ "delta": { "content": content } }] }));
        let sse = [data("<thi"), data("nk>hm</think>"), ": keep-alive\n\ndata: {\"choices\":[{\"delta\":{\"reasoning\":\"x\"}}]}\n\n".into(), data("Hi "), data("Ann"), "data: [DONE]\n\n".into()].concat();
        let mut seen = Vec::new();
        assert_eq!(read_stream(sse.as_bytes(), &mut |t| seen.push(t.to_string())).as_deref(), Ok("Hi Ann"));
        assert_eq!(seen, ["Hi", "Hi Ann"]);
    }

    #[test]
    fn a_stream_that_fails_says_why() {
        let read = |sse: &str| read_stream(sse.as_bytes(), &mut |_| {});
        assert_eq!(read("data: {\"error\":{\"message\":\"out of memory\"}}\n\n"), Err("out of memory".into()));
        assert!(read("data: {\"choices\":[{\"delta\":{\"content\":\"Hi\"}}]}\n\n").unwrap_err().contains("stopped early"));
        assert!(read("data: {\"choices\":[{\"delta\":{\"content\":\"Hi\"},\"finish_reason\":\"length\"}]}\n\n").unwrap().contains("output limit"));
    }

    #[test]
    fn streaming_is_asked_for_only_when_it_is_on() {
        let c = Connection { model: "m".into(), stream: true, ..Connection::default() };
        assert_eq!(request_body(&c, json!([])), json!({ "model": "m", "messages": [], "stream": true }));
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
