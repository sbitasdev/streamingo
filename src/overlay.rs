//! Chat en pantalla de NoOBS: una página local con el chat de Twitch y Kick juntos,
//! para ponerla como fuente web en vez de Social Stream Ninja.
//!
//!   http://127.0.0.1:4466/chat?max=12&fade=30&size=22
//!
//! - `/chat`: la página (fondo transparente, mensajes abajo).
//! - `/events`: los mensajes en directo (Server-Sent Events). Al conectarse se reenvían
//!   los últimos, así una fuente que se recarga no se queda vacía.
//!
//! Solo escucha en 127.0.0.1: no se ve desde fuera del PC.

use crate::chat::{ChatEvent, Platform};
use anyhow::{Context, Result};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, unbounded};
use parking_lot::Mutex;
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const DEFAULT_PORT: u16 = 4466;
const HISTORY: usize = 50;

#[derive(Default)]
struct Hub {
    clients: Mutex<Vec<Sender<String>>>,
    history: Mutex<VecDeque<String>>,
}

#[derive(Clone)]
pub struct Overlay {
    hub: Arc<Hub>,
    pub port: u16,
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
        log::info!("chat en pantalla en http://127.0.0.1:{port}/chat");
        Ok(Self { hub, port })
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/chat", self.port)
    }

    /// Reparte un mensaje a todas las páginas abiertas (los avisos de estado no se muestran).
    pub fn publish(&self, ev: &ChatEvent) {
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

fn serve(stream: TcpStream, hub: &Hub) -> Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request = String::new();
    reader.read_line(&mut request)?;
    // Cabeceras: no se usan, pero hay que leerlas.
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 || line == "\r\n" || line == "\n" {
            break;
        }
    }
    let path = request.split_whitespace().nth(1).unwrap_or("/");
    let route = path.split('?').next().unwrap_or("/");
    let mut out = stream;
    match route {
        "/chat" | "/" => {
            let body = PAGE.as_bytes();
            write!(out, "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n", body.len())?;
            out.write_all(body)?;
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
        _ => {
            write!(out, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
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
<html lang="es"><head><meta charset="utf-8"><title>Chat NoOBS</title>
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
    const u = document.createElement("span"); u.className = "u"; u.textContent = m.u + ":";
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn get(port: u16, path: &str) -> TcpStream {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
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
}
