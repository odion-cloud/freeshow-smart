# FreeShow Smart (Headless Native Rust Backend + Svelte Components)

Standalone native Rust AI Smart module for [FreeShow](https://freeshow.app/). FreeShow renders all Smart tab panels natively inside FreeShow using its own Svelte components — no separate browser dashboard.

## What's Inside `v1.1.0`

- **Native Rust Unified STT Manager** (`src/stt_manager.rs`, `src/sherpa_ffi.rs`, `src/ort_models.rs`, `src/audio_pipeline.rs`):
  - **Peel Listen 1 (71 MB INT8)** — **30.6× RT**, **366 MB RSS** (native `sherpa-onnx-c-api.dll` FFI + exact `_tidy()` detokenizer)
  - **Sherpa Parakeet TDT 0.6B v2 EN** — **7.6× RT**, **5.9% WER**
  - **Kirinki-110M (193 MB ONNX INT8)** — **19.1× RT**, **328 MB RSS** (native `ort` dynamic load)
  - **Telegram TinyASR INT4 (38 MB)** — **3.6× RT streaming**, **80 MB RSS** (native Rust AVX-512)
  - **Minko Voice Isolation (`voicelock_pit_int8.onnx`)** — optional addon (0.5× RT laptop CPU, OFF by default)
- **Headless HTTP + Threaded SSE Server** (`http://127.0.0.1:5520`):
  - `GET /health`, `GET /events` (SSE), `POST /stt/start`, `POST /stt/audio` (raw PCM16), `POST /stt/pause|resume|flush|stop|scene`, `GET /models`, `GET /bibles`, `GET /devices`, `GET /status`, `GET/POST /config`.
- **Packaged FreeShow Smart Svelte Components** (`svelte/` + `svelte/manifest.json`):
  - Live Transcript (`AISidebar.svelte`), Summary Notes (`AILayout.svelte`), Detection Queue (`AIContent.svelte`), Activity Timeline (`AITabs.svelte`), Smart Monitor (`AIInfo.svelte`), `SmartSession.svelte`, `SuperSmartOverlay.svelte`, `SmartSettings.svelte`, `SmartModelsTab.svelte`, `SmartTabs.svelte`, `AutoScriptureOptions.svelte`, `RichNoteEditor.svelte`.
- **Auto-starts on FreeShow launch** once installed, stops cleanly on exit.
