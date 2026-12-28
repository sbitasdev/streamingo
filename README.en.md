<p align="center"><a href="README.md">Español</a> · <b>English</b></p>

<p align="center">
  <img src="res/marca/icono-256.png" width="150" alt="Streamingo">
</p>

<h1 align="center">Streamingo</h1>

<p align="center">
  <b>Stream like a pro. Your PC won't even notice.</b><br>
  The free live-streaming app for Windows that goes live on Twitch, Kick and YouTube at the same time, records your
  best moments and has your chat and alerts built in. All in one lightweight program, in English and Spanish.
</p>

<p align="center">
  <a href="https://github.com/sbitasdev/streamingo/releases/latest"><img src="https://img.shields.io/badge/Download_for_Windows-free-ff3d8b?style=for-the-badge&logo=windows&logoColor=white" alt="Download for Windows"></a>
</p>

<p align="center">
  Truly free · No ads · No accounts · No telemetry · Free software · In English and Spanish
</p>

<p align="center">
  <img src="docs/capturas/streamingo-en.png" alt="Streamingo with a game, camera, chat and alerts on the canvas" width="900">
</p>

---

## Why Streamingo?

### 🪶 Genuinely lightweight
It captures, mixes and encodes on the graphics card. Streaming at 1080p 60 fps **while recording**, Streamingo uses
around **3% of one CPU core** and 225 MB of memory. Web overlays are extra, as in any streaming program: four of them
added 13% of a core and 487 MB. Measured with version 1.4 on an RTX 3080
([the numbers](README_TECHNICAL.md#measured-usage)).

### 🧩 All in one, no plugins
Multistreaming, Twitch and Kick chat, alerts, vertical format for TikTok and Shorts, instant replay… What used to take
three programs and several plugins is built in and works out of the box.

### 🛟 Built not to let you down live
If a destination drops, it reconnects by itself without cutting off the others. If your connection struggles, quality
goes down for a moment instead of the stream breaking. If the power goes out, your recording is still playable. And if
something fails, it tells you clearly.

### 🔁 From OBS to Streamingo in a minute
Bring your scenes, sources, filters, audio, hotkeys and destinations from OBS in one click. Your overlays and your
phone deck keep working: Streamingo speaks obs-websocket.

---

## Everything your stream needs

<table>
<tr>
<td width="50%" valign="top">

### 📡 Stream everywhere
- **Twitch, Kick, YouTube** and any RTMP server, **all at once** and with a single encode.
- **Vertical 9:16** at the same time, for TikTok, Shorts and Reels.
- **H.264, HEVC and AV1** with your graphics card's encoder (NVIDIA, AMD or Intel).
- **Adaptive bitrate** and a **connection test** with Twitch that tells you what quality your upload can handle.
- **Stream delay** against stream sniping.

</td>
<td width="50%" valign="top">

### 🎬 Record and clip
- **MP4 recording** with its own bitrate and codec, which you can **pause** without splitting the file.
- **Instant replay**: save the last few seconds with a hotkey.
- **Vertical recording** alongside the horizontal one.
- **Each audio on its own track**, ready to edit.
- **Music-free VOD**: record without whatever you mark as "live only".

</td>
</tr>
<tr>
<td valign="top">

### 🎨 Scenes your way
- Screen, window or **game** (hooks on by itself when it opens), camera, images, video, text and **web overlays**.
- **GPU filters**: chroma key, masks, blur, color correction, LUT…
- **Transitions**: fade, slide, wipe or your own video (*stinger*).
- **Automatic scenes**: switches by itself when you open or close the game.
- **Studio mode**, **multiview**, source groups and scene collections.
- **Profiles** (like in OBS) you can export and import, never carrying your keys.
- A classic **menu bar** (File, Edit, View, Tools and Help), also with Alt.

</td>
<td valign="top">

### 🎧 Studio-grade audio
- **Per-application audio**: game, Discord and music, each with its own volume.
- **Noise suppression** (RNNoise), gate, compressor, **equalizer**, expander and **limiter**.
- **Listen through your headphones** to any input you want.
- **Per-input delay** to line up the mic with the camera.

</td>
</tr>
<tr>
<td valign="top">

### 💬 Your community, front and center
- **Twitch and Kick chat together** in one panel, and write to both at once.
- Its own **on-screen chat** with Twitch, Kick, 7TV and BetterTTV **emotes**.
- Its own **on-screen alerts** for followers, subs, resubs, gift subs, bits, raids and Kicks: good-looking with zero
  setup, with your text, GIF and sound if you like (previewed in their window), and queued so they never overlap. No
  StreamElements, Streamlabs or Social Stream Ninja needed (and compatible with alerts made for SSN).

</td>
<td valign="top">

### ⌨️ Total control
- **Global hotkeys** that work with the game in front.
- Compatible with **obs-websocket**: your controllers, decks and OBS tools keep working.
- Live **statistics**, PNG canvas capture and a full-screen **projector**.
- **Panels** your way: in one or several columns, on the sides or below, with a horizontal or vertical mixer.

</td>
</tr>
</table>

<p align="center">
  <img src="docs/capturas/directo-en.png" alt="What your audience sees: game, camera, chat and an alert" width="640">
  &nbsp;
  <img src="docs/capturas/vertical-en.png" alt="The same scene in vertical for TikTok and Shorts" width="203">
</p>
<p align="center"><i>What your audience sees, horizontal and vertical at the same time.</i></p>

<p align="center">
  <img src="docs/capturas/paneles-en.png" alt="Streamingo with its panels in two columns" width="760">
</p>
<p align="center"><i>The same panels, in two columns. Drag them by the title and put them wherever you like.</i></p>

---

## Get started in two minutes

1. **[Download Streamingo](https://github.com/sbitasdev/streamingo/releases/latest)**: the **installer** (it doesn't ask
   for administrator rights) or the **portable** version, which you just unzip and open.
2. **Follow "Getting started"**: choose where you stream, paste your key, and pick your mic, your screen and the
   quality. If you come from OBS, bring your scenes as they are.
3. **Test your connection** (on Twitch, without going live) and Streamingo suggests the best quality for your upload.
4. **Press "Start stream".** You're live.

**What you need:** 64-bit Windows 10 or 11 and a graphics card with a video encoder (NVIDIA, AMD or Intel from recent
years). Web overlays use WebView2, which already comes with Windows.

---

## Frequently asked questions

<details>
<summary><b>Is it really free?</b></summary>

Yes. No paid version, no ads, no watermarks and no limits. Streamingo is free software ([GPL v3](LICENSE)).
</details>

<details>
<summary><b>What does it do with my data?</b></summary>

Nothing. There are no accounts and no telemetry: everything stays on your PC, and your stream keys are encrypted with
your Windows user. It only connects to what you ask it to (your platforms, the chat…). It's all in the
[privacy policy](PRIVACY.md).
</details>

<details>
<summary><b>I use OBS. Will I lose my scenes?</b></summary>

No. The first time you open Streamingo it offers to bring your OBS collection: scenes, sources, filters, audio,
transitions, hotkeys and destinations. The few things with no equivalent are shown to you in a list.
</details>

<details>
<summary><b>Does it work with full-screen games?</b></summary>

With **borderless window** games, yes, which is what most use today. *Exclusive* full screen can't be seen by Windows
capture; if your game uses it, switch it to borderless.
</details>

<details>
<summary><b>Can I stream in HEVC or AV1?</b></summary>

Yes, if your graphics card encodes them and your platform accepts them (YouTube does; Twitch and Kick, for now, only
H.264). You can also stream in H.264 and **record in HEVC** for higher-quality files.
</details>

<details>
<summary><b>How do I update it?</b></summary>

Streamingo looks for new versions when it opens and lets you know with a button next to the status bar; it never updates
while you're live or recording. Every update is signed and checked before it's installed. You can also download the new
installer and run it over the old one. Your settings, scenes and keys are kept.
</details>

<details>
<summary><b>Windows warns about an "unknown publisher". Is that normal?</b></summary>

Yes. The installer doesn't have a Windows signing certificate yet, since those cost money, so SmartScreen warns you.
Download it only from [this repository's releases](https://github.com/sbitasdev/streamingo/releases/latest); then,
"More info" → "Run anyway". If you prefer, you can [build it yourself](README_TECHNICAL.md#build-it-yourself).
</details>

<details>
<summary><b>What computers has it been tested on?</b></summary>

It's developed and tested on Windows 11 with an NVIDIA RTX 3080. AMD, Intel, Windows 10 and AV1 should work, but we
haven't tried them on a real machine yet. Do a test before an important stream, and if something fails,
[tell us](https://github.com/sbitasdev/streamingo/issues): it helps a lot.
</details>

---

## For the curious and for developers

Want to know how it works inside, see the measured usage or build it yourself? It's all in the
**[technical documentation](README_TECHNICAL.md)**.

## License

Streamingo is **free software** under the [GNU GPL v3 or later](LICENSE): use it, share it and modify it. If you
distribute your own version, it must say it comes from Streamingo and be published under the same license. See the
[terms of use](TERMS.md) and the [privacy policy](PRIVACY.md).

<sub>Streamingo is not affiliated with the OBS Project, Twitch, Kick or YouTube. Their names are trademarks of their
owners.</sub>
