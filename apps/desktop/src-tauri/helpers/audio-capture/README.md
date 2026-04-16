# discovery-audio-capture

Swift CLI that captures macOS system audio via ScreenCaptureKit and pipes raw PCM f32 to stdout.

## Build

```bash
cd apps/desktop/src-tauri/helpers/audio-capture
swift build -c release
```

Binary lands at `.build/release/discovery-audio-capture`.

## Usage

The Rust side spawns this as a subprocess. It is not meant to be run interactively.

- **stdout**: raw f32 PCM samples (little-endian, mono)
- **stderr**: status messages (`SAMPLE_RATE:48000`, `STATUS:capturing`, errors)
- **stdin**: reading a line (or EOF) triggers a clean exit

## Requirements

- macOS 13+
- Screen Recording permission (System Settings > Privacy & Security > Screen Recording)

## Test standalone

```bash
.build/release/discovery-audio-capture 2>/tmp/audio-status.txt | head -c 10000 > /tmp/audio-raw.pcm
cat /tmp/audio-status.txt
```
