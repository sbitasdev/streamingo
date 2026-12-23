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
    /// Seguidor, suscripción, regalo, bits, raid o Kicks. `event` usa los mismos nombres que
    /// Social Stream Ninja (`new_follower`, `new_subscriber`, `resub`, `subscription_gift`,
    /// `cheer`, `gift`, `raid`) para que las alertas del kit funcionen igual; `meta` lleva los
    /// datos (`cumulativeMonths`, `total`, `bits`, `viewers`, `amount`).
    Alert {
        platform: Platform,
        event: String,
        user: String,
        text: String,
        meta: Value,
    },
}

fn alert(platform: Platform, event: &str, user: &str, text: &str, meta: Value) -> ChatEvent {
    ChatEvent::Alert { platform, event: event.to_owned(), user: user.to_owned(), text: text.to_owned(), meta }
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
            let started = std::time::Instant::now();
            if let Err(e) = run(&tx, &stop) {
                // Si llevaba un rato conectado, no es que el servicio falle: se vuelve enseguida.
                if started.elapsed() > Duration::from_secs(60) {
                    wait = 2;
                }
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

/// El comando de una línea IRC (`PRIVMSG`, `RECONNECT`…), sin etiquetas ni remitente. Buscarlo en
/// la línea entera dejaba que un espectador lo pusiera en su mensaje y cortara el chat.
fn irc_command(line: &str) -> &str {
    let rest = if line.starts_with('@') { line.split_once(' ').map_or("", |(_, r)| r) } else { line };
    let rest = if rest.starts_with(':') { rest.split_once(' ').map_or("", |(_, r)| r) } else { rest };
    rest.split(' ').next().unwrap_or("")
}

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

/// Valor de una etiqueta IRC con sus escapes deshechos (`\s` espacio, `\:` punto y coma…).
fn irc_tag(tags: &str, key: &str) -> Option<String> {
    let raw = tags.split(';').find_map(|t| t.strip_prefix(key)?.strip_prefix('='))?;
    if raw.is_empty() {
        return None;
    }
    let mut out = String::new();
    let mut it = raw.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('s') => out.push(' '),
            Some(':') => out.push(';'),
            Some('\\') => out.push('\\'),
            Some('r') | Some('n') | None => {}
            Some(o) => out.push(o),
        }
    }
    Some(out)
}

/// Una línea IRC de Twitch → alerta: suscripciones, regalos y raids (USERNOTICE) y bits
/// (PRIVMSG con la etiqueta `bits`). Todo llega por el chat anónimo, sin cuenta.
pub fn parse_twitch_alert(line: &str) -> Option<ChatEvent> {
    let (tags, rest) = line.strip_prefix('@')?.split_once(' ')?;
    let rest = rest.strip_prefix(':')?;
    let (prefix, rest) = rest.split_once(' ')?;
    let text = rest.split_once(" :").map(|(_, t)| t).unwrap_or("");
    let tag = |k: &str| irc_tag(tags, k);
    let num = |k: &str| tag(k).and_then(|v| v.parse::<u64>().ok());
    let login = prefix.split('!').next().unwrap_or(prefix);
    let user = tag("display-name").unwrap_or_else(|| tag("login").unwrap_or_else(|| login.to_owned()));
    let t = Platform::Twitch;
    if rest.starts_with("PRIVMSG ") {
        let bits = num("bits")?;
        return Some(alert(t, "cheer", &user, text, serde_json::json!({ "bits": bits })));
    }
    if !rest.starts_with("USERNOTICE ") {
        return None;
    }
    match tag("msg-id")?.as_str() {
        "sub" => Some(alert(t, "new_subscriber", &user, text, serde_json::json!({ "tier": tag("msg-param-sub-plan") }))),
        "resub" => Some(alert(t, "resub", &user, text, serde_json::json!({ "cumulativeMonths": num("msg-param-cumulative-months"), "tier": tag("msg-param-sub-plan") }))),
        "submysterygift" => Some(alert(t, "subscription_gift", &user, text, serde_json::json!({ "total": num("msg-param-mass-gift-count").unwrap_or(1) }))),
        // Las de un regalo múltiple llegan además una a una: esas no son otra alerta.
        "subgift" if tag("msg-param-community-gift-id").is_none() => {
            Some(alert(t, "subscription_gift", &user, text, serde_json::json!({ "total": 1, "recipient": tag("msg-param-recipient-display-name") })))
        }
        "raid" => {
            let from = tag("msg-param-displayName").unwrap_or(user);
            Some(alert(t, "raid", &from, text, serde_json::json!({ "viewers": num("msg-param-viewerCount") })))
        }
        _ => None,
    }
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
    let mut line = Vec::new();
    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        // Si se agota la espera a media línea, lo leído se queda en `line` y se sigue: tirarlo
        // haría pasar el final de un mensaje por una línea del servidor.
        match reader.read_until(b'\n', &mut line) {
            Ok(0) => bail!("Twitch cerró la conexión"),
            Ok(_) => {}
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => continue,
            Err(e) => return Err(e.into()),
        }
        let text = String::from_utf8_lossy(&line).into_owned();
        line.clear();
        let l = text.trim_end();
        let command = irc_command(l);
        if let Some(p) = l.strip_prefix("PING ") {
            write!(reader.get_mut(), "PONG {p}\r\n")?;
            reader.get_mut().flush()?;
        } else if command == "RECONNECT" {
            bail!("Twitch pidió reconectar");
        } else if command == "ROOMSTATE" {
            let _ = tx.send(ChatEvent::Status { platform: Platform::Twitch, text: format!("conectado a #{channel}") });
            // El id numérico del canal llega aquí; con él se piden los emotes de 7TV/BTTV (una vez).
            let room = l.split([';', ' ']).find_map(|t| t.strip_prefix("@room-id=").or_else(|| t.strip_prefix("room-id=")));
            if let Some(room) = room.filter(|r| !r.is_empty() && r.chars().all(|c| c.is_ascii_digit()))
                && !loading.swap(true, Ordering::Relaxed)
            {
                let (extra, room) = (extra.clone(), room.to_owned());
                std::thread::spawn(move || extra.load_twitch_channel(&room));
            }
        } else {
            // Los bits son a la vez alerta y mensaje del chat.
            if let Some(a) = parse_twitch_alert(l) {
                let _ = tx.send(a);
            }
            if let Some(mut ev) = parse_twitch(l) {
                if let ChatEvent::Message { text, emotes, .. } = &mut ev {
                    extra.mark(text, emotes);
                }
                let _ = tx.send(ev);
            }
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

/// Un evento de Pusher de Kick → alerta (suscripciones, regalos, raids, seguidores y Kicks).
pub fn parse_kick_alert(raw: &str) -> Option<ChatEvent> {
    let v: Value = serde_json::from_str(raw).ok()?;
    let event = v["event"].as_str()?;
    let name = event.rsplit('\\').next().unwrap_or(event);
    let data: Value = match &v["data"] {
        Value::String(s) => serde_json::from_str(s).ok()?,
        d => d.clone(),
    };
    let k = Platform::Kick;
    let s = |v: &Value| v.as_str().map(str::to_owned);
    match name {
        "SubscriptionEvent" => {
            let user = s(&data["username"])?;
            let months = data["months"].as_u64().unwrap_or(1);
            Some(if months > 1 { alert(k, "resub", &user, "", serde_json::json!({ "cumulativeMonths": months })) } else { alert(k, "new_subscriber", &user, "", Value::Null) })
        }
        "GiftedSubscriptionsEvent" => {
            let user = s(&data["gifter_username"]).unwrap_or_else(|| "Alguien".into());
            let total = data["gifted_usernames"].as_array().map_or(1, |a| a.len().max(1));
            Some(alert(k, "subscription_gift", &user, "", serde_json::json!({ "total": total })))
        }
        "StreamHostEvent" => {
            let user = s(&data["host_username"])?;
            Some(alert(k, "raid", &user, data["optional_message"].as_str().unwrap_or(""), serde_json::json!({ "viewers": data["number_viewers"].as_u64() })))
        }
        // Kick manda el recuento de seguidores; con `followed` y el nombre es un seguidor nuevo.
        "FollowersUpdated" if data["followed"].as_bool() == Some(true) => {
            let user = s(&data["username"])?;
            Some(alert(k, "new_follower", &user, "", serde_json::json!({ "followers": data["followersCount"].as_u64() })))
        }
        "KicksGifted" => {
            let user = s(&data["sender"]["username"]).or_else(|| s(&data["username"]))?;
            let amount = data["gift"]["amount"].as_u64().or_else(|| data["amount"].as_u64()).unwrap_or(0);
            Some(alert(k, "gift", &user, data["message"].as_str().unwrap_or(""), serde_json::json!({ "amount": amount })))
        }
        _ => None,
    }
}

/// Lo más que se lee de una API (los emotes de un canal grande son unos pocos MB).
pub(crate) const MAX_JSON: usize = 32 * 1024 * 1024;

/// Lee una respuesta HTTP hasta que el servidor cierra, con un tope de `max` bytes. Los errores
/// de lectura cuentan como el final: muchos servidores cierran TLS sin avisar.
pub(crate) fn read_response(s: &mut impl Read, max: usize) -> Result<Vec<u8>> {
    let mut raw = Vec::new();
    let _ = s.take(max as u64 + 1).read_to_end(&mut raw);
    if raw.len() > max {
        bail!("la respuesta del servidor es demasiado grande");
    }
    Ok(raw)
}

/// Pide el id del chatroom a la API pública de Kick.
/// GET por HTTPS que devuelve JSON (APIs públicas de Kick, 7TV y BTTV).
pub(crate) fn https_get_json(host: &str, path: &str) -> Result<Value> {
    let mut s = tls_connect(host, 443)?;
    write!(s, "GET {path} HTTP/1.1\r\nHost: {host}\r\nAccept: application/json\r\nUser-Agent: Mozilla/5.0 (Windows NT 10.0; Win64; x64) Streamingo\r\nConnection: close\r\n\r\n")?;
    s.flush()?;
    let raw = read_response(&mut s, MAX_JSON)?;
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

/// Ids del chat y del canal (el del canal da los avisos de seguidores).
fn kick_ids(slug: &str) -> Result<(u64, Option<u64>)> {
    let v = https_get_json("kick.com", &format!("/api/v2/channels/{slug}")).context("Kick no dio el id del chat; ponlo en «kick_chatroom_id»")?;
    let chat = v["chatroom"]["id"].as_u64().ok_or_else(|| anyhow!("la respuesta de Kick no trae chatroom.id"))?;
    Ok((chat, v["id"].as_u64()))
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

/// Suceso y canal de un mensaje de Pusher. Se leen del JSON, no se buscan en el texto: dentro va lo
/// que escriben los espectadores.
fn pusher_event(raw: &str) -> (String, String) {
    let v: Value = serde_json::from_str(raw).unwrap_or_default();
    let field = |k: &str| v[k].as_str().unwrap_or_default().to_owned();
    (field("event"), field("channel"))
}

fn kick(slug: &str, id: Option<u64>, key: &str, tx: &Sender<ChatEvent>, stop: &AtomicBool, extra: &ExtraEmotes) -> Result<()> {
    // Con el id puesto a mano se intenta igualmente sacar el del canal (para los seguidores).
    let (id, channel_id) = match id {
        Some(i) => (i, kick_ids(slug).ok().and_then(|(_, c)| c)),
        None => kick_ids(slug).context("id del chat de Kick")?,
    };
    let host = "ws-us2.pusher.com";
    let mut s = tls_connect(host, 443)?;
    crate::ws::client_handshake(&mut s, host, &format!("/app/{key}?protocol=7&client=js&version=8.4.0&flash=false"))?;
    let sub = serde_json::json!({ "event": "pusher:subscribe", "data": { "auth": "", "channel": format!("chatrooms.{id}.v2") } });
    crate::ws::write_client_text(&mut s, &sub.to_string())?;
    // Seguidores, Kicks y demás avisos del canal van por otros canales de Pusher.
    if let Some(c) = channel_id {
        for ch in [format!("channel.{c}"), format!("channel_{c}"), format!("chatrooms.{id}")] {
            let sub = serde_json::json!({ "event": "pusher:subscribe", "data": { "auth": "", "channel": ch } });
            crate::ws::write_client_text(&mut s, &sub.to_string())?;
        }
    }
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
        let (event, on) = pusher_event(&text);
        if event == "pusher:ping" {
            crate::ws::write_client_text(&mut s, r#"{"event":"pusher:pong","data":{}}"#)?;
        } else if event == "pusher:error" {
            bail!("Pusher: {text}");
        } else if event == "pusher_internal:subscription_succeeded" && on.ends_with(".v2") {
            let _ = tx.send(ChatEvent::Status { platform: Platform::Kick, text: format!("conectado a {slug}") });
        } else if let Some(a) = parse_kick_alert(&text) {
            let _ = tx.send(a);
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
    fn un_mensaje_no_se_hace_pasar_por_una_orden_del_servidor() {
        assert_eq!(irc_command(":tmi.twitch.tv RECONNECT"), "RECONNECT");
        assert_eq!(irc_command("@emote-only=0;room-id=123 :tmi.twitch.tv ROOMSTATE #canal"), "ROOMSTATE");
        assert_eq!(irc_command("PING :tmi.twitch.tv"), "PING");
        for text in ["hola RECONNECT", "RECONNECT", " RECONNECT ", ":tmi.twitch.tv RECONNECT", "x ROOMSTATE #canal"] {
            let l = format!("@display-name=Ana :ana!ana@ana.tmi.twitch.tv PRIVMSG #canal :{text}");
            assert_eq!(irc_command(&l), "PRIVMSG", "{text}");
            assert!(parse_twitch(&l).is_some(), "{text}");
        }
        for bad in ["", "@", ":", "@a :b", " "] {
            irc_command(bad);
        }
        let real = r#"{"event":"pusher_internal:subscription_succeeded","data":"{}","channel":"chatrooms.1.v2"}"#;
        assert_eq!(pusher_event(real), ("pusher_internal:subscription_succeeded".into(), "chatrooms.1.v2".into()));
        for text in ["pusher_internal:subscription_succeeded", "\"pusher:error\"", "\"pusher:ping\""] {
            let data = serde_json::json!({ "content": text, "sender": { "username": "ana" } });
            for data in [data.clone(), data.to_string().into()] {
                let raw = serde_json::json!({ "event": "App\\Events\\ChatMessageEvent", "data": data, "channel": "chatrooms.1.v2" }).to_string();
                assert_eq!(pusher_event(&raw).0, "App\\Events\\ChatMessageEvent");
                assert!(parse_kick(&raw).is_some(), "{raw}");
            }
        }
        assert_eq!(pusher_event("no es json"), Default::default());
    }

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
        let me = ":lucas!lucas@lucas.tmi.twitch.tv PRIVMSG #sbitas :\x01ACTION saluda\x01";
        assert!(matches!(parse_twitch(me), Some(ChatEvent::Message { user, text, .. }) if user == "lucas" && text == "saluda"));
        assert_eq!(parse_twitch(":tmi.twitch.tv 001 justinfan1 :Welcome"), None);
    }

    fn alert_of(ev: Option<ChatEvent>) -> (String, String, Value) {
        match ev {
            Some(ChatEvent::Alert { event, user, meta, .. }) => (event, user, meta),
            other => panic!("no es alerta: {other:?}"),
        }
    }

    #[test]
    fn alertas_de_twitch() {
        let sub = r"@display-name=Ana;login=ana;msg-id=resub;msg-param-cumulative-months=7;msg-param-sub-plan=1000;system-msg=Ana\ssubscribed :tmi.twitch.tv USERNOTICE #sbitas :otro mes!";
        let (event, user, meta) = alert_of(parse_twitch_alert(sub));
        assert_eq!((event.as_str(), user.as_str(), meta["cumulativeMonths"].as_u64()), ("resub", "Ana", Some(7)));
        let mystery = "@display-name=Bea;msg-id=submysterygift;msg-param-mass-gift-count=5 :tmi.twitch.tv USERNOTICE #sbitas";
        assert_eq!(alert_of(parse_twitch_alert(mystery)).2["total"], 5);
        // Cada sub de un regalo múltiple llega también suelta: no es otra alerta.
        let part = "@display-name=Bea;msg-id=subgift;msg-param-community-gift-id=123 :tmi.twitch.tv USERNOTICE #sbitas";
        assert_eq!(parse_twitch_alert(part), None);
        let raid = r"@display-name=lucas;msg-id=raid;msg-param-displayName=Pixelina__;msg-param-viewerCount=12 :tmi.twitch.tv USERNOTICE #sbitas";
        let (event, user, meta) = alert_of(parse_twitch_alert(raid));
        assert_eq!((event.as_str(), user.as_str(), meta["viewers"].as_u64()), ("raid", "Pixelina__", Some(12)));
        let bits = "@bits=100;display-name=Carla :carla!carla@carla.tmi.twitch.tv PRIVMSG #sbitas :Cheer100 vamos";
        let (event, _, meta) = alert_of(parse_twitch_alert(bits));
        assert_eq!((event.as_str(), meta["bits"].as_u64()), ("cheer", Some(100)));
        // El mensaje con bits sigue siendo también un mensaje del chat; uno normal no es alerta.
        assert!(matches!(parse_twitch(bits), Some(ChatEvent::Message { .. })));
        assert_eq!(parse_twitch_alert("@display-name=X :x!x@x PRIVMSG #sbitas :hola"), None);
        assert_eq!(irc_tag(r"a=uno\sdos\:tres", "a").as_deref(), Some("uno dos;tres"));
    }

    #[test]
    fn alertas_de_kick() {
        let ev = |name: &str, data: &str| format!(r#"{{"event":"App\\Events\\{name}","data":{},"channel":"x"}}"#, serde_json::to_string(data).unwrap());
        let (e, u, m) = alert_of(parse_kick_alert(&ev("SubscriptionEvent", r#"{"chatroom_id":1,"username":"ana","months":3}"#)));
        assert_eq!((e.as_str(), u.as_str(), m["cumulativeMonths"].as_u64()), ("resub", "ana", Some(3)));
        assert_eq!(alert_of(parse_kick_alert(&ev("SubscriptionEvent", r#"{"username":"ana","months":1}"#))).0, "new_subscriber");
        let (e, u, m) = alert_of(parse_kick_alert(&ev("GiftedSubscriptionsEvent", r#"{"gifted_usernames":["a","b","c"],"gifter_username":"bea"}"#)));
        assert_eq!((e.as_str(), u.as_str(), m["total"].as_u64()), ("subscription_gift", "bea", Some(3)));
        let (e, u, m) = alert_of(parse_kick_alert(&ev("StreamHostEvent", r#"{"host_username":"Pixelina","number_viewers":8,"optional_message":""}"#)));
        assert_eq!((e.as_str(), u.as_str(), m["viewers"].as_u64()), ("raid", "Pixelina", Some(8)));
        let (e, u, _) = alert_of(parse_kick_alert(&ev("FollowersUpdated", r#"{"followersCount":101,"username":"nuevo","followed":true}"#)));
        assert_eq!((e.as_str(), u.as_str()), ("new_follower", "nuevo"));
        // Dejar de seguir (o un recuento sin nombre) no es alerta.
        assert_eq!(parse_kick_alert(&ev("FollowersUpdated", r#"{"followersCount":100,"followed":false}"#)), None);
        let (e, _, m) = alert_of(parse_kick_alert(&ev("KicksGifted", r#"{"sender":{"username":"carla"},"gift":{"amount":100,"name":"Rage"},"message":"gg"}"#)));
        assert_eq!((e.as_str(), m["amount"].as_u64()), ("gift", Some(100)));
        assert_eq!(parse_kick_alert(&ev("ChatMessageEvent", r#"{"content":"hola","sender":{"username":"x"}}"#)), None);
    }

    #[test]
    fn http_troceado() {
        assert_eq!(dechunk(b"4\r\n{\"a\"\r\n3\r\n:1}\r\n0\r\n\r\n").unwrap(), b"{\"a\":1}");
    }

    #[test]
    fn mensaje_de_kick() {
        let raw = r##"{"event":"App\\Events\\ChatMessageEvent","data":"{\"content\":\"gg [emote:37226:KEKW] wp\",\"sender\":{\"username\":\"Pixelina__\",\"identity\":{\"color\":\"#FF283A\"}}}","channel":"chatrooms.1.v2"}"##;
        assert_eq!(
            parse_kick(raw),
            Some(ChatEvent::Message {
                platform: Platform::Kick,
                user: "Pixelina__".into(),
                color: Some("#FF283A".into()),
                text: "gg KEKW wp".into(),
                emotes: vec![Emote { start: 3, end: 7, url: "https://files.kick.com/emotes/37226/fullsize".into() }]
            })
        );
        assert_eq!(parse_kick(r#"{"event":"pusher:pong","data":{}}"#), None);
    }
}
