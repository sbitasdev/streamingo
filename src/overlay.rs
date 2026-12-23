//! Chat en pantalla de Streamingo: una página local con el chat de Twitch y Kick juntos,
//! para ponerla como fuente web en vez de Social Stream Ninja.
//!
//!   http://127.0.0.1:4466/chat?max=12&fade=30&size=22[&nocolon]
//!
//! - `/chat`: la página (fondo transparente, mensajes abajo).
//! - `/events`: los mensajes en directo (Server-Sent Events). Al conectarse se reenvían
//!   los últimos, así una fuente que se recarga no se queda vacía.
//! - `/api`: WebSocket con el chat **y las alertas** (seguidores, subs, regalos, bits, raids,
//!   Kicks) en el mismo formato que la API de Social Stream Ninja (`type`, `chatname`,
//!   `chatmessage`, `event`, `meta`…). Las alertas, metas y comandos del kit se conectan aquí
//!   en vez de a SSN. No repite lo anterior al conectarse (una alerta no debe salir dos veces).
//!
//! - `/alertas`: las alertas propias en pantalla (ver `alerts.rs`), con `/alertas/events` (las
//!   alertas en directo, de una en una y sin pisarse) y `/alertas/media/<tipo>/<image|sound>`
//!   (la imagen y el sonido de cada tipo, tal como dice la configuración).
//!
//! Solo escucha en 127.0.0.1: no se ve desde fuera del PC. Y solo contesta si le llaman por ese
//! nombre (cabecera `Host`) y, en `/api`, si la página es de este PC (`Origin`): si no, una web
//! cualquiera podría leerlo desde el navegador (DNS rebinding, WebSocket entre orígenes).

use crate::alerts::{AlertData, AlertKind, AlertQueue, AlertShow, AlertsConfig};
use crate::chat::{ChatEvent, Platform};
use anyhow::{Context, Result};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, unbounded};
use parking_lot::Mutex;
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const DEFAULT_PORT: u16 = 4466;
const HISTORY: usize = 50;

/// Número de una alerta, su imagen y su sonido.
type RecentMedia = (u64, Option<String>, Option<String>);

#[derive(Default)]
struct Hub {
    clients: Mutex<Vec<Sender<String>>>,
    history: Mutex<VecDeque<String>>,
    /// Conexiones a `/api` (formato de SSN).
    api: Mutex<Vec<Sender<String>>>,
    /// Páginas de alertas abiertas (`/alertas/events`).
    alert_pages: Mutex<Vec<Sender<String>>>,
    /// Vistas previas de la ventana de Alertas (`/alertas/preview-events`): sin cola ni lienzo.
    preview_pages: Mutex<Vec<Sender<String>>>,
    alerts: Mutex<AlertsConfig>,
    /// Imagen y sonido de las últimas alertas, por su número (`/alertas/media/<n>/…`).
    recent_media: Mutex<VecDeque<RecentMedia>>,
    next_alert_id: AtomicU64,
}

#[derive(Clone)]
pub struct Overlay {
    hub: Arc<Hub>,
    pub port: u16,
    /// A la cola de alertas (la lleva su propio hilo).
    queue: Sender<QueueCmd>,
}

enum QueueCmd {
    Push(AlertShow),
    Clear,
}

impl Overlay {
    /// Escucha en 127.0.0.1:`port` (0 = uno libre, para los tests).
    pub fn start(port: u16) -> Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", port)).with_context(|| format!("el puerto {port} del chat en pantalla está ocupado"))?;
        let port = listener.local_addr()?.port();
        let hub = Arc::new(Hub::default());
        let h = hub.clone();
        std::thread::Builder::new().name("chat en pantalla".into()).spawn(move || {
            for conn in listener.incoming() {
                let Ok(stream) = conn else { continue };
                let h = h.clone();
                let _ = std::thread::Builder::new().name("chat en pantalla (cliente)".into()).spawn(move || {
                    if let Err(e) = serve(stream, &h) {
                        log::debug!("chat en pantalla: {e:#}");
                    }
                });
            }
        })?;
        let (queue, rx) = unbounded();
        let h = hub.clone();
        std::thread::Builder::new().name("alertas".into()).spawn(move || run_queue(&h, rx))?;
        log::info!("chat en pantalla en http://127.0.0.1:{port}/chat y alertas en /alertas");
        Ok(Self { hub, port, queue })
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/chat", self.port)
    }

    pub fn alerts_url(&self) -> String {
        format!("http://127.0.0.1:{}/alertas", self.port)
    }

    /// La configuración de las alertas (al arrancar y cada vez que cambia).
    pub fn set_alerts(&self, cfg: &AlertsConfig) {
        let mut cur = self.hub.alerts.lock();
        if *cur != *cfg {
            *cur = cfg.clone();
        }
    }

    /// Lanza una alerta de ejemplo de ese tipo (sale aunque esté apagada).
    pub fn test_alert(&self, kind: AlertKind) {
        let cfg = self.hub.alerts.lock().clone();
        self.test_alert_with(&cfg, kind);
    }

    /// Como `test_alert`, con otra configuración (la de la ventana de Alertas, sin guardar).
    pub fn test_alert_with(&self, cfg: &AlertsConfig, kind: AlertKind) {
        let english = crate::i18n::is_english();
        if let Some(a) = cfg.show(&kind.sample(english), english, true) {
            let _ = self.queue.send(QueueCmd::Push(a));
        }
    }

    pub fn preview_url(&self) -> String {
        format!("http://127.0.0.1:{}/alertas?preview=1", self.port)
    }

    /// Enseña una alerta de ejemplo solo en las vistas previas (al momento, sin cola: no sale
    /// en el lienzo ni en el directo).
    pub fn preview_alert(&self, cfg: &AlertsConfig, kind: AlertKind) {
        let english = crate::i18n::is_english();
        if let Some(a) = cfg.show(&kind.sample(english), english, true) {
            let json = register(&self.hub, &a);
            self.hub.preview_pages.lock().retain(|c| c.send(json.clone()).is_ok());
        }
    }

    /// Silencia (o no) las vistas previas, también lo que esté sonando.
    pub fn preview_mute(&self, muted: bool) {
        let json = serde_json::json!({ "mute": muted }).to_string();
        self.hub.preview_pages.lock().retain(|c| c.send(json.clone()).is_ok());
    }

    /// Quita las alertas que esperan en la cola.
    pub fn clear_alerts(&self) {
        let _ = self.queue.send(QueueCmd::Clear);
    }

    /// Reparte un mensaje a todas las páginas abiertas (los avisos de estado no se muestran)
    /// y, con las alertas, a las conexiones de `/api` y a la cola de las alertas propias.
    pub fn publish(&self, ev: &ChatEvent) {
        if let Some(json) = ssn_json(ev) {
            self.hub.api.lock().retain(|c| c.send(json.clone()).is_ok());
        }
        if let Some(d) = AlertData::from_event(ev) {
            let english = crate::i18n::is_english();
            if let Some(a) = self.hub.alerts.lock().show(&d, english, false) {
                let _ = self.queue.send(QueueCmd::Push(a));
            }
        }
        let ChatEvent::Message { platform, user, color, text, emotes } = ev else { return };
        let e: Vec<_> = emotes.iter().map(|e| serde_json::json!([e.start, e.end, e.url])).collect();
        let ts = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
        let p = if *platform == Platform::Twitch { "twitch" } else { "kick" };
        let json = serde_json::json!({ "p": p, "u": user, "c": color, "t": text, "e": e, "ts": ts }).to_string();
        // Mismo cerrojo que al conectarse: ningún mensaje se pierde ni se repite.
        let mut history = self.hub.history.lock();
        history.push_back(json.clone());
        if history.len() > HISTORY {
            history.pop_front();
        }
        self.hub.clients.lock().retain(|c| c.send(json.clone()).is_ok());
    }
}

/// El hilo de la cola: saca cada alerta cuando le toca y la manda a las páginas abiertas.
fn run_queue(hub: &Hub, rx: Receiver<QueueCmd>) {
    let mut q = AlertQueue::default();
    loop {
        let wait = q.wait(Instant::now()).unwrap_or(Duration::from_secs(1));
        match rx.recv_timeout(wait) {
            Ok(QueueCmd::Push(a)) => {
                if !q.push(a) {
                    log::warn!("alertas: la cola está llena; se tira una");
                }
            }
            Ok(QueueCmd::Clear) => q.clear(),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        let gap = Duration::from_millis(hub.alerts.lock().gap_ms.min(10_000) as u64);
        while let Some(a) = q.next_due(Instant::now(), gap) {
            let json = register(hub, &a);
            log::info!("alerta {}: {}", a.kind.id(), a.parts.iter().map(|(t, _)| t.as_str()).collect::<String>());
            hub.alert_pages.lock().retain(|c| c.send(json.clone()).is_ok());
        }
    }
}

/// Le da número a una alerta, apunta su imagen y su sonido (para servirlos) y la pasa a JSON.
fn register(hub: &Hub, a: &AlertShow) -> String {
    let id = hub.next_alert_id.fetch_add(1, Ordering::Relaxed) + 1;
    if a.image.is_some() || a.sound.is_some() {
        let mut recent = hub.recent_media.lock();
        recent.push_back((id, a.image.clone(), a.sound.clone()));
        while recent.len() > RECENT_MEDIA {
            recent.pop_front();
        }
    }
    a.to_json(id)
}

/// Tipo de un archivo de imagen o sonido por su extensión.
fn media_type(path: &str) -> &'static str {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "gif" => "image/gif",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "apng" => "image/apng",
        "webm" => "video/webm",
        "mp4" => "video/mp4",
        "mp3" => "audio/mpeg",
        "ogg" | "oga" => "audio/ogg",
        "wav" => "audio/wav",
        "m4a" | "aac" => "audio/aac",
        "flac" => "audio/flac",
        "opus" => "audio/opus",
        _ => "application/octet-stream",
    }
}

/// Cuántas alertas recientes guardan su imagen y su sonido (las que la página puede pedir aún).
const RECENT_MEDIA: usize = 32;

/// Lo que se sirve en `/alertas/media/<n>/<image|sound>`: solo la imagen o el sonido que llevaba
/// la alerta `n`, nunca una ruta que venga en la dirección.
fn media_target(hub: &Hub, rest: &str) -> Option<String> {
    let (id, what) = rest.split_once('/')?;
    let id: u64 = id.parse().ok()?;
    let recent = hub.recent_media.lock();
    let (_, image, sound) = recent.iter().find(|(n, _, _)| *n == id)?;
    match what {
        "image" => image.clone(),
        "sound" => sound.clone(),
        _ => None,
    }
}

/// Cabeceras de un archivo de alerta. Un SVG puede llevar código: en un `<img>` no se ejecuta,
/// pero abierto como página sería una de `127.0.0.1` y podría leer el chat. `sandbox` se lo impide
/// (sin código y sin origen), y `nosniff`, que otro archivo se tome por una página.
fn media_headers(path: &str, len: usize) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {len}\r\nContent-Security-Policy: sandbox\r\nX-Content-Type-Options: nosniff\r\nCache-Control: max-age=3600\r\nConnection: close\r\n\r\n",
        media_type(path)
    )
}

fn serve_media(out: &mut TcpStream, target: Option<String>) -> Result<()> {
    let Some(t) = target else {
        write!(out, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
        return Ok(());
    };
    let lower = t.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        // Sin saltos de línea: no se puede colar otra cabecera.
        let loc: String = t.chars().filter(|c| !c.is_control()).collect();
        write!(out, "HTTP/1.1 302 Found\r\nLocation: {loc}\r\nContent-Length: 0\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n")?;
        return Ok(());
    }
    let path = crate::alerts::media_path(&crate::config::config_dir(), &t).display().to_string();
    match std::fs::metadata(&path) {
        Ok(m) if m.is_file() && m.len() <= crate::alerts::MEDIA_MAX => {
            let body = std::fs::read(&path)?;
            out.write_all(media_headers(&path, body.len()).as_bytes())?;
            out.write_all(&body)?;
        }
        _ => {
            log::warn!("alertas: no se puede leer «{path}»");
            write!(out, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
        }
    }
    Ok(())
}

fn platform_name(p: Platform) -> &'static str {
    if p == Platform::Twitch { "twitch" } else { "kick" }
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

/// Un mensaje o una alerta con los campos de la API de Social Stream Ninja.
fn ssn_json(ev: &ChatEvent) -> Option<String> {
    let v = match ev {
        ChatEvent::Message { platform, user, color, text, .. } => serde_json::json!({
            "type": platform_name(*platform),
            "chatname": html_escape(user),
            "chatmessage": html_escape(text),
            "nameColor": color.clone().unwrap_or_default(),
        }),
        ChatEvent::Alert { platform, event, user, text, meta } => {
            let mut v = serde_json::json!({
                "type": platform_name(*platform),
                "event": event,
                "chatname": html_escape(user),
                "chatmessage": html_escape(text),
                "meta": meta,
            });
            if let Some(bits) = meta["bits"].as_u64() {
                v["bits"] = bits.into();
            }
            if event == "gift"
                && let Some(n) = meta["amount"].as_u64()
            {
                v["hasDonation"] = format!("{n} Kicks").into();
            }
            if let Some(n) = meta["total"].as_u64() {
                v["total"] = n.into();
            }
            v
        }
        ChatEvent::Status { .. } => return None,
    };
    Some(v.to_string())
}

fn serve(stream: TcpStream, hub: &Hub) -> Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request = String::new();
    reader.read_line(&mut request)?;
    let mut ws_key = None;
    let (mut local_host, mut local_origin) = (false, true);
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            match k.trim().to_ascii_lowercase().as_str() {
                "sec-websocket-key" => ws_key = Some(v.trim().to_owned()),
                "host" => local_host = crate::ws::is_local_host(v),
                "origin" => local_origin = crate::ws::is_local_origin(v),
                _ => {}
            }
        }
    }
    let path = request.split_whitespace().nth(1).unwrap_or("/");
    let route = path.split('?').next().unwrap_or("/");
    let mut out = stream;
    if !local_host || (route == "/api" && !local_origin) {
        write!(out, "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
        return Ok(());
    }
    match route {
        "/chat" | "/" => {
            let body = PAGE.as_bytes();
            write!(out, "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n", body.len())?;
            out.write_all(body)?;
        }
        "/alertas" => {
            let body = ALERTS_PAGE.as_bytes();
            write!(out, "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n", body.len())?;
            out.write_all(body)?;
        }
        "/alertas/events" | "/alertas/preview-events" => {
            // Sin historial: una alerta no debe salir dos veces al recargar la página.
            let (tx, rx) = unbounded();
            if route == "/alertas/events" { &hub.alert_pages } else { &hub.preview_pages }.lock().push(tx);
            out.set_write_timeout(Some(Duration::from_secs(10)))?;
            write!(out, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nCache-Control: no-store\r\nConnection: keep-alive\r\n\r\n: hola\n\n")?;
            out.flush()?;
            stream_events(out, rx)?;
        }
        r if r.starts_with("/alertas/media/") => {
            let target = media_target(hub, &r["/alertas/media/".len()..]);
            serve_media(&mut out, target)?;
        }
        "/events" => {
            let (tx, rx) = unbounded();
            let backlog: Vec<String> = {
                let history = hub.history.lock();
                hub.clients.lock().push(tx);
                history.iter().cloned().collect()
            };
            out.set_write_timeout(Some(Duration::from_secs(10)))?;
            write!(out, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nCache-Control: no-store\r\nConnection: keep-alive\r\n\r\n")?;
            for m in backlog {
                write!(out, "data: {m}\n\n")?;
            }
            out.flush()?;
            stream_events(out, rx)?;
        }
        "/api" if ws_key.is_some() => {
            let key = ws_key.unwrap();
            write!(out, "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n", crate::ws::accept_key(&key))?;
            out.flush()?;
            let (tx, rx) = unbounded();
            hub.api.lock().push(tx);
            api_client(out, rx)?;
        }
        _ => {
            write!(out, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
        }
    }
    Ok(())
}

/// Una conexión a `/api`: se le mandan los mensajes; lo que mande ella (el `join` de SSN) se
/// lee y se ignora, solo para saber cuándo se cierra.
fn api_client(out: TcpStream, rx: Receiver<String>) -> Result<()> {
    let mut reader = out.try_clone()?;
    reader.set_read_timeout(None)?;
    let closed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let c2 = closed.clone();
    std::thread::spawn(move || {
        while let Ok(f) = crate::ws::read_message(&mut reader) {
            if matches!(f, crate::ws::Frame::Close) {
                break;
            }
        }
        c2.store(true, std::sync::atomic::Ordering::Relaxed);
    });
    let mut out = out;
    out.set_write_timeout(Some(Duration::from_secs(10)))?;
    while !closed.load(std::sync::atomic::Ordering::Relaxed) {
        match rx.recv_timeout(Duration::from_secs(15)) {
            Ok(m) => crate::ws::write_text(&mut out, &m)?,
            // Ping: mantiene viva la conexión y detecta las que se cortaron sin avisar.
            Err(RecvTimeoutError::Timeout) => crate::ws::write_frame(&mut out, 0x9, b"")?,
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    Ok(())
}

fn stream_events(mut out: TcpStream, rx: Receiver<String>) -> Result<()> {
    loop {
        match rx.recv_timeout(Duration::from_secs(15)) {
            Ok(m) => write!(out, "data: {m}\n\n")?,
            // Comentario SSE: mantiene viva la conexión y detecta páginas cerradas.
            Err(RecvTimeoutError::Timeout) => write!(out, ": sigo aquí\n\n")?,
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
        out.flush()?;
    }
}

const PAGE: &str = r##"<!doctype html>
<html lang="es"><head><meta charset="utf-8"><title>Chat Streamingo</title>
<style>
  :root { --size: 22px; }
  html, body { margin: 0; height: 100%; background: transparent; overflow: hidden; }
  body { display: flex; flex-direction: column; justify-content: flex-end; padding: 8px; box-sizing: border-box;
         font: 600 var(--size)/1.3 "Segoe UI", system-ui, sans-serif; color: #fff; text-shadow: 0 1px 3px #000, 0 0 2px #000; }
  .m { margin: 3px 0; overflow-wrap: anywhere; transition: opacity .6s; }
  .m.out { opacity: 0; }
  .p { display: inline-block; width: .8em; height: .8em; border-radius: .2em; margin-right: .35em; vertical-align: -.05em; }
  .twitch .p { background: #9146ff; }
  .kick .p { background: #53fc18; }
  .u { font-weight: 800; margin-right: .25em; }
  .t { font-weight: 500; }
  .e { height: 1.5em; vertical-align: middle; margin: -.25em .05em; }
</style></head><body>
<script>
  const q = new URLSearchParams(location.search);
  const max = +(q.get("max") || 12), fade = +(q.get("fade") || 0) * 1000;
  if (q.get("size")) document.documentElement.style.setProperty("--size", q.get("size") + "px");
  const fallback = { twitch: "#bf94ff", kick: "#53fc18" };
  function add(m) {
    const age = Date.now() - m.ts;
    if (fade && age >= fade) return;
    const d = document.createElement("div");
    d.className = "m " + m.p;
    const p = document.createElement("span"); p.className = "p";
    const u = document.createElement("span"); u.className = "u"; u.textContent = m.u + (q.has("nocolon") ? "" : ":");
    u.style.color = m.c || fallback[m.p];
    const t = document.createElement("span"); t.className = "t";
    // Emotes: posiciones en caracteres (no en unidades UTF-16), como las da Twitch.
    const chars = Array.from(m.t); let pos = 0;
    for (const [s, e, url] of (m.e || [])) {
      if (s > pos) t.append(chars.slice(pos, s).join(""));
      const img = document.createElement("img"); img.className = "e"; img.src = url; img.alt = chars.slice(s, e).join("");
      t.append(img); pos = e;
    }
    if (pos < chars.length) t.append(chars.slice(pos).join(""));
    d.append(p, u, t);
    document.body.append(d);
    while (document.body.querySelectorAll(".m").length > max) document.body.querySelector(".m").remove();
    if (fade) setTimeout(() => { d.classList.add("out"); setTimeout(() => d.remove(), 700); }, fade - age);
  }
  const es = new EventSource("/events");
  es.onmessage = e => add(JSON.parse(e.data));
</script>
</body></html>
"##;

/// La página de las alertas: fondo transparente, una tarjeta azul marino y rosa (los colores de
/// la app) que entra, se queda su duración y sale. `?pos=top|center|bottom&size=PX`.
const ALERTS_PAGE: &str = r##"<!doctype html>
<html><head><meta charset="utf-8"><title>Alertas Streamingo</title>
<style>
  :root { --pink: #F8387F; --navy: #131F38; --size: 46px; }
  html, body { margin: 0; height: 100%; background: transparent; overflow: hidden; }
  body { display: flex; justify-content: center; align-items: flex-start; padding-top: 6vh; box-sizing: border-box;
         font: 800 var(--size)/1.15 "Segoe UI", system-ui, sans-serif; color: #fff; }
  body.center { align-items: center; padding-top: 0; }
  body.bottom { align-items: flex-end; padding: 0 0 6vh; }
  .a { position: relative; display: flex; flex-direction: column; align-items: center; text-align: center; max-width: 80vw;
       opacity: 0; transform: translateY(-40px) scale(.6); }
  .a.in { animation: entra .75s cubic-bezier(.2, 1.4, .4, 1) forwards; }
  .a.out { animation: sale .6s ease-in forwards; }
  @keyframes entra { from { opacity: 0; transform: translateY(-40px) scale(.6); } to { opacity: 1; transform: none; } }
  @keyframes sale { from { opacity: 1; transform: none; } to { opacity: 0; transform: translateY(-30px) scale(.9); } }
  .pic { max-width: 46vw; max-height: 42vh; margin-bottom: -.35em; position: relative; z-index: 1;
         filter: drop-shadow(0 6px 18px rgba(0,0,0,.45)); }
  .icon { width: 2.6em; height: 2.6em; margin-bottom: -.55em; position: relative; z-index: 1;
          filter: drop-shadow(0 4px 14px rgba(248,56,127,.65)); animation: late 1.2s ease-in-out .7s infinite alternate; }
  @keyframes late { to { transform: scale(1.08) rotate(-4deg); } }
  .card { position: relative; overflow: hidden; background: linear-gradient(160deg, #1b2b4d, var(--navy) 65%); border-radius: .5em;
          padding: .75em 1.1em .6em; border: .08em solid var(--pink);
          box-shadow: 0 0 0 .08em rgba(248,56,127,.25), 0 .3em 1.2em rgba(248,56,127,.45), 0 .5em 1.5em rgba(0,0,0,.5); }
  .card::after { content: ""; position: absolute; inset: 0; background: linear-gradient(100deg, transparent 35%, rgba(255,255,255,.22) 50%, transparent 65%);
                 transform: translateX(-120%); animation: brillo 1.4s ease-out .5s 1 forwards; }
  @keyframes brillo { to { transform: translateX(120%); } }
  .t { text-shadow: 0 2px 6px rgba(0,0,0,.5); overflow-wrap: anywhere; }
  .v { color: var(--pink); }
  .m { margin-top: .35em; font-size: .5em; font-weight: 600; color: #dfe6f5; overflow-wrap: anywhere; }
  .p { position: absolute; top: .45em; right: .55em; width: .28em; height: .28em; border-radius: 50%; }
  .twitch .p { background: #9146ff; }
  .kick .p { background: #53fc18; }
</style></head><body>
<script>
  const q = new URLSearchParams(location.search);
  if (q.get("pos")) document.body.className = q.get("pos");
  // Vista previa (ventana de Alertas): sin cola, la nueva quita a la anterior, y se puede silenciar.
  const preview = q.has("preview");
  let muted = q.has("mute"), cur = null;
  if (q.get("size")) document.documentElement.style.setProperty("--size", q.get("size") + "px");
  // Dibujos de serie, uno por tipo (rosa con brillo blanco).
  const P = "#F8387F", W = "rgba(255,255,255,.85)";
  const ICONS = {
    follow: `<path fill="${P}" d="M12 21s-7.6-4.7-10-9.4C.3 8.3 2.3 4 6.4 4c2.4 0 4 1.4 5.6 3.4C13.6 5.4 15.2 4 17.6 4c4.1 0 6.1 4.3 4.4 7.6C19.6 16.3 12 21 12 21z"/><path fill="${W}" d="M6 7.2c-1.4.3-2.3 1.5-2.4 2.9.7-1 1.6-1.7 2.8-2z"/>`,
    sub: `<path fill="${P}" d="M12 1.8l3.1 6.5 7.1.9-5.2 4.9 1.3 7.1L12 17.8l-6.3 3.4 1.3-7.1L1.8 9.2l7.1-.9z"/><path fill="${W}" d="M12 5.5l1.2 2.6-2.4.3z"/>`,
    resub: `<path fill="${P}" d="M2.5 7.5l5 4.2L12 3.5l4.5 8.2 5-4.2-1.8 11.3H4.3z"/><rect fill="${P}" x="4.3" y="19.6" width="15.4" height="2.2" rx="1"/><circle fill="${W}" cx="12" cy="13.5" r="1.6"/>`,
    gift_sub: `<rect fill="${P}" x="3" y="10.5" width="18" height="11" rx="1.5"/><rect fill="${P}" x="1.8" y="6.8" width="20.4" height="4" rx="1.2"/><rect fill="${W}" x="10.8" y="6.8" width="2.4" height="14.7"/><path fill="${P}" d="M12 6.8C9.5 2.5 5.5 3 6.2 5.4c.5 1.4 3.5 1.4 5.8 1.4zM12 6.8c2.5-4.3 6.5-3.8 5.8-1.4-.5 1.4-3.5 1.4-5.8 1.4z"/>`,
    bits: `<path fill="${P}" d="M6.5 3h11l4.5 6.2L12 21.5 2 9.2z"/><path fill="${W}" d="M6.5 3h5.5L8.6 9.2H2z" opacity=".55"/>`,
    raid: `<path fill="${P}" d="M13.5 1.5L4 13.8h6.5L9 22.5l10.5-13H12.8z"/><path fill="${W}" d="M12 4.6L7.4 11h2.2z"/>`,
    kicks: `<circle fill="${P}" cx="12" cy="12" r="10.5"/><circle fill="none" stroke="${W}" stroke-width="1.2" cx="12" cy="12" r="8.2" opacity=".6"/><path fill="#fff" d="M8 6.5h3v4l3.2-4h3.6l-4.2 5.3 4.4 5.7h-3.7L11 13.4v4.1H8z"/>`,
  };
  let ctx = null;
  // Campanita de serie (dos notas), con WebAudio: sin archivos.
  function chime(vol) {
    if (vol <= 0 || muted) return;
    ctx = ctx || new AudioContext();
    if (ctx.state === "suspended") ctx.resume();
    const t = ctx.currentTime;
    [[880, 0], [1318.5, .13], [1760, .26]].forEach(([f, d]) => {
      const o = ctx.createOscillator(), g = ctx.createGain();
      o.type = "sine"; o.frequency.value = f;
      g.gain.setValueAtTime(0, t + d);
      g.gain.linearRampToValueAtTime(.35 * vol, t + d + .02);
      g.gain.exponentialRampToValueAtTime(.0001, t + d + .9);
      o.connect(g).connect(ctx.destination); o.start(t + d); o.stop(t + d + 1);
    });
  }
  const waiting = []; let busy = false;
  function next() {
    if (busy || !waiting.length) return;
    busy = true;
    const a = waiting.shift();
    const el = document.createElement("div");
    el.className = "a " + a.platform + " " + a.kind;
    if (a.image) {
      const isVideo = /\.(webm|mp4)$/i.test(a.image.split("?")[0]) || /video/.test(a.image);
      const img = document.createElement(isVideo ? "video" : "img");
      img.className = "pic"; img.src = a.image;
      if (isVideo) { img.autoplay = true; img.muted = true; img.loop = true; }
      el.append(img);
    } else {
      const ns = "http://www.w3.org/2000/svg", svg = document.createElementNS(ns, "svg");
      svg.setAttribute("viewBox", "0 0 24 24"); svg.setAttribute("class", "icon");
      svg.innerHTML = ICONS[a.kind] || ICONS.sub;
      el.append(svg);
    }
    const card = document.createElement("div"); card.className = "card";
    const dot = document.createElement("span"); dot.className = "p";
    const t = document.createElement("div"); t.className = "t";
    for (const [text, value] of a.parts) {
      const s = document.createElement("span"); if (value) s.className = "v";
      s.textContent = text; t.append(s);
    }
    card.append(dot, t);
    if (a.message && !a.parts.some(([x, v]) => v && x === a.message)) {
      const m = document.createElement("div"); m.className = "m"; m.textContent = a.message; card.append(m);
    }
    el.append(card);
    document.body.append(el);
    requestAnimationFrame(() => el.classList.add("in"));
    const vol = Math.max(0, Math.min(100, a.volume)) / 100;
    let audio = null;
    if (a.sound) { audio = new Audio(a.sound); audio.volume = vol; if (vol > 0 && !muted) audio.play().catch(() => {}); }
    else chime(vol);
    const t1 = setTimeout(() => { el.classList.remove("in"); el.style.opacity = 1; el.style.transform = "none"; el.classList.add("out"); }, Math.max(1000, a.duration - 650));
    const t2 = setTimeout(() => { el.remove(); cur = null; busy = false; next(); }, a.duration);
    cur = { el, audio, timers: [t1, t2] };
  }
  function stopSound() {
    if (cur && cur.audio) cur.audio.pause();
    if (ctx) ctx.suspend();
  }
  const es = new EventSource(preview ? "/alertas/preview-events" : "/alertas/events");
  es.onmessage = e => {
    const m = JSON.parse(e.data);
    if ("mute" in m) { muted = m.mute; if (muted) stopSound(); return; }
    if (preview && cur) { stopSound(); cur.timers.forEach(clearTimeout); cur.el.remove(); cur = null; busy = false; waiting.length = 0; }
    waiting.push(m); next();
  };
</script>
</body></html>
"##;

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn get(port: u16, path: &str) -> TcpStream {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n").unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        s
    }

    fn read_until(s: &mut TcpStream, needle: &str) -> String {
        let mut got = Vec::new();
        let mut buf = [0u8; 4096];
        while !String::from_utf8_lossy(&got).contains(needle) {
            let n = s.read(&mut buf).unwrap();
            assert!(n > 0, "cerrado sin «{needle}»: {}", String::from_utf8_lossy(&got));
            got.extend_from_slice(&buf[..n]);
        }
        String::from_utf8_lossy(&got).into_owned()
    }

    #[test]
    fn pagina_y_mensajes_en_directo() {
        let o = Overlay::start(0).unwrap();
        let mut page = get(o.port, "/chat?max=5");
        assert!(read_until(&mut page, "</html>").starts_with("HTTP/1.1 200"));
        // Un mensaje antes de conectarse llega como historial; otro después, en directo.
        let msg = |user: &str, text: &str| ChatEvent::Message { platform: Platform::Kick, user: user.into(), color: None, text: text.into(), emotes: vec![] };
        o.publish(&msg("ana", "hola <b>"));
        let mut events = get(o.port, "/events");
        let first = read_until(&mut events, "hola");
        assert!(first.contains("text/event-stream") && first.contains(r#""u":"ana""#) && first.contains(r#""p":"kick""#), "{first}");
        // Los avisos de estado no se muestran en pantalla.
        o.publish(&ChatEvent::Status { platform: Platform::Twitch, text: "conectado".into() });
        o.publish(&ChatEvent::Message { platform: Platform::Twitch, user: "Bea".into(), color: Some("#FF0000".into()), text: "gg".into(), emotes: vec![] });
        let live = read_until(&mut events, "gg");
        assert!(live.contains(r##""c":"#FF0000""##) && !live.contains("conectado"), "{live}");
        let mut missing = get(o.port, "/nada");
        assert!(read_until(&mut missing, "\r\n").starts_with("HTTP/1.1 404"));
    }

    #[test]
    fn solo_contesta_a_este_pc() {
        let o = Overlay::start(0).unwrap();
        let ask = |head: &str| {
            let mut s = TcpStream::connect(("127.0.0.1", o.port)).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            write!(s, "{head}\r\n\r\n").unwrap();
            read_until(&mut s, "\r\n").lines().next().unwrap().to_owned()
        };
        // DNS rebinding: el nombre es el de la web atacante aunque la IP sea la de este PC.
        for path in ["/chat", "/events", "/alertas/events", "/alertas/media/1/image"] {
            assert!(ask(&format!("GET {path} HTTP/1.1\r\nHost: malo.com:4466")).contains("403"), "{path}");
        }
        assert!(ask("GET /chat HTTP/1.1").contains("403"));
        assert!(ask("GET /chat HTTP/1.1\r\nHost: localhost:4466").contains("200"));
        let ws = "GET /api HTTP/1.1\r\nHost: 127.0.0.1:4466\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==";
        assert!(ask(&format!("{ws}\r\nOrigin: https://malo.com")).contains("403"));
        assert!(ask(&format!("{ws}\r\nOrigin: http://127.0.0.1:8080")).contains("101"));
        assert!(ask(&format!("{ws}\r\nOrigin: file://")).contains("101"));
        assert!(ask(ws).contains("101"));
    }

    #[test]
    fn api_como_social_stream_ninja() {
        let o = Overlay::start(0).unwrap();
        let mut s = TcpStream::connect(("127.0.0.1", o.port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        crate::ws::client_handshake(&mut s, "127.0.0.1", "/api").unwrap();
        // Lo que manda el kit al conectarse (el «join» de SSN) se ignora.
        crate::ws::write_client_text(&mut s, r#"{"join":"x","out":3,"in":4}"#).unwrap();
        let mut next = || loop {
            if let crate::ws::Frame::Text(t) = crate::ws::read_server_message(&mut s).unwrap() {
                return serde_json::from_str::<serde_json::Value>(&t).unwrap();
            }
        };
        // Espera a que el servidor haya apuntado la conexión.
        for _ in 0..50 {
            if !o.hub.api.lock().is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        o.publish(&ChatEvent::Alert { platform: Platform::Kick, event: "gift".into(), user: "carla".into(), text: "gg".into(), meta: serde_json::json!({ "amount": 100 }) });
        let a = next();
        assert_eq!((a["type"].as_str(), a["event"].as_str(), a["chatname"].as_str(), a["hasDonation"].as_str()), (Some("kick"), Some("gift"), Some("carla"), Some("100 Kicks")));
        o.publish(&ChatEvent::Message { platform: Platform::Twitch, user: "<img>Ana".into(), color: None, text: "!rango <ya>".into(), emotes: vec![] });
        let m = next();
        assert_eq!(m["chatname"].as_str(), Some("&lt;img&gt;Ana"), "el nombre, escapado como el mensaje");
        assert_eq!((m["type"].as_str(), m["chatmessage"].as_str(), m.get("event")), (Some("twitch"), Some("!rango &lt;ya&gt;"), None));
        // Los avisos de estado no salen por la API.
        assert_eq!(ssn_json(&ChatEvent::Status { platform: Platform::Kick, text: "x".into() }), None);
    }

    #[test]
    fn alertas_en_cola_por_la_pagina() {
        let o = Overlay::start(0).unwrap();
        let mut cfg = AlertsConfig::default();
        cfg.follow.duration_ms = crate::alerts::MIN_DURATION_MS;
        cfg.gap_ms = 0;
        cfg.bits.min_amount = 100;
        cfg.kicks.image = Some(std::env::current_exe().unwrap().display().to_string());
        o.set_alerts(&cfg);
        let mut page = get(o.port, "/alertas?pos=center");
        assert!(read_until(&mut page, "</html>").contains("/alertas/events"));
        let mut events = get(o.port, "/alertas/events");
        read_until(&mut events, ": hola");
        let alert =
            |event: &str, user: &str, meta: serde_json::Value| ChatEvent::Alert { platform: Platform::Twitch, event: event.into(), user: user.into(), text: String::new(), meta };
        let t0 = Instant::now();
        o.publish(&alert("new_follower", "ana", serde_json::Value::Null));
        // No llega al mínimo de bits: no sale.
        o.publish(&alert("cheer", "tacaño", serde_json::json!({ "bits": 10 })));
        o.test_alert(AlertKind::Kicks);
        let first = read_until(&mut events, "ana");
        assert!(first.contains(r#""kind":"follow""#) && !first.contains("kicks"), "{first}");
        // La de prueba espera a que acabe la primera (2 s): no se pisan.
        let second = read_until(&mut events, "Streamingo");
        assert!(t0.elapsed() >= Duration::from_millis(1900), "{:?}", t0.elapsed());
        assert!(second.contains(r#""kind":"kicks""#) && !second.contains("tacaño"), "{second}");
        // La imagen de esa alerta se sirve; lo que no llevaba imagen, no.
        let id = |ev: &str| ev.rsplit(r#""id":"#).next().and_then(|r| r.split(',').next()).unwrap().to_owned();
        let mut img = get(o.port, &format!("/alertas/media/{}/image", id(&second)));
        assert!(read_until(&mut img, "\r\n\r\n").starts_with("HTTP/1.1 200"));
        let mut none = get(o.port, &format!("/alertas/media/{}/image", id(&first)));
        assert!(read_until(&mut none, "\r\n").starts_with("HTTP/1.1 404"));
        let mut bad = get(o.port, "/alertas/media/kicks/..%2f..%2fwin.ini");
        assert!(read_until(&mut bad, "\r\n").starts_with("HTTP/1.1 404"));
    }

    #[test]
    fn la_vista_previa_no_sale_en_el_lienzo() {
        let o = Overlay::start(0).unwrap();
        let mut live = get(o.port, "/alertas/events");
        read_until(&mut live, ": hola");
        let mut preview = get(o.port, "/alertas/preview-events");
        read_until(&mut preview, ": hola");
        let mut cfg = AlertsConfig::default();
        cfg.raid.text = Some("Vista {usuario}".into());
        cfg.raid.enabled = false;
        // Con cambios sin guardar y el tipo apagado: sale igual, solo en la vista previa.
        o.preview_alert(&cfg, AlertKind::Raid);
        assert!(read_until(&mut preview, "Vista").contains(r#""kind":"raid""#));
        o.preview_mute(true);
        assert!(read_until(&mut preview, "mute").contains(r#"{"mute":true}"#));
        // Al lienzo solo llega lo que pasa por la cola.
        o.test_alert(AlertKind::Sub);
        let l = read_until(&mut live, "Streamingo");
        assert!(l.contains(r#""kind":"sub""#) && !l.contains("Vista") && !l.contains("mute"), "{l}");
        assert!(o.preview_url().ends_with("/alertas?preview=1"));
    }

    #[test]
    fn tipos_de_archivo() {
        let h = media_headers("a.svg", 7);
        assert!(h.contains("Content-Type: image/svg+xml\r\n") && h.contains("Content-Length: 7\r\n") && h.ends_with("\r\n\r\n"), "{h}");
        assert!(h.contains("Content-Security-Policy: sandbox\r\n") && h.contains("X-Content-Type-Options: nosniff\r\n"), "{h}");
        assert_eq!((media_type("a.GIF"), media_type("b.mp3"), media_type("c")), ("image/gif", "audio/mpeg", "application/octet-stream"));
    }
}
