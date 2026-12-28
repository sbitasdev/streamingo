[Español](SEGURIDAD.md) · **English**

# Streamingo security audit

Code reviewed: version 1.8.0 (`a6da3f0`), December 2026. The line numbers are from that version; the fixes are in the
commits given.

| Severity | Findings | Fixed |
|---|---|---|
| Critical | 0 | – |
| High | 2 | 2 |
| Medium | 3 | 3 |
| Low | 9 | 8 |

## How it was done and what is missing

- This audit is a **manual review** of 1.8.0. Afterwards, an **independent scan** with Claude Security reviewed all of
  1.9.0 without having read it: see "Second review" below.
- **How:** following each piece of untrusted data from where it comes in to where it's used. The findings come from
  reading the code.
- **What was tested:** almost all the fixes have tests (those that don't: 9, 14 and the exact cap on each download in
  11). In addition, with the app built, on a hidden desktop and with test settings: chat and alerts on the canvas, an
  outside website rejected by obs-websocket and by `/api`, a Node client that does connect, exporting a profile, importing
  a tampered one, and the `rtmp://` warning.
- **What was not tested:** a real stream, the real Kick login and the phone deck. CI with pinned actions now passes.
- **Not reviewed in depth:** the `unsafe` blocks for Direct3D, WASAPI and Media Foundation, Windows' decoders when given
  malicious video or image files, and what WebView2 does with pop-ups or permissions requested by a web source.

## Who can attack

| Attacker | Way in |
|---|---|
| A website open in the streamer's browser | `127.0.0.1` servers: obs-websocket (4455), chat and alerts (4466), Kick callback (4467) |
| Whoever controls the GitHub releases | Automatic update |
| Whoever hands over a profile "to import" | `profiles.rs` |
| A viewer | Names, messages and emotes in the chat and alerts |
| A malicious RTMP server, or someone on the network with `rtmp://` | RTMP/AMF responses, stream key |

A program already running as the Windows user is out of scope: it can read the keys (DPAPI opens them for that user) and
replace the executable without any help from Streamingo.

## High

### 1. Any website could control Streamingo through obs-websocket — FIXED (`5f51746`)

- **Where:** `src/obsws.rs:107` (the `Origin` isn't checked), `src/obsws.rs:45` (the password only comes from OBS's
  settings) and `src/ui/mod.rs:1027` (it always starts).
- **Attack:** someone who has never used OBS has the server without a password. Browsers let any page open a WebSocket to
  `127.0.0.1`, so a website open while Streamingo is running can:
  - take a picture of what's in the program output (`GetSourceScreenshot`, line 589);
  - if there's a text source in the scene, make it show a file from the disk (`SetInputSettings`, line 229) and read it in
    the capture;
  - overwrite the user's files with a PNG (`SaveSourceScreenshot`, line 594);
  - start streaming with the stored keys (`StartStream`, line 512).
- **Fix:** without a password, every `Origin` that isn't this PC is rejected. Programs don't send one (checked with
  Node 24, the deck's) and keep working. With a password, the password decides, so web-based controllers don't break.
  **One thing changes:** a web controller hosted on the internet no longer gets in without a password.
- **After 1.9.0:** there's always a password, and a switch in Settings (E in "Second review").

### 2. Updates were not signed — FIXED (`3030fdb`)

- **Where:** `src/update.rs:148-169` and `scripts/publicar.ps1:39-44`.
- **What was there:** the SHA-256 was checked before installing, over HTTPS with validated certificates, and the user
  confirms. But the hash is in `latest.json`, in the same release as the executable: it detects a broken download, not a
  malicious one.
- **Attack:** whoever gets hold of the GitHub account or a token with permission to publish uploads an executable and its
  hash, and runs code on every PC that accepts the update.
- **Fix** (`src/firma.rs`): `publicar.ps1` signs the version and the SHA-256 with an Ed25519 key that is never on GitHub.
  Streamingo carries the public keys inside (`src/claves_firma.txt`) and neither offers nor installs anything without a
  valid signature. Tested with the real executable and a local server: it refuses without a signature and installs with
  one.
- **Keys:** created by the owner on 22 December 2026 (main one on their PC, backup elsewhere). A copy built without public
  keys accepts no updates, and `publicar.ps1` refuses to publish without them.
- **Limits:**
  - 1.8.0 doesn't check signatures: the first version that includes this is still installed without that protection.
  - If both keys are lost, installed copies will never be able to update themselves again.
  - Whoever controls the release can't slip in an executable, but can keep new versions from being seen.
  - Copies run from a git clone (`update.rs:125`) still trust the tag.
- A second factor on GitHub is still needed: the installer and the zip downloaded by hand don't carry this signature
  (finding 13).

## Medium

### 3. An imported profile could take the stream keys — FIXED (`5a1915a`)

- **Where:** `src/ui/barra.rs:737` and `src/engine.rs:854` (the key is looked up only by the destination's name).
- **Attack:** someone shares "my 1440p profile" with a destination called `Twitch` that points to their server. The victim
  imports it, streams, and their Twitch key reaches the attacker. A destination called `chat.kick.secret` took Kick's
  secret key in the same way.
- **Fix:** if the name already has a key and the address isn't the one you had, the imported destination is renamed
  ("Twitch (importado)") and asks for its own.
- **It wasn't enough:** other paths remained (A in "Second review"). Closed after 1.9.0.

### 4. An imported profile could send the Windows credentials to another server — FIXED (`5a1915a`)

- **Where:** `src/overlay.rs:263` and `src/alerts.rs:415`; also the transition video and the recording folder.
- **Attack:** the profile sets `\\server\x.png` as an alert image. When the alert appears, Windows connects and tries to
  authenticate, and the attacker gets the user's NTLM hash. With the recording folder, they would also get the videos.
- **Fix:** when importing, only paths on a local disk, the `alertas` folder and, for alerts, web addresses are accepted.
  **One thing changes:** a recording folder on a NAS (`\\nas\…`) isn't imported; the current one stays.

### 5. A website could read the chat and the alerts — FIXED (`6ba39fb`)

- **Where:** `src/overlay.rs:320-392`: neither `Host` nor `Origin` was checked.
- **Attack:** a website opens `ws://127.0.0.1:4466/api`, or uses DNS rebinding to read `/events` and
  `/alertas/media/…`. It then knows which channel the visitor runs and reads their chat, their alerts and the alerts'
  files.
- **Fix:** every route requires `Host` to be this PC, and `/api` also a local `Origin`. Overlay pages opened as a file or
  from `127.0.0.1` keep working.

## Low

| No. | Finding | Where | Scenario | Status |
|---|---|---|---|---|
| 6 | The exported profile included the recording folder | `src/profiles.rs:162` | Sharing it reveals the Windows user name (`C:\Users\…`) | Fixed in `5a1915a` |
| 7 | The exported profile may include other full paths | `src/profiles.rs:162` | The same, with the transition video or an alert image typed by hand | Fixed in `4b97d4c`; an address typed by hand may still contain your data |
| 8 | An RTMP message that shrinks halfway made memory grow | `src/rtmp.rs:212` | A malicious RTMP server exhausts memory while live | Fixed in `b14beb5` |
| 9 | Unlimited WebSocket fragments | `src/ws.rs:113` and `238` | A local program exhausts memory before authenticating | Fixed in `b14beb5` |
| 10 | With `rtmp://` the key travels unencrypted | `src/ui/emision.rs:675` | Someone on the same wifi reads it. "New destination" suggests `rtmp://` | Fixed in `ff45f73`; see the note |
| 11 | HTTP responses with no size limit | `src/update.rs:189`, `src/chat.rs:382` | A compromised emote service exhausts memory | Fixed in `3394770` |
| 12 | A website can interrupt the Kick login | `src/chat_send.rs:323` | It calls `localhost:4467/callback` during those minutes. It can't steal the session: there's `state` and PKCE | Fixed in `93d702c` |
| 13 | The executable and the installer carry no Windows signature | `scripts/publicar.ps1`, `installer/streamingo.iss` | SmartScreen warns, and nobody can tell a fake copy apart | Pending: it needs an Authenticode certificate; the owner decides |
| 14 | CI uses third-party actions by tag and without `permissions` | `.github/workflows/ci.yml` | A compromised action runs with the CI token | Fixed in `899c48d` |

**Note on 10:** in 1.9.0 the default Twitch and YouTube addresses were still `rtmp://`. See B in "Second review".

**Note on 14:** pinned actions don't update themselves. Dependabot can propose the changes.

## Second review: independent scan of 1.9.0

December 2026, on `3693d67`. It read all the code without running it: nothing critical or high. These ten issues are fixed
in 1.9.1:

| | What happened | Fix |
|---|---|---|
| A | The stream key was looked up only by the destination's name. Someone else's profile or collection could take it if the key was entered after importing, with "Test connection", or with the keys window open while switching profiles | Each key is stored with the server it was entered for and is only sent to that one (`Secrets::stream_key`). A "Twitch" destination that isn't Twitch is renamed on import, and there's a warning when pasting a Twitch key into another server |
| B | Twitch and YouTube used `rtmp://` by default, with the key unencrypted | They use `rtmps://`, including destinations already saved, those in profiles and those that come from OBS |
| C | A viewer could cut off the chat and the alerts by writing a server command in their message | The command is checked, not the text of the message, on Twitch and on Kick |
| D | Someone else's profile brought in global hotkeys without warning: Ctrl+C could start a stream | They're shown and you're asked. By default yours are kept |
| E | Without a password in OBS, obs-websocket listened without one and accepted pages opened from a file. And whoever got in could make Windows authenticate to another computer | There's always a password: OBS's or a random one, encrypted, which you can see and change in Settings, where the server can also be turned off. Pages from a file don't get in, failed attempts are slowed down and only paths on this PC's disks are valid |
| F | Someone else's OBS collection could make Windows authenticate to another computer, and a network drive that doesn't answer froze the video | Network paths are removed before opening anything and you're asked, with the names of the computers. Files are opened in separate threads |
| G | With a delay, what was said while muted or what an already hidden source showed could come out later. And an item hidden while its scene wasn't on screen appeared for an instant when going back to it | What was stored is erased, and there's no fade for what changed while the scene wasn't drawn |
| H | Capturing "game.exe" was also matched against titles: a website with that text in its title could end up on stream | A name ending in `.exe` is that program, in full |
| I | An alert SVG, opened as a page, could run code in the chat's origin | It's served with `Content-Security-Policy: sandbox` and `nosniff` |
| J | Huge sizes in an image, a text or a collection overflowed the arithmetic: the program closing or reads outside memory | 64-bit arithmetic and a common maximum of 16384 per side and 128 megapixels |

- **Earlier keys:** the first time the new version is opened, each key is tied to the server its destination has at that
  moment. If a destination is moved to another server, the key has to be entered again.
- **Your own network folders (E and F):** anyone who keeps their files on a NAS says yes when importing the collection, or
  sets them by hand or on a drive with a letter. From obs-websocket, only with a letter.
- **Not tested:** a real `rtmps://` stream to Twitch and YouTube, the phone deck with the mandatory password, and a real
  NAS that stops answering (it was simulated).
- **Pending:** other findings of medium and low severity remain. They'll be described here as they are fixed.

## What is in good shape

- **Keys:** encrypted with DPAPI in `secrets.bin`. They don't go into `config.json`, and no log or report was found to
  write them. If an RTMP server repeats the key in its error text, it's masked (`3661d20`).
- **TLS:** RTMPS and HTTPS use rustls with Mozilla's roots; nothing disables validation.
- **Chat and alerts:** names and messages are set with `textContent`, and emote identifiers are filtered before building
  the address. A viewer can't inject HTML or code. `/api` sends the message escaped and, since `8e83f23`, the name too.
- **Alert files:** requested by number, never by path, and the name is cleaned when they're copied.
- **AMF0:** length and nesting limits.
- **Importing from OBS:** it reads the user's own OBS settings. A collection made by someone else can indeed bring web
  sources, just as in OBS; network paths, only if accepted (F).
- **Web source CSS:** inserted as escaped text, not as code.
- **Installer:** no administrator rights. When uninstalling it asks (No by default) and only deletes Streamingo's two
  folders.
- **Migration from NoOBS:** copies without deleting and doesn't touch existing settings.
- **Dependencies:** `cargo audit` (112 dependencies) and `cargo deny check`, with no warnings.

## Before making the repository public

**Secrets:** none in the whole git history (all branches and tags). The search covered Twitch, Kick, Google, AWS, Slack,
GitHub and Anthropic keys, private keys, OAuth tokens and passwords written in the code. The only matches are made-up keys
in the tests.

**Personal data:** the commit emails are `noreply` addresses, there are no `C:\Users\…` paths and the screenshots use
sample data. A few harmless traces remain, such as the owner's channel name in the tests and the paths of their working
folders.

**Conclusion:** nothing in the history prevents publishing it. It was advisable to release a version with these fixes
first, because this report explains how to attack 1.8.0; that has been done.

## Reporting a vulnerability

If you find one, please don't describe it in a public issue: use **Security → Report a vulnerability** in this repository
if it's available, or open an issue that only asks for a private contact.
