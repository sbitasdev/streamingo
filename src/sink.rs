//! Receptor RTMP local para pruebas: acepta publicaciones y guarda cada una en un .flv.
//!
//!   streamingo sink --port 1935 --dir salida      (y luego emitir a rtmp://127.0.0.1:1935/app)
//!   streamingo sink --kbps 3000                   (simula una subida lenta: lee como mucho 3000 kbps)
//!   streamingo sink --descartar                   (no guarda nada: para pruebas de horas sin llenar el disco)

use crate::amf::{self, Amf};
use crate::rtmp::{CSID_COMMAND, ChunkReader, HANDSHAKE_SIZE, MSG_COMMAND_AMF0, write_chunks};
use anyhow::{Context, Result};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;

pub fn run(args: &[String]) -> Result<()> {
    let mut port = 1935u16;
    let mut dir = PathBuf::from(".");
    let mut kbps: Option<u64> = None;
    let mut discard = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--port" => port = it.next().context("falta el puerto")?.parse()?,
            "--dir" => dir = it.next().context("falta la carpeta")?.into(),
            "--kbps" => kbps = Some(it.next().context("faltan los kbps")?.parse()?),
            "--descartar" => discard = true,
            other => anyhow::bail!("opción desconocida: {other}"),
        }
    }
    std::fs::create_dir_all(&dir)?;
    let listener = TcpListener::bind(("127.0.0.1", port)).with_context(|| format!("puerto {port} ocupado"))?;
    if discard {
        println!("Receptor RTMP en rtmp://127.0.0.1:{port}/app (sin guardar)");
    } else {
        println!("Receptor RTMP en rtmp://127.0.0.1:{port}/app → {}", dir.display());
    }
    for (n, conn) in listener.incoming().enumerate() {
        let Ok(s) = conn else { continue };
        let path = (!discard).then(|| dir.join(format!("recibido-{n}.flv")));
        std::thread::spawn(move || match serve(Throttled::new(s, kbps), path.as_ref()) {
            Ok(count) => println!("conexión {n}: {count} mensajes → {}", path.map_or("(descartados)".into(), |p| p.display().to_string())),
            Err(e) => println!("conexión {n}: {e:#}"),
        });
    }
    Ok(())
}

/// Conexión que, si se pide, no lee más deprisa que `kbps` (para probar el bitrate adaptativo).
struct Throttled {
    s: TcpStream,
    bytes_per_sec: Option<u64>,
    start: std::time::Instant,
    read: u64,
}

impl Throttled {
    fn new(s: TcpStream, kbps: Option<u64>) -> Self {
        if kbps.is_some() {
            // Búfer pequeño: la congestión llega antes al emisor, como en una red real.
            let _ = socket_rcvbuf(&s, 64 * 1024);
        }
        Self { s, bytes_per_sec: kbps.map(|k| k * 1000 / 8), start: std::time::Instant::now(), read: 0 }
    }
}

fn socket_rcvbuf(s: &TcpStream, size: i32) -> Result<()> {
    use std::os::windows::io::AsRawSocket;
    use windows::Win32::Networking::WinSock::{SO_RCVBUF, SOCKET, SOL_SOCKET, setsockopt};
    let v = size.to_ne_bytes();
    unsafe { setsockopt(SOCKET(s.as_raw_socket() as usize), SOL_SOCKET, SO_RCVBUF, Some(&v)) };
    Ok(())
}

impl Read for Throttled {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let Some(rate) = self.bytes_per_sec else { return self.s.read(buf) };
        let due = std::time::Duration::from_secs_f64(self.read as f64 / rate as f64);
        if let Some(wait) = due.checked_sub(self.start.elapsed()) {
            std::thread::sleep(wait);
        }
        let n = buf.len().min(16 * 1024);
        let got = self.s.read(&mut buf[..n])?;
        self.read += got as u64;
        Ok(got)
    }
}

impl Write for Throttled {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.s.write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.s.flush()
    }
}

fn serve(mut s: Throttled, path: Option<&PathBuf>) -> Result<u64> {
    let mut c0c1 = vec![0u8; 1 + HANDSHAKE_SIZE];
    s.read_exact(&mut c0c1)?;
    let mut reply = vec![3u8];
    reply.extend_from_slice(&[0u8; HANDSHAKE_SIZE]);
    reply.extend_from_slice(&c0c1[1..]);
    s.write_all(&reply)?;
    let mut c2 = vec![0u8; HANDSHAKE_SIZE];
    s.read_exact(&mut c2)?;
    let mut file: Box<dyn Write> = match path {
        Some(p) => Box::new(std::io::BufWriter::new(std::fs::File::create(p)?)),
        None => Box::new(std::io::sink()),
    };
    file.write_all(&[b'F', b'L', b'V', 1, 0x05, 0, 0, 0, 9, 0, 0, 0, 0])?;
    let mut r = ChunkReader::new();
    let mut count = 0u64;
    let reply = |s: &mut Throttled, sid: u32, v: &[Amf]| -> Result<()> {
        let mut out = Vec::new();
        write_chunks(&mut out, 128, CSID_COMMAND, MSG_COMMAND_AMF0, sid, 0, &amf::encode_all(v));
        s.write_all(&out)?;
        Ok(())
    };
    while let Ok(m) = r.read_message(&mut s) {
        match m.kind {
            MSG_COMMAND_AMF0 => {
                let v = amf::decode_all(&m.payload)?;
                let tx = v.get(1).cloned().unwrap_or(Amf::Number(0.0));
                match v.first().and_then(Amf::as_str) {
                    Some("connect") => reply(&mut s, 0, &[Amf::str("_result"), tx, Amf::Null, Amf::obj(&[("code", Amf::str("NetConnection.Connect.Success"))])])?,
                    Some("createStream") => reply(&mut s, 0, &[Amf::str("_result"), tx, Amf::Null, Amf::Number(1.0)])?,
                    Some("publish") => reply(
                        &mut s,
                        1,
                        &[Amf::str("onStatus"), Amf::Number(0.0), Amf::Null, Amf::obj(&[("level", Amf::str("status")), ("code", Amf::str("NetStream.Publish.Start"))])],
                    )?,
                    _ => {}
                }
            }
            8 | 9 | 18 => {
                // Quita el envoltorio @setDataFrame de los metadatos, como en un .flv normal.
                let data: &[u8] = if m.kind == 18 && m.payload.starts_with(&[0x02, 0x00, 0x0D]) { &m.payload[16..] } else { &m.payload };
                let len = data.len() as u32;
                let mut head = [0u8; 11];
                head[0] = m.kind;
                head[1..4].copy_from_slice(&len.to_be_bytes()[1..]);
                head[4..7].copy_from_slice(&m.timestamp.to_be_bytes()[1..]);
                head[7] = (m.timestamp >> 24) as u8;
                file.write_all(&head)?;
                file.write_all(data)?;
                file.write_all(&(len + 11).to_be_bytes())?;
                count += 1;
            }
            _ => {}
        }
    }
    file.flush()?;
    Ok(count)
}
