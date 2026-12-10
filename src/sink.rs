//! Receptor RTMP local para pruebas: acepta publicaciones y guarda cada una en un .flv.
//!
//!   noobs sink --port 1935 --dir salida      (y luego emitir a rtmp://127.0.0.1:1935/app)

use crate::amf::{self, Amf};
use crate::rtmp::{CSID_COMMAND, ChunkReader, HANDSHAKE_SIZE, MSG_COMMAND_AMF0, write_chunks};
use anyhow::{Context, Result};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;

pub fn run(args: &[String]) -> Result<()> {
    let mut port = 1935u16;
    let mut dir = PathBuf::from(".");
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--port" => port = it.next().context("falta el puerto")?.parse()?,
            "--dir" => dir = it.next().context("falta la carpeta")?.into(),
            other => anyhow::bail!("opción desconocida: {other}"),
        }
    }
    std::fs::create_dir_all(&dir)?;
    let listener = TcpListener::bind(("127.0.0.1", port)).with_context(|| format!("puerto {port} ocupado"))?;
    println!("Receptor RTMP en rtmp://127.0.0.1:{port}/app → {}", dir.display());
    for (n, conn) in listener.incoming().enumerate() {
        let Ok(s) = conn else { continue };
        let path = dir.join(format!("recibido-{n}.flv"));
        std::thread::spawn(move || match serve(s, &path) {
            Ok(count) => println!("conexión {n}: {count} mensajes → {}", path.display()),
            Err(e) => println!("conexión {n}: {e:#}"),
        });
    }
    Ok(())
}

fn serve(mut s: TcpStream, path: &PathBuf) -> Result<u64> {
    let mut c0c1 = vec![0u8; 1 + HANDSHAKE_SIZE];
    s.read_exact(&mut c0c1)?;
    let mut reply = vec![3u8];
    reply.extend_from_slice(&[0u8; HANDSHAKE_SIZE]);
    reply.extend_from_slice(&c0c1[1..]);
    s.write_all(&reply)?;
    let mut c2 = vec![0u8; HANDSHAKE_SIZE];
    s.read_exact(&mut c2)?;
    let mut file = std::io::BufWriter::new(std::fs::File::create(path)?);
    file.write_all(&[b'F', b'L', b'V', 1, 0x05, 0, 0, 0, 9, 0, 0, 0, 0])?;
    let mut r = ChunkReader::new();
    let mut count = 0u64;
    let reply = |s: &mut TcpStream, sid: u32, v: &[Amf]| -> Result<()> {
        let mut out = Vec::new();
        write_chunks(&mut out, 128, CSID_COMMAND, MSG_COMMAND_AMF0, sid, 0, &amf::encode_all(v));
        s.write_all(&out)?;
        Ok(())
    };
    loop {
        let m = match r.read_message(&mut s) {
            Ok(m) => m,
            Err(_) => break,
        };
        match m.kind {
            MSG_COMMAND_AMF0 => {
                let v = amf::decode_all(&m.payload)?;
                let tx = v.get(1).cloned().unwrap_or(Amf::Number(0.0));
                match v.first().and_then(Amf::as_str) {
                    Some("connect") => reply(&mut s, 0, &[Amf::str("_result"), tx, Amf::Null, Amf::obj(&[("code", Amf::str("NetConnection.Connect.Success"))])])?,
                    Some("createStream") => reply(&mut s, 0, &[Amf::str("_result"), tx, Amf::Null, Amf::Number(1.0)])?,
                    Some("publish") => reply(&mut s, 1, &[Amf::str("onStatus"), Amf::Number(0.0), Amf::Null, Amf::obj(&[("level", Amf::str("status")), ("code", Amf::str("NetStream.Publish.Start"))])])?,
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
