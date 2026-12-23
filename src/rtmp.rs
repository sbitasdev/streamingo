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
pub(crate) const HANDSHAKE_SIZE: usize = 1536;
const IO_TIMEOUT: Duration = Duration::from_secs(10);

const CSID_PROTOCOL: u8 = 2;
pub(crate) const CSID_COMMAND: u8 = 3;
const CSID_AUDIO: u8 = 4;
const CSID_DATA: u8 = 5;
const CSID_VIDEO: u8 = 6;

const MSG_SET_CHUNK_SIZE: u8 = 1;
const MSG_ACK: u8 = 3;
const MSG_USER_CONTROL: u8 = 4;
const MSG_WINDOW_ACK: u8 = 5;
pub(crate) const MSG_COMMAND_AMF0: u8 = 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RtmpUrl {
    pub tls: bool,
    pub host: String,
    pub port: u16,
    pub app: String,
    pub tc_url: String,
}

/// Aviso si la clave de un destino de Twitch no tiene la forma de una clave de emisión
/// (`live_…`). Twitch no contesta con un error: corta la conexión, y es fácil acabar con un
/// token u otra cadena en su lugar (pasó con una clave importada de OBS).
pub fn twitch_key_warning(name: &str, url: &str, key: &str) -> Option<String> {
    let key = key.trim();
    (is_twitch(url) && !key.is_empty() && !key.starts_with("live_"))
        .then(|| format!("La clave de «{name}» no empieza por live_, como las claves de emisión de Twitch. Cópiala de dashboard.twitch.tv → Ajustes → Emisión."))
}

/// Aviso si la clave de este destino va a viajar sin cifrar por internet: con `rtmp://` puede
/// leerla cualquiera que esté por medio (la misma wifi, por ejemplo). En la red de casa no.
pub fn plain_warning(name: &str, url: &str) -> Option<String> {
    let u = parse_url(url).ok()?;
    let local = match u.host.trim_matches(['[', ']']).parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(ip)) => ip.is_loopback() || ip.is_private() || ip.is_link_local(),
        Ok(std::net::IpAddr::V6(ip)) => ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local(),
        Err(_) => !u.host.contains('.') || u.host.to_ascii_lowercase().ends_with(".local"),
    };
    (!u.tls && !local)
        .then(|| format!("«{name}» usa rtmp://: la clave de emisión viaja sin cifrar y podría leerla alguien de tu misma red. Si el servicio da una dirección rtmps://, usa esa."))
}

/// El servidor de una dirección RTMP, en minúsculas y sin usuario, contraseña ni puerto.
/// None si no es una dirección RTMP válida.
pub fn host_of(url: &str) -> Option<String> {
    let host = parse_url(url).ok()?.host;
    let host = host.rsplit('@').next()?.trim_end_matches('.').to_ascii_lowercase();
    (!host.is_empty() && host.chars().all(|c| c.is_ascii_alphanumeric() || "-_.:[]".contains(c))).then_some(host)
}

fn in_domain(host: &str, domain: &str) -> bool {
    host.strip_suffix(domain).is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
}

/// De quién es la clave que se manda a esta dirección: el dominio en Twitch y YouTube (tienen
/// varios servidores y la clave es la misma) y el servidor exacto en los demás.
pub fn key_owner(url: &str) -> Option<String> {
    let host = host_of(url)?;
    Some(["twitch.tv", "youtube.com"].into_iter().find(|d| in_domain(&host, d)).map_or(host, str::to_owned))
}

/// Si la dirección es de Twitch de verdad (no basta con que lleve «twitch.tv» en algún sitio).
pub fn is_twitch(url: &str) -> bool {
    key_owner(url).is_some_and(|o| o == "twitch.tv")
}

/// El servidor de entrada de Kick. Exacto: los demás «*.global-contribute.live-video.net» son
/// canales de otros clientes de Amazon.
const KICK_INGEST: &str = "fa723fc1b171.global-contribute.live-video.net";

/// Los servidores de entrada de Twitch: el general y los de cada región.
fn is_twitch_ingest(url: &str) -> bool {
    is_twitch(url) || host_of(url).is_some_and(|h| in_domain(&h, "contribute.live-video.net") || h == "ingest.global-contribute.live-video.net")
}

/// Si el nombre dice un servicio conocido y la dirección no es suya («Twitch» en otro servidor).
pub fn misleading_name(name: &str, url: &str) -> bool {
    let name = name.to_lowercase();
    let owner = key_owner(url).unwrap_or_default();
    (name.contains("twitch") && !is_twitch_ingest(url)) || (name.contains("youtube") && owner != "youtube.com") || (name.contains("kick") && owner != KICK_INGEST)
}

/// Si es una clave de Twitch (`live_…`) y la dirección no es de Twitch.
pub fn twitch_key_elsewhere(url: &str, key: &str) -> bool {
    key.trim().starts_with("live_") && !is_twitch_ingest(url)
}

/// La misma dirección con cifrado (`rtmps://`), si es de un servicio que se sabe que lo admite
/// (Twitch, YouTube y los servidores de Amazon que usan Twitch y Kick). Las demás no cambian.
pub fn secure_url(url: &str) -> String {
    let url = url.trim();
    let (Some(rest), Ok(u), Some(host)) = (url.strip_prefix("rtmp://"), parse_url(url), host_of(url)) else { return url.to_owned() };
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    if u.port != 1935 || authority.contains('@') {
        return url.to_owned();
    }
    let secure = if let Some(server) = host.strip_suffix(".rtmp.youtube.com") {
        format!("{server}.rtmps.youtube.com")
    } else if host == "live.twitch.tv" || host.ends_with(".contribute.live-video.net") || host.ends_with(".global-contribute.live-video.net") {
        host
    } else {
        return url.to_owned();
    };
    format!("rtmps://{secure}/{path}")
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
            // Una cabecera nueva a mitad de mensaje puede decir un tamaño menor que lo ya leído.
            let left = st.length.checked_sub(st.buf.len()).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "mensaje RTMP que encoge a medias"))?;
            let n = left.min(self.chunk_size);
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
    /// Para taparla en lo que diga el servidor (ver `hide_key`).
    key: String,
}

impl RtmpClient {
    /// Conecta, hace el handshake y deja el flujo publicado con la clave `key`.
    #[cfg(test)]
    pub fn publish(server: &str, key: &str) -> Result<Self> {
        Self::publish_with(server, key, None)
    }

    /// `video_fourcc`: si el vídeo va por Enhanced RTMP (HEVC, AV1), se anuncia en el connect
    /// (`fourCcList`), como OBS.
    pub fn publish_with(server: &str, key: &str, video_fourcc: Option<[u8; 4]>) -> Result<Self> {
        let url = parse_url(server)?;
        let addrs: Vec<_> = (url.host.as_str(), url.port).to_socket_addrs().with_context(|| format!("no se pudo resolver {}", url.host))?.collect();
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
            key: key.trim().to_owned(),
        };
        client.handshake().context("handshake RTMP")?;
        client.start_publish(&url, key, video_fourcc)?;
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
                ("_error", Some(t)) if id == Some(t) => bail!("el servidor rechazó el comando: {}", self.describe(&values)),
                ("onStatus", None) => return Ok(values),
                _ => {}
            }
        }
        bail!("el servidor no respondió a tiempo")
    }

    fn start_publish(&mut self, url: &RtmpUrl, key: &str, video_fourcc: Option<[u8; 4]>) -> Result<()> {
        self.send_raw(CSID_PROTOCOL, MSG_SET_CHUNK_SIZE, 0, 0, &(OUT_CHUNK_SIZE as u32).to_be_bytes())?;
        let mut fields =
            vec![("app", Amf::str(&url.app)), ("type", Amf::str("nonprivate")), ("flashVer", Amf::str("FMLE/3.0 (compatible; Streamingo)")), ("tcUrl", Amf::str(&url.tc_url))];
        if let Some(f) = video_fourcc {
            fields.push(("fourCcList", Amf::StrictArray(vec![Amf::str(&String::from_utf8_lossy(&f))])));
        }
        let tx = self.command(0, "connect", &[Amf::obj(&fields)])?;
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
        // Twitch, Kick y YouTube no contestan si la clave no vale: cierran la conexión.
        let status = self.wait_reply(None).context("el servidor cerró la conexión al publicar; casi siempre es la clave de emisión, que no es válida o ha caducado")?;
        let info = status.get(3);
        let level = info.and_then(|i| i.get("level")).and_then(Amf::as_str).unwrap_or("");
        let code = info.and_then(|i| i.get("code")).and_then(Amf::as_str).unwrap_or("");
        if level == "error" || (code != "NetStream.Publish.Start" && !code.is_empty() && code.contains("Bad")) {
            bail!("publicación rechazada: {}", self.describe(&status));
        }
        log::info!("RTMP publicando en {} ({})", url.host, hide_key(code, key));
        Ok(())
    }

    pub fn send(&mut self, pkt: &MediaPacket) -> io::Result<()> {
        use crate::flv::PacketKind::*;
        let csid = match pkt.kind {
            Audio | VodAudio | TrackAudio(_) => CSID_AUDIO,
            Video | RecordVideo => CSID_VIDEO,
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
                    if let Some(v) = self.handle(msg)?
                        && v.first().and_then(Amf::as_str) == Some("onStatus")
                    {
                        let level = v.get(3).and_then(|i| i.get("level")).and_then(Amf::as_str);
                        if level == Some("error") {
                            break Err(anyhow!("el servidor cortó la emisión: {}", self.describe(&v)));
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

    /// Lo que dijo el servidor, para enseñarlo: sin la clave de emisión.
    fn describe(&self, values: &[Amf]) -> String {
        hide_key(&describe(values), &self.key)
    }
}

/// Tapa la clave de emisión en un texto del servidor: entera o sin sus parámetros (`?…`).
fn hide_key(text: &str, key: &str) -> String {
    let key = key.trim();
    let bare = key.split('?').next().unwrap_or("");
    [key, bare].into_iter().filter(|k| !k.is_empty()).fold(text.to_owned(), |t, k| t.replace(k, "•••"))
}

fn describe(values: &[Amf]) -> String {
    let info = values.iter().find(|v| v.get("code").is_some());
    match info {
        Some(i) => format!("{} {}", i.get("code").and_then(Amf::as_str).unwrap_or(""), i.get("description").and_then(Amf::as_str).unwrap_or("")),
        None => format!("{values:?}"),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn de_quien_es_cada_servidor() {
        assert_eq!(key_owner("rtmps://live.twitch.tv/app").as_deref(), Some("twitch.tv"));
        assert_eq!(key_owner("rtmp://b.rtmp.youtube.com/live2?backup=1"), key_owner("rtmps://a.rtmps.youtube.com:443/live2"));
        assert_eq!(key_owner("rtmp://u:p@Mi.Servidor:1936/live").as_deref(), Some("mi.servidor"));
        for bad in [
            "rtmp://live.twitch.tv.malo.example/app",
            "rtmp://malotwitch.tv/app",
            "rtmp://malo.example/twitch.tv",
            "rtmp://live.twitch.tv@malo.example/app",
            "rtmp://malo.example?x=.twitch.tv/app",
            "rtmp://malo.example#.twitch.tv/app",
            "https://live.twitch.tv/app",
        ] {
            assert!(!is_twitch(bad) && twitch_key_elsewhere(bad, "live_1_x"), "{bad}");
            assert!(misleading_name("Mi Twitch", bad), "{bad}");
        }
        assert!(!misleading_name("Twitch", "rtmps://mad01.contribute.live-video.net/app") && !misleading_name("Propio", "rtmp://mi.servidor/live"));
        assert!(misleading_name("Kick", "rtmps://aaaaaaaaaaaa.global-contribute.live-video.net/app"));
        assert!(misleading_name("YouTube", "rtmp://malo.example/live2") && misleading_name("Kick", "rtmp://malo.example/app"));
        for p in &crate::wizard::PLATFORMS {
            assert!(!misleading_name(p.name, p.url) && p.url.starts_with("rtmps://"), "{}", p.name);
        }
    }

    /// Con una clave inventada y sin mandar vídeo: solo que las direcciones de serie contestan a
    /// RTMP dentro de TLS. `cargo test direcciones_de_serie -- --ignored --nocapture`
    #[test]
    #[ignore = "necesita red"]
    fn las_direcciones_de_serie_contestan_cifradas() {
        for p in &crate::wizard::PLATFORMS {
            let r = RtmpClient::publish(p.url, "clave-inventada-de-prueba");
            let text = r.as_ref().map_or_else(|e| format!("{e:#}"), |_| "publicación aceptada".into());
            println!("{}: {text}", p.name);
        }
    }

    #[test]
    fn las_direcciones_conocidas_pasan_a_ir_cifradas() {
        for (old, new) in [
            ("rtmp://live.twitch.tv/app", "rtmps://live.twitch.tv/app"),
            (" rtmp://live.twitch.tv:1935/app ", "rtmps://live.twitch.tv/app"),
            ("rtmp://mad01.contribute.live-video.net/app", "rtmps://mad01.contribute.live-video.net/app"),
            ("rtmp://a.rtmp.youtube.com/live2", "rtmps://a.rtmps.youtube.com/live2"),
            ("rtmp://b.rtmp.youtube.com/live2?backup=1", "rtmps://b.rtmps.youtube.com/live2?backup=1"),
        ] {
            assert_eq!(secure_url(old), new);
            assert_eq!(key_owner(old), key_owner(new), "la clave guardada tiene que seguir valiendo");
        }
        for same in ["rtmps://live.twitch.tv/app", "rtmp://192.168.1.10/live", "rtmp://live.twitch.tv:1936/app", "rtmp://live.twitch.tv.malo.example/app", "nada"] {
            assert_eq!(secure_url(same), same);
        }
    }

    #[test]
    fn urls() {
        assert!(twitch_key_warning("Twitch", "rtmp://live.twitch.tv/app", "abcdef0123456789abcdef01234567").is_some());
        assert!(twitch_key_warning("Twitch", "rtmp://live.twitch.tv/app", " live_1_abc?bandwidthtest=true").is_none());
        assert!(twitch_key_warning("Kick", "rtmps://x.global-contribute.live-video.net/app", "sk_us-west_abc").is_none());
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
    fn la_clave_no_sale_en_los_errores() {
        let key = "live_1_abcDEF?bandwidthtest=true";
        for text in ["clave live_1_abcDEF?bandwidthtest=true no válida", "app/live_1_abcDEF: denegado", "live_1_abcDEF y live_1_abcDEF"] {
            let t = hide_key(text, key);
            assert!(!t.contains("abcDEF") && t.contains("•••"), "{t}");
        }
        assert_eq!(hide_key("NetStream.Publish.BadName", ""), "NetStream.Publish.BadName");
        // De punta a punta: un servidor que rechaza el connect repitiendo la clave.
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("rtmp://{}/app", l.local_addr().unwrap());
        let t = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut c0c1 = vec![0u8; 1 + HANDSHAKE_SIZE];
            s.read_exact(&mut c0c1).unwrap();
            let mut reply = vec![3u8];
            reply.extend_from_slice(&[7u8; HANDSHAKE_SIZE]);
            reply.extend_from_slice(&c0c1[1..]);
            s.write_all(&reply).unwrap();
            s.read_exact(&mut vec![0u8; HANDSHAKE_SIZE]).unwrap();
            let info = Amf::obj(&[("code", Amf::str("NetConnection.Connect.Rejected")), ("description", Amf::str("no: live_1_abcDEF"))]);
            let body = crate::amf::encode_all(&[Amf::str("_error"), Amf::Number(1.0), Amf::Null, info]);
            let mut wire = Vec::new();
            write_chunks(&mut wire, 128, CSID_COMMAND, MSG_COMMAND_AMF0, 0, 0, &body);
            s.write_all(&wire).unwrap();
            let _ = s.read_to_end(&mut Vec::new());
        });
        let Err(e) = RtmpClient::publish(&url, key) else { panic!("debía rechazarlo") };
        let e = format!("{e:#}");
        assert!(e.contains("Connect.Rejected") && e.contains("•••") && !e.contains("abcDEF"), "{e}");
        t.join().unwrap();
    }

    #[test]
    fn aviso_de_clave_sin_cifrar() {
        for plain in ["rtmp://live.twitch.tv/app", "rtmp://8.8.8.8/live", "rtmp://casa.example.com:1935/live"] {
            assert!(plain_warning("X", plain).is_some(), "{plain}");
        }
        for ok in ["rtmps://live.twitch.tv/app", "rtmp://127.0.0.1/live", "rtmp://192.168.0.7:1935/live", "rtmp://localhost/live", "rtmp://nas.local/live", "no es una dirección"]
        {
            assert!(plain_warning("X", ok).is_none(), "{ok}");
        }
    }

    #[test]
    fn un_mensaje_que_encoge_a_medias_es_un_error() {
        // 200 bytes en chunks de 128: tras el primero, otra cabecera completa dice que son 10.
        let mut wire = vec![3, 0, 0, 0, 0, 0, 200, 20, 0, 0, 0, 0];
        wire.extend_from_slice(&[0; 128]);
        wire.extend_from_slice(&[3, 0, 0, 0, 0, 0, 10, 20, 0, 0, 0, 0]);
        wire.extend_from_slice(&[0; 4096]);
        let e = ChunkReader::new().read_message(&mut wire.as_slice()).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidData);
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

    #[derive(Debug, Clone)]
    pub(crate) enum ServerEvent {
        Command { _conn: usize, name: String, args: Vec<Amf> },
        Media { conn: usize, kind: u8, timestamp: u32, payload: Vec<u8> },
    }

    /// Servidor RTMP de juguete: atiende `conns` conexiones seguidas y apunta todo lo que llega.
    /// `cut(conexión, nº de mensaje de medios)` decide cuándo cortar una conexión a propósito.
    pub(crate) struct FakeServer {
        port: u16,
        thread: std::thread::JoinHandle<Vec<ServerEvent>>,
    }

    impl FakeServer {
        pub(crate) fn start(conns: usize, cut: impl Fn(usize, usize) -> bool + Send + 'static) -> Self {
            use std::net::TcpListener;
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let thread = std::thread::spawn(move || {
                let mut events = Vec::new();
                for conn in 0..conns {
                    let (mut s, _) = listener.accept().unwrap();
                    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
                    let mut c0c1 = vec![0u8; 1 + HANDSHAKE_SIZE];
                    if s.read_exact(&mut c0c1).is_err() {
                        continue;
                    }
                    let mut reply = vec![3u8];
                    reply.extend_from_slice(&[7u8; HANDSHAKE_SIZE]);
                    reply.extend_from_slice(&c0c1[1..]);
                    s.write_all(&reply).unwrap();
                    let mut c2 = vec![0u8; HANDSHAKE_SIZE];
                    if s.read_exact(&mut c2).is_err() {
                        continue;
                    }
                    let mut r = ChunkReader::new();
                    let send = |s: &mut TcpStream, sid: u32, v: &[Amf]| {
                        let mut out = Vec::new();
                        write_chunks(&mut out, 128, CSID_COMMAND, MSG_COMMAND_AMF0, sid, 0, &amf::encode_all(v));
                        let _ = s.write_all(&out);
                    };
                    let mut media = 0usize;
                    while let Ok(m) = r.read_message(&mut s) {
                        if m.kind == MSG_COMMAND_AMF0 {
                            let v = amf::decode_all(&m.payload).unwrap();
                            let name = v[0].as_str().unwrap_or("").to_owned();
                            let tx = v[1].clone();
                            match name.as_str() {
                                "connect" => send(&mut s, 0, &[Amf::str("_result"), tx, Amf::Null, Amf::obj(&[("code", Amf::str("NetConnection.Connect.Success"))])]),
                                "createStream" => send(&mut s, 0, &[Amf::str("_result"), tx, Amf::Null, Amf::Number(1.0)]),
                                "publish" => send(
                                    &mut s,
                                    1,
                                    &[Amf::str("onStatus"), Amf::Number(0.0), Amf::Null, Amf::obj(&[("level", Amf::str("status")), ("code", Amf::str("NetStream.Publish.Start"))])],
                                ),
                                _ => {}
                            }
                            events.push(ServerEvent::Command { _conn: conn, name, args: v });
                        } else if matches!(m.kind, 8 | 9 | 18) {
                            events.push(ServerEvent::Media { conn, kind: m.kind, timestamp: m.timestamp, payload: m.payload });
                            media += 1;
                            if cut(conn, media) {
                                let _ = s.shutdown(std::net::Shutdown::Both);
                                break;
                            }
                        }
                    }
                }
                events
            });
            Self { port, thread }
        }

        pub(crate) fn url(&self) -> String {
            format!("rtmp://127.0.0.1:{}/app", self.port)
        }

        pub(crate) fn finish(self) -> Vec<ServerEvent> {
            self.thread.join().unwrap()
        }
    }

    #[test]
    fn publica_contra_servidor_de_prueba() {
        let server = FakeServer::start(1, |_, _| false);
        let mut c = RtmpClient::publish(&server.url(), "clave").unwrap();
        c.send(&MediaPacket { kind: crate::flv::PacketKind::Audio, timestamp_ms: 20, keyframe: false, is_header: false, data: bytes::Bytes::from_static(b"aac") }).unwrap();
        c.flush().unwrap();
        drop(c);
        let events = server.finish();
        let publish = events
            .iter()
            .find_map(|e| match e {
                ServerEvent::Command { name, args, .. } if name == "publish" => Some(args.clone()),
                _ => None,
            })
            .unwrap();
        assert_eq!(publish[3].as_str(), Some("clave"));
        let last = events
            .iter()
            .rev()
            .find_map(|e| match e {
                ServerEvent::Media { kind, timestamp, payload, .. } => Some((*kind, *timestamp, payload.clone())),
                _ => None,
            })
            .unwrap();
        assert_eq!(last, (8, 20, b"aac".to_vec()));
    }
}
