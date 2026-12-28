[Español (diario completo)](HOJA_DE_RUTA.md) · **English**

# Streamingo — Roadmap

This is a **summary** as of version 1.9.2 (December 2026). The [Spanish document](HOJA_DE_RUTA.md) is the full work
diary: it records how things stood on each date, how each feature was tested and the numbers measured.

## Done

- **Engine:** capture, compositing and encoding on the GPU; one encode for all destinations; Twitch, Kick, YouTube and
  any RTMP/RTMPS server at once; vertical 9:16 at the same time; H.264, HEVC and AV1; adaptive bitrate; stream delay.
- **Robustness:** a mic, camera, audio output or graphics card that fails comes back without stopping the stream
  (measured by simulating the failures); reconnection per destination; a report after each session. In a 4-hour run
  against a local receiver: 0 dropped frames, 0 reconnections and stable memory (195–217 MB), with 3 unexplained brief
  video stutters.
- **Recording:** MP4 that survives a power cut, pause, instant replay, its own codec and bitrate, one track per audio
  input, vertical recording.
- **What was missing compared to OBS:** source groups, stinger transitions, studio mode, multiview, projectors, scene
  collections, profiles, audio and video filters, statistics, automatic scenes.
- **Community:** Twitch and Kick chat, on-screen chat with emotes, built-in alerts, music kept out of the Twitch VOD.
- **Product:** "Getting started" wizard, connection test, English and Spanish, menu bar, movable panels, installer,
  portable zip, signed updates, GPL v3 license, CI, and a [security audit](SECURITY_AUDIT.md).

## Still to be tested for real

- AMD and Intel graphics cards, Windows 10 and AV1. Everything so far has been tried on Windows 11 with an RTX 3080.
- HEVC to YouTube.
- That the Twitch VOD really comes out without the music marked as "Live only".

Can you try any of these? [Tell us how it went](https://github.com/sbitasdev/streamingo/issues).

## Ideas for later

- **Virtual camera**, to use Streamingo in Discord and video calls.
- **Automatic clips** of the moments with the most chat activity.
- **Its own web or phone panel**, instead of relying on obs-websocket decks.
- **Twitch Enhanced Broadcasting** (several qualities).
- **SRT and WHIP**, if a destination asks for them.
- **Plugins and scripts**, when there are people asking for them.
- **Windows code signing**, so SmartScreen stops warning. It needs a paid certificate.

None of these has a date. What people ask for in the [issues](https://github.com/sbitasdev/streamingo/issues) sets the
order.
