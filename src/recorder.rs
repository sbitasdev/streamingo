//! Grabación a MP4 fragmentado, sin recodificar: usa los mismos paquetes que van al directo.
//!
//! Estructura: ftyp + moov (sin muestras) y luego un `moof`+`mdat` por cada GOP. Si el
//! programa o el PC se apagan de golpe, el archivo se puede reproducir hasta el último
//! fragmento completo.

use crate::flv::{MediaPacket, PacketKind};
use anyhow::{Context, Result};
use crossbeam_channel::{Sender, unbounded};
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;

const VIDEO_TIMESCALE: u32 = 1000; // las marcas FLV vienen en ms
const VIDEO_TRACK: u32 = 1;
const AUDIO_TRACK: u32 = 2;

pub struct Recorder {
    tx: Option<Sender<MediaPacket>>,
    thread: Option<JoinHandle<Result<PathBuf>>>,
    gate: parking_lot::Mutex<PauseGate>,
    /// Si el hilo de grabación se paró antes de tiempo (disco lleno, fallo inesperado), el porqué.
    failure: std::sync::Arc<parking_lot::Mutex<Option<String>>>,
}

/// Pausa de la grabación sin cortar el archivo: mientras dura no pasa ningún paquete; al
/// reanudar se espera al siguiente keyframe y las marcas de tiempo se corren lo que duró
/// la pausa, así el archivo sigue sin huecos (como «Pausar grabación» de OBS).
#[derive(Debug)]
pub struct PauseGate {
    paused: bool,
    /// Reanudada, a la espera de un keyframe para seguir.
    waiting_key: bool,
    /// Lo que se resta a las marcas de tiempo (lo que han durado las pausas).
    offset: u32,
    /// Última marca de vídeo que salió (ya corrida).
    last_video: Option<u32>,
    frame_ms: u32,
    /// Cuándo se reanudó (para medir la espera al keyframe).
    resumed_at: Option<std::time::Instant>,
}

impl PauseGate {
    pub fn new(fps: u32) -> Self {
        Self { paused: false, waiting_key: false, offset: 0, last_video: None, frame_ms: (1000 / fps.max(1)).max(1), resumed_at: None }
    }

    pub fn set_paused(&mut self, paused: bool) {
        if paused == self.paused {
            return;
        }
        self.paused = paused;
        if !paused {
            self.waiting_key = true;
            self.resumed_at = Some(std::time::Instant::now());
        }
    }

    /// El paquete tal como debe ir al archivo, o None si no va.
    pub fn filter(&mut self, p: &MediaPacket) -> Option<MediaPacket> {
        if p.is_header {
            return Some(p.clone());
        }
        if self.paused {
            return None;
        }
        if self.waiting_key {
            if p.kind != PacketKind::Video || !p.keyframe {
                return None;
            }
            // El keyframe va justo un frame después del último que salió.
            if let Some(last) = self.last_video {
                self.offset = p.timestamp_ms.saturating_sub(last + self.frame_ms);
            }
            self.waiting_key = false;
            if let Some(t) = self.resumed_at.take() {
                log::info!("tiempos: primer keyframe tras reanudar a {} ms", t.elapsed().as_millis());
            }
        }
        if p.timestamp_ms < self.offset {
            return None; // audio de antes de reanudar que llega tarde
        }
        let mut out = p.clone();
        out.timestamp_ms -= self.offset;
        if p.kind == PacketKind::Video {
            self.last_video = Some(out.timestamp_ms);
        }
        Some(out)
    }
}

impl Recorder {
    /// `pressed`: cuándo se pidió grabar, para medir cuánto tarda en entrar el primer frame.
    /// `tracks`: una pista de audio aparte por cada nombre, además de la mezcla.
    #[allow(clippy::too_many_arguments)]
    pub fn create(path: &Path, width: u32, height: u32, fps: u32, sample_rate: u32, channels: u16, pressed: std::time::Instant, tracks: Vec<String>) -> Result<Self> {
        let file = std::fs::File::create(path).with_context(|| format!("no se pudo crear {}", path.display()))?;
        let (tx, rx) = unbounded::<MediaPacket>();
        let path = path.to_owned();
        let failure = std::sync::Arc::new(parking_lot::Mutex::new(None));
        let fail = failure.clone();
        let thread = std::thread::Builder::new().name("grabación".into()).spawn(move || -> Result<PathBuf> {
            let shown = path.display().to_string();
            let body = std::panic::AssertUnwindSafe(move || -> Result<PathBuf> {
                let mut m = Muxer::with_tracks(std::io::BufWriter::new(file), width, height, fps, sample_rate, channels, &tracks);
                for p in rx {
                    let before = m.t0.is_some();
                    m.push(&p)?;
                    if !before && m.t0.is_some() {
                        log::info!("tiempos: primer frame en el MP4 a {} ms de pulsar Grabar", pressed.elapsed().as_millis());
                    }
                    if crate::fault::fire_once(&crate::fault::Target::Recording) {
                        panic!("fallo simulado de la grabación (STREAMINGO_SIMULAR_FALLOS)");
                    }
                }
                m.finish()?;
                Ok(path)
            });
            // Si se para antes de tiempo, que se sepa ya (estado y registro), no al pulsar Parar.
            let res = std::panic::catch_unwind(body).unwrap_or_else(|p| Err(anyhow::anyhow!("fallo inesperado: {}", crate::fault::panic_text(p.as_ref()))));
            if let Err(e) = &res {
                let msg = format!("{e:#}");
                log::error!("grabación: se ha parado ({msg}); {shown} se puede reproducir hasta el último fragmento completo");
                *fail.lock() = Some(msg);
            }
            res
        })?;
        Ok(Self { tx: Some(tx), thread: Some(thread), gate: parking_lot::Mutex::new(PauseGate::new(fps)), failure })
    }

    /// Por qué se paró la grabación antes de tiempo, si se paró (sigue «grabando» hasta pulsar Parar).
    pub fn failure(&self) -> Option<String> {
        self.failure.lock().clone()
    }

    pub fn push(&self, p: &MediaPacket) {
        if let Some(tx) = &self.tx
            && let Some(p) = self.gate.lock().filter(p)
        {
            let _ = tx.send(p);
        }
    }

    pub fn set_paused(&self, paused: bool) {
        self.gate.lock().set_paused(paused);
    }

    /// Cierra el archivo y devuelve su ruta.
    pub fn finish(mut self) -> Result<String> {
        drop(self.tx.take());
        let t = self.thread.take().unwrap();
        let p = t.join().map_err(|_| anyhow::anyhow!("el hilo de grabación falló"))??;
        Ok(p.display().to_string())
    }
}

/// Repetición instantánea: los últimos segundos ya codificados, en memoria, para guardar
/// un clip cuando pasa algo. Se recorta por GOPs enteros: el clip siempre empieza en un
/// keyframe y dura entre `secs` y `secs` + un GOP.
pub struct ReplayBuffer {
    secs: u32,
    packets: std::collections::VecDeque<MediaPacket>,
}

impl ReplayBuffer {
    pub fn new(secs: u32) -> Self {
        Self { secs: secs.clamp(5, 300), packets: Default::default() }
    }

    pub fn push(&mut self, p: &MediaPacket) {
        if p.is_header {
            return; // las cabeceras se ponen al guardar
        }
        self.packets.push_back(p.clone());
        let last = p.timestamp_ms;
        let cutoff = last.saturating_sub(self.secs * 1000);
        // Se tira el GOP más viejo mientras el siguiente keyframe ya cubra la ventana.
        loop {
            let next_key = self.packets.iter().enumerate().skip(1).find(|(_, q)| q.kind == PacketKind::Video && q.keyframe && !q.is_header).map(|(i, q)| (i, q.timestamp_ms));
            match next_key {
                Some((i, ts)) if ts <= cutoff => {
                    self.packets.drain(..i);
                }
                _ => break,
            }
        }
    }

    pub fn clear(&mut self) {
        self.packets.clear();
    }

    /// Duración aproximada guardada ahora mismo.
    pub fn span_ms(&self) -> u32 {
        match (self.packets.front(), self.packets.back()) {
            (Some(a), Some(b)) => b.timestamp_ms.saturating_sub(a.timestamp_ms),
            _ => 0,
        }
    }

    /// Escribe el clip (cabeceras + paquetes guardados) en un MP4.
    #[allow(clippy::too_many_arguments)]
    pub fn save(&self, path: &Path, headers: &[MediaPacket], width: u32, height: u32, fps: u32, sample_rate: u32, channels: u16) -> Result<()> {
        if self.span_ms() == 0 {
            anyhow::bail!("la repetición aún está vacía");
        }
        let file = std::fs::File::create(path).with_context(|| format!("no se pudo crear {}", path.display()))?;
        let mut m = Muxer::new(std::io::BufWriter::new(file), width, height, fps, sample_rate, channels);
        for p in headers.iter().chain(self.packets.iter()) {
            m.push(p)?;
        }
        m.finish()
    }
}

/// Una pista de audio del archivo: su nombre y lo acumulado para el próximo fragmento.
#[derive(Default)]
struct AudioTrack {
    name: String,
    frames: Vec<Vec<u8>>,
    /// Primera muestra (en muestras desde el principio del archivo) y las ya escritas.
    base: Option<u64>,
    written: u64,
}

struct VideoSample {
    dts_ms: u32,
    cts: i32,
    key: bool,
    data: Vec<u8>,
}

pub struct Muxer<W: Write + Seek> {
    out: W,
    width: u32,
    height: u32,
    fps: u32,
    sample_rate: u32,
    channels: u16,
    /// Configuración del códec (avcC, hvcC o av1C) y su FourCC en el MP4.
    avcc: Option<Vec<u8>>,
    fourcc: [u8; 4],
    asc: Option<Vec<u8>>,
    wrote_header: bool,
    /// Marca del primer keyframe: el archivo empieza en 0 a partir de ahí.
    t0: Option<u32>,
    video: Vec<VideoSample>,
    /// Pistas de audio: la 0 es la mezcla; las demás, una por entrada (si se graban aparte).
    audio: Vec<AudioTrack>,
    sequence: u32,
    /// Fin del último frame escrito (ms), para la duración total.
    end_ms: u32,
    /// Posiciones de los campos de duración en la cabecera, para rellenarlos al cerrar.
    duration_fields: Option<(u64, u64)>,
}

fn bx(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(body.len() + 8);
    v.extend_from_slice(&((body.len() + 8) as u32).to_be_bytes());
    v.extend_from_slice(kind);
    v.extend_from_slice(body);
    v
}

fn full(kind: &[u8; 4], version: u8, flags: u32, body: &[u8]) -> Vec<u8> {
    let mut b = vec![version, (flags >> 16) as u8, (flags >> 8) as u8, flags as u8];
    b.extend_from_slice(body);
    bx(kind, &b)
}

fn cat(parts: &[Vec<u8>]) -> Vec<u8> {
    parts.concat()
}

const MATRIX: [u32; 9] = [0x0001_0000, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000];

fn u32s(v: &[u32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_be_bytes()).collect()
}

impl<W: Write + Seek> Muxer<W> {
    pub fn new(out: W, width: u32, height: u32, fps: u32, sample_rate: u32, channels: u16) -> Self {
        Self::with_tracks(out, width, height, fps, sample_rate, channels, &[])
    }

    /// Con pistas de audio aparte (una por entrada), además de la mezcla.
    pub fn with_tracks(out: W, width: u32, height: u32, fps: u32, sample_rate: u32, channels: u16, extra: &[String]) -> Self {
        let mut audio = vec![AudioTrack { name: "Mezcla".into(), ..Default::default() }];
        audio.extend(extra.iter().map(|n| AudioTrack { name: n.clone(), ..Default::default() }));
        Self {
            out,
            width,
            height,
            fps: fps.max(1),
            sample_rate,
            channels,
            avcc: None,
            fourcc: *b"avc1",
            asc: None,
            wrote_header: false,
            t0: None,
            video: Vec::new(),
            audio,
            sequence: 0,
            end_ms: 0,
            duration_fields: None,
        }
    }

    pub fn push(&mut self, p: &MediaPacket) -> Result<()> {
        match (p.kind, p.is_header) {
            (PacketKind::Video, true) => {
                if p.data.len() > 5 && self.avcc.is_none() {
                    self.avcc = Some(p.data[5..].to_vec());
                    self.fourcc = crate::codec::fourcc_of(&p.data).unwrap_or(*b"avc1");
                }
            }
            (PacketKind::Audio, true) => {
                if p.data.len() > 2 && self.asc.is_none() {
                    self.asc = Some(p.data[2..].to_vec());
                }
            }
            (PacketKind::Video, false) if p.data.len() > 5 => {
                let key = p.keyframe;
                if self.t0.is_none() {
                    if !key || self.avcc.is_none() {
                        return Ok(()); // el archivo empieza en un keyframe
                    }
                    self.t0 = Some(p.timestamp_ms);
                }
                if key && !self.video.is_empty() {
                    self.flush_fragment(Some(p.timestamp_ms))?;
                }
                // H.264: tiempo de composición en los bytes 2–4. Enhanced RTMP: HEVC con
                // CodedFrames (1) lo lleva tras el FourCC; CodedFramesX y AV1, no.
                let (c, start) = match crate::codec::fourcc_of(&p.data) {
                    None => (&p.data[2..5], 5),
                    Some(f) if &f == b"hvc1" && p.data[0] & 0x0F == 1 && p.data.len() > 8 => (&p.data[5..8], 8),
                    Some(_) => (&[0u8, 0, 0][..], 5),
                };
                let cts = ((((c[0] as u32) << 16) | ((c[1] as u32) << 8) | c[2] as u32) << 8) as i32 >> 8;
                self.video.push(VideoSample { dts_ms: p.timestamp_ms.saturating_sub(self.t0.unwrap()), cts, key, data: p.data[start..].to_vec() });
            }
            (PacketKind::Audio | PacketKind::TrackAudio(_), false) if p.data.len() > 2 => {
                let index = match p.kind {
                    PacketKind::TrackAudio(i) => i as usize + 1,
                    _ => 0,
                };
                let Some(t0) = self.t0 else { return Ok(()) };
                let rate = self.sample_rate as u64;
                let Some(track) = self.audio.get_mut(index) else { return Ok(()) };
                if p.timestamp_ms < t0 {
                    return Ok(());
                }
                if track.base.is_none() {
                    track.base = Some((p.timestamp_ms - t0) as u64 * rate / 1000);
                }
                track.frames.push(p.data[2..].to_vec());
            }
            _ => {}
        }
        Ok(())
    }

    fn header(&self) -> Vec<u8> {
        let ftyp = bx(b"ftyp", &[b"isom".as_slice(), &0x200u32.to_be_bytes(), b"isom", b"iso6", &self.fourcc, b"mp41"].concat());
        let tracks = if self.asc.is_some() { self.audio.len() as u32 } else { 0 };
        let mvhd = full(
            b"mvhd",
            0,
            0,
            &cat(&[u32s(&[0, 0, VIDEO_TIMESCALE, 0, 0x0001_0000]), vec![0x01, 0x00, 0, 0], vec![0; 8], u32s(&MATRIX), vec![0; 24], u32s(&[AUDIO_TRACK + tracks])]),
        );
        let mut moov = vec![mvhd, self.video_trak()];
        for i in 0..tracks {
            moov.push(self.audio_trak(i));
        }
        let trex = |id: u32| full(b"trex", 0, 0, &u32s(&[id, 1, 0, 0, 0]));
        // mehd: duración total, que se rellena al cerrar (si no, los reproductores la estiman mal).
        let mut mvex = vec![full(b"mehd", 1, 0, &0u64.to_be_bytes()), trex(VIDEO_TRACK)];
        for i in 0..tracks {
            mvex.push(trex(AUDIO_TRACK + i));
        }
        moov.push(bx(b"mvex", &cat(&mvex)));
        cat(&[ftyp, bx(b"moov", &cat(&moov))])
    }

    /// `group`: grupo alternativo (las pistas de audio comparten el 1: un reproductor suena una).
    fn tkhd(id: u32, volume: u16, w: u32, h: u32, group: u16) -> Vec<u8> {
        let layer_group = cat(&[vec![0, 0], group.to_be_bytes().to_vec()]);
        full(b"tkhd", 0, 3, &cat(&[u32s(&[0, 0, id, 0, 0]), vec![0; 8], layer_group, volume.to_be_bytes().to_vec(), vec![0, 0], u32s(&MATRIX), u32s(&[w << 16, h << 16])]))
    }

    fn mdia(timescale: u32, handler: &[u8; 4], name: &str, header: Vec<u8>, stsd_entry: Vec<u8>) -> Vec<u8> {
        let mdhd = full(b"mdhd", 0, 0, &cat(&[u32s(&[0, 0, timescale, 0]), vec![0x55, 0xC4, 0, 0]]));
        let mut hdlr_body = cat(&[u32s(&[0]), handler.to_vec(), vec![0; 12], name.as_bytes().to_vec()]);
        hdlr_body.push(0);
        let hdlr = full(b"hdlr", 0, 0, &hdlr_body);
        let dinf = bx(b"dinf", &full(b"dref", 0, 0, &cat(&[u32s(&[1]), full(b"url ", 0, 1, &[])])));
        let stsd = full(b"stsd", 0, 0, &cat(&[u32s(&[1]), stsd_entry]));
        let empty = |k: &[u8; 4]| full(k, 0, 0, &u32s(&[0]));
        let stbl = bx(b"stbl", &cat(&[stsd, empty(b"stts"), empty(b"stsc"), full(b"stsz", 0, 0, &u32s(&[0, 0])), empty(b"stco")]));
        let minf = bx(b"minf", &cat(&[header, dinf, stbl]));
        bx(b"mdia", &cat(&[mdhd, hdlr, minf]))
    }

    fn video_trak(&self) -> Vec<u8> {
        let config_box = match &self.fourcc {
            b"hvc1" => b"hvcC",
            b"av01" => b"av1C",
            _ => b"avcC",
        };
        let avcc = bx(config_box, self.avcc.as_deref().unwrap_or_default());
        let mut avc1 = cat(&[vec![0; 6], vec![0, 1], vec![0; 16], (self.width as u16).to_be_bytes().to_vec(), (self.height as u16).to_be_bytes().to_vec()]);
        avc1.extend_from_slice(&u32s(&[0x0048_0000, 0x0048_0000, 0]));
        avc1.extend_from_slice(&[0, 1]);
        let mut name = [0u8; 32];
        // Nombre del compresor: un byte con la longitud y el texto (31 como mucho).
        let compressor = b"Streamingo";
        name[0] = compressor.len() as u8;
        name[1..=compressor.len()].copy_from_slice(compressor);
        avc1.extend_from_slice(&name);
        avc1.extend_from_slice(&[0x00, 0x18, 0xFF, 0xFF]);
        avc1.extend_from_slice(&avcc);
        let vmhd = full(b"vmhd", 0, 1, &[0; 8]);
        let mdia = Self::mdia(VIDEO_TIMESCALE, b"vide", "Streamingo video", vmhd, bx(&self.fourcc, &avc1));
        bx(b"trak", &cat(&[Self::tkhd(VIDEO_TRACK, 0, self.width, self.height, 0), mdia]))
    }

    fn audio_trak(&self, index: u32) -> Vec<u8> {
        let asc = self.asc.clone().unwrap_or_default();
        let dsi = cat(&[vec![0x05, asc.len() as u8], asc]);
        let mut dcd = vec![0x40, 0x15, 0, 0, 0];
        dcd.extend_from_slice(&u32s(&[320_000, 160_000]));
        dcd.extend_from_slice(&dsi);
        let dcd = cat(&[vec![0x04, dcd.len() as u8], dcd]);
        let es = cat(&[vec![0, 0, 0], dcd, vec![0x06, 0x01, 0x02]]);
        let esds = full(b"esds", 0, 0, &cat(&[vec![0x03, es.len() as u8], es]));
        let mut mp4a = cat(&[vec![0; 6], vec![0, 1], vec![0; 8]]);
        mp4a.extend_from_slice(&self.channels.to_be_bytes());
        mp4a.extend_from_slice(&[0, 16, 0, 0, 0, 0]);
        mp4a.extend_from_slice(&(self.sample_rate << 16).to_be_bytes());
        mp4a.extend_from_slice(&esds);
        let smhd = full(b"smhd", 0, 0, &[0; 4]);
        // El nombre de la pista (la mezcla o la entrada) es el que enseñan los editores de vídeo.
        let name = if index == 0 { "Streamingo audio".to_owned() } else { format!("Streamingo {}", self.audio[index as usize].name) };
        let mdia = Self::mdia(self.sample_rate, b"soun", &name, smhd, bx(b"mp4a", &mp4a));
        // Las pistas aparte, en el mismo grupo que la mezcla y desactivadas: un reproductor
        // normal suena solo la mezcla; el editor las ve todas.
        let volume = if index == 0 { 0x0100 } else { 0 };
        let mut trak = Self::tkhd(AUDIO_TRACK + index, volume, 0, 0, 1);
        if index > 0 {
            trak[11] = 2; // flags: en la película pero no activada
        }
        bx(b"trak", &cat(&[trak, mdia]))
    }

    /// Escribe un fragmento con lo acumulado. `next_dts` da la duración del último frame.
    fn flush_fragment(&mut self, next_dts: Option<u32>) -> Result<()> {
        if self.video.is_empty() {
            return Ok(());
        }
        if !self.wrote_header {
            let h = self.header();
            let start = self.out.stream_position()?;
            let at = |kind: &[u8; 4]| h.windows(4).position(|w| w == kind).map(|i| start + i as u64);
            // mvhd v0: tipo + versión/flags + creación + modificación + escala → duración (u32).
            // mehd v1: tipo + versión/flags → duración (u64).
            self.duration_fields = at(b"mvhd").zip(at(b"mehd")).map(|(m, e)| (m + 20, e + 8));
            self.out.write_all(&h)?;
            self.wrote_header = true;
        }
        self.sequence += 1;
        let video = std::mem::take(&mut self.video);
        let audio: Vec<Vec<Vec<u8>>> = self.audio.iter_mut().map(|t| std::mem::take(&mut t.frames)).collect();
        let bases: Vec<u64> = self.audio.iter().map(|t| t.base.unwrap_or(0) + t.written).collect();
        let has_audio = self.asc.is_some();
        let frame_ms = 1000 / self.fps;
        let durations: Vec<u32> = (0..video.len())
            .map(|i| {
                let next = video.get(i + 1).map(|s| s.dts_ms).or(next_dts.map(|t| t.saturating_sub(self.t0.unwrap_or(0))));
                next.map_or(frame_ms, |n| n.saturating_sub(video[i].dts_ms).max(1))
            })
            .collect();

        let video_bytes: usize = video.iter().map(|s| s.data.len()).sum();
        let audio_sizes: Vec<usize> = audio.iter().map(|frames| frames.iter().map(Vec::len).sum()).collect();
        let build = |data_offset_v: i32, data_offset_a: i32| -> Vec<u8> {
            let mfhd = full(b"mfhd", 0, 0, &u32s(&[self.sequence]));
            let mut trun_v = u32s(&[video.len() as u32, data_offset_v as u32]);
            for (s, d) in video.iter().zip(&durations) {
                let flags = if s.key { 0x0200_0000 } else { 0x0101_0000 };
                trun_v.extend_from_slice(&u32s(&[*d, s.data.len() as u32, flags, s.cts as u32]));
            }
            let traf_v = bx(
                b"traf",
                &cat(&[full(b"tfhd", 0, 0x02_0000, &u32s(&[VIDEO_TRACK])), full(b"tfdt", 1, 0, &(video[0].dts_ms as u64).to_be_bytes()), full(b"trun", 1, 0x0F01, &trun_v)]),
            );
            let mut parts = vec![mfhd, traf_v];
            // En el mdat: el vídeo y luego cada pista de audio, una detrás de otra.
            let mut offset = data_offset_a;
            for (i, frames) in audio.iter().enumerate() {
                if !has_audio || frames.is_empty() {
                    continue;
                }
                let mut trun_a = u32s(&[frames.len() as u32, offset as u32]);
                for a in frames {
                    trun_a.extend_from_slice(&u32s(&[1024, a.len() as u32]));
                }
                let id = AUDIO_TRACK + i as u32;
                parts.push(bx(b"traf", &cat(&[full(b"tfhd", 0, 0x02_0000, &u32s(&[id])), full(b"tfdt", 1, 0, &bases[i].to_be_bytes()), full(b"trun", 0, 0x0301, &trun_a)])));
                offset += audio_sizes[i] as i32;
            }
            bx(b"moof", &cat(&parts))
        };
        // Primero con desplazamientos falsos para saber el tamaño del moof; luego los reales.
        let moof_len = build(0, 0).len() as i32;
        let moof = build(moof_len + 8, moof_len + 8 + video_bytes as i32);
        let audio_bytes: usize = if has_audio { audio_sizes.iter().sum() } else { 0 };
        self.out.write_all(&moof)?;
        self.out.write_all(&((video_bytes + audio_bytes + 8) as u32).to_be_bytes())?;
        self.out.write_all(b"mdat")?;
        for s in &video {
            self.out.write_all(&s.data)?;
        }
        if has_audio {
            for frames in &audio {
                for a in frames {
                    self.out.write_all(a)?;
                }
            }
        }
        self.out.flush()?;
        for (t, frames) in self.audio.iter_mut().zip(&audio) {
            t.written += frames.len() as u64 * 1024;
        }
        if let (Some(last), Some(d)) = (video.last(), durations.last()) {
            self.end_ms = last.dts_ms + d;
        }
        Ok(())
    }

    pub fn finish(&mut self) -> Result<()> {
        self.flush_fragment(None)?;
        if let Some((mvhd, mehd)) = self.duration_fields {
            let end = self.out.stream_position()?;
            self.out.seek(SeekFrom::Start(mvhd))?;
            self.out.write_all(&self.end_ms.to_be_bytes())?;
            self.out.seek(SeekFrom::Start(mehd))?;
            self.out.write_all(&(self.end_ms as u64).to_be_bytes())?;
            self.out.seek(SeekFrom::Start(end))?;
        }
        self.out.flush()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes::Bytes;

    fn find(buf: &[u8], kind: &[u8; 4]) -> Vec<usize> {
        buf.windows(4).enumerate().filter(|(_, w)| w == kind).map(|(i, _)| i - 4).collect()
    }

    #[test]
    fn repeticion_guarda_los_ultimos_segundos() {
        let pkt = |kind, ts, key, data: Vec<u8>| MediaPacket { kind, timestamp_ms: ts, keyframe: key, is_header: false, data: Bytes::from(data) };
        let mut r = ReplayBuffer::new(5);
        // 20 s a 30 fps con keyframe cada 2 s, y audio.
        for i in 0..600u32 {
            let key = i % 60 == 0;
            r.push(&pkt(PacketKind::Video, i * 33, key, vec![if key { 0x17 } else { 0x27 }, 1, 0, 0, 0, 7]));
            r.push(&pkt(PacketKind::Audio, i * 33, false, vec![0xAF, 1, 1]));
        }
        // Empieza en keyframe y cubre al menos 5 s, como mucho 5 s + un GOP.
        let first = r.packets.front().unwrap();
        assert!(first.kind == PacketKind::Video && first.keyframe);
        assert!((5000..=7100).contains(&r.span_ms()), "{}", r.span_ms());
        let dir = std::env::temp_dir().join(format!("streamingo-replay-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("clip.mp4");
        let headers = [
            MediaPacket {
                kind: PacketKind::Video,
                timestamp_ms: 0,
                keyframe: true,
                is_header: true,
                data: Bytes::from(vec![0x17, 0, 0, 0, 0, 1, 0x64, 0, 0x28, 0xFF, 0xE1, 0, 0, 1, 0, 0]),
            },
            MediaPacket { kind: PacketKind::Audio, timestamp_ms: 0, keyframe: false, is_header: true, data: Bytes::from(vec![0xAF, 0, 0x11, 0x90]) },
        ];
        r.save(&path, &headers, 64, 32, 30, 48000, 2).unwrap();
        let out = std::fs::read(&path).unwrap();
        let mehd = find(&out, b"mehd")[0];
        let dur = u64::from_be_bytes(out[mehd + 12..mehd + 20].try_into().unwrap());
        assert!((5000..=7200).contains(&dur), "{dur}");
        let _ = std::fs::remove_dir_all(dir);
        assert!(ReplayBuffer::new(5).save(Path::new("x.mp4"), &headers, 1, 1, 1, 1, 1).is_err());
    }

    #[test]
    fn pistas_de_audio_aparte_con_su_nombre() {
        let mut out = std::io::Cursor::new(Vec::new());
        let mut m = Muxer::with_tracks(&mut out, 640, 360, 30, 48000, 2, &["Micro".into(), "Juego".into()]);
        let p = |kind, ts, key, header, data: Vec<u8>| MediaPacket { kind, timestamp_ms: ts, keyframe: key, is_header: header, data: Bytes::from(data) };
        m.push(&p(PacketKind::Video, 0, true, true, vec![0x17, 0, 0, 0, 0, 1, 2, 3])).unwrap();
        m.push(&p(PacketKind::Audio, 0, false, true, vec![0xAF, 0, 0x11, 0x90])).unwrap();
        for i in 0..60u32 {
            let key = i % 30 == 0;
            m.push(&p(PacketKind::Video, i * 33, key, false, vec![if key { 0x17 } else { 0x27 }, 1, 0, 0, 0, 9])).unwrap();
            m.push(&p(PacketKind::Audio, i * 33, false, false, vec![0xAF, 1, 1])).unwrap();
            m.push(&p(PacketKind::TrackAudio(0), i * 33, false, false, vec![0xAF, 1, 2, 2])).unwrap();
            m.push(&p(PacketKind::TrackAudio(1), i * 33, false, false, vec![0xAF, 1, 3, 3, 3])).unwrap();
            // Una pista que no existe se ignora.
            m.push(&p(PacketKind::TrackAudio(7), i * 33, false, false, vec![0xAF, 1, 4])).unwrap();
        }
        m.finish().unwrap();
        let buf = out.into_inner();
        assert_eq!(find(&buf, b"trak").len(), 4, "vídeo + mezcla + 2 pistas");
        assert_eq!(find(&buf, b"trex").len(), 4);
        let has = |t: &[u8]| buf.windows(t.len()).any(|w| w == t);
        assert!(has(b"Streamingo Micro") && has(b"Streamingo Juego"));
        // Cada fragmento lleva un traf por pista con datos: 2 fragmentos x (vídeo + 3 audio).
        assert_eq!(find(&buf, b"traf").len(), 8);
        // Y el mdat lleva las muestras de todas (1 + 2 + 3 bytes por bloque de audio).
        let (mut pos, mut mdat) = (0, 0);
        while pos + 8 <= buf.len() {
            let size = u32::from_be_bytes(buf[pos..pos + 4].try_into().unwrap()) as usize;
            if &buf[pos + 4..pos + 8] == b"mdat" {
                mdat += size - 8;
            }
            pos += size.max(8);
        }
        assert_eq!(mdat, 60 + 60 * (1 + 2 + 3));
    }

    #[test]
    fn estructura_de_fragmentos() {
        let mut cur = std::io::Cursor::new(Vec::new());
        {
            let mut m = Muxer::new(&mut cur, 64, 32, 30, 48000, 2);
            let pkt = |kind, ts, key, header, data: Vec<u8>| MediaPacket { kind, timestamp_ms: ts, keyframe: key, is_header: header, data: Bytes::from(data) };
            m.push(&pkt(PacketKind::Audio, 0, false, true, vec![0xAF, 0, 0x11, 0x90])).unwrap();
            m.push(&pkt(PacketKind::Audio, 0, false, false, vec![0xAF, 1, 9, 9])).unwrap(); // antes del keyframe: fuera
            m.push(&pkt(PacketKind::Video, 0, true, true, vec![0x17, 0, 0, 0, 0, 1, 0x64, 0, 0x28, 0xFF, 0xE1, 0, 0, 1, 0, 0])).unwrap();
            for i in 0..90u32 {
                let key = i % 30 == 0;
                m.push(&pkt(PacketKind::Video, 1000 + i * 33, key, false, vec![if key { 0x17 } else { 0x27 }, 1, 0, 0, 0, 0, 0, 0, 1, i as u8])).unwrap();
                if i % 2 == 0 {
                    m.push(&pkt(PacketKind::Audio, 1000 + i * 33, false, false, vec![0xAF, 1, 1, 2, 3])).unwrap();
                }
            }
            m.finish().unwrap();
        }
        let out = cur.into_inner();
        assert_eq!(&out[4..8], b"ftyp");
        // Duración total escrita al cerrar: 90 frames de 33 ms.
        let mehd = find(&out, b"mehd")[0];
        assert_eq!(u64::from_be_bytes(out[mehd + 12..mehd + 20].try_into().unwrap()), 89 * 33 + 33);
        let mvhd = find(&out, b"mvhd")[0];
        assert_eq!(u32::from_be_bytes(out[mvhd + 24..mvhd + 28].try_into().unwrap()), 89 * 33 + 33);
        assert_eq!(find(&out, b"moov").len(), 1);
        assert_eq!(find(&out, b"moof").len(), 3, "un fragmento por GOP");
        assert_eq!(find(&out, b"mdat").len(), 3);
        // Las cajas de primer nivel encadenan bien sus tamaños hasta el final.
        let mut p = 0;
        let mut top = Vec::new();
        while p + 8 <= out.len() {
            let size = u32::from_be_bytes(out[p..p + 4].try_into().unwrap()) as usize;
            top.push(String::from_utf8_lossy(&out[p + 4..p + 8]).into_owned());
            assert!(size >= 8);
            p += size;
        }
        assert_eq!(p, out.len());
        assert_eq!(top, ["ftyp", "moov", "moof", "mdat", "moof", "mdat", "moof", "mdat"]);
        // El primer tfdt de vídeo empieza en 0 (relativo al primer keyframe).
        let tfdt = find(&out, b"tfdt")[0];
        assert_eq!(&out[tfdt + 12..tfdt + 20], &0u64.to_be_bytes());
    }

    #[test]
    fn pausa_sin_huecos() {
        let pkt = |kind, ts, key| MediaPacket { kind, timestamp_ms: ts, keyframe: key, is_header: false, data: Bytes::from_static(b"x") };
        let mut g = PauseGate::new(50); // 20 ms por frame
        assert_eq!(g.filter(&pkt(PacketKind::Video, 0, true)).unwrap().timestamp_ms, 0);
        assert_eq!(g.filter(&pkt(PacketKind::Video, 20, false)).unwrap().timestamp_ms, 20);
        assert!(g.filter(&pkt(PacketKind::Audio, 21, false)).is_some());
        g.set_paused(true);
        assert!(g.filter(&pkt(PacketKind::Video, 40, true)).is_none());
        assert!(g.filter(&pkt(PacketKind::Audio, 41, false)).is_none());
        g.set_paused(false);
        // Tras reanudar: nada hasta un keyframe.
        assert!(g.filter(&pkt(PacketKind::Video, 5000, false)).is_none());
        assert!(g.filter(&pkt(PacketKind::Audio, 5001, false)).is_none());
        // El keyframe sale justo después del último frame (20 + 20).
        assert_eq!(g.filter(&pkt(PacketKind::Video, 5020, true)).unwrap().timestamp_ms, 40);
        assert_eq!(g.filter(&pkt(PacketKind::Audio, 5021, false)).unwrap().timestamp_ms, 41);
        assert_eq!(g.filter(&pkt(PacketKind::Video, 5040, false)).unwrap().timestamp_ms, 60);
        // Las cabeceras pasan siempre.
        g.set_paused(true);
        let mut h = pkt(PacketKind::Video, 0, false);
        h.is_header = true;
        assert!(g.filter(&h).is_some());
    }
}
