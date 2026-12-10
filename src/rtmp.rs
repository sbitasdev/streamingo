//! Cliente RTMP/RTMPS mínimo, solo para publicar. Escrito a partir de la especificación
//! de Adobe (RTMP 1.0): handshake simple, chunks, comandos AMF0 y control de flujo.

use crate::amf::{self, Amf};
use crate::flv::MediaPacket;
use anyhow::{Context, Result, anyhow, bail};
use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

const OUT_CHUNK_SIZE: usize = 4096;
const HANDSHAKE_SIZE: usize = 1536;
const IO_TIMEOUT: Duration = Duration::from_secs(10);

const CSID_PROTOCOL: u8 = 2;
const CSID_COMMAND: u8 = 3;
const CSID_AUDIO: u8 = 4;
const CSID_DATA: u8 = 5;
const CSID_VIDEO: u8 = 6;

const MSG_SET_CHUNK_SIZE: u8 = 1;
const MSG_ACK: u8 = 3;
const MSG_USER_CONTROL: u8 = 4;
const MSG_WINDOW_ACK: u8 = 5;
const MSG_COMMAND_AMF0: u8 = 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RtmpUrl {
    pub tls: bool,
    pub host: String,
    pub port: u16,
    pub app: String,
    pub tc_url: String,
}

pub fn parse_url(server: &str) -> Result<RtmpUrl> {
    let server = server.trim();
    let (tls, rest) = if let Some(r) = server.strip_prefix("rtmps://") {
        (true, r)
    } else if let Some(r) = server.strip_prefix("rtmp://") {
        (false, r)
    } else {
        bail!("la URL debe empezar por rtmp:// o rtmps://");
    };
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, p.parse().context("puerto no válido")?),
        None => (authority, if tls { 443 } else { 1935 }),
    };
    if host.is_empty() {
        bail!("falta el servidor en la URL");
    }
    let app = path.trim_end_matches('/').to_owned();
    if app.is_empty() {
        bail!("falta la aplicación en la URL (por ejemplo /app)");
    }
    let scheme = if tls { "rtmps" } else { "rtmp" };
    Ok(RtmpUrl { tls, host: host.to_owned(), port, tc_url: format!("{scheme}://{authority}/{app}"), app })
}

trait Io: Read + Write + Send {
    fn set_read_timeout(&self, t: Option<Duration>) -> io::Result<()>;
}

impl Io for TcpStream {
    fn set_read_timeout(&self, t: Option<Duration>) -> io::Result<()> {
        TcpStream::set_read_timeout(self, t)
    }
}

impl Io for rustls::StreamOwned<rustls::ClientConnection, TcpStream> {
    fn set_read_timeout(&self, t: Option<Duration>) -> io::Result<()> {
        self.sock.set_read_timeout(t)
    }
}

fn tls_config() -> Arc<rustls::ClientConfig> {
    static CONFIG: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
            Arc::new(rustls::ClientConfig::builder().with_root_certificates(roots).with_no_client_auth())
        })
        .clone()
}

/// Un mensaje RTMP completo, ya reensamblado de sus chunks.
#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub kind: u8,
    pub stream_id: u32,
    pub timestamp: u32,
    pub payload: Vec<u8>,
}

#[derive(Default)]
struct ChunkState {
    timestamp: u32,
    delta: u32,
    length: usize,
    kind: u8,
    stream_id: u32,
    extended: bool,
    buf: Vec<u8>,
}

/// Reensambla mensajes a partir de chunks. Lleva la cuenta de bytes leídos para los ACK.
#[derive(Default)]
pub struct ChunkReader {
    chunk_size: usize,
    streams: HashMap<u32, ChunkState>,
    pub bytes_read: u64,
}

impl ChunkReader {
    pub fn new() -> Self {
        Self { chunk_size: 128, ..Default::default() }
    }

    fn read_exact(&mut self, r: &mut impl Read, buf: &mut [u8]) -> io::Result<()> {
        r.read_exact(buf)?;
        self.bytes_read += buf.len() as u64;
        Ok(())
    }

    fn u24(&mut self, r: &mut impl Read) -> io::Result<u32> {
        let mut b = [0u8; 3];
        self.read_exact(r, &mut b)?;
        Ok(u32::from_be_bytes([0, b[0], b[1], b[2]]))
    }

    /// Lee chunks hasta completar un mensaje.
    pub fn read_message(&mut self, r: &mut impl Read) -> io::Result<Message> {
        loop {
            let mut b0 = [0u8; 1];
            self.read_exact(r, &mut b0)?;
            let fmt = b0[0] >> 6;
            let csid = match b0[0] & 0x3F {
                0 => {
                    let mut b = [0u8; 1];
                    self.read_exact(r, &mut b)?;
                    64 + b[0] as u32
                }
                1 => {
                    let mut b = [0u8; 2];
                    self.read_exact(r, &mut b)?;
                    64 + b[0] as u32 + 256 * b[1] as u32
                }
                n => n as u32,
            };
            let mut st = self.streams.remove(&csid).unwrap_or_default();
            let starting = st.buf.is_empty();
            let mut ts_field = None;
            if fmt <= 2 {
                ts_field = Some(self.u24(r)?);
            }
            if fmt <= 1 {
                st.length = self.u24(r)? as usize;
                let mut t = [0u8; 1];
                self.read_exact(r, &mut t)?;
                st.kind = t[0];
            }
            if fmt == 0 {
                let mut s = [0u8; 4];
                self.read_exact(r, &mut s)?;
                st.stream_id = u32::from_le_bytes(s);
            }
            if let Some(f) = ts_field {
                st.extended = f == 0xFF_FFFF;
            }
            let ts = match ts_field {
                Some(0xFF_FFFF) => {
                    let mut e = [0u8; 4];
                    self.read_exact(r, &mut e)?;
                    Some(u32::from_be_bytes(e))
                }
                Some(f) => Some(f),
                None if st.extended => {
                    let mut e = [0u8; 4];
                    self.read_exact(r, &mut e)?;
                    None // repetido en un chunk de tipo 3: no cambia nada
                }
                None => None,
            };
            if starting {
                match (fmt, ts) {
                    (0, Some(t)) => {
                        st.timestamp = t;
                        st.delta = 0;
                    }
                    (_, Some(d)) => {
                        st.delta = d;
                        st.timestamp = st.timestamp.wrapping_add(d);
                    }
                    (_, None) => st.timestamp = st.timestamp.wrapping_add(st.delta),
                }
            }
            if st.length > 16 * 1024 * 1024 {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "mensaje RTMP demasiado grande"));
            }
            let n = (st.length - st.buf.len()).min(self.chunk_size);
            let old = st.buf.len();
            st.buf.resize(old + n, 0);
            let mut tmp = std::mem::take(&mut st.buf);
            let res = self.read_exact(r, &mut tmp[old..]);
            st.buf = tmp;
            res?;
            if st.buf.len() == st.length {
                let payload = std::mem::take(&mut st.buf);
                let msg = Message { kind: st.kind, stream_id: st.stream_id, timestamp: st.timestamp, payload };
                self.streams.insert(csid, st);
                if msg.kind == MSG_SET_CHUNK_SIZE && msg.payload.len() >= 4 {
                    let p = &msg.payload;
                    self.chunk_size = (u32::from_be_bytes([p[0], p[1], p[2], p[3]]) & 0x7FFF_FFFF).max(1) as usize;
                }
                return Ok(msg);
            }
            self.streams.insert(csid, st);
        }
    }
}

/// Serializa un mensaje en chunks: el primero con cabecera completa (tipo 0) y el resto de tipo 3.
pub fn write_chunks(out: &mut Vec<u8>, chunk_size: usize, csid: u8, kind: u8, stream_id: u32, timestamp: u32, payload: &[u8]) {
    debug_assert!((2..64).contains(&csid));
    let extended = timestamp >= 0xFF_FFFF;
    let ts_field = if extended { 0xFF_FFFF } else { timestamp };
    out.push(csid);
    out.extend_from_slice(&ts_field.to_be_bytes()[1..]);
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes()[1..]);
    out.push(kind);
    out.extend_from_slice(&stream_id.to_le_bytes());
    if extended {
        out.extend_from_slice(&timestamp.to_be_bytes());
    }
    let mut chunks = payload.chunks(chunk_size);
    if let Some(first) = chunks.next() {
        out.extend_from_slice(first);
    }
    for c in chunks {
        out.push(0xC0 | csid);
        if extended {
            out.extend_from_slice(&timestamp.to_be_bytes());
        }
        out.extend_from_slice(c);
    }
}

pub struct RtmpClient {
    io: Box<dyn Io>,
    reader: ChunkReader,
    stream_id: u32,
    next_tx: f64,
    window_ack: u64,
    last_ack: u64,
    out: Vec<u8>,
    pub bytes_sent: u64,
}

impl RtmpClient {
    /// Conecta, hace el handshake y deja el flujo publicado con la clave `key`.
    pub fn publish(server: &str, key: &str) -> Result<Self> {
        let url = parse_url(server)?;
        let addrs: Vec<_> = (url.host.as_str(), url.port)
            .to_socket_addrs()
            .with_context(|| format!("no se pudo resolver {}", url.host))?
            .collect();
        let mut last_err = anyhow!("{} no tiene direcciones", url.host);
        let mut tcp = None;
        for addr in addrs {
            match TcpStream::connect_timeout(&addr, IO_TIMEOUT) {
                Ok(s) => {
                    tcp = Some(s);
                    break;
                }
                Err(e) => last_err = anyhow!("no se pudo conectar a {addr}: {e}"),
            }
        }
        let tcp = tcp.ok_or(last_err)?;
        tcp.set_nodelay(true)?;
        tcp.set_read_timeout(Some(IO_TIMEOUT))?;
        tcp.set_write_timeout(Some(IO_TIMEOUT))?;
        let io: Box<dyn Io> = if url.tls {
            let name = rustls::pki_types::ServerName::try_from(url.host.clone()).context("nombre de servidor no válido")?;
            let conn = rustls::ClientConnection::new(tls_config(), name)?;
            Box::new(rustls::StreamOwned::new(conn, tcp))
        } else {
            Box::new(tcp)
        };
        let mut client = RtmpClient {
            io,
            reader: ChunkReader::new(),
            stream_id: 0,
            next_tx: 1.0,
            window_ack: 2_500_000,
            last_ack: 0,
            out: Vec::with_capacity(64 * 1024),
            bytes_sent: 0,
        };
        client.handshake().context("handshake RTMP")?;
        client.start_publish(&url, key)?;
        Ok(client)
    }

    fn handshake(&mut self) -> Result<()> {
        let mut c0c1 = vec![0u8; 1 + HANDSHAKE_SIZE];
        c0c1[0] = 3;
        // Hora + relleno pseudoaleatorio: el handshake simple no exige nada más.
        let mut seed = Instant::now().elapsed().as_nanos() as u64 ^ 0x9E37_79B9_7F4A_7C15 ^ std::process::id() as u64;
        for b in &mut c0c1[9..] {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            *b = seed as u8;
        }
        self.io.write_all(&c0c1)?;
        self.io.flush()?;
        let mut s0s1 = vec![0u8; 1 + HANDSHAKE_SIZE];
        self.io.read_exact(&mut s0s1)?;
        if s0s1[0] != 3 {
            bail!("versión RTMP {} no soportada", s0s1[0]);
        }
        self.io.write_all(&s0s1[1..])?; // C2 = eco de S1
        self.io.flush()?;
        let mut s2 = vec![0u8; HANDSHAKE_SIZE];
        self.io.read_exact(&mut s2)?;
        Ok(())
    }

    fn send_raw(&mut self, csid: u8, kind: u8, stream_id: u32, timestamp: u32, payload: &[u8]) -> io::Result<()> {
        self.out.clear();
        write_chunks(&mut self.out, OUT_CHUNK_SIZE, csid, kind, stream_id, timestamp, payload);
        self.io.write_all(&self.out)?;
        self.bytes_sent += self.out.len() as u64;
        Ok(())
    }

    fn command(&mut self, stream_id: u32, name: &str, args: &[Amf]) -> Result<f64> {
        let tx = self.next_tx;
        self.next_tx += 1.0;
        let mut values = vec![Amf::str(name), Amf::Number(tx)];
        values.extend_from_slice(args);
        self.send_raw(CSID_COMMAND, MSG_COMMAND_AMF0, stream_id, 0, &amf::encode_all(&values))?;
        Ok(tx)
    }

    /// Atiende mensajes de control. Devuelve los comandos AMF0 para quien los espera.
    fn handle(&mut self, msg: Message) -> Result<Option<Vec<Amf>>> {
        if self.reader.bytes_read - self.last_ack >= self.window_ack {
            self.last_ack = self.reader.bytes_read;
            let seq = (self.reader.bytes_read as u32).to_be_bytes();
            self.send_raw(CSID_PROTOCOL, MSG_ACK, 0, 0, &seq)?;
        }
        match msg.kind {
            MSG_WINDOW_ACK if msg.payload.len() >= 4 => {
                let p = &msg.payload;
                self.window_ack = u32::from_be_bytes([p[0], p[1], p[2], p[3]]).max(1) as u64;
            }
            MSG_USER_CONTROL if msg.payload.len() >= 6 && msg.payload[1] == 6 => {
                // PingRequest → PingResponse con la misma marca
                let mut pong = vec![0, 7];
                pong.extend_from_slice(&msg.payload[2..6]);
                self.send_raw(CSID_PROTOCOL, MSG_USER_CONTROL, 0, 0, &pong)?;
                self.io.flush()?;
            }
            MSG_COMMAND_AMF0 => return Ok(Some(amf::decode_all(&msg.payload)?)),
            _ => {}
        }
        Ok(None)
    }

    /// Espera la respuesta a la transacción `tx` (o un onStatus si `tx` es None).
    fn wait_reply(&mut self, tx: Option<f64>) -> Result<Vec<Amf>> {
        let deadline = Instant::now() + IO_TIMEOUT;
        while Instant::now() < deadline {
            let msg = self.reader.read_message(&mut self.io)?;
            let Some(values) = self.handle(msg)? else { continue };
            let name = values.first().and_then(Amf::as_str).unwrap_or("");
            let id = values.get(1).and_then(Amf::as_number);
            match (name, tx) {
                ("_result", Some(t)) if id == Some(t) => return Ok(values),
                ("_error", Some(t)) if id == Some(t) => bail!("el servidor rechazó el comando: {}", describe(&values)),
                ("onStatus", None) => return Ok(values),
                _ => {}
            }
        }
        bail!("el servidor no respondió a tiempo")
    }

    fn start_publish(&mut self, url: &RtmpUrl, key: &str) -> Result<()> {
        self.send_raw(CSID_PROTOCOL, MSG_SET_CHUNK_SIZE, 0, 0, &(OUT_CHUNK_SIZE as u32).to_be_bytes())?;
        let tx = self.command(
            0,
            "connect",
            &[Amf::obj(&[
                ("app", Amf::str(&url.app)),
                ("type", Amf::str("nonprivate")),
                ("flashVer", Amf::str("FMLE/3.0 (compatible; NoOBS)")),
                ("tcUrl", Amf::str(&url.tc_url)),
            ])],
        )?;
        self.io.flush()?;
        self.wait_reply(Some(tx)).context("connect")?;

        self.command(0, "releaseStream", &[Amf::Null, Amf::str(key)])?;
        self.command(0, "FCPublish", &[Amf::Null, Amf::str(key)])?;
        let tx = self.command(0, "createStream", &[Amf::Null])?;
        self.io.flush()?;
        let reply = self.wait_reply(Some(tx)).context("createStream")?;
        self.stream_id = reply.get(3).and_then(Amf::as_number).ok_or_else(|| anyhow!("createStream sin id"))? as u32;

        let sid = self.stream_id;
        self.command(sid, "publish", &[Amf::Null, Amf::str(key), Amf::str("live")])?;
        self.io.flush()?;
        let status = self.wait_reply(None).context("publish")?;
        let info = status.get(3);
        let level = info.and_then(|i| i.get("level")).and_then(Amf::as_str).unwrap_or("");
        let code = info.and_then(|i| i.get("code")).and_then(Amf::as_str).unwrap_or("");
        if level == "error" || (code != "NetStream.Publish.Start" && !code.is_empty() && code.contains("Bad")) {
            bail!("publicación rechazada: {}", describe(&status));
        }
        log::info!("RTMP publicando en {} ({code})", url.host);
        Ok(())
    }

    pub fn send(&mut self, pkt: &MediaPacket) -> io::Result<()> {
        use crate::flv::PacketKind::*;
        let csid = match pkt.kind {
            Audio => CSID_AUDIO,
            Video => CSID_VIDEO,
            Script => CSID_DATA,
        };
        let sid = self.stream_id;
        self.send_raw(csid, pkt.kind.rtmp_type(), sid, pkt.timestamp_ms, &pkt.data)
    }

    pub fn flush(&mut self) -> io::Result<()> {
        self.io.flush()
    }

    /// Lee lo que haya mandado el servidor sin bloquear (pings, ACK, errores).
    pub fn poll(&mut self) -> Result<()> {
        self.io.set_read_timeout(Some(Duration::from_millis(1)))?;
        let res = loop {
            match self.reader.read_message(&mut self.io) {
                Ok(msg) => {
                    if let Some(v) = self.handle(msg)? {
                        if v.first().and_then(Amf::as_str) == Some("onStatus") {
                            let level = v.get(3).and_then(|i| i.get("level")).and_then(Amf::as_str);
                            if level == Some("error") {
                                break Err(anyhow!("el servidor cortó la emisión: {}", describe(&v)));
                            }
                        }
                    }
                }
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => break Ok(()),
                Err(e) => break Err(e.into()),
            }
        };
        self.io.set_read_timeout(Some(IO_TIMEOUT))?;
        res
    }
}

fn describe(values: &[Amf]) -> String {
    let info = values.iter().find(|v| v.get("code").is_some());
    match info {
        Some(i) => format!(
            "{} {}",
            i.get("code").and_then(Amf::as_str).unwrap_or(""),
            i.get("description").and_then(Amf::as_str).unwrap_or("")
        ),
        None => format!("{values:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        let u = parse_url("rtmp://live.twitch.tv/app").unwrap();
        assert_eq!((u.tls, u.host.as_str(), u.port, u.app.as_str()), (false, "live.twitch.tv", 1935, "app"));
        let k = parse_url("rtmps://abc.global-contribute.live-video.net/app/").unwrap();
        assert_eq!((k.tls, k.port, k.app.as_str()), (true, 443, "app"));
        assert_eq!(k.tc_url, "rtmps://abc.global-contribute.live-video.net/app");
        let l = parse_url("rtmp://127.0.0.1:1936/live/sub").unwrap();
        assert_eq!((l.port, l.app.as_str()), (1936, "live/sub"));
        assert!(parse_url("http://x/app").is_err());
        assert!(parse_url("rtmp://host").is_err());
    }

    #[test]
    fn chunks_ida_y_vuelta() {
        let payload: Vec<u8> = (0..10_000u32).map(|i| i as u8).collect();
        let mut wire = Vec::new();
        // El lector empieza con chunks de 128: primero le decimos que serán de 4096.
        write_chunks(&mut wire, 128, CSID_PROTOCOL, MSG_SET_CHUNK_SIZE, 0, 0, &4096u32.to_be_bytes());
        write_chunks(&mut wire, 4096, CSID_VIDEO, 9, 1, 0x0100_0000, &payload);
        write_chunks(&mut wire, 4096, CSID_AUDIO, 8, 1, 33, b"abc");
        let mut r = ChunkReader::new();
        let mut cur = io::Cursor::new(wire);
        assert_eq!(r.read_message(&mut cur).unwrap().kind, MSG_SET_CHUNK_SIZE);
        let v = r.read_message(&mut cur).unwrap();
        assert_eq!((v.kind, v.stream_id, v.timestamp, v.payload.len()), (9, 1, 0x0100_0000, 10_000));
        assert_eq!(v.payload, payload);
        let a = r.read_message(&mut cur).unwrap();
        assert_eq!((a.kind, a.timestamp, a.payload.as_slice()), (8, 33, &b"abc"[..]));
    }

    /// Servidor RTMP de juguete en un hilo: comprueba el diálogo completo de publicación.
    #[test]
    fn publica_contra_servidor_de_prueba() {
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || -> Vec<Message> {
            let (mut s, _) = listener.accept().unwrap();
            let mut c0c1 = vec![0u8; 1 + HANDSHAKE_SIZE];
            s.read_exact(&mut c0c1).unwrap();
            let mut reply = vec![3u8];
            reply.extend_from_slice(&[7u8; HANDSHAKE_SIZE]);
            reply.extend_from_slice(&c0c1[1..]);
            s.write_all(&reply).unwrap();
            let mut c2 = vec![0u8; HANDSHAKE_SIZE];
            s.read_exact(&mut c2).unwrap();
            assert!(c2.iter().all(|&b| b == 7));
            let mut r = ChunkReader::new();
            let mut got = Vec::new();
            let mut reply = |s: &mut TcpStream, sid: u32, v: &[Amf]| {
                let mut out = Vec::new();
                write_chunks(&mut out, 128, CSID_COMMAND, MSG_COMMAND_AMF0, sid, 0, &amf::encode_all(v));
                s.write_all(&out).unwrap();
            };
            loop {
                let Ok(m) = r.read_message(&mut s) else { break };
                if m.kind == MSG_COMMAND_AMF0 {
                    let v = amf::decode_all(&m.payload).unwrap();
                    let tx = v[1].clone();
                    match v[0].as_str().unwrap() {
                        "connect" => reply(&mut s, 0, &[Amf::str("_result"), tx, Amf::Null, Amf::obj(&[("code", Amf::str("NetConnection.Connect.Success"))])]),
                        "createStream" => reply(&mut s, 0, &[Amf::str("_result"), tx, Amf::Null, Amf::Number(1.0)]),
                        "publish" => reply(&mut s, 1, &[Amf::str("onStatus"), Amf::Number(0.0), Amf::Null, Amf::obj(&[("level", Amf::str("status")), ("code", Amf::str("NetStream.Publish.Start"))])]),
                        _ => {}
                    }
                }
                let done = m.kind == 8;
                got.push(m);
                if done {
                    break;
                }
            }
            got
        });
        let mut c = RtmpClient::publish(&format!("rtmp://127.0.0.1:{port}/app"), "clave").unwrap();
        c.send(&MediaPacket {
            kind: crate::flv::PacketKind::Audio,
            timestamp_ms: 20,
            keyframe: false,
            is_header: false,
            data: bytes::Bytes::from_static(b"aac"),
        })
        .unwrap();
        c.flush().unwrap();
        let got = server.join().unwrap();
        let last = got.last().unwrap();
        assert_eq!((last.kind, last.stream_id, last.timestamp, last.payload.as_slice()), (8, 1, 20, &b"aac"[..]));
        let publish = got.iter().filter(|m| m.kind == MSG_COMMAND_AMF0).map(|m| amf::decode_all(&m.payload).unwrap()).find(|v| v[0].as_str() == Some("publish")).unwrap();
        assert_eq!(publish[3].as_str(), Some("clave"));
    }
}
