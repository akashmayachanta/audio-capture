# AudCap

AudCap records meetings on Windows. It writes the mic to the left channel and system audio to the right channel of an Ogg Opus file. It also does dictation: hold a key, speak, and AudCap types the text.

- User docs: `README.md`.
- Code layout, file roles, output, config, known issues: `docs/architecture.md`. Read it before you change a module.

## Rules

1. Leave all changes uncommitted. The user commits. Do not run `git commit`, `git push`, or make branches.
2. Write the test first for each logic change.
3. Keep logic in pure, testable code: `controller.rs`, `web_api/mod.rs`, `dictation/*` state machines, `frontend/src/lib/*.ts`.
4. Do not change `backend/tinyasr/src`: it is a copy of the upstream code. See `backend/tinyasr/VENDORED.md`.
5. Keep `npm run check` at 0 errors and 0 warnings.

## Build and test

Run all build commands from PowerShell. In Git Bash, `/usr/bin/link` replaces MSVC `link.exe`, and the link fails.

| Task | Command |
| --- | --- |
| Build (frontend + release exe) | `.\build.ps1` |
| Deploy (install + start) | `.\copy-release.bat` |
| All tests | `.\build.ps1 -Test` |
| Rust tests | `cargo test --lib` in `backend/recorder` |
| Frontend tests | `npm test` in `frontend` |
| Hardware tests | `cargo test --lib -- --ignored` |

- After you finish a feature and its tests pass, wait 30 seconds, then run `.\build.ps1` yourself (PowerShell: `Start-Sleep 30; .\build.ps1`). Report whether it succeeded.
- `build.ps1` builds release only. The user deploys, so after the build tell them to run `.\copy-release.bat`. Do not suggest debug builds.
- Release builds use LTO and need much RAM. For a quick check of your own, `cargo build` (debug) still works.
- The exe is in `backend\recorder\target\x86_64-pc-windows-msvc\release\audcap.exe` (`debug\` for a plain `cargo build`).
- If you run `cargo` without `build.ps1`, set these first:

  ```powershell
  $env:RC_PATH = (Get-Command rc.exe).Source
  $env:CMAKE_GENERATOR = 'Ninja'
  $env:CFLAGS = '/FS'
  ```

- After you change one of these variables, run `cargo clean -p audiopus_sys`.

## Live runs

- Set `AUDCAP_CONFIG` to a scratch config. This keeps the user's config and recordings safe.
- **Do not start a second tray (`audcap.exe` with no arguments), also not with `AUDCAP_CONFIG`.** It rewrites the real `HKCU\...\Run\AudCap` entry. To test dictation live, use an `#[ignore]` test.
- The dictation live tests overwrite the clipboard and send key presses.
- To test speech recognition on this PC, run the ignored `local_stt` test with `AUDCAP_TEST_OPUS=<recording.opus>`.
- The window uses WebView2. Screenshots of it are black. To check it, set `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9333` and use CDP.
- Logs: `%APPDATA%\AudCap\logs`. Set `AUDCAP_LOG=debug` for more detail.
