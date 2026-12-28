# Streamingo privacy policy

[Español](PRIVACIDAD.md) · **English**

Last updated: 21 December 2026. This is a translation of the [Spanish original](PRIVACIDAD.md).

**In short: Streamingo collects no data about you.** There are no accounts, no telemetry, no usage
statistics and no ads. Everything it stores stays on your computer, and it only connects to the
services you ask it to.

## What it stores on your computer
| What | Where |
|---|---|
| Settings (scenes, sources, options) and daily backups | `%APPDATA%\Streamingo` |
| Stream keys and Twitch/Kick chat sessions, **encrypted with your Windows user (DPAPI)** | `%APPDATA%\Streamingo\secrets.bin` |
| The app's log and a report of each session (fps, drops, graphics card usage) | `%LOCALAPPDATA%\Streamingo` |
| Recordings, replays and captures | the folder you choose |

The reports and the log never leave your computer: if we get them to look into a problem, it's
because you sent them. To delete everything, delete those folders.

## What it connects to, and only if you use it
- **Your streaming destinations** (Twitch, Kick, YouTube or the server you set): the video, the
  audio and your stream key, in order to stream.
- **The chat** of the channels you set: Twitch (`irc.chat.twitch.tv`, `api.twitch.tv`,
  `eventsub.wss.twitch.tv`) and Kick (`kick.com`, `api.kick.com`, `ws-us2.pusher.com`). If you log
  in to write in the chat, each platform's official login is used (`id.twitch.tv`, `id.kick.com`);
  Streamingo never sees your password.
- **Chat emotes**: Twitch, 7TV (`7tv.io`) and BetterTTV (`api.betterttv.net`) and their CDNs.
- **Web sources** you add (alerts, widgets…): they open with Microsoft Edge WebView2 as in a
  browser, under each website's own privacy rules.
- **Updates**, if the version has them enabled: it checks on GitHub whether there is a new version.

Each of those services sees your IP address, like any internet connection, and handles the data
under its own privacy policy.

## Local servers
The on-screen chat and the obs-websocket compatibility listen only on `127.0.0.1`: they can't be
reached from outside your computer.

## Minors
Streamingo collects no data, from minors or anyone else. Each platform has its own minimum age for
streaming.

## Contact
<https://github.com/sbitasdev/streamingo/issues>
