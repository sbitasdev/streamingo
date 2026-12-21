Streamingo
==========

Thanks for choosing Streamingo, the free live-streaming app for Windows: stream to Twitch,
Kick, YouTube and more at once, record, save your best moments and get your chat and alerts
built in. This is the portable version: nothing gets installed.

GETTING STARTED
1. Unzip it into a folder of yours (for example Documents\Streamingo). Don't open it from
   inside the zip.
2. Open streamingo.exe. If Windows warns about an "unknown publisher", click "More info"
   and then "Run anyway".
3. The "Getting started" window shows up: choose where you stream, paste your stream key,
   your mic, your screen and the quality. If you come from OBS, you can bring your scenes.
4. If you stream on Twitch, accept the "connection test": 15 seconds in test mode (you
   don't go live) that tell you whether your upload can handle the chosen quality.

The app follows your Windows language (Spanish or English); you can change it in Settings.

Prefer to install it? The download page also has the installer, with a Start menu entry
and an uninstaller: https://github.com/sbitasdev/streamingo/releases/latest

WHAT YOU NEED
- Windows 10 or 11, 64-bit (not the "N" editions without the Media Feature Pack).
- A graphics card with a video encoder: NVIDIA, AMD or Intel from recent years.
- Web sources (alerts, on-screen chat) use WebView2, which comes with Windows 11 and with
  an up-to-date Windows 10.

YOUR DATA
- Settings: %APPDATA%\Streamingo (config.json and daily backups in "copias").
- Stream keys are stored encrypted with your Windows user (secrets.bin) and are never
  shown or sent anywhere other than your platform.
- Nothing is sent to anyone unless you do it: there is no telemetry.

UPDATING
Streamingo checks for new versions by itself and offers to update with a button next to the
status bar (never while you stream or record). Your settings, scenes and keys are kept:
they are not in this folder.

IF SOMETHING GOES WRONG
After each stream, Streamingo saves a session report (fps, drops, dropped frames, graphics
and memory use) in:
    %LOCALAPPDATA%\Streamingo\informes
and the detailed log in:
    %LOCALAPPDATA%\Streamingo\logs\streamingo.log
Paste those paths into the File Explorer address bar to open them. Tell us about the
problem, with the report if you can, at https://github.com/sbitasdev/streamingo/issues

LICENSE
Streamingo is free software (GNU GPL v3 or later, in LICENSE): you can use, copy and modify
it; if you share your version, say it comes from Streamingo and publish it under the same
license. It comes with no warranty. TERMINOS.md and PRIVACIDAD.md hold the terms of use and
the privacy policy (in Spanish); AVISOS-TERCEROS.txt, the licenses of the libraries it uses.
Also in Streamingo: right-click the preview -> "About Streamingo...".
