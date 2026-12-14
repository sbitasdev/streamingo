//! Chat de Twitch y Kick, solo lectura y sin cuentas.
//!
//! - Twitch: IRC anónimo (usuario `justinfan…`) por TLS, con etiquetas para nombre y color.
//! - Kick: WebSocket público de Pusher, canal `chatrooms.<id>.v2`. El id del chatroom se
//!   pide a la API de Kick; si Kick la bloquea, se puede poner a mano en la configuración.
//!
//! Cada plataforma vive en su hilo y reconecta sola.

use crate::config::ChatSettings;
use crate::emotes::ExtraEmotes;
use anyhow::{Context, Result, anyhow, bail};
use crossbeam_channel::{Receiver, Sender, unbounded};
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Twitch,
    Kick,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ChatEvent {
    /// `text` lleva los emotes como su nombre (KEKW); `emotes` dice dónde están, para pintarlos.
    Message {
        platform: Platform,
        user: String,
        color: Option<String>,
        text: String,
        emotes: Vec<Emote>,
    },
    Status {
        platform: Platform,
        text: String,
    },
}

/// Un emote dentro del texto: caracteres `start..end` (no bytes) y su imagen.
#[derive(Clone, Debug, PartialEq)]
pub struct Emote {
    pub start: usize,
    pub end: usize,
    pub url: String,
}

/// Etiqueta `emotes` de Twitch: `25:0-4,12-16/1902:6-10` (posiciones en caracteres, fin incluido).
fn twitch_emotes(tag: &str, text_chars: usize) -> Vec<Emote> {
    let mut out: Vec<Emote> = tag
        .split('/')
        .filter_map(|e| e.split_once(':'))
        .flat_map(|(id, ranges)| {
            ranges.split(',').filter_map(move |r| {
                let (a, b) = r.split_once('-')?;
                let (start, end): (usize, usize) = (a.parse().ok()?, b.parse::<usize>().ok()? + 1);
                // Los ids son alfanuméricos y con «_»: nada que se pueda colar en la URL.
                let safe = !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
                (safe && start < end && end <= text_chars).then(|| Emote { start, end, url: format!("https://static-cdn.jtvnw.net/emoticons/v2/{id}/default/dark/2.0") })
            })
        })
        .collect();
    out.sort_by_key(|e| e.start);
    out.dedup_by(|b, a| b.start < a.end); // sin solapes
    out
}

pub struct Chat {
    pub rx: Receiver<ChatEvent>,
    stop: Arc<AtomicBool>,
}

impl Drop for Chat {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

pub(crate) fn tls_connect(host: &str, port: u16) -> Result<rustls::StreamOwned<rustls::ClientConnection, TcpStream>> {
    let addr = std::net::ToSocketAddrs::to_socket_addrs(&(host, port))?.next().ok_or_else(|| anyhow!("no se pudo resolver {host}"))?;
    let tcp = TcpStream::connect_timeout(&addr, Duration::from_secs(10))?;
    tcp.set_read_timeout(Some(Duration::from_secs(360)))?;
    let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    let cfg = Arc::new(rustls::ClientConfig::builder().with_root_certificates(roots).with_no_client_auth());
    let conn = rustls::ClientConnection::new(cfg, rustls::pki_types::ServerName::try_from(host.to_owned())?)?;
    Ok(rustls::StreamOwned::new(conn, tcp))
}

/// Bucle con reconexión: 2, 4, 8… hasta 60 s entre intentos.
fn supervise(platform: Platform, stop: Arc<AtomicBool>, tx: Sender<ChatEvent>, run: impl Fn(&Sender<ChatEvent>, &AtomicBool) -> Result<()> + Send + 'static) {
    std::thread::spawn(move || {
        let mut wait = 2u64;
        while !stop.load(Ordering::Relaxed) {
            if let Err(e) = run(&tx, &stop) {
                let _ = tx.send(ChatEvent::Status { platform, text: format!("desconectado ({e:#}); reintento en {wait} s") });
                for _ in 0..wait * 10 {
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                wait = (wait * 2).min(60);
            } else {
                wait = 2;
            }
        }
    });
}

pub fn start(cfg: &ChatSettings) -> Option<Chat> {
    if cfg.twitch.is_none() && cfg.kick.is_none() {
        return None;
    }
    let (tx, rx) = unbounded();
    let stop = Arc::new(AtomicBool::new(false));
    // Emotes de 7TV/BTTV del canal de Twitch: se usan también en los mensajes de Kick.
    let extra = ExtraEmotes::default();
    let loading = Arc::new(AtomicBool::new(false));
    if let Some(channel) = cfg.twitch.clone() {
        let (extra, loading) = (extra.clone(), loading.clone());
        supervise(Platform::Twitch, stop.clone(), tx.clone(), move |tx, stop| twitch(&channel, tx, stop, &extra, &loading));
    }
    if let Some(slug) = cfg.kick.clone() {
        let (id, key) = (cfg.kick_chatroom_id, cfg.kick_pusher_key.clone());
        let extra = extra.clone();
        supervise(Platform::Kick, stop.clone(), tx, move |tx, stop| kick(&slug, id, &key, tx, stop, &extra));
    }
    Some(Chat { rx, stop })
}

// ------------------------------------------------------------------ Twitch

/// Una línea IRC de Twitch con etiquetas → mensaje (si es un PRIVMSG).
pub fn parse_twitch(line: &str) -> Option<ChatEvent> {
    let (tags, rest) = match line.strip_prefix('@') {
        Some(l) => l.split_once(' ')?,
        None => ("", line),
    };
    let rest = rest.strip_prefix(':')?;
    let (prefix, rest) = rest.split_once(' ')?;
    let rest = rest.strip_prefix("PRIVMSG ")?;
    let (_channel, text) = rest.split_once(" :")?;
    let tag = |k: &str| tags.split(';').find_map(|t| t.strip_prefix(k)?.strip_prefix('=')).filter(|v| !v.is_empty());
    let login = prefix.split('!').next().unwrap_or(prefix);
    let user = tag("display-name").map(|n| n.replace("\\s", " ")).unwrap_or_else(|| login.to_owned());
    // /me llega como ACTION envuelto en \x01.
    let text = text.strip_prefix("\x01ACTION ").and_then(|t| t.strip_suffix('\x01')).unwrap_or(text);
    let emotes = tag("emotes").map(|e| twitch_emotes(e, text.chars().count())).unwrap_or_default();
    Some(ChatEvent::Message { platform: Platform::Twitch, user, color: tag("color").map(str::to_owned), text: text.to_owned(), emotes })
}

fn twitch(channel: &str, tx: &Sender<ChatEvent>, stop: &AtomicBool, extra: &ExtraEmotes, loading: &Arc<AtomicBool>) -> Result<()> {
    let channel = channel.trim().trim_start_matches('#').to_lowercase();
    let mut s = tls_connect("irc.chat.twitch.tv", 6697)?;
    let mut n = [0u8; 4];
    let _ = getrandom::fill(&mut n);
    let nick = format!("justinfan{}", 10_000 + u32::from_le_bytes(n) % 80_000);
    write!(s, "CAP REQ :twitch.tv/tags twitch.tv/commands\r\nPASS SCHMOOPIIE\r\nNICK {nick}\r\nJOIN #{channel}\r\n")?;
    s.flush()?;
    s.sock.set_read_timeout(Some(Duration::from_millis(500)))?;
    let mut reader = BufReader::new(s);
    let mut line = String::new();
    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => bail!("Twitch cerró la conexión"),
            Ok(_) => {}
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => continue,
            Err(e) => return Err(e.into()),
        }
        let l = line.trim_end();
        if let Some(p) = l.strip_prefix("PING ") {
            write!(reader.get_mut(), "PONG {p}\r\n")?;
            reader.get_mut().flush()?;
        } else if l.contains(" RECONNECT") {
            bail!("Twitch pidió reconectar");
        } else if l.contains(" ROOMSTATE ") {
            let _ = tx.send(ChatEvent::Status { platform: Platform::Twitch, text: format!("conectado a #{channel}") });
            // El id numérico del canal llega aquí; con él se piden los emotes de 7TV/BTTV (una vez).
            let room = l.split([';', ' ']).find_map(|t| t.strip_prefix("@room-id=").or_else(|| t.strip_prefix("room-id=")));
            if let Some(room) = room.filter(|r| !r.is_empty() && r.chars().all(|c| c.is_ascii_digit()))
                && !loading.swap(true, Ordering::Relaxed)
            {
                let (extra, room) = (extra.clone(), room.to_owned());
                std::thread::spawn(move || extra.load_twitch_channel(&room));
            }
        } else if let Some(mut ev) = parse_twitch(l) {
            if let ChatEvent::Message { text, emotes, .. } = &mut ev {
                extra.mark(text, emotes);
            }
            let _ = tx.send(ev);
        }
    }
}

// ------------------------------------------------------------------ Kick

/// `[emote:123:nombre]` → `nombre`.
/// `gg [emote:37226:KEKW] wp` → `gg KEKW wp` y dónde está el emote.
fn strip_kick_emotes(text: &str) -> (String, Vec<Emote>) {
    let mut out = String::new();
    let mut emotes = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find("[emote:") {
        out.push_str(&rest[..i]);
        let after = &rest[i + 7..];
        match after.find(']') {
            Some(end) => {
                let mut parts = after[..end].splitn(2, ':');
                let (id, name) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
                let start = out.chars().count();
                out.push_str(name);
                if !id.is_empty() && id.chars().all(|c| c.is_ascii_digit()) && !name.is_empty() {
                    emotes.push(Emote { start, end: start + name.chars().count(), url: format!("https://files.kick.com/emotes/{id}/fullsize") });
                }
                rest = &after[end + 1..];
            }
            None => {
                out.push_str(&rest[i..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    (out, emotes)
}

/// Un mensaje de Pusher → mensaje de chat (si es uno).
pub fn parse_kick(raw: &str) -> Option<ChatEvent> {
    let v: Value = serde_json::from_str(raw).ok()?;
    if !v["event"].as_str()?.ends_with("ChatMessageEvent") {
        return None;
    }
    // Pusher manda `data` como texto JSON dentro del JSON.
    let data: Value = match &v["data"] {
        Value::String(s) => serde_json::from_str(s).ok()?,
        d => d.clone(),
    };
    let sender = &data["sender"];
    let (text, emotes) = strip_kick_emotes(data["content"].as_str().unwrap_or(""));
    Some(ChatEvent::Message {
        platform: Platform::Kick,
        user: sender["username"].as_str()?.to_owned(),
        color: sender["identity"]["color"].as_str().map(str::to_owned),
        text,
        emotes,
    })
}

/// Pide el id del chatroom a la API pública de Kick.
/// GET por HTTPS que devuelve JSON (APIs públicas de Kick, 7TV y BTTV).
pub(crate) fn https_get_json(host: &str, path: &str) -> Result<Value> {
    let mut s = tls_connect(host, 443)?;
    write!(s, "GET {path} HTTP/1.1\r\nHost: {host}\r\nAccept: application/json\r\nUser-Agent: Mozilla/5.0 (Windows NT 10.0; Win64; x64) NoOBS\r\nConnection: close\r\n\r\n")?;
    s.flush()?;
    let mut raw = Vec::new();
    let _ = s.read_to_end(&mut raw);
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or_else(|| anyhow!("respuesta vacía de {host}"))?;
    let head = String::from_utf8_lossy(&raw[..split]).to_ascii_lowercase();
    let status = head.lines().next().unwrap_or("").to_owned();
    if !status.contains(" 200") {
        bail!("{host} respondió {status}");
    }
    let mut body = raw[split + 4..].to_vec();
    if head.contains("transfer-encoding: chunked") {
        body = dechunk(&body)?;
    }
    serde_json::from_slice(&body).with_context(|| format!("JSON no válido de {host}"))
}

fn kick_chatroom(slug: &str) -> Result<u64> {
    let v = https_get_json("kick.com", &format!("/api/v2/channels/{slug}")).context("Kick no dio el id del chat; ponlo en «kick_chatroom_id»")?;
    v["chatroom"]["id"].as_u64().ok_or_else(|| anyhow!("la respuesta de Kick no trae chatroom.id"))
}

/// Cuerpo HTTP con Transfer-Encoding: chunked → bytes seguidos.
pub(crate) fn dechunk(mut data: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let eol = data.windows(2).position(|w| w == b"\r\n").ok_or_else(|| anyhow!("chunk sin tamaño"))?;
        let size_txt = String::from_utf8_lossy(&data[..eol]);
        let size = usize::from_str_radix(size_txt.split(';').next().unwrap_or("").trim(), 16).context("tamaño de chunk")?;
        data = &data[eol + 2..];
        if size == 0 {
            return Ok(out);
        }
        if data.len() < size {
            bail!("chunk incompleto");
        }
        out.extend_from_slice(&data[..size]);
        data = data.get(size + 2..).unwrap_or(&[]);
    }
}

fn kick(slug: &str, id: Option<u64>, key: &str, tx: &Sender<ChatEvent>, stop: &AtomicBool, extra: &ExtraEmotes) -> Result<()> {
    let id = match id {
        Some(i) => i,
        None => kick_chatroom(slug).context("id del chat de Kick")?,
    };
    let host = "ws-us2.pusher.com";
    let mut s = tls_connect(host, 443)?;
    crate::ws::client_handshake(&mut s, host, &format!("/app/{key}?protocol=7&client=js&version=8.4.0&flash=false"))?;
    let sub = serde_json::json!({ "event": "pusher:subscribe", "data": { "auth": "", "channel": format!("chatrooms.{id}.v2") } });
    crate::ws::write_client_text(&mut s, &sub.to_string())?;
    s.sock.set_read_timeout(Some(Duration::from_secs(150)))?;
    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        let text = match crate::ws::read_server_message(&mut s)? {
            crate::ws::Frame::Text(t) => t,
            crate::ws::Frame::Close => bail!("Kick cerró la conexión"),
            crate::ws::Frame::Binary(_) => continue,
        };
        if text.contains("\"pusher:ping\"") {
            crate::ws::write_client_text(&mut s, r#"{"event":"pusher:pong","data":{}}"#)?;
        } else if text.contains("\"pusher:error\"") {
            bail!("Pusher: {text}");
        } else if text.contains("pusher_internal:subscription_succeeded") {
            let _ = tx.send(ChatEvent::Status { platform: Platform::Kick, text: format!("conectado a {slug}") });
        } else if let Some(mut ev) = parse_kick(&text) {
            if let ChatEvent::Message { text, emotes, .. } = &mut ev {
                extra.mark(text, emotes);
            }
            let _ = tx.send(ev);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mensaje_de_twitch() {
        let l = "@badge-info=;color=#FF4500;display-name=Sbitas;emotes=;id=1 :sbitas!sbitas@sbitas.tmi.twitch.tv PRIVMSG #sbitas :hola chat";
        assert_eq!(
            parse_twitch(l),
            Some(ChatEvent::Message { platform: Platform::Twitch, user: "Sbitas".into(), color: Some("#FF4500".into()), text: "hola chat".into(), emotes: vec![] })
        );
        let e = "@color=;display-name=Ana;emotes=25:0-4,12-16/emotesv2_ab12:6-10 :ana!ana@ana.tmi.twitch.tv PRIVMSG #sbitas :Kappa Keepo Kappa";
        let Some(ChatEvent::Message { emotes, .. }) = parse_twitch(e) else { panic!() };
        let spans: Vec<_> = emotes.iter().map(|e| (e.start, e.end)).collect();
        assert_eq!(spans, [(0, 5), (6, 11), (12, 17)]);
        assert!(emotes[1].url.contains("/emotesv2_ab12/"));
        // Posiciones fuera del texto o ids raros se ignoran.
        assert!(twitch_emotes("25:0-99/a\"b:0-1", 5).is_empty());
        let me = ":jorge!jorge@jorge.tmi.twitch.tv PRIVMSG #sbitas :\x01ACTION saluda\x01";
        assert!(matches!(parse_twitch(me), Some(ChatEvent::Message { user, text, .. }) if user == "jorge" && text == "saluda"));
        assert_eq!(parse_twitch(":tmi.twitch.tv 001 justinfan1 :Welcome"), None);
    }

    #[test]
    fn http_troceado() {
        assert_eq!(dechunk(b"4\r\n{\"a\"\r\n3\r\n:1}\r\n0\r\n\r\n").unwrap(), b"{\"a\":1}");
    }

    #[test]
    fn mensaje_de_kick() {
        let raw = r##"{"event":"App\\Events\\ChatMessageEvent","data":"{\"content\":\"gg [emote:37226:KEKW] wp\",\"sender\":{\"username\":\"Yugueross__\",\"identity\":{\"color\":\"#FF283A\"}}}","channel":"chatrooms.1.v2"}"##;
        assert_eq!(
            parse_kick(raw),
            Some(ChatEvent::Message {
                platform: Platform::Kick,
                user: "Yugueross__".into(),
                color: Some("#FF283A".into()),
                text: "gg KEKW wp".into(),
                emotes: vec![Emote { start: 3, end: 7, url: "https://files.kick.com/emotes/37226/fullsize".into() }]
            })
        );
        assert_eq!(parse_kick(r#"{"event":"pusher:pong","data":{}}"#), None);
    }
}
