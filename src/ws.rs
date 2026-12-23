//! Servidor WebSocket mínimo (RFC 6455): handshake HTTP, tramas de texto, ping/pong y cierre.

use anyhow::{Result, bail};
use base64::Engine as _;
use sha1::{Digest, Sha1};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;

/// Tamaño máximo de un mensaje, también sumando sus fragmentos.
const MAX_MESSAGE: usize = 16 * 1024 * 1024;

const GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

pub fn accept_key(key: &str) -> String {
    let mut h = Sha1::new();
    h.update(key.trim().as_bytes());
    h.update(GUID.as_bytes());
    base64::engine::general_purpose::STANDARD.encode(h.finalize())
}

/// Nombre de este mismo PC, con o sin puerto (`127.0.0.1:4455`, `localhost`, `[::1]:80`).
pub fn is_local_host(host: &str) -> bool {
    let host = host.trim();
    let name = match host.rsplit_once(':') {
        Some((h, port)) if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => h,
        _ => host,
    };
    ["127.0.0.1", "localhost", "[::1]"].iter().any(|l| name.eq_ignore_ascii_case(l))
}

/// Si una cabecera `Origin` es de confianza: una página de este PC o un archivo abierto a mano.
/// Los navegadores la mandan siempre en un WebSocket y la página no la puede falsear; sin ella
/// quien se conecta es un programa. «null» (un iframe aislado de cualquier web) no vale.
pub fn is_local_origin(origin: &str) -> bool {
    let origin = origin.trim();
    origin == "file://" || origin.strip_prefix("http://").or_else(|| origin.strip_prefix("https://")).is_some_and(is_local_host)
}

/// Si una cabecera `Origin` dice de qué web viene. Un archivo abierto a mano («file://») y un
/// iframe aislado («null») no lo dicen: puede ser cualquier página descargada.
pub fn is_web_origin(origin: &str) -> bool {
    let origin = origin.trim();
    !(origin.is_empty() || origin.eq_ignore_ascii_case("null") || origin.to_ascii_lowercase().starts_with("file:"))
}

/// Lee la petición HTTP de upgrade y responde. Devuelve de qué página web viene, o None si es un
/// programa. Los navegadores dejan que cualquier página abra un WebSocket a 127.0.0.1: las que no
/// dicen de dónde vienen se rechazan aquí y las demás tienen que saber la contraseña.
pub fn handshake(stream: &mut TcpStream) -> Result<Option<String>> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut key = None;
    let mut protocol = None;
    let mut origin = None;
    let mut first = true;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            bail!("conexión cerrada durante el handshake");
        }
        let line = line.trim_end();
        if first {
            if !line.starts_with("GET ") {
                bail!("no es una petición WebSocket");
            }
            first = false;
            continue;
        }
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            match name.trim().to_ascii_lowercase().as_str() {
                "origin" => origin = Some(value.trim().to_owned()),
                "sec-websocket-key" => key = Some(value.trim().to_owned()),
                "sec-websocket-protocol" => protocol = value.split(',').map(str::trim).find(|p| p.starts_with("obswebsocket")).map(str::to_owned),
                _ => {}
            }
        }
    }
    if !reader.buffer().is_empty() {
        bail!("datos inesperados tras el handshake");
    }
    if let Some(origin) = origin.as_deref().filter(|o| !is_web_origin(o)) {
        stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")?;
        log::warn!("obs-websocket: se rechaza una página abierta desde un archivo o que no dice de dónde es ({origin:?})");
        bail!("origen no permitido");
    }
    let Some(key) = key else {
        stream.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n")?;
        bail!("falta Sec-WebSocket-Key");
    };
    let mut resp = format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n", accept_key(&key));
    if let Some(p) = &protocol {
        resp.push_str(&format!("Sec-WebSocket-Protocol: {p}\r\n"));
    }
    resp.push_str("\r\n");
    stream.write_all(resp.as_bytes())?;
    Ok(origin)
}

pub enum Frame {
    Text(String),
    /// obs-websocket no usa tramas binarias; se aceptan y se ignoran.
    Binary(#[allow(dead_code)] Vec<u8>),
    Close,
}

/// Lee el siguiente mensaje completo (une fragmentos y contesta pings).
pub fn read_message(stream: &mut TcpStream) -> Result<Frame> {
    let mut message = Vec::new();
    let mut kind = 0u8;
    loop {
        let mut h = [0u8; 2];
        stream.read_exact(&mut h)?;
        let fin = h[0] & 0x80 != 0;
        let opcode = h[0] & 0x0F;
        let masked = h[1] & 0x80 != 0;
        let mut len = (h[1] & 0x7F) as u64;
        if len == 126 {
            let mut b = [0u8; 2];
            stream.read_exact(&mut b)?;
            len = u16::from_be_bytes(b) as u64;
        } else if len == 127 {
            let mut b = [0u8; 8];
            stream.read_exact(&mut b)?;
            len = u64::from_be_bytes(b);
        }
        if len > MAX_MESSAGE as u64 {
            bail!("mensaje WebSocket demasiado grande");
        }
        let mut mask = [0u8; 4];
        if masked {
            stream.read_exact(&mut mask)?;
        }
        let mut payload = vec![0u8; len as usize];
        stream.read_exact(&mut payload)?;
        if masked {
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= mask[i % 4];
            }
        }
        match opcode {
            0x8 => return Ok(Frame::Close),
            0x9 => write_frame(stream, 0xA, &payload)?, // ping → pong
            0xA => {}
            0x0..=0x2 => {
                if opcode != 0 {
                    kind = opcode;
                }
                if message.len() + payload.len() > MAX_MESSAGE {
                    bail!("mensaje WebSocket demasiado grande");
                }
                message.extend_from_slice(&payload);
                if fin {
                    return Ok(if kind == 0x1 { Frame::Text(String::from_utf8_lossy(&message).into_owned()) } else { Frame::Binary(message) });
                }
            }
            _ => bail!("opcode WebSocket desconocido {opcode}"),
        }
    }
}

pub fn write_frame(stream: &mut impl Write, opcode: u8, payload: &[u8]) -> std::io::Result<()> {
    let mut out = Vec::with_capacity(payload.len() + 10);
    out.push(0x80 | opcode);
    match payload.len() {
        n if n < 126 => out.push(n as u8),
        n if n <= u16::MAX as usize => {
            out.push(126);
            out.extend_from_slice(&(n as u16).to_be_bytes());
        }
        n => {
            out.push(127);
            out.extend_from_slice(&(n as u64).to_be_bytes());
        }
    }
    out.extend_from_slice(payload);
    stream.write_all(&out)
}

pub fn write_text(stream: &mut impl Write, text: &str) -> std::io::Result<()> {
    write_frame(stream, 0x1, text.as_bytes())
}

/// Cliente: handshake de upgrade sobre una conexión ya abierta (TCP o TLS).
pub fn client_handshake<S: Read + Write>(stream: &mut S, host: &str, path: &str) -> Result<()> {
    let mut key = [0u8; 16];
    let _ = getrandom::fill(&mut key);
    let key = base64::engine::general_purpose::STANDARD.encode(key);
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\nOrigin: https://{host}\r\nUser-Agent: Streamingo\r\n\r\n"
    );
    stream.write_all(req.as_bytes())?;
    stream.flush()?;
    // Cabecera de respuesta byte a byte, para no comernos la primera trama.
    let mut head = Vec::new();
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut b)?;
        head.push(b[0]);
        if head.len() > 16 * 1024 {
            bail!("respuesta HTTP demasiado larga");
        }
    }
    let text = String::from_utf8_lossy(&head);
    if !text.starts_with("HTTP/1.1 101") {
        bail!("el servidor no aceptó el WebSocket: {}", text.lines().next().unwrap_or(""));
    }
    let expected = accept_key(&key);
    if !text.lines().any(|l| l.to_ascii_lowercase().starts_with("sec-websocket-accept:") && l.split(':').nth(1).map(str::trim) == Some(&expected)) {
        bail!("Sec-WebSocket-Accept incorrecto");
    }
    Ok(())
}

/// Trama de cliente (los clientes deben enmascarar).
pub fn write_client_text(stream: &mut impl Write, text: &str) -> std::io::Result<()> {
    let payload = text.as_bytes();
    let mut mask = [0u8; 4];
    let _ = getrandom::fill(&mut mask);
    let mut out = Vec::with_capacity(payload.len() + 14);
    out.push(0x81);
    match payload.len() {
        n if n < 126 => out.push(0x80 | n as u8),
        n if n <= u16::MAX as usize => {
            out.push(0x80 | 126);
            out.extend_from_slice(&(n as u16).to_be_bytes());
        }
        n => {
            out.push(0x80 | 127);
            out.extend_from_slice(&(n as u64).to_be_bytes());
        }
    }
    out.extend_from_slice(&mask);
    out.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
    stream.write_all(&out)?;
    stream.flush()
}

/// Lee un mensaje de texto del servidor (sin máscara). Contesta pings con pong enmascarado.
pub fn read_server_message<S: Read + Write>(stream: &mut S) -> Result<Frame> {
    let mut message = Vec::new();
    loop {
        let mut h = [0u8; 2];
        stream.read_exact(&mut h)?;
        let (fin, opcode) = (h[0] & 0x80 != 0, h[0] & 0x0F);
        let mut len = (h[1] & 0x7F) as u64;
        if len == 126 {
            let mut x = [0u8; 2];
            stream.read_exact(&mut x)?;
            len = u16::from_be_bytes(x) as u64;
        } else if len == 127 {
            let mut x = [0u8; 8];
            stream.read_exact(&mut x)?;
            len = u64::from_be_bytes(x);
        }
        if len > MAX_MESSAGE as u64 {
            bail!("mensaje WebSocket demasiado grande");
        }
        let mut payload = vec![0u8; len as usize];
        stream.read_exact(&mut payload)?;
        match opcode {
            0x8 => {
                let code = payload.get(..2).map(|c| u16::from_be_bytes([c[0], c[1]])).unwrap_or(0);
                let reason = String::from_utf8_lossy(payload.get(2..).unwrap_or(&[]));
                bail!("el servidor cerró el WebSocket ({code} {reason})");
            }
            0x9 => {
                let mut mask = [0u8; 4];
                let _ = getrandom::fill(&mut mask);
                let mut out = vec![0x8A, 0x80 | payload.len().min(125) as u8];
                out.extend_from_slice(&mask);
                out.extend(payload.iter().take(125).enumerate().map(|(i, b)| b ^ mask[i % 4]));
                stream.write_all(&out)?;
            }
            0xA => {}
            _ => {
                if message.len() + payload.len() > MAX_MESSAGE {
                    bail!("mensaje WebSocket demasiado grande");
                }
                message.extend_from_slice(&payload);
                if fin {
                    return Ok(Frame::Text(String::from_utf8_lossy(&message).into_owned()));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clave_del_rfc() {
        // Ejemplo de la RFC 6455, sección 1.3.
        assert_eq!(accept_key("dGhlIHNhbXBsZSBub25jZQ=="), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    }

    #[test]
    fn origenes_y_nombres_locales() {
        for ok in ["127.0.0.1:4455", "localhost", "LOCALHOST:80", "[::1]:4466", "[::1]"] {
            assert!(is_local_host(ok), "{ok}");
        }
        for bad in ["", "malo.com", "malo.com:4455", "127.0.0.1.malo.com", "localhost.malo.com:80", "127.0.0.1@malo.com", "192.168.1.5:4455"] {
            assert!(!is_local_host(bad), "{bad}");
        }
        assert!(is_local_origin("http://127.0.0.1:4466") && is_local_origin("https://localhost") && is_local_origin("file://"));
        for bad in ["null", "", "https://malo.com", "http://127.0.0.1.malo.com", "http://localhost@malo.com", "127.0.0.1"] {
            assert!(!is_local_origin(bad), "{bad}");
        }
    }

    /// Lo que contesta el servidor a un navegador (con `Origin`) o a un programa (sin él).
    fn answer(origin: Option<&str>) -> String {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut c = TcpStream::connect(l.local_addr().unwrap()).unwrap();
        let (mut s, _) = l.accept().unwrap();
        let origin = origin.map(|o| format!("Origin: {o}\r\n")).unwrap_or_default();
        write!(c, "GET / HTTP/1.1\r\nHost: 127.0.0.1\r\n{origin}Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n").unwrap();
        let ok = handshake(&mut s).is_ok();
        drop(s);
        let mut got = String::new();
        c.read_to_string(&mut got).unwrap();
        assert_eq!(ok, got.starts_with("HTTP/1.1 101"));
        got.lines().next().unwrap().to_owned()
    }

    #[test]
    fn un_archivo_abierto_a_mano_no_entra() {
        for bad in ["null", "file://", "FILE://", "file:///C:/x.html", ""] {
            assert!(answer(Some(bad)).contains("403"), "{bad}");
        }
        // Un programa, y una web que diga cuál es: a esas les toca la contraseña.
        assert!(answer(None).contains("101"));
        assert!(answer(Some("https://mando.example")).contains("101"));
        assert!(answer(Some("http://127.0.0.1:8080")).contains("101"));
    }

    #[test]
    fn tramas_largas() {
        let mut out = Vec::new();
        write_text(&mut out, &"x".repeat(70_000)).unwrap();
        assert_eq!(out[1], 127);
        assert_eq!(u64::from_be_bytes(out[2..10].try_into().unwrap()), 70_000);
    }
}
