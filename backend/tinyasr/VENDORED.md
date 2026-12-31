# tinyasr, copied into AudCap

- Source: <https://github.com/dkaraush/tinyasr>, commit `c2e03f26442ab2e4b9e14c3919a85eede2f86d84` (2026-12-29).
- License: Apache-2.0 (`LICENSE`), models included. `models/silero_vad.onnx.gz` is Silero VAD
  (<https://github.com/snakers4/silero-vad>, MIT).
- `src/` is unchanged. `Cargo.toml` is AudCap's: only a Rust library (no `staticlib`), no profile.
- `models/` holds only English/Russian/Ukrainian, the VAD and the language detector (`tinylid.bin.gz`, from
  the Hugging Face revision in `speech_models.rs`); all are embedded in `audcap.exe`.

To update: copy `src/`, `LICENSE` and the model files from a newer commit, change the commit
above, then run `cargo test --lib local_stt` in `backend/recorder`.
