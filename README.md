# FreeShow Smart

Standalone native Rust AI Smart module for [FreeShow](https://freeshow.app/) — completely separate from FreeShow's core bundle so it runs with minimal RAM (~80 MB active on TinyASR), zero Electron renderer stalls, and clean one-click install/update/uninstall from FreeShow.

## Features

- **Native Rust TinyASR (AVX-512)**: ~6.7× RT on 2 CPU threads with ~80 MB active RAM and built-in Silero VAD.
- **Native ONNX Runtime (Dynamic `onnxruntime.dll`)**: Supports **Kirinki-110M** (Parakeet-TDT-110M English dictation) and **Minko Voice Isolation** (`voicelock_pit_int8.onnx`).
- **Auto-Detects Existing Models**: Scans `%APPDATA%\freeshow\bin\` immediately on startup — models you already downloaded in FreeShow (`peel-listen-1`, `tinyasr-en`, `kirinki-110m`, `sherpa-parakeet-v2-en`, `cohere-nano-q4`, `earshot-nano-q4`, `minko-voice-isolation`, `gtcrn-denoiser`, `dpdfnet-denoiser`, `yamnet-scene`, `wespeaker-voice-lock`, `brain-qwen25-05b`, `brain-qwen3-06b`) are ready with **zero re-downloading**.
- **Standalone Web UI** (`http://127.0.0.1:5520`): Live Transcript & Scriptures, Models, Notes archive, and Native Settings.
- **Zero-Lag Scripture Engine**: Reads local FreeShow `.fsb` Bibles and projects live via FreeShow's REST API (`http://127.0.0.1:5506`).
- **Disk-Backed Notes**: Streams transcripts directly to `%USERPROFILE%\Documents\FreeShow\Notes\*.txt` and caps RAM usage so multi-hour sermons never slow down.

## CLI Usage

```powershell
# Run standalone daemon + Web UI on http://127.0.0.1:5520
.\freeshow-smart.exe

# Benchmark TinyASR or Kirinki-110M against a 16 kHz mono WAV
.\freeshow-smart.exe --bench pastor8.wav --engine tinyasr
.\freeshow-smart.exe --bench pastor8.wav --engine kirinki

# Benchmark Minko Voice Isolation (voicelock_pit_int8.onnx)
.\freeshow-smart.exe --bench-minko pastor8.wav
```

## Module Manifest

FreeShow checks `module.json` and GitHub Releases (`odion-cloud/freeshow-smart`) to install, update, and uninstall this module cleanly inside `%APPDATA%\freeshow\modules\freeshow-smart\`.
