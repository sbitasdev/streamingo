//! Prueba de punta a punta sin interfaz: captura el monitor principal y el audio
//! elegido, codifica en la GPU y lo escribe a un .flv y/o lo emite por RTMP.
//!
//!   noobs selftest --secs 10 --flv prueba.flv --mic --app Spotify.exe
//!   noobs selftest --secs 30 --rtmp rtmp://live.twitch.tv/app --desktop   (clave en NOOBS_STREAM_KEY)

use crate::aac::{self, AacEncoder};
use crate::audio::{self, AudioSource, CHANNELS, SAMPLE_RATE};
use crate::capture::{Capture, Target};
use crate::convert::Converter;
use crate::encoder::{self, VideoConfig, VideoEncoder};
use crate::flv::{self, MediaPacket, PacketKind, StreamInfo};
use crate::gpu::{Gpu, texture_size};
use crate::output::{Broadcaster, DestState, Destination};
use anyhow::{Context, Result, bail};
use crossbeam_channel::unbounded;
use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Direct3D11::{D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_NV12;

/// Muestras por frame AAC.
const AAC_FRAME: usize = 1024;

pub struct Options {
    pub secs: u64,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub kbps: u32,
    pub audio_kbps: u32,
    pub audio: Vec<audio::Input>,
    pub flv: Option<String>,
    pub rtmp: Vec<String>,
}

impl Options {
    pub fn parse(args: &[String]) -> Result<Self> {
        let mut o = Options {
            secs: 10,
            width: 1920,
            height: 1080,
            fps: 30,
            kbps: 6000,
            audio_kbps: 160,
            audio: Vec::new(),
            flv: None,
            rtmp: Vec::new(),
        };
        let mut it = args.iter();
        while let Some(a) = it.next() {
            let mut val = || it.next().cloned().with_context(|| format!("falta el valor de {a}"));
            match a.as_str() {
                "--secs" => o.secs = val()?.parse()?,
                "--fps" => o.fps = val()?.parse()?,
                "--kbps" => o.kbps = val()?.parse()?,
                "--audio-kbps" => o.audio_kbps = aac::valid_kbps(val()?.parse()?),
                "--720p" => (o.width, o.height) = (1280, 720),
                "--mic" => o.audio.push(audio::Input::Mic(None)),
                "--desktop" => o.audio.push(audio::Input::Desktop),
                "--app" => o.audio.push(audio::Input::App(val()?)),
                "--flv" => o.flv = Some(val()?),
                "--rtmp" => o.rtmp.push(val()?),
                other => bail!("opción desconocida: {other}"),
            }
        }
        if o.flv.is_none() && o.rtmp.is_empty() {
            bail!("indica --flv <archivo> y/o --rtmp <url>");
        }
        Ok(o)
    }
}

/// Escribe un .flv: sirve para comprobar la salida con cualquier reproductor.
struct FlvFile(std::io::BufWriter<std::fs::File>);

impl FlvFile {
    fn create(path: &str, audio: bool) -> Result<Self> {
        let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
        let flags = if audio { 0x05 } else { 0x01 };
        f.write_all(&[b'F', b'L', b'V', 1, flags, 0, 0, 0, 9, 0, 0, 0, 0])?;
        Ok(Self(f))
    }

    fn write(&mut self, pkt: &MediaPacket) -> Result<()> {
        // En archivo, los metadatos van sin el envoltorio @setDataFrame.
        let data: &[u8] = if pkt.kind == PacketKind::Script { &pkt.data[16..] } else { &pkt.data };
        let len = data.len() as u32;
        let ts = pkt.timestamp_ms;
        let mut head = [0u8; 11];
        head[0] = pkt.kind.rtmp_type();
        head[1..4].copy_from_slice(&len.to_be_bytes()[1..]);
        head[4..7].copy_from_slice(&ts.to_be_bytes()[1..]);
        head[7] = (ts >> 24) as u8;
        self.0.write_all(&head)?;
        self.0.write_all(data)?;
        self.0.write_all(&(len + 11).to_be_bytes())?;
        Ok(())
    }
}

pub fn run(o: Options) -> Result<()> {
    encoder::startup()?;
    let gpu = Gpu::new()?;
    let capture = Capture::start(&gpu, Target::PrimaryMonitor)?;
    let audio_sources: Vec<AudioSource> = o.audio.iter().cloned().map(AudioSource::start).collect();
    let has_audio = !audio_sources.is_empty();

    // Espera al primer frame para saber el tamaño real de la pantalla.
    let t0 = Instant::now();
    let first = loop {
        if let Some(t) = capture.latest.lock().texture.clone() {
            break t;
        }
        if t0.elapsed() > Duration::from_secs(5) {
            bail!("la captura no entregó ningún frame en 5 s");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let input_size = texture_size(&first);
    let mut converter = Converter::new(&gpu, input_size, (o.width, o.height), o.fps)?;

    let ring: Vec<_> = (0..12)
        .map(|_| -> Result<_> {
            let t = gpu.texture(o.width, o.height, DXGI_FORMAT_NV12, D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE)?;
            let v = converter.output_view(&t)?;
            Ok((t, v))
        })
        .collect::<Result<_>>()?;

    let (pkt_tx, pkt_rx) = unbounded::<MediaPacket>();
    let cfg = VideoConfig { width: o.width, height: o.height, fps: o.fps, kbps: o.kbps, keyframe_secs: 2 };
    let video_tx = pkt_tx.clone();
    let encoder = VideoEncoder::start(&gpu, cfg, move |frame| {
        let ts = (frame.pts_100ns / 10_000) as u32;
        let avc = flv::avc_frame(&frame.data, 0);
        let header = avc.header.or_else(|| flv::avc_frame(frame.sequence_header.as_ref()?, 0).header);
        if let Some(h) = header {
            let _ = video_tx.send(MediaPacket { kind: PacketKind::Video, timestamp_ms: ts, keyframe: true, is_header: true, data: h });
        }
        if let Some(data) = avc.frame {
            let _ = video_tx.send(MediaPacket { kind: PacketKind::Video, timestamp_ms: ts, keyframe: avc.keyframe, is_header: false, data });
        }
    })?;

    let info = StreamInfo {
        width: o.width,
        height: o.height,
        fps: o.fps as f64,
        video_kbps: o.kbps,
        audio_kbps: if has_audio { o.audio_kbps } else { 0 },
        sample_rate: SAMPLE_RATE,
        channels: if has_audio { CHANNELS as u8 } else { 0 },
    };
    let mut headers = vec![MediaPacket { kind: PacketKind::Script, timestamp_ms: 0, keyframe: false, is_header: true, data: flv::metadata(&info) }];
    if has_audio {
        headers.push(MediaPacket {
            kind: PacketKind::Audio,
            timestamp_ms: 0,
            keyframe: false,
            is_header: true,
            data: flv::aac_sequence_header(SAMPLE_RATE, CHANNELS as u8),
        });
    }

    let flv_path = o.flv.clone();
    let dests = o
        .rtmp
        .iter()
        .enumerate()
        .map(|(i, url)| -> Result<Destination> {
            let var = format!("NOOBS_STREAM_KEY_{}", i + 1);
            let key = std::env::var(&var)
                .or_else(|_| if i == 0 { std::env::var("NOOBS_STREAM_KEY") } else { Err(std::env::VarError::NotPresent) })
                .with_context(|| format!("falta la clave de {url} en {var}"))?;
            let name = crate::rtmp::parse_url(url)?.host;
            Ok(Destination { name, url: url.clone(), key })
        })
        .collect::<Result<Vec<_>>>()?;
    let broadcaster = (!dests.is_empty()).then(|| Broadcaster::start(dests));
    let statuses = broadcaster.as_ref().map(|b| b.statuses()).unwrap_or_default();
    let output = std::thread::Builder::new().name("salida".into()).spawn(move || -> Result<(u64, u64, u64)> {
        let mut file = flv_path.as_deref().map(|p| FlvFile::create(p, has_audio)).transpose()?;
        let mut send = |p: &MediaPacket| -> Result<()> {
            if let Some(f) = &mut file {
                f.write(p)?;
            }
            if let Some(b) = &broadcaster {
                b.push(p);
            }
            Ok(())
        };
        for h in &headers {
            send(h)?;
        }
        let mut have_video_header = false;
        let (mut vframes, mut aframes, mut bytes) = (0u64, 0u64, 0u64);
        for p in pkt_rx {
            // Nada de medios hasta tener la cabecera AVC (llega con el primer keyframe).
            if p.kind == PacketKind::Video && p.is_header {
                have_video_header = true;
            } else if !have_video_header {
                continue;
            }
            send(&p)?;
            if !p.is_header {
                bytes += p.data.len() as u64;
                match p.kind {
                    PacketKind::Video => vframes += 1,
                    PacketKind::Audio => aframes += 1,
                    PacketKind::Script => {}
                }
            }
        }
        drop(send);
        if let Some(b) = broadcaster {
            b.stop();
        }
        if let Some(mut f) = file {
            f.0.flush()?;
        }
        Ok((vframes, aframes, bytes))
    })?;

    // Reloj común: el PTS de vídeo y el de audio cuentan desde el mismo instante.
    let start = Instant::now();
    let stop_audio = Arc::new(AtomicBool::new(false));
    let mixer = if has_audio {
        let mut aac = AacEncoder::new(SAMPLE_RATE, CHANNELS as u32, o.audio_kbps)?;
        let audio_tx = pkt_tx.clone();
        let block_100ns = (AAC_FRAME as i64 * 10_000_000) / SAMPLE_RATE as i64;
        let buffers = std::sync::Arc::new(parking_lot::Mutex::new(audio_sources.iter().map(|s| s.buffer.clone()).collect()));
        Some(audio::run_mixer(buffers, AAC_FRAME, start, stop_audio.clone(), move |pcm, pts| {
            for f in aac.encode(&pcm, pts, block_100ns)? {
                let _ = audio_tx.send(MediaPacket {
                    kind: PacketKind::Audio,
                    timestamp_ms: (f.pts_100ns / 10_000) as u32,
                    keyframe: false,
                    is_header: false,
                    data: flv::aac_frame(&f.data),
                });
            }
            Ok(())
        })?)
    } else {
        None
    };
    drop(pkt_tx);

    println!("Codificador: {}", encoder.name);
    let labels: Vec<_> = audio_sources.iter().map(|s| s.label.as_str()).collect();
    println!(
        "Capturando {}x{} → {}x{} a {} fps durante {} s. Audio: {}",
        input_size.0,
        input_size.1,
        o.width,
        o.height,
        o.fps,
        o.secs,
        if labels.is_empty() { "ninguno".into() } else { labels.join(", ") }
    );
    let frame_dur = Duration::from_nanos(1_000_000_000 / o.fps as u64);
    let total = o.secs * o.fps as u64;
    let (mut dropped, mut late) = (0u64, 0u64);
    let mut peaks = vec![0f32; audio_sources.len()];
    for n in 0..total {
        let due = start + frame_dur * n as u32;
        let now = Instant::now();
        if due > now {
            std::thread::sleep(due - now);
        } else if now - due > frame_dur {
            late += 1;
        }
        for (p, s) in peaks.iter_mut().zip(&audio_sources) {
            *p = p.max(f32::from_bits(s.buffer.peak.load(Ordering::Relaxed)));
        }
        let Some(src) = capture.latest.lock().texture.clone() else { continue };
        let (tex, view) = &ring[(n % ring.len() as u64) as usize];
        converter.convert(&src, view)?;
        let pts = (n as i64 * 10_000_000) / o.fps as i64;
        if !encoder.push(tex.clone(), pts) {
            dropped += 1;
        }
    }
    stop_audio.store(true, Ordering::Relaxed);
    if let Some(m) = mixer {
        let _ = m.join();
    }
    encoder.stop();
    let (vframes, aframes, bytes) = output.join().map_err(|_| anyhow::anyhow!("el hilo de salida falló"))??;
    let secs = start.elapsed().as_secs_f64();
    println!(
        "Hecho: {vframes} frames de vídeo y {aframes} de audio ({:.0} kbps de media), {dropped} descartados, {late} tarde.",
        bytes as f64 * 8.0 / 1000.0 / secs,
    );
    for st in &statuses {
        let state = match &*st.state.lock() {
            DestState::Live | DestState::Stopped => "bien".to_string(),
            DestState::Connecting => "no llegó a conectar".to_string(),
            DestState::Reconnecting { error, .. } => format!("caído: {error}"),
        };
        println!(
            "  {}: {} kB enviados, {} frames descartados, {} reconexiones ({state})",
            st.name,
            st.bytes_sent.load(Ordering::Relaxed) / 1000,
            st.dropped_frames.load(Ordering::Relaxed),
            st.reconnects.load(Ordering::Relaxed)
        );
    }
    for (s, p) in audio_sources.iter().zip(&peaks) {
        let db = if *p > 0.0 { 20.0 * p.log10() } else { f32::NEG_INFINITY };
        println!("  pico de {}: {db:.1} dBFS", s.label);
    }
    Ok(())
}
