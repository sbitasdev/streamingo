[Español](ARQUITECTURA.md) · **English**

# Streamingo — Architecture

A native live-streaming app for Windows, in Rust, that replaces OBS + Aitum Multistream + Social Stream Ninja with a
single program. **Written from scratch.**

## Principles

1. **Video never touches the CPU.** Capture, compositing, preview and encoding share D3D11 textures on the GPU.
2. **Encode once, send to everyone.** One encoder per canvas; each RTMP destination has its own thread and queue.
   A slow or dropped destination discards its own frames and reconnects by itself.
3. **Don't redraw what doesn't change.** The compositor only redraws a canvas when a source brings a new frame.
4. **Compatible with what you already have.** HTML overlays work as web sources, and Streamingo speaks a subset of
   **obs-websocket v5**, so existing decks and OBS tools keep working.
5. **Few dependencies.** No ffmpeg, no CEF, no Electron. Everything uses Windows APIs through the `windows` crate.

## Pieces

| Piece | Windows API | Notes |
|---|---|---|
| GPU device | D3D11 (+ DXGI) | A single multithreaded `ID3D11Device` shared by everything |
| Screen and window capture | Windows.Graphics.Capture | Works for borderless-window games. No yellow border (`IsBorderRequired = false`) |
| Camera | Media Foundation Source Reader | With `IMFDXGIDeviceManager`, to receive textures. Works with NVIDIA Broadcast (virtual camera) |
| Web sources | WebView2 with `CompositionController` → `GraphicsCaptureItem.CreateFromVisual` | Transparent background, frames straight to D3D11 |
| Images and text | WIC / DirectWrite | |
| Compositor | Own HLSL shaders | Crop, scale, opacity and transitions. NV12 output for the encoder |
| Video | Hardware Media Foundation: H.264, HEVC and AV1, depending on the card (tested with NVENC) | CBR, keyframe every 2 s; H.264 in High profile |
| Audio input | WASAPI: mic + **per-process loopback** (`AUDIOCLIENT_PROCESS_LOOPBACK`) | Per-application audio: game, launcher, Discord, music |
| Mixer | Own, f32 at 48 kHz | Volume, mute, meters and tracks (music kept out of the VOD) |
| AAC | Media Foundation AAC Encoder | 160 kbps stereo |
| Output | Own RTMP/RTMPS (handshake, AMF0, chunks, FLV) | RTMPS with `rustls` (Kick requires it) |
| Recording | Own fragmented MP4, no re-encoding | Playable even if the power goes out |
| Interface | Native Win32 window and panels + preview (D3D11 swapchain) | Drawn in the app's colors |
| Chat | Twitch (IRC over WebSocket) + Kick (Pusher WebSocket) | Replaces SSN. One panel and one on-screen chat source |
| Remote control | obs-websocket v5 server (subset) | Scenes, streaming, recording, source capture, events |

## Threads

```
capture (WGC, per source) ──┐
camera (MF, per source) ────┼─> last frame per source ─> compositor (60/30 fps) ─> NV12 ─> H.264 ─┐
web (WebView2 → WGC) ───────┘                                    │                                 ├─> fan-out ─> destination 1 (thread, queue)
                                                                 └─> preview                       │              destination 2 (thread, queue)
audio (WASAPI, per input) ─> mixer (10 ms) ─> AAC ─────────────────────────────────────────────────┘              recording
```

## Settings

`%APPDATA%\Streamingo\config.json`: scenes, sources, destinations and options. **Stream keys** are kept apart, encrypted
with DPAPI (`CryptProtectData`) in `%APPDATA%\Streamingo\secrets.bin`. They are never written in the clear or logged.

## Milestones

Status in 1.9.2: H0–H7 done. Chat is shown in a panel of the interface (Twitch IRC and Kick over Pusher) and in its own
source for the canvas. Added beyond the plan: right-click editing of scenes, sources and mixer (`editor.rs`), adaptive
bitrate (`abr.rs`), choosing a specific mic, filters and chroma key in the shader, its own on-screen chat and alerts
(`overlay.rs`, `alerts.rs`, `emotes.rs`), global hotkeys (`hotkeys.rs`), instant replay, scene fades, limiter and signed
self-updates (`update.rs`, `firma.rs`, `scripts/publicar.ps1`). Web sources were solved as planned (composition Visual +
WGC). Deviations: the interface is native Win32 instead of WebView2 panels, to keep it light; the OBS importer came
earlier than planned.

- **H0. Base:** Cargo workspace, log in `%LOCALAPPDATA%\Streamingo\logs`, settings, `--selftest` CLI.
- **H1. Stream something:** capture the monitor → hardware H.264 → RTMP to Twitch in test mode
  (`?bandwidthtest=true`). No interface.
- **H2. Audio:** mic + per-process loopback, mixer, AAC and A/V sync.
- **H3. Scenes:** compositor with several sources, camera, images and a **web source spike** with real overlays.
- **H4. Multistream and recording:** Twitch + Kick (RTMPS) reconnecting at 1-2-4-8-10 s, per-destination queues,
  fragmented MP4.
- **H5. Interface:** window, preview, scene and source editor (drag and resize), hotkeys, stream and record.
- **H6. Integrations:** obs-websocket v5 (for phone decks and scripts), Twitch and Kick chat, chat source.
- **H7. Extras:** vertical 9:16 canvas, adaptive bitrate, automatic device recovery, importing scenes from OBS.

## Risks and limits

- **Web sources without CEF:** WebView2 has no official off-screen rendering, so its `Visual` is captured with WGC. It
  works well, but it depends on Windows and WebView2 continuing to allow it.
- **Pages run at the canvas frame rate:** Chromium draws them at the monitor's refresh rate, and on a 144 Hz one more than
  half of that work was wasted. They are capped with `--fake-vsync-rate` (`source_args` in `web.rs`). It isn't a documented
  option: if it goes away, pages still work, but cost what they used to.
- **Games in exclusive full screen:** WGC can't capture them; OBS uses a hook. Borderless works.
- **Twitch Enhanced Broadcasting** (multitrack): out of scope for now.
