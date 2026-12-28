[Español](README_TECNICO.md) · **English**

# Streamingo · technical documentation

> Looking for what Streamingo is and how to download it? That's in the [README](README.en.md). Here are the details: what
> each feature does, measured usage, commands, how it's published and how to build it.

A native live-streaming app for Windows, in Rust: capture, compositing, encoding and multistreaming on the GPU.
The design is in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md); what's done and what's left, in
[docs/ROADMAP.md](docs/ROADMAP.md). The code, its comments and the command-line options are in Spanish.

## What it does

- **Multistream**: Twitch and Kick (RTMPS) at once from a single encode. Each destination reconnects by itself (1, 2, 4,
  8 and then every 10 s) without affecting the others. It replaces Aitum Multistream.
- **Scenes** with screen, window or game sources (by executable; they hook on when the program opens), camera, images,
  colors, **text** and **web pages** (your `localhost` overlays, VDO.Ninja…) with a transparent background and custom
  CSS.
- **Text** with whatever font, size, color, outline and alignment you want, typed in or **read from a file** (it updates
  when the file changes: "now playing", counters). It sits in a fixed box: if it grows, it doesn't stretch.
- **Scenes inside scenes** (Add → Scene): build the "Camera" with its frame once and put it in every scene you like;
  change it and it changes everywhere. It can be moved, scaled, rotated, flipped and made transparent like any source
  (cropping and filters on the item that places the scene are not applied). Streamingo won't let you put a scene inside
  itself.
- **Image slideshow**: every image in a folder, every few seconds, looping or shuffled, fitted without distortion.
- **Video or audio from a file** (mp4, mkv, mov, webm, mp3…), looping or once, decoded on the GPU. Its sound shows up in
  the mixer as one more input (volume, filters, headphones). It only plays while visible and starts over each time the
  scene appears; **Restart** plays it again (also from obs-websocket).
- **Dark, adjustable interface**: dark theme with a matching title bar, buttons with icons, segmented audio meters
  (green, yellow, red) and chat in each user's color. Panels are resized by dragging the gap between them, and the layout
  is remembered in `%APPDATA%\Streamingo\interfaz.json`, as are the window's position and size.
- **Menu bar** at the top, as in any Windows program: **File** (profiles, collections, import from OBS, recordings and
  reports folders, exit), **Edit** (undo, redo and whatever applies to the selected source), **View** (panels, studio
  mode, multiview, projectors, statistics and capture), **Tools** (Settings, Keys and destinations, On-screen alerts,
  hotkeys, automatic scenes and language) and **Help** (Getting started, check for updates, report a problem and About).
  It's drawn in the app's colors and opens the same dark menus as right-clicking, which is still there; Alt or F10
  selects it with the keyboard (arrows, Enter, Esc) and Alt+letter opens its menu. Reopening **Getting started**
  overwrites nothing: your choices come in as a new profile and a new collection, and the current ones are saved first
  (plus a copy of `config.json` in `config.json.antes-de-primeros-pasos`). It lives in `ui/barra.rs`.
- **Profiles** (File → Profile), as in OBS: each one stores video, bitrate, destinations, recording, chat, hotkeys and
  alerts, and combines with any scene collection. They live in `%APPDATA%\Streamingo\perfiles` and can be **exported and
  imported** as a `.json` file that never carries stream keys or chat sessions (those are encrypted separately in
  `secrets.bin`); destination addresses are exported without user or password, and neither the recording folder nor
  files with a path on this PC are included. When importing one, Streamingo tells you which destinations need their key.
  Logic and tests in `profiles.rs`.
- **Panels wherever you want**: there's a column on each side of the preview and a strip below, and each has rows with
  one or several panels. Drag a panel by its title and drop it on another: near its left or right edge it goes beside it,
  and above or below it makes a new row (in the bottom strip, beside it except near the top or bottom). On the edges of
  the preview it creates that column or the strip. The line marks where it will land: vertical, beside; horizontal, new
  row. The gaps change width and height. Right-click a title to hide it, show the hidden ones, move the column to the
  other side (or swap the two), **Panels in two columns** or **Reset panels** (also in **View** in the menu bar and in
  **Panels** in the preview's menu). In a narrow column the mixer puts each input on two lines, and with **Vertical
  mixer** (in **View** or in the mixer's "⋯") the meters and faders run bottom to top, side by side.
- **Settings without JSON**: **Tools → Settings…** for resolution, fps, video, audio and recording bitrate, adaptive
  bitrate, transition length, recordings folder and instant replay. Everything is checked before saving.
- **Editing in the interface**: right-click Scenes or Sources to add (screen, window, camera, image, color, web or a
  source from another scene), reorder, rename, fit to the canvas, crop, change properties and remove. Each source opens
  the same menu with its "⋯". Sources also have **Rotate and flip** (90°, 180°, any angle and mirror). On web sources,
  **Custom CSS…** opens it in Notepad and applies it every time you save. Sources are dragged and resized in the preview
  (Shift to distort) and cropped with **Alt + drag** from the edge you want to remove. A click without dragging moves
  nothing, the arrow keys move 1 px (10 with Shift) and **Ctrl+Z / Ctrl+Y** undo and redo scene and source changes.
- **Per-source filters** (right-click → Filters): brightness, contrast, saturation, gamma, **chroma key** for a green
  screen (or any color), **image mask** (round camera, frames; by transparency or brightness), **scroll** (moving
  captions), **blur** (Gaussian, 1 to 100 px, also to blur a background), **sharpen** and **color table (LUT)** as
  `.cube` or 512×512 PNG like OBS's, with its intensity. All on the GPU.
- **Per-application audio** (game, launcher, Discord, music, overlays) plus mic and desktop, with a **volume slider** as
  in OBS (wheel: 1 dB; double click: 0 dB) and mute. Any input can be **heard through your headphones**, on the output
  you pick in **Listen through**; the mixer marks it with an icon. Desktop sound only if that output isn't the Windows
  default (otherwise it would hear itself). You can choose a specific mic (e.g. NVIDIA Broadcast). Click an input's name
  in the mixer to pick the mic, set volume in dB, rename, add or remove inputs, and give them **noise suppression**
  (RNNoise, the same as OBS's filter), **noise gate** or **compressor** and **delay** (up to 2 s, to line up the mic with
  the camera), even while live (inputs that don't change aren't interrupted).
- **Adaptive bitrate**: if your upload can't keep up, quality goes down instead of the stream breaking, and comes back
  by itself when the connection clears. Tested against a receiver limited to 3000 kbps: it goes from 6000 to about 3000
  without losing frames. It also affects the recording while it lasts; turn it off in **Settings**.
- **MP4 recording** without re-encoding, still playable if the power goes out. It can be **paused** (right-click
  **Record**, with a hotkey or from obs-websocket) without splitting the file or leaving gaps.
- **Instant replay**: the last 30 s of the stream in memory (turned on automatically when streaming) and a hotkey to save
  them as an MP4 clip. Right-click **Record** to turn it on, save it or give it a hotkey.
- **Global hotkeys** that work with the game in front: scene, mute, stream, record and save replay. Right-click the scene,
  the mixer input or the buttons. Ending the stream with a hotkey requires pressing it twice.
- **Scene transitions**: cut, fade, slide and wipe, in any direction and with any length (scenes menu → Transition).
  Also from obs-websocket. A **limiter** on the audio mix keeps peaks from distorting.
- **Updates itself**: see below.
- **Hard to break by accident**: opening it twice brings up the window that was already there (never two streams), a
  daily copy of the settings in `%APPDATA%\Streamingo\copias` (if `config.json` gets damaged, it recovers by itself) and
  unexpected failures are logged with their trace.
- **obs-websocket v5 compatible**: phone decks and scripts made for OBS work unchanged. It always asks for a password:
  the one OBS has or, if there's none, one Streamingo creates. View it, copy it, change it and turn the server off in
  **Settings → Remote control**. If OBS has authentication turned off, turn it on: that's the only way a deck will send
  the password.
- **Imports your OBS collection** with scenes, sources (text and media too), rotation and flips, audio and video filters
  (noise suppression, gate, compressor, gain, chroma key, color correction, mask, scroll, sharpen and LUT), audio, audio
  monitoring, transition, destinations and hotkeys (scenes, mute, stream, record and replay). Whatever Streamingo doesn't
  have is listed when it finishes. It's offered the first time you open Streamingo, and later it's in the Scenes menu
  (**Import from OBS…**).
- **Twitch and Kick chat** in a panel. Right-click the chat to set your channels; reading needs no account.
- **Write in the chat** from the box below it (Enter sends) to Twitch, Kick or both (**Write to**). You log in with your
  account once (right-click → **Log in to Twitch / Kick**) and Streamingo remembers it, encrypted with your Windows user.
  You need your own application on each site (registered once, for free):
  - Twitch: dev.twitch.tv/console → Register Your Application, with redirect URL `http://localhost`, category Chat Bot and
    client type **Public**. Streamingo asks for its Client ID, opens `twitch.tv/activate`, and you enter the code shown in
    the chat.
  - Kick: kick.com/settings/developer (requires 2FA), with callback address `http://localhost:4467/callback` and
    permissions to read user, read channel and write to chat. Streamingo asks for its Client ID and Client Secret and
    opens the browser for you to accept.
- **Studio mode** (scenes menu or right-click the preview): what you edit is on the left and isn't seen live; the live
  output is on the right with a red frame. Send it over with **Go live** (with the transition; also with a hotkey or from
  obs-websocket). When you turn studio mode off, what was live stays live.
- **Projector**: right-click the preview to see the live output full screen on another monitor or in a separate window
  (Esc closes it).
- **Status bar** with fps, Streamingo's CPU and, when live, each destination's state and the bitrate.
- **Its own on-screen chat** (Add → On-screen chat): both chats together in a transparent source, without Social Stream
  Ninja, with **emotes as images**: Twitch's, Kick's, and 7TV's and BetterTTV's (global and your channel's, downloaded
  when connecting). It's a local page, `http://127.0.0.1:4466/chat?max=12&fade=60&size=22` (`fade` in seconds, 0 = they
  never disappear; `nocolon` removes the colon after the name), so you can restyle it with **Custom CSS…**.
  `streamingo run --chat-demo` shows it with sample messages.
- **Vertical 9:16 streaming** (TikTok, Shorts): right-click Scenes → **New vertical scene**, which already comes with your
  horizontal scene inside over a background; it's edited like the others, on a vertical canvas. In **Keys and
  destinations** you add destinations and tick "9:16" on the ones that should get it. "Start stream" sends both at once,
  with the same audio; vertical resolution and bitrate are in **Settings**.
- **Alerts without Social Stream Ninja**: Streamingo reads followers, subscriptions, resubs, gift subs, bits, raids and
  Kicks from Twitch and Kick, shows them in the chat panel and relays them, along with the chat, at
  `ws://127.0.0.1:4466/api` with the same fields as SSN's API (`type`, `chatname`, `chatmessage`, `event`, `meta`…). Just
  change the WebSocket address in alerts, goals or command bots made for SSN. Twitch followers require having logged in to
  Twitch in the chat (`moderator:read:followers` permission).
- **Its own on-screen alerts** (Sources → Add → **On-screen alerts**): a transparent web source the size of the canvas,
  `http://127.0.0.1:4466/alertas` (`?pos=top|center|bottom&size=46`). Each alert comes in with an animation, stays for its
  duration and leaves; those arriving at once wait in a **queue** (in `alerts.rs`, inside Streamingo) with a pause in
  between, so they never overlap. Out of the box they have a drawing per type, a chime made with WebAudio and the app's
  colors (pink `#F8387F` and navy `#131F38`), with text in the app's language. Change them without touching JSON in the
  **On-screen alerts** window (right-click the chat, or **Alerts…** on the source): the type on the left and its settings
  on the right (enabled, text with the placeholders `{user}`,
  `{months}`, `{amount}`, `{viewers}`, `{message}`, `{platform}`; image or GIF; sound; volume; duration and minimum bits,
  Kicks, viewers or gift subs). Images and sounds picked with **Choose…** are copied to `%APPDATA%\Streamingo\alertas\`
  (the relative path is stored), so the alert keeps working even if the original is deleted or moved; you can also paste
  an `https://` address. Below, a **preview** with a small canvas shows the selected type's alert with what's typed in,
  even unsaved, and plays through the speakers (the **Sound** switch mutes it). The preview has its own WebView2 browser,
  which the web sound capture doesn't pick up: it doesn't appear on the canvas or on stream (although, like any sound from
  the speakers, it does go into the desktop sound if you capture it). **Test on the canvas** does put it in the scene (and
  on stream, if you're live). It's stored in `config.json`, under `"alerts"`:

  ```json
  "alerts": { "bits": { "min_amount": 100, "text": "{user} drops {amount} bits!", "image": "C:\\gifs\\bits.gif",
                        "sound": "C:\\sounds\\cash.mp3", "volume": 60, "duration_ms": 7000 },
              "follow": { "enabled": false }, "gap_ms": 800 }
  ```

  Each alert's image and sound are served at `/alertas/media/<n>/<image|sound>` (`n` is the alert's number: only the files
  it carried, never a path from the address). The preview is `/alertas?preview=1`. `streamingo run --alertas-demo` fires a
  test alert of each type, one after another, to see them on the canvas.
- It only redraws the canvas when something changes.

## Measured usage

An imported scene (background, 4 web overlays and SSN chat), streaming at 1080p60 6000 kbps to a local receiver **and
recording at the same time**, RTX 3080:

| | CPU (one core) | Private memory | Threads |
|---|---|---|---|
| Streamingo | **3.1%** | 225 MB | 91 |
| Its web overlays (WebView2) | 13.3% | 487 MB | 339 |

A steady 60 fps, 0 dropped frames. Measured with version 1.4 and not repeated since; in 1.9.2 the executable takes 7.7 MB
and the installer 4.7 MB. Streamingo and its web overlays are counted separately: the total is the sum. With the overlay
server off, the scene was almost still; with animated overlays the compositor redraws more, although each draw costs
hundredths of a millisecond.

### Compared with OBS

The same scene in both, recording at 1080p60 and 6000 kbps with NVENC, without streaming, on an RTX 3080 with a 144 Hz
monitor. Every process of each program is added up, including the ones for web pages:

| Scene | | OBS 33.0.3 | Streamingo |
|---|---|---|---|
| 4 animated web pages | CPU (one core) | 32.8% | **20.1%** |
| | Private memory | 928 MB | **556 MB** |
| A video and an image | CPU (one core) | 26.7% | **8.2%** |
| | Private memory | 1042 MB | **279 MB** |

The first is the average of 3 runs of 1.9.3 and the second, of 2 runs of 1.9.2. They are few and from a single PC: take them
as a guide. Up to 1.9.2, pages were drawn at the monitor's refresh rate and that first case cost 43% of a core; since
1.9.3 they run at the video's frame rate.

## Moving from OBS to Streamingo

1. [Download Streamingo](https://github.com/sbitasdev/streamingo/releases/latest) or [build it](#build-it-yourself).
2. **Close OBS** (they share the obs-websocket port) and open `streamingo.exe`.
3. The first time, it asks whether to bring your OBS setup and, separately, whether to copy the stream keys (encrypted
   with your Windows user, never shown). Also from the console: `streamingo import-obs [--claves]`. If the collection uses
   files from other computers on the network, it asks before opening them (in the console, `--carpetas-de-red`).
4. Check the scenes in the preview. The importer brings the same mic OBS was using.
5. Test on Twitch without going public: in **Keys and destinations** add `?bandwidthtest=true` to the end of the Twitch
   key, turn Kick off and stream for a minute. Look at it in Twitch Inspector and remove `?bandwidthtest=true` afterwards.

Settings are in `%APPDATA%\Streamingo\config.json` (**Settings → Open config.json**) and the log in
`%LOCALAPPDATA%\Streamingo\logs\streamingo.log`.

## Updates

When it opens (and every 6 hours) Streamingo checks whether there's a newer version. If there is, an **Update to vX.Y.Z**
button appears next to the status bar. It never updates while live or recording. There are two ways:

- **Installer and portable:** it reads `latest.json` from the latest GitHub release, checks its signature, downloads the
  executable, checks its SHA-256 and swaps it for the current one.
- **From a clone of this repository:** it looks for a newer `vX.Y.Z` tag on the remote, brings the code
  (`merge --ff-only`), rebuilds in the background and restarts Streamingo. If there are uncommitted local changes, or the
  branch has diverged, it touches nothing and says so.

To publish a version, with a clean tree:

```powershell
.\scripts\publicar.ps1 1.0.1
```

The script bumps the number in `Cargo.toml`, runs the tests, builds, signs, packages, commits, tags `v1.0.1`, pushes it
and creates the GitHub release (it needs `gh`, Inno Setup and Python). You can also update by hand with
`streamingo update` (or check with `streamingo update --check`).

**Signature.** `latest.json` is signed (see `src/firma.rs`) and installed copies accept nothing without that signature.
The keys are created only once, with the executable built from the repository:

```powershell
.\target\release\streamingo.exe firma nueva E:\ | Out-Host
```

The main key goes to `%USERPROFILE%\.streamingo-firma\principal.key` (only your Windows user can open it). The backup key
goes unencrypted to the folder you choose: keep it off the PC. The public ones are written to `src/claves_firma.txt`, which
must be committed. If the main key is lost, publish with the backup by putting its path in `STREAMINGO_FIRMA_CLAVE`, and
change the keys in that version. **Without either of them, nobody will be able to update automatically.**

Each version comes in two forms, in `dist\` and in the GitHub release:
- **Installer** (`Streamingo-X.Y.Z-instalador.exe`, made with [Inno Setup](https://jrsoftware.org/isinfo.php)): installs
  for your user only, without asking for an administrator, in `%LOCALAPPDATA%\Programs\Streamingo` (or the folder you
  choose), in English or Spanish, with Start menu and desktop shortcuts (ticked by default) and an uninstaller. When
  uninstalling it asks whether to delete the settings too (no by default; silently, only with `/BORRARDATOS=si`). It's
  made with `.\scripts\instalador.ps1 X.Y.Z` (needs `winget install JRSoftware.InnoSetup`).
- **Portable zip** (`Streamingo-X.Y.Z.zip`): unzip and open, nothing to install.

## Commands

```powershell
streamingo                                         # the application
streamingo import-obs [--coleccion X] [--perfil Y] [--salida file] [--claves] [--carpetas-de-red]
streamingo run --config scene.json --secs 10 --snapshot canvas.png --record [--rtmp url] [--ws] [--switch scene] [--replay] [--chat-demo] [--alertas-demo]
streamingo selftest --secs 10 --flv test.flv --mic --app Discord.exe
streamingo sink --port 1935 --dir folder [--kbps 3000]    # local RTMP receiver (with a simulated slow upload)
streamingo devices                                 # cameras, monitors and mics
streamingo update [--check]                        # brings the latest published version and rebuilds
streamingo chat twitch:channel kick:channel        # shows the chat in the console
streamingo probe file.mp4                          # decodes a whole video and counts frames and gaps
cargo test                                    # about 260 tests (RTMP, FLV, MP4, GPU compositor, mixer, settings…)
```

`import-obs`: `--coleccion` is the scene collection, `--perfil` the profile, `--salida` the output file, `--claves` also
copies the stream keys and `--carpetas-de-red` allows files on other computers of the network.

## Build it yourself

You need 64-bit Windows, [Rust](https://rustup.rs) and Visual Studio's C++ tools (the Rust installer asks for them).

```powershell
git clone https://github.com/sbitasdev/streamingo
cd streamingo
cargo build --release
```

The executable ends up in `target\release\streamingo.exe`.

## Pending

- Games in exclusive full screen: Windows capture can't see them (OBS injects itself into the game for that); borderless
  works.
- Not tested on real machines: AMD and Intel graphics, Windows 10 and AV1. Testing is done on Windows 11 with an RTX 3080.

## License

GPL v3 or later: see [LICENSE](LICENSE), the [terms of use](TERMS.md) and the [privacy policy](PRIVACY.md). The libraries
it uses keep their licenses: `python scripts/avisos.py` generates `AVISOS-TERCEROS.txt`, which ships in the zip and the
installer, and `cargo deny check` (also in CI) checks that they are all compatible.
