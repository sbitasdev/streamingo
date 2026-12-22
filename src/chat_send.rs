//! Escribir en el chat de Twitch y de Kick con tu cuenta.
//!
//! - Twitch: inicio de sesión con código de dispositivo (abres twitch.tv/activate y pones el
//!   código). Basta el «client id» de una aplicación **pública** registrada en
//!   dev.twitch.tv/console; no hace falta clave secreta ni servidor local. Se envía con
//!   `POST /helix/chat/messages` (permiso `user:write:chat`).
//! - Kick: OAuth 2.1 con PKCE. Kick pide el «client id» y la clave secreta de una aplicación
//!   registrada en kick.com/settings/developer, con la dirección de vuelta
//!   `http://localhost:PUERTO/callback`; Streamingo atiende esa dirección un momento para
//!   recoger el código. Se envía con `POST api.kick.com/public/v1/chat` (`chat:write`).
//!
//! Los tokens de renovación y la clave secreta de Kick van cifrados en `secrets.bin` (DPAPI);
//! los tokens de acceso solo viven en memoria. Todo corre en un hilo propio: la interfaz
//! manda órdenes y recibe avisos, nunca espera a la red.

use crate::chat::{ChatEvent, Platform};
use crate::secrets::Secrets;
use anyhow::{Context, Result, anyhow, bail};
use crossbeam_channel::{Receiver, Sender, unbounded};
use serde_json::Value;
use std::io::{Read, Write};
use std::time::{Duration, Instant};

/// `moderator:read:followers`: avisar de los seguidores nuevos (EventSub `channel.follow`).
const TWITCH_SCOPES: &str = "user:write:chat moderator:read:followers";
const KICK_SCOPES: &str = "user:read channel:read chat:write";
const KEY_TWITCH_REFRESH: &str = "chat.twitch.refresh";
pub const KEY_KICK_SECRET: &str = "chat.kick.secret";
const KEY_KICK_REFRESH: &str = "chat.kick.refresh";

/// Lo que la interfaz le pide al hilo.
pub enum Command {
    /// Escribir `text` en esas plataformas (las que tengan sesión).
    Send {
        to: Vec<Platform>,
        text: String,
    },
    LoginTwitch,
    /// La clave secreta, si se acaba de escribir (si no, la guardada).
    LoginKick {
        secret: Option<String>,
    },
    Logout(Platform),
    /// El hilo de seguidores pide credenciales vigentes de Twitch: client id, token de
    /// acceso, id de quien inició sesión e id del canal.
    TwitchCreds(Sender<Result<(String, String, String, String)>>),
    /// Ha cambiado la configuración del chat (canales o client id).
    Config(crate::config::ChatSettings),
}

/// Canal de órdenes y avisos con el hilo que escribe en el chat.
pub struct ChatSender {
    tx: Sender<Command>,
    pub rx: Receiver<ChatEvent>,
    /// Qué plataformas tienen sesión ahora mismo (lo actualiza el hilo).
    pub logged: std::sync::Arc<parking_lot::Mutex<Vec<Platform>>>,
}

impl ChatSender {
    pub fn start(cfg: crate::config::ChatSettings) -> Self {
        let (tx, cmd_rx) = unbounded();
        let (ev_tx, rx) = unbounded();
        let logged = std::sync::Arc::new(parking_lot::Mutex::new(Vec::new()));
        let l2 = logged.clone();
        let me = tx.clone();
        let _ = std::thread::Builder::new().name("chat-escribir".into()).spawn(move || Worker::new(cfg, ev_tx, l2, me).run(cmd_rx));
        Self { tx, rx, logged }
    }

    pub fn send(&self, cmd: Command) {
        let _ = self.tx.send(cmd);
    }

    pub fn is_logged(&self, p: Platform) -> bool {
        self.logged.lock().contains(&p)
    }
}

// ------------------------------------------------------------------ HTTP

/// Respuesta: código HTTP y el cuerpo como JSON (Null si vacío o no es JSON).
struct Response {
    status: u16,
    body: Value,
}

/// Petición HTTPS sencilla (una por conexión). `form` va como x-www-form-urlencoded y
/// `json` como application/json.
fn request(method: &str, host: &str, path: &str, headers: &[(&str, &str)], form: Option<&[(&str, &str)]>, json: Option<&Value>) -> Result<Response> {
    let body = match (form, json) {
        (Some(f), _) => Some(("application/x-www-form-urlencoded", form_encode(f).into_bytes())),
        (None, Some(j)) => Some(("application/json", serde_json::to_vec(j)?)),
        _ => None,
    };
    let mut s = crate::chat::tls_connect(host, 443)?;
    let mut head = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nAccept: application/json\r\nUser-Agent: Streamingo\r\nConnection: close\r\n");
    for (k, v) in headers {
        head += &format!("{k}: {v}\r\n");
    }
    match &body {
        Some((ct, b)) => head += &format!("Content-Type: {ct}\r\nContent-Length: {}\r\n\r\n", b.len()),
        None => head += "Content-Length: 0\r\n\r\n",
    }
    s.write_all(head.as_bytes())?;
    if let Some((_, b)) = &body {
        s.write_all(b)?;
    }
    s.flush()?;
    let raw = crate::chat::read_response(&mut s, crate::chat::MAX_JSON)?;
    parse_response(&raw).with_context(|| format!("respuesta de {host}"))
}

fn parse_response(raw: &[u8]) -> Result<Response> {
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or_else(|| anyhow!("respuesta vacía"))?;
    let head = String::from_utf8_lossy(&raw[..split]).to_ascii_lowercase();
    let status = head.lines().next().and_then(|l| l.split_whitespace().nth(1)).and_then(|c| c.parse().ok()).ok_or_else(|| anyhow!("respuesta sin código"))?;
    let mut body = raw[split + 4..].to_vec();
    if head.contains("transfer-encoding: chunked") {
        body = crate::chat::dechunk(&body)?;
    }
    Ok(Response { status, body: serde_json::from_slice(&body).unwrap_or(Value::Null) })
}

fn url_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn form_encode(pairs: &[(&str, &str)]) -> String {
    pairs.iter().map(|(k, v)| format!("{}={}", url_encode(k), url_encode(v))).collect::<Vec<_>>().join("&")
}

/// El mensaje de error que da la API (los dos usan «message»; Kick a veces «error»).
fn api_error(r: &Response) -> String {
    let m = r.body["message"].as_str().or_else(|| r.body["error"].as_str()).unwrap_or("");
    if m.is_empty() { format!("HTTP {}", r.status) } else { format!("HTTP {}: {m}", r.status) }
}

// ------------------------------------------------------------------ tokens

#[derive(Clone, Debug, PartialEq)]
struct Tokens {
    access: String,
    refresh: String,
    expires: Instant,
}

fn tokens_from(v: &Value) -> Result<Tokens> {
    let access = v["access_token"].as_str().context("la respuesta no trae access_token")?.to_owned();
    let refresh = v["refresh_token"].as_str().unwrap_or("").to_owned();
    // Un minuto de margen para no enviar con un token a punto de caducar.
    let secs = v["expires_in"].as_u64().unwrap_or(3600).saturating_sub(60).max(30);
    Ok(Tokens { access, refresh, expires: Instant::now() + Duration::from_secs(secs) })
}

// ------------------------------------------------------------------ Twitch

#[derive(Debug, PartialEq)]
struct DeviceCode {
    device_code: String,
    user_code: String,
    verification_uri: String,
    interval: u64,
    expires_in: u64,
}

fn parse_device(v: &Value) -> Result<DeviceCode> {
    Ok(DeviceCode {
        device_code: v["device_code"].as_str().context("falta device_code")?.to_owned(),
        user_code: v["user_code"].as_str().context("falta user_code")?.to_owned(),
        verification_uri: v["verification_uri"].as_str().unwrap_or("https://www.twitch.tv/activate").to_owned(),
        interval: v["interval"].as_u64().unwrap_or(5).clamp(1, 30),
        expires_in: v["expires_in"].as_u64().unwrap_or(1800),
    })
}

fn twitch_device(client_id: &str) -> Result<DeviceCode> {
    let r = request("POST", "id.twitch.tv", "/oauth2/device", &[], Some(&[("client_id", client_id), ("scopes", TWITCH_SCOPES)]), None)?;
    if r.status != 200 {
        bail!("Twitch no dio código ({}); ¿el client id es de una aplicación de tipo «Público»?", api_error(&r));
    }
    parse_device(&r.body)
}

/// Ok(None) mientras el usuario no lo ha confirmado.
fn twitch_poll(client_id: &str, device_code: &str) -> Result<Option<Tokens>> {
    let form = [("client_id", client_id), ("scopes", TWITCH_SCOPES), ("device_code", device_code), ("grant_type", "urn:ietf:params:oauth:grant-type:device_code")];
    let r = request("POST", "id.twitch.tv", "/oauth2/token", &[], Some(&form), None)?;
    match r.status {
        200 => tokens_from(&r.body).map(Some),
        400 if r.body["message"].as_str() == Some("authorization_pending") => Ok(None),
        _ => bail!("Twitch: {}", api_error(&r)),
    }
}

fn twitch_refresh(client_id: &str, refresh: &str) -> Result<Tokens> {
    let r = request("POST", "id.twitch.tv", "/oauth2/token", &[], Some(&[("grant_type", "refresh_token"), ("refresh_token", refresh), ("client_id", client_id)]), None)?;
    if r.status != 200 {
        bail!("la sesión de Twitch ha caducado ({}); vuelve a iniciarla", api_error(&r));
    }
    tokens_from(&r.body)
}

/// Id del usuario de Twitch: el de la sesión (sin `login`) o el de un canal.
fn twitch_user(client_id: &str, access: &str, login: Option<&str>) -> Result<(String, String)> {
    let path = match login {
        Some(l) => format!("/helix/users?login={}", url_encode(l)),
        None => "/helix/users".into(),
    };
    let auth = format!("Bearer {access}");
    let r = request("GET", "api.twitch.tv", &path, &[("Authorization", &auth), ("Client-Id", client_id)], None, None)?;
    if r.status != 200 {
        bail!("Twitch (usuarios): {}", api_error(&r));
    }
    let u = &r.body["data"][0];
    let id = u["id"].as_str().ok_or_else(|| anyhow!("Twitch no conoce el canal {}", login.unwrap_or("")))?;
    Ok((id.to_owned(), u["login"].as_str().unwrap_or("").to_owned()))
}

/// Error si Twitch no lo publica (y por qué: modo lento, duplicado, AutoMod…).
fn twitch_sent(r: &Response) -> Result<()> {
    if r.status != 200 {
        bail!("{}", api_error(r));
    }
    let d = &r.body["data"][0];
    if d["is_sent"].as_bool() == Some(true) {
        return Ok(());
    }
    let why = d["drop_reason"]["message"].as_str().or_else(|| d["drop_reason"]["code"].as_str()).unwrap_or("sin motivo");
    bail!("Twitch no lo publicó: {why}")
}

// ------------------------------------------------------------------ Kick

/// PKCE: verificador aleatorio y su desafío (SHA-256 en base64url sin relleno).
fn pkce_challenge(verifier: &str) -> String {
    use base64::Engine;
    use sha2::Digest;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(verifier.as_bytes()))
}

fn random_token(len: usize) -> String {
    const ABC: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~";
    let mut bytes = vec![0u8; len];
    let _ = getrandom::fill(&mut bytes);
    bytes.iter().map(|b| ABC[*b as usize % ABC.len()] as char).collect()
}

pub fn kick_redirect(port: u16) -> String {
    format!("http://localhost:{port}/callback")
}

fn kick_auth_url(client_id: &str, redirect: &str, state: &str, challenge: &str) -> String {
    format!(
        "https://id.kick.com/oauth/authorize?response_type=code&client_id={}&redirect_uri={}&scope={}&state={}&code_challenge={}&code_challenge_method=S256",
        url_encode(client_id),
        url_encode(redirect),
        url_encode(KICK_SCOPES),
        url_encode(state),
        url_encode(challenge)
    )
}

/// `GET /callback?code=…&state=…` → el código, o el error que mandó Kick. `None` si no trae el
/// `state` de esta petición: la ha llamado otro (una web cualquiera), no la vuelta de Kick.
fn parse_callback(request_line: &str, state: &str) -> Option<Result<String>> {
    let path = request_line.split_whitespace().nth(1).unwrap_or("");
    let query = path.split_once('?').map_or("", |(_, q)| q);
    let get = |k: &str| query.split('&').find_map(|p| p.split_once('=').filter(|(a, _)| *a == k).map(|(_, v)| url_decode(v)));
    if get("state").as_deref() != Some(state) {
        return None;
    }
    Some(match get("error") {
        Some(e) => Err(anyhow!("Kick no dio permiso: {e}")),
        None => get("code").context("la vuelta de Kick no trae el código"),
    })
}

fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => match u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or(""), 16) {
                Ok(v) => {
                    out.push(v);
                    i += 2;
                }
                Err(_) => out.push(b'%'),
            },
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Espera la vuelta del navegador en localhost (IPv4 e IPv6) durante `timeout`. Devuelve el código.
fn wait_callback(port: u16, state: &str, timeout: Duration) -> Result<String> {
    let listeners: Vec<std::net::TcpListener> = ["127.0.0.1", "[::1]"]
        .iter()
        .filter_map(|h| std::net::TcpListener::bind(format!("{h}:{port}")).ok())
        .inspect(|l| {
            let _ = l.set_nonblocking(true);
        })
        .collect();
    if listeners.is_empty() {
        bail!("el puerto {port} está ocupado; cambia «kick_redirect_port» y la dirección de vuelta de tu app de Kick");
    }
    let end = Instant::now() + timeout;
    while Instant::now() < end {
        for l in &listeners {
            let Ok((mut s, _)) = l.accept() else { continue };
            let _ = s.set_nonblocking(false);
            let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
            let mut buf = [0u8; 4096];
            let n = s.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let first = req.lines().next().unwrap_or("");
            if !first.contains("/callback") {
                let _ = s.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                continue;
            }
            let Some(result) = parse_callback(first, state) else {
                log::warn!("Kick: se ignora una vuelta que no es de esta petición");
                let _ = s.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                continue;
            };
            let page = match &result {
                Ok(_) => "<h2>Streamingo: sesi&oacute;n de Kick iniciada.</h2><p>Ya puedes cerrar esta pesta&ntilde;a.</p>".to_owned(),
                Err(e) => format!("<h2>Streamingo: no se pudo iniciar sesi&oacute;n en Kick.</h2><p>{}</p>", html_escape(&format!("{e:#}"))),
            };
            let html = format!("<!doctype html><meta charset=utf-8><body style=\"font-family:sans-serif;background:#16171d;color:#eee;padding:40px\">{page}</body>");
            let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}", html.len());
            return result;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    bail!("no llegó la vuelta de Kick en {} minutos; vuelve a intentarlo", timeout.as_secs() / 60)
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn kick_token(form: &[(&str, &str)]) -> Result<Tokens> {
    let r = request("POST", "id.kick.com", "/oauth/token", &[], Some(form), None)?;
    if r.status != 200 {
        bail!("Kick no dio el token ({})", api_error(&r));
    }
    tokens_from(&r.body)
}

fn kick_channel(access: &str, slug: &str) -> Result<u64> {
    let auth = format!("Bearer {access}");
    let r = request("GET", "api.kick.com", &format!("/public/v1/channels?slug={}", url_encode(slug)), &[("Authorization", &auth)], None, None)?;
    if r.status != 200 {
        bail!("Kick (canales): {}", api_error(&r));
    }
    r.body["data"][0]["broadcaster_user_id"].as_u64().ok_or_else(|| anyhow!("Kick no conoce el canal {slug}"))
}

fn kick_me(access: &str) -> Result<String> {
    let auth = format!("Bearer {access}");
    let r = request("GET", "api.kick.com", "/public/v1/users", &[("Authorization", &auth)], None, None)?;
    if r.status != 200 {
        bail!("Kick (usuario): {}", api_error(&r));
    }
    Ok(r.body["data"][0]["name"].as_str().unwrap_or("?").to_owned())
}

fn kick_sent(r: &Response) -> Result<()> {
    if r.status != 200 {
        bail!("{}", api_error(r));
    }
    if r.body["data"]["is_sent"].as_bool() == Some(false) {
        bail!("Kick no lo publicó");
    }
    Ok(())
}

// ------------------------------------------------------------------ hilo

struct Session {
    tokens: Tokens,
    /// Twitch: id del usuario de la sesión (quien escribe).
    me: String,
    /// Id del canal donde se escribe, ya pedido (se borra si cambia el canal).
    channel_id: Option<String>,
}

struct Worker {
    cfg: crate::config::ChatSettings,
    tx: Sender<ChatEvent>,
    logged: std::sync::Arc<parking_lot::Mutex<Vec<Platform>>>,
    twitch: Option<Session>,
    kick: Option<Session>,
    /// Para que el hilo de seguidores pida credenciales a este mismo hilo.
    me: Sender<Command>,
    /// Sube al cerrar sesión o cambiar de canal: el hilo de seguidores de antes se para.
    follows_gen: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

impl Worker {
    fn new(cfg: crate::config::ChatSettings, tx: Sender<ChatEvent>, logged: std::sync::Arc<parking_lot::Mutex<Vec<Platform>>>, me: Sender<Command>) -> Self {
        Self { cfg, tx, logged, twitch: None, kick: None, me, follows_gen: Default::default() }
    }

    /// Avisos de seguidores nuevos de Twitch (EventSub). Se lanza al tener sesión y canal.
    fn start_follows(&self) {
        if self.twitch.is_none() || self.cfg.twitch.is_none() {
            return;
        }
        let generation = self.follows_gen.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        let (gen_now, me, tx) = (self.follows_gen.clone(), self.me.clone(), self.tx.clone());
        let _ = std::thread::Builder::new().name("twitch-seguidores".into()).spawn(move || {
            let alive = || gen_now.load(std::sync::atomic::Ordering::SeqCst) == generation;
            let mut wait = 5u64;
            while alive() {
                match follows_session(&me, &tx, &alive) {
                    Ok(()) => wait = 5,
                    Err(FollowsError::Stop(msg)) => {
                        let _ = tx.send(ChatEvent::Status { platform: Platform::Twitch, text: msg });
                        return;
                    }
                    Err(FollowsError::Retry(e)) => {
                        log::warn!("seguidores de Twitch: {e:#}");
                        for _ in 0..wait * 10 {
                            if !alive() {
                                return;
                            }
                            std::thread::sleep(Duration::from_millis(100));
                        }
                        wait = (wait * 2).min(120);
                    }
                }
            }
        });
    }

    fn stop_follows(&self) {
        self.follows_gen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    fn twitch_creds(&mut self) -> Result<(String, String, String, String)> {
        self.fresh(Platform::Twitch)?;
        let cid = self.cfg.twitch_client_id.clone().context("falta el client id de Twitch")?;
        let channel = self.cfg.twitch.clone().context("no hay canal de Twitch")?;
        let s = self.twitch.as_mut().context("no has iniciado sesión en Twitch")?;
        if s.channel_id.is_none() {
            s.channel_id = Some(twitch_user(&cid, &s.tokens.access, Some(&channel))?.0);
        }
        Ok((cid, s.tokens.access.clone(), s.me.clone(), s.channel_id.clone().unwrap_or_default()))
    }

    fn say(&self, platform: Platform, text: impl Into<String>) {
        let _ = self.tx.send(ChatEvent::Status { platform, text: text.into() });
    }

    fn publish_logged(&self) {
        let mut l = Vec::new();
        if self.twitch.is_some() {
            l.push(Platform::Twitch);
        }
        if self.kick.is_some() {
            l.push(Platform::Kick);
        }
        *self.logged.lock() = l;
    }

    fn run(mut self, rx: Receiver<Command>) {
        // Las sesiones guardadas se recuperan solas al abrir.
        let secrets = Secrets::load().unwrap_or_default();
        for (p, key) in [(Platform::Twitch, KEY_TWITCH_REFRESH), (Platform::Kick, KEY_KICK_REFRESH)] {
            if secrets.has(key)
                && let Err(e) = self.resume(p)
            {
                self.say(p, format!("no se pudo recuperar la sesión: {e:#}"));
            }
        }
        self.publish_logged();
        self.start_follows();
        for cmd in rx {
            let had_twitch = self.twitch.is_some();
            let old_channel = self.cfg.twitch.clone();
            let relogin = matches!(cmd, Command::LoginTwitch);
            let result = match cmd {
                Command::TwitchCreds(reply) => {
                    let _ = reply.send(self.twitch_creds());
                    continue;
                }
                Command::Send { to, text } => {
                    for p in to {
                        if let Err(e) = self.send(p, &text) {
                            self.say(p, format!("no se envió: {e:#}"));
                        }
                    }
                    Ok(())
                }
                Command::LoginTwitch => self.login_twitch().map_err(|e| (Platform::Twitch, e)),
                Command::LoginKick { secret } => self.login_kick(secret).map_err(|e| (Platform::Kick, e)),
                Command::Logout(p) => {
                    self.logout(p);
                    Ok(())
                }
                Command::Config(c) => {
                    // Otro canal: su id se vuelve a pedir al escribir.
                    if c.twitch != self.cfg.twitch
                        && let Some(s) = &mut self.twitch
                    {
                        s.channel_id = None;
                    }
                    if c.kick != self.cfg.kick
                        && let Some(s) = &mut self.kick
                    {
                        s.channel_id = None;
                    }
                    self.cfg = c;
                    Ok(())
                }
            };
            if let Err((p, e)) = result {
                self.say(p, format!("{e:#}"));
            }
            self.publish_logged();
            // Sesión nueva, cerrada o canal distinto: el aviso de seguidores vuelve a empezar.
            if relogin || self.twitch.is_some() != had_twitch || self.cfg.twitch != old_channel {
                self.stop_follows();
                self.start_follows();
            }
        }
    }

    fn save_refresh(key: &str, refresh: &str) -> Result<()> {
        let mut s = Secrets::load()?;
        s.set(key, refresh)?;
        s.save()
    }

    /// Vuelve a pedir el token de acceso con el de renovación guardado.
    fn resume(&mut self, p: Platform) -> Result<()> {
        let secrets = Secrets::load()?;
        match p {
            Platform::Twitch => {
                let cid = self.cfg.twitch_client_id.clone().context("falta el client id de Twitch")?;
                let refresh = secrets.get(KEY_TWITCH_REFRESH).context("no hay sesión guardada")?.to_owned();
                let tokens = twitch_refresh(&cid, &refresh)?;
                // En Twitch el token de renovación sirve una sola vez: se guarda el nuevo.
                Self::save_refresh(KEY_TWITCH_REFRESH, &tokens.refresh)?;
                let (me, login) = twitch_user(&cid, &tokens.access, None)?;
                self.twitch = Some(Session { tokens, me, channel_id: None });
                self.say(p, format!("puedes escribir como {login}"));
            }
            Platform::Kick => {
                let cid = self.cfg.kick_client_id.clone().context("falta el client id de Kick")?;
                let secret = secrets.get(KEY_KICK_SECRET).context("falta la clave secreta de Kick")?.to_owned();
                let refresh = secrets.get(KEY_KICK_REFRESH).context("no hay sesión guardada")?.to_owned();
                let tokens = kick_token(&[("grant_type", "refresh_token"), ("refresh_token", &refresh), ("client_id", &cid), ("client_secret", &secret)])?;
                if !tokens.refresh.is_empty() {
                    Self::save_refresh(KEY_KICK_REFRESH, &tokens.refresh)?;
                }
                let name = kick_me(&tokens.access)?;
                self.kick = Some(Session { tokens, me: name.clone(), channel_id: None });
                self.say(p, format!("puedes escribir como {name}"));
            }
        }
        Ok(())
    }

    fn login_twitch(&mut self) -> Result<()> {
        let cid = self.cfg.twitch_client_id.clone().context("falta el client id de Twitch")?;
        let dc = twitch_device(&cid)?;
        self.say(Platform::Twitch, format!("abre {} e introduce el código {} (te lo abro en el navegador)", dc.verification_uri, dc.user_code));
        open_browser(&dc.verification_uri);
        let end = Instant::now() + Duration::from_secs(dc.expires_in.min(1800));
        let tokens = loop {
            if Instant::now() > end {
                bail!("el código ha caducado; vuelve a iniciar sesión");
            }
            std::thread::sleep(Duration::from_secs(dc.interval));
            if let Some(t) = twitch_poll(&cid, &dc.device_code)? {
                break t;
            }
        };
        Self::save_refresh(KEY_TWITCH_REFRESH, &tokens.refresh)?;
        let (me, login) = twitch_user(&cid, &tokens.access, None)?;
        self.twitch = Some(Session { tokens, me, channel_id: None });
        self.say(Platform::Twitch, format!("sesión iniciada: puedes escribir como {login}"));
        Ok(())
    }

    fn login_kick(&mut self, new_secret: Option<String>) -> Result<()> {
        let cid = self.cfg.kick_client_id.clone().context("falta el client id de Kick")?;
        let mut secrets = Secrets::load()?;
        if let Some(s) = new_secret {
            secrets.set(KEY_KICK_SECRET, &s)?;
            secrets.save()?;
        }
        let secret = secrets.get(KEY_KICK_SECRET).context("falta la clave secreta de Kick")?.to_owned();
        let redirect = kick_redirect(self.cfg.kick_redirect_port);
        let (verifier, state) = (random_token(64), random_token(24));
        let url = kick_auth_url(&cid, &redirect, &state, &pkce_challenge(&verifier));
        self.say(Platform::Kick, "acepta el permiso en el navegador (te lo abro)");
        open_browser(&url);
        let code = wait_callback(self.cfg.kick_redirect_port, &state, Duration::from_secs(300))?;
        let form = [
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("client_id", &cid),
            ("client_secret", &secret),
            ("redirect_uri", &redirect),
            ("code_verifier", &verifier),
        ];
        let tokens = kick_token(&form)?;
        Self::save_refresh(KEY_KICK_REFRESH, &tokens.refresh)?;
        let name = kick_me(&tokens.access)?;
        self.kick = Some(Session { tokens, me: name.clone(), channel_id: None });
        self.say(Platform::Kick, format!("sesión iniciada: puedes escribir como {name}"));
        Ok(())
    }

    fn logout(&mut self, p: Platform) {
        match p {
            Platform::Twitch => self.twitch = None,
            Platform::Kick => self.kick = None,
        }
        if let Ok(mut s) = Secrets::load() {
            s.remove(if p == Platform::Twitch { KEY_TWITCH_REFRESH } else { KEY_KICK_REFRESH });
            let _ = s.save();
        }
        self.say(p, "sesión cerrada");
    }

    /// Token de acceso vigente (lo renueva si ha caducado).
    fn fresh(&mut self, p: Platform) -> Result<()> {
        let expired = match p {
            Platform::Twitch => self.twitch.as_ref().map(|s| s.tokens.expires <= Instant::now()),
            Platform::Kick => self.kick.as_ref().map(|s| s.tokens.expires <= Instant::now()),
        };
        match expired {
            None => bail!("no has iniciado sesión (clic derecho en el chat)"),
            Some(true) => self.resume(p),
            Some(false) => Ok(()),
        }
    }

    fn send(&mut self, p: Platform, text: &str) -> Result<()> {
        self.fresh(p)?;
        let r = self.send_once(p, text)?;
        // 401: el token se invalidó antes de tiempo (cambio de contraseña…); se renueva una vez.
        if r.status == 401 {
            self.resume(p)?;
            let r = self.send_once(p, text)?;
            return if p == Platform::Twitch { twitch_sent(&r) } else { kick_sent(&r) };
        }
        if p == Platform::Twitch { twitch_sent(&r) } else { kick_sent(&r) }
    }

    fn send_once(&mut self, p: Platform, text: &str) -> Result<Response> {
        match p {
            Platform::Twitch => {
                let cid = self.cfg.twitch_client_id.clone().context("falta el client id de Twitch")?;
                let channel = self.cfg.twitch.clone().context("pon tu canal de Twitch (clic derecho en el chat)")?;
                let s = self.twitch.as_mut().context("no has iniciado sesión en Twitch")?;
                if s.channel_id.is_none() {
                    s.channel_id = Some(twitch_user(&cid, &s.tokens.access, Some(&channel))?.0);
                }
                let body = serde_json::json!({ "broadcaster_id": s.channel_id, "sender_id": s.me, "message": text });
                let auth = format!("Bearer {}", s.tokens.access);
                request("POST", "api.twitch.tv", "/helix/chat/messages", &[("Authorization", &auth), ("Client-Id", &cid)], None, Some(&body))
            }
            Platform::Kick => {
                let slug = self.cfg.kick.clone().context("pon tu canal de Kick (clic derecho en el chat)")?;
                let s = self.kick.as_mut().context("no has iniciado sesión en Kick")?;
                if s.channel_id.is_none() {
                    s.channel_id = Some(kick_channel(&s.tokens.access, &slug)?.to_string());
                }
                let id: u64 = s.channel_id.as_deref().unwrap_or("0").parse().unwrap_or(0);
                let body = serde_json::json!({ "broadcaster_user_id": id, "content": text, "type": "user" });
                let auth = format!("Bearer {}", s.tokens.access);
                request("POST", "api.kick.com", "/public/v1/chat", &[("Authorization", &auth)], None, Some(&body))
            }
        }
    }
}

enum FollowsError {
    /// No tiene arreglo sin que el usuario haga algo (permiso que falta…): se avisa y se para.
    Stop(String),
    Retry(anyhow::Error),
}

impl<E: Into<anyhow::Error>> From<E> for FollowsError {
    fn from(e: E) -> Self {
        FollowsError::Retry(e.into())
    }
}

/// Una conexión a EventSub de Twitch: se suscribe a `channel.follow` y manda cada seguidor
/// nuevo como alerta. Vuelve al cerrarse la conexión (el que llama reconecta).
fn follows_session(me: &Sender<Command>, tx: &Sender<ChatEvent>, alive: &dyn Fn() -> bool) -> std::result::Result<(), FollowsError> {
    let host = "eventsub.wss.twitch.tv";
    let mut s = crate::chat::tls_connect(host, 443)?;
    crate::ws::client_handshake(&mut s, host, "/ws")?;
    s.sock.set_read_timeout(Some(Duration::from_secs(40)))?;
    loop {
        if !alive() {
            return Ok(());
        }
        let text = match crate::ws::read_server_message(&mut s)? {
            crate::ws::Frame::Text(t) => t,
            crate::ws::Frame::Close => return Ok(()),
            crate::ws::Frame::Binary(_) => continue,
        };
        let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        match v["metadata"]["message_type"].as_str().unwrap_or("") {
            "session_welcome" => {
                let session = v["payload"]["session"]["id"].as_str().unwrap_or("").to_owned();
                let (reply, rx) = unbounded();
                me.send(Command::TwitchCreds(reply)).map_err(|_| FollowsError::Stop("sesión de Twitch cerrada".into()))?;
                let (cid, access, user, channel) = rx.recv_timeout(Duration::from_secs(60)).map_err(|e| FollowsError::Retry(e.into()))??;
                let body = serde_json::json!({
                    "type": "channel.follow",
                    "version": "2",
                    "condition": { "broadcaster_user_id": channel, "moderator_user_id": user },
                    "transport": { "method": "websocket", "session_id": session },
                });
                let auth = format!("Bearer {access}");
                let r = request("POST", "api.twitch.tv", "/helix/eventsub/subscriptions", &[("Authorization", &auth), ("Client-Id", &cid)], None, Some(&body))?;
                match r.status {
                    200..=299 => {
                        let _ = tx.send(ChatEvent::Status { platform: Platform::Twitch, text: "avisos de seguidores activados".into() });
                    }
                    401 | 403 => {
                        return Err(FollowsError::Stop(format!(
                            "para avisar de los seguidores, cierra la sesión de Twitch y vuelve a iniciarla (falta un permiso nuevo; {})",
                            api_error(&r)
                        )));
                    }
                    _ => return Err(FollowsError::Retry(anyhow!("EventSub: {}", api_error(&r)))),
                }
            }
            "notification" if v["payload"]["subscription"]["type"] == "channel.follow" => {
                let e = &v["payload"]["event"];
                let user = e["user_name"].as_str().or_else(|| e["user_login"].as_str()).unwrap_or("Alguien");
                let _ = tx.send(ChatEvent::Alert { platform: Platform::Twitch, event: "new_follower".into(), user: user.to_owned(), text: String::new(), meta: Value::Null });
            }
            // Twitch pide cambiar de servidor: se reconecta (y se vuelve a suscribir).
            "session_reconnect" => return Ok(()),
            _ => {}
        }
    }
}

/// Abre una dirección https en el navegador de Windows.
fn open_browser(url: &str) {
    if !url.starts_with("https://") {
        return;
    }
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::{HSTRING, PCWSTR, w};
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
        ShellExecuteW(None, w!("open"), &HSTRING::from(url), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
    }
}

/// Lo que se puede escribir de una vez (los dos cortan en 500 caracteres).
pub fn check_message(text: &str) -> Result<String> {
    let t = text.trim();
    if t.is_empty() {
        bail!("el mensaje está vacío");
    }
    if t.chars().count() > 500 {
        bail!("el mensaje tiene {} caracteres; el máximo es 500", t.chars().count());
    }
    Ok(t.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_s256() {
        // Valor calculado aparte (hashlib + base64url sin relleno de Python).
        assert_eq!(pkce_challenge("dBjftJeZ4CVP-mgYsJ5GYrHQr5Ty2mgf1A4lRdOHzOE"), "KtXYxycLAJy1BwOX_JTPqvSEnW2vZyMvNCB0EGwm6wk");
        let v = random_token(64);
        assert_eq!(v.len(), 64);
        assert_ne!(v, random_token(64));
    }

    #[test]
    fn codificar_formularios_y_urls() {
        assert_eq!(form_encode(&[("scopes", "user:write:chat"), ("a b", "ñ&=")]), "scopes=user%3Awrite%3Achat&a%20b=%C3%B1%26%3D");
        let url = kick_auth_url("cid", "http://localhost:4467/callback", "st", "ch");
        assert!(url.starts_with("https://id.kick.com/oauth/authorize?response_type=code&client_id=cid&redirect_uri=http%3A%2F%2Flocalhost%3A4467%2Fcallback"));
        assert!(url.contains("scope=user%3Aread%20channel%3Aread%20chat%3Awrite") && url.ends_with("code_challenge=ch&code_challenge_method=S256"));
        assert_eq!(url_decode("a%20b+c%C3%B1%zz%"), "a b cñ%zz%");
    }

    #[test]
    fn vuelta_de_kick() {
        assert_eq!(parse_callback("GET /callback?code=abc%2D1&state=xyz HTTP/1.1", "xyz").unwrap().unwrap(), "abc-1");
        for other in ["GET /callback?code=abc&state=otro HTTP/1.1", "GET /callback?code=abc HTTP/1.1", "GET /callback?error=access_denied HTTP/1.1"] {
            assert!(parse_callback(other, "xyz").is_none(), "{other}");
        }
        let e = parse_callback("GET /callback?error=access_denied&state=x HTTP/1.1", "x").unwrap().unwrap_err();
        assert!(format!("{e}").contains("access_denied"));
        assert!(parse_callback("GET /callback HTTP/1.1", "").is_none());
    }

    #[test]
    fn respuestas() {
        let r = parse_response(b"HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\n\r\n{\"status\":400,\"message\":\"authorization_pending\"}").unwrap();
        assert_eq!((r.status, r.body["message"].as_str()), (400, Some("authorization_pending")));
        let dc = parse_device(&serde_json::json!({"device_code":"d","user_code":"ABCDEFGH","verification_uri":"https://www.twitch.tv/activate?public=true&device-code=ABCDEFGH","interval":5,"expires_in":1800})).unwrap();
        assert_eq!((dc.user_code.as_str(), dc.interval), ("ABCDEFGH", 5));
        let ok = Response { status: 200, body: serde_json::json!({"data":[{"message_id":"1","is_sent":true,"drop_reason":null}]}) };
        assert!(twitch_sent(&ok).is_ok());
        let drop = Response { status: 200, body: serde_json::json!({"data":[{"is_sent":false,"drop_reason":{"code":"msg_duplicate","message":"duplicado"}}]}) };
        assert!(format!("{}", twitch_sent(&drop).unwrap_err()).contains("duplicado"));
        let kick = Response { status: 200, body: serde_json::json!({"message":"OK","data":{"is_sent":true,"message_id":"u"}}) };
        assert!(kick_sent(&kick).is_ok());
        assert!(kick_sent(&Response { status: 401, body: serde_json::json!({"message":"Unauthorized"}) }).is_err());
        let t = tokens_from(&serde_json::json!({"access_token":"a","refresh_token":"r","expires_in":14400})).unwrap();
        assert_eq!((t.access.as_str(), t.refresh.as_str()), ("a", "r"));
    }

    #[test]
    fn mensajes() {
        assert_eq!(check_message("  hola  ").unwrap(), "hola");
        assert!(check_message("   ").is_err());
        assert!(check_message(&"é".repeat(501)).is_err());
        assert!(check_message(&"é".repeat(500)).is_ok());
    }

    /// Contra las APIs de verdad con credenciales inventadas: tienen que contestar con un
    /// error que se entienda. `cargo test -- --ignored red_`
    #[test]
    #[ignore]
    fn red_twitch_y_kick_rechazan_credenciales_falsas() {
        let e = twitch_device("streamingoclientidinventado0000000").unwrap_err();
        println!("Twitch: {e:#}");
        assert!(format!("{e:#}").contains("HTTP 4"), "{e:#}");
        let e = kick_token(&[("grant_type", "refresh_token"), ("refresh_token", "x"), ("client_id", "inventado"), ("client_secret", "inventada")]).unwrap_err();
        println!("Kick: {e:#}");
        assert!(format!("{e:#}").contains("HTTP 4"), "{e:#}");
        let e = twitch_user("streamingoclientidinventado0000000", "tokeninventado", None).unwrap_err();
        println!("Twitch usuarios: {e:#}");
    }

    #[test]
    fn la_vuelta_llega_por_localhost() {
        let port = 47_000 + (std::process::id() % 1000) as u16;
        let t = std::thread::spawn(move || wait_callback(port, "s", Duration::from_secs(5)));
        std::thread::sleep(Duration::from_millis(200));
        // Una web que llama antes no corta la espera.
        let mut web = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        web.write_all(b"GET /callback?error=x&state=inventado HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
        let mut no = String::new();
        let _ = web.read_to_string(&mut no);
        assert!(no.starts_with("HTTP/1.1 400"), "{no}");
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.write_all(b"GET /callback?code=c0de&state=s HTTP/1.1\r\nHost: localhost\r\n\r\n").unwrap();
        let mut page = String::new();
        let _ = s.read_to_string(&mut page);
        assert!(page.starts_with("HTTP/1.1 200") && page.contains("iniciada"));
        assert_eq!(t.join().unwrap().unwrap(), "c0de");
    }
}
