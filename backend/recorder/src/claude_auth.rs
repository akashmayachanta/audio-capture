//! The Claude Code sign-in that Claude dictation uses: `<dir>\.credentials.json`
//! (`claudeAiOauth.accessToken`), refreshed by running the installed Claude Code
//! CLI with `CLAUDE_CONFIG_DIR=<dir>` (AudCap never signs in itself).
//!
//! The token leaves this module only for the `Authorization` header: it is never
//! logged, put in an error message or written anywhere.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::config::ClaudeVoice;

/// A dictation needs the token to stay valid this much longer.
pub const DICTATION_MARGIN_MS: i64 = 60_000;
/// The background refresher renews tokens that expire within this.
const BACKGROUND_MARGIN_MS: i64 = 15 * 60_000;
/// After a failed background refresh, the next background try waits this long.
const BACKGROUND_BACKOFF: Duration = Duration::from_secs(5 * 60);
const STATUS_TIMEOUT: Duration = Duration::from_secs(30);
const PROMPT_TIMEOUT: Duration = Duration::from_secs(90);
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// The folder whose sign-in is used: the config value, else `CLAUDE_CONFIG_DIR`,
/// else `%USERPROFILE%\.claude`.
pub fn resolve_dir(cfg: &ClaudeVoice) -> PathBuf {
    if !cfg.config_dir.is_empty() {
        return PathBuf::from(&cfg.config_dir);
    }
    if let Some(d) = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(d);
    }
    let home = directories::UserDirs::new().map(|u| u.home_dir().to_path_buf()).unwrap_or_default();
    home.join(".claude")
}

pub struct Credentials {
    pub access_token: String,
    pub expires_at_ms: i64,
    pub subscription_type: Option<String>,
}

impl std::fmt::Debug for Credentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Credentials")
            .field("expires_at_ms", &self.expires_at_ms)
            .field("subscription_type", &self.subscription_type)
            .finish_non_exhaustive()
    }
}

/// `{"claudeAiOauth": {"accessToken", "expiresAt" (ms), "subscriptionType"}}`.
pub fn parse_credentials(json: &str) -> Option<Credentials> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let o = v.get("claudeAiOauth")?;
    let access_token = o.get("accessToken")?.as_str().filter(|t| !t.is_empty())?.to_string();
    let expires_at_ms = o.get("expiresAt").and_then(serde_json::Value::as_i64).unwrap_or(0);
    let subscription_type = o.get("subscriptionType").and_then(|s| s.as_str()).map(str::to_string);
    Some(Credentials { access_token, expires_at_ms, subscription_type })
}

/// The token is still valid `margin_ms` from now.
pub fn usable(c: &Credentials, now_ms: i64, margin_ms: i64) -> bool {
    c.expires_at_ms - margin_ms > now_ms
}

/// "Claude Max", "Claude Pro", ...; `None` when unknown.
pub fn plan_name(subscription: Option<&str>) -> Option<String> {
    let s = subscription.filter(|s| !s.is_empty())?;
    let mut chars = s.chars();
    let first = chars.next()?.to_uppercase().collect::<String>();
    Some(format!("Claude {first}{}", chars.as_str()))
}

/// The sign-in in `dir`, if there is one.
pub fn current(dir: &Path) -> Option<Credentials> {
    parse_credentials(&std::fs::read_to_string(dir.join(".credentials.json")).ok()?)
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// `claude.exe` / `claude.cmd` on `PATH`, else `%USERPROFILE%\.local\bin\claude.exe`.
pub fn find_claude() -> Option<PathBuf> {
    let dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    for name in ["claude.exe", "claude.cmd"] {
        if let Some(p) = dirs.iter().map(|d| d.join(name)).find(|p| p.is_file()) {
            return Some(p);
        }
    }
    let local = directories::UserDirs::new()?.home_dir().join(r".local\bin\claude.exe");
    local.is_file().then_some(local)
}

/// A token for a dictation (valid ≥ 60 s more), refreshing it first when needed;
/// gives up at `deadline` or when `cancel` is set.
pub fn access_token(dir: &Path, deadline: Instant, cancel: &AtomicBool) -> Result<String, String> {
    let claude = find_claude();
    let r = access_token_with(
        dir,
        &|| current(dir),
        &|budget| claude.as_deref().is_some_and(|c| refresh_cli(c, dir, budget, DICTATION_MARGIN_MS, false)),
        &now_ms,
        deadline,
        cancel,
    );
    match r {
        Err(e) if claude.is_none() && e.starts_with("Couldn't refresh") => {
            Err("The Claude sign-in has expired, and Claude Code isn't installed or not on PATH to refresh it.".into())
        }
        r => r,
    }
}

/// After the server refused the token although the file says it is valid:
/// makes Claude Code renew it, then reads it again.
pub fn refreshed_token(dir: &Path, deadline: Instant, cancel: &AtomicBool) -> Result<String, String> {
    if cancel.load(Ordering::SeqCst) {
        return Err("cancelled".into());
    }
    if let Some(claude) = find_claude() {
        let budget = deadline.saturating_duration_since(Instant::now());
        if !budget.is_zero() {
            refresh_cli(&claude, dir, budget, DICTATION_MARGIN_MS, true);
        }
    }
    access_token(dir, deadline, cancel)
}

fn access_token_with(
    dir: &Path,
    read: &dyn Fn() -> Option<Credentials>,
    refresh: &dyn Fn(Duration) -> bool,
    now_ms: &dyn Fn() -> i64,
    deadline: Instant,
    cancel: &AtomicBool,
) -> Result<String, String> {
    if cancel.load(Ordering::SeqCst) {
        return Err("cancelled".into());
    }
    if let Some(c) = read().filter(|c| usable(c, now_ms(), DICTATION_MARGIN_MS)) {
        return Ok(c.access_token);
    }
    let budget = deadline.saturating_duration_since(Instant::now());
    if !budget.is_zero() {
        refresh(budget);
    }
    if cancel.load(Ordering::SeqCst) {
        return Err("cancelled".into());
    }
    match read() {
        Some(c) if usable(&c, now_ms(), DICTATION_MARGIN_MS) => Ok(c.access_token),
        Some(_) => Err("Couldn't refresh the Claude sign-in. Check your connection, or run `claude` once.".into()),
        None => Err(format!(
            "Not signed in to Claude Code in {}. Run `claude` with CLAUDE_CONFIG_DIR set to it and sign in.",
            dir.display()
        )),
    }
}

/// One refresh at a time across the tray and the window (`Local\AudCap.ClaudeRefresh`).
struct RefreshLock(windows::Win32::Foundation::HANDLE);

impl RefreshLock {
    fn take(budget: Duration) -> Option<Self> {
        use windows::core::w;
        use windows::Win32::Foundation::{CloseHandle, WAIT_ABANDONED, WAIT_OBJECT_0};
        use windows::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};
        let h = unsafe { CreateMutexW(None, false, w!("Local\\AudCap.ClaudeRefresh")) }.ok()?;
        let ms = budget.as_millis().min(u32::MAX as u128 - 1) as u32;
        let r = unsafe { WaitForSingleObject(h, ms) };
        if r == WAIT_OBJECT_0 || r == WAIT_ABANDONED {
            Some(Self(h))
        } else {
            unsafe {
                let _ = CloseHandle(h);
            }
            None
        }
    }
}

impl Drop for RefreshLock {
    fn drop(&mut self) {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Threading::ReleaseMutex;
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

/// `claude auth status`, then (still not valid for `margin_ms`, or `force`) a
/// one-line prompt: any real request makes Claude Code renew its token.
fn refresh_cli(claude: &Path, dir: &Path, budget: Duration, margin_ms: i64, force: bool) -> bool {
    let end = Instant::now() + budget;
    let Some(_lock) = RefreshLock::take(budget) else { return false };
    let valid = || current(dir).is_some_and(|c| usable(&c, now_ms(), margin_ms));
    let before = current(dir).map(|c| c.expires_at_ms);
    if !force && valid() {
        return true; // another process refreshed it meanwhile
    }
    tracing::info!("claude auth: refreshing");
    if !force {
        run_cli(claude, dir, &["auth", "status"], STATUS_TIMEOUT.min(end.saturating_duration_since(Instant::now())));
        if valid() {
            tracing::info!("claude auth: refreshed");
            return true;
        }
    }
    let left = end.saturating_duration_since(Instant::now());
    if left.is_zero() {
        tracing::warn!("claude auth: refresh failed (timed out)");
        return false;
    }
    let outcome = run_cli(claude, dir, &["-p", "Reply with just: ok", "--model", "haiku"], PROMPT_TIMEOUT.min(left));
    let renewed = current(dir).map(|c| c.expires_at_ms) != before;
    if valid() && (renewed || !force) {
        tracing::info!("claude auth: refreshed");
        true
    } else {
        tracing::warn!("claude auth: refresh failed ({outcome})");
        false
    }
}

/// Runs the CLI hidden and kills it after `timeout`. Returns how it ended, for the log.
fn run_cli(claude: &Path, dir: &Path, args: &[&str], timeout: Duration) -> String {
    use std::os::windows::process::CommandExt;
    let child = Command::new(claude)
        .args(args)
        .env("CLAUDE_CONFIG_DIR", dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => return format!("could not start: {}", e.kind()),
    };
    let end = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return format!("exit {}", status.code().unwrap_or(-1)),
            Ok(None) if Instant::now() >= end => {
                let _ = child.kill();
                let _ = child.wait();
                return "timed out".into();
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => return format!("wait failed: {}", e.kind()),
        }
    }
}

#[derive(Default)]
struct RefresherState {
    running: bool,
    last_failed: Option<Instant>,
}

/// Renews the token in the background before a dictation needs it (the CLI can
/// take tens of seconds): poked at start, on config change and on key presses.
#[derive(Clone, Default)]
pub struct Refresher {
    state: Arc<Mutex<RefresherState>>,
}

impl Refresher {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn poke(&self, dir: PathBuf) {
        {
            let mut s = self.state.lock().unwrap();
            if s.running || s.last_failed.is_some_and(|t| t.elapsed() < BACKGROUND_BACKOFF) {
                return;
            }
            s.running = true;
        }
        let state = self.state.clone();
        let spawned = std::thread::Builder::new().name("claude-auth".into()).spawn(move || {
            let fresh = || current(&dir).is_some_and(|c| usable(&c, now_ms(), BACKGROUND_MARGIN_MS));
            let ok = fresh()
                || find_claude().is_some_and(|claude| refresh_cli(&claude, &dir, STATUS_TIMEOUT + PROMPT_TIMEOUT, BACKGROUND_MARGIN_MS, false));
            let mut s = state.lock().unwrap();
            s.running = false;
            s.last_failed = (!ok).then(Instant::now);
        });
        if spawned.is_err() {
            self.state.lock().unwrap().running = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const FILE: &str = r#"{"claudeAiOauth":{"accessToken":"sk-ant-oat-x","refreshToken":"r","expiresAt":1800000000000,"subscriptionType":"team"}}"#;

    fn creds(expires_at_ms: i64) -> Credentials {
        Credentials { access_token: "tok".into(), expires_at_ms, subscription_type: None }
    }

    #[test]
    fn parses_the_claude_code_credentials_file() {
        let c = parse_credentials(FILE).unwrap();
        assert_eq!((c.access_token.as_str(), c.expires_at_ms, c.subscription_type.as_deref()), ("sk-ant-oat-x", 1_800_000_000_000, Some("team")));
    }

    #[test]
    fn missing_token_or_bad_json_is_none() {
        assert!(parse_credentials(r#"{"claudeAiOauth":{"expiresAt":1}}"#).is_none());
        assert!(parse_credentials("{not json").is_none());
        assert!(parse_credentials(r#"{"other":{}}"#).is_none());
    }

    #[test]
    fn debug_never_shows_the_token() {
        assert!(!format!("{:?}", parse_credentials(FILE).unwrap()).contains("sk-ant"));
    }

    #[test]
    fn usable_needs_the_margin_left() {
        let c = parse_credentials(FILE).unwrap();
        assert!(usable(&c, 1_800_000_000_000 - 61_000, 60_000));
        assert!(!usable(&c, 1_800_000_000_000 - 59_000, 60_000));
    }

    #[test]
    fn plan_names() {
        assert_eq!(plan_name(Some("max")).as_deref(), Some("Claude Max"));
        assert_eq!(plan_name(Some("pro")).as_deref(), Some("Claude Pro"));
        assert_eq!(plan_name(Some("team")).as_deref(), Some("Claude Team"));
        assert_eq!(plan_name(Some("enterprise")).as_deref(), Some("Claude Enterprise"));
        assert_eq!(plan_name(Some("")), None);
        assert_eq!(plan_name(None), None);
    }

    #[test]
    fn resolve_dir_prefers_the_config_value() {
        assert_eq!(resolve_dir(&ClaudeVoice { config_dir: r"D:\x".into() }), PathBuf::from(r"D:\x"));
    }

    const NOW: i64 = 1_000_000_000;

    #[test]
    fn a_valid_token_is_used_without_refreshing() {
        let r = access_token_with(
            Path::new("d"),
            &|| Some(creds(NOW + 3_600_000)),
            &|_| panic!("no refresh needed"),
            &|| NOW,
            Instant::now() + Duration::from_secs(5),
            &AtomicBool::new(false),
        );
        assert_eq!(r.unwrap(), "tok");
    }

    #[test]
    fn an_expiring_token_is_refreshed_then_used() {
        let refreshed = Cell::new(false);
        let r = access_token_with(
            Path::new("d"),
            &|| Some(creds(if refreshed.get() { NOW + 3_600_000 } else { NOW + 1_000 })),
            &|_| {
                refreshed.set(true);
                true
            },
            &|| NOW,
            Instant::now() + Duration::from_secs(5),
            &AtomicBool::new(false),
        );
        assert_eq!(r.unwrap(), "tok");
        assert!(refreshed.get());
    }

    #[test]
    fn access_token_gives_up_at_the_deadline() {
        let start = Instant::now();
        let deadline = start + Duration::from_millis(200);
        let r = access_token_with(
            Path::new("d"),
            &|| Some(creds(NOW - 1)),
            &|budget| {
                assert!(budget <= Duration::from_millis(200));
                std::thread::sleep(budget);
                false
            },
            &|| NOW,
            deadline,
            &AtomicBool::new(false),
        );
        assert!(r.unwrap_err().contains("Couldn't refresh the Claude sign-in"));
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn signed_out_folder_says_so() {
        let r = access_token_with(Path::new(r"C:\c"), &|| None, &|_| false, &|| NOW, Instant::now() + Duration::from_secs(1), &AtomicBool::new(false));
        let e = r.unwrap_err();
        assert!(e.contains("Not signed in to Claude Code"), "{e}");
        assert!(e.contains(r"C:\c"), "{e}");
    }

    #[test]
    fn cancel_stops_waiting() {
        let start = Instant::now();
        let r = access_token_with(Path::new("d"), &|| Some(creds(NOW - 1)), &|_| panic!("no refresh after cancel"), &|| NOW, Instant::now() + Duration::from_secs(5), &AtomicBool::new(true));
        assert_eq!(r.unwrap_err(), "cancelled");
        assert!(start.elapsed() < Duration::from_millis(100));
    }

    #[test]
    #[ignore = "needs a signed-in Claude Code folder in AUDCAP_TEST_CLAUDE_DIR"]
    fn live_token_from_env_folder() {
        let dir = PathBuf::from(std::env::var("AUDCAP_TEST_CLAUDE_DIR").expect("AUDCAP_TEST_CLAUDE_DIR"));
        let t = access_token(&dir, Instant::now() + Duration::from_secs(60), &AtomicBool::new(false));
        assert!(t.map(|t| !t.is_empty()).unwrap_or(false), "no token");
    }
}
