//! Multistream: un único flujo codificado se reparte a N destinos RTMP.
//!
//! Cada destino tiene su hilo y su cola acotada. Si un destino va lento, vacía su
//! cola y espera al siguiente keyframe (el resto no se entera). Si se cae, reconecta
//! tras 1, 2, 4 y 8 s y luego cada 10 s, y reenvía metadatos y cabeceras al volver.

use crate::flv::{MediaPacket, PacketKind};
use crate::rtmp::RtmpClient;
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, TrySendError, bounded};
use parking_lot::Mutex;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Unos 5 s de vídeo a 60 fps con su audio.
const QUEUE_CAPACITY: usize = 600;

#[derive(Clone, Debug)]
pub struct Destination {
    pub name: String,
    pub url: String,
    pub key: String,
    /// FourCC del vídeo si va por Enhanced RTMP (HEVC o AV1); `None` en H.264.
    pub video_fourcc: Option<[u8; 4]>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DestState {
    Connecting,
    Live,
    Reconnecting {
        attempt: u32,
        error: String,
    },
    /// Parado: a petición, o porque su hilo cayó (entonces `DestStatus::failure` dice por qué).
    Stopped,
}

/// Cabeceras vigentes: se mandan al conectar y en cada reconexión.
#[derive(Default, Clone)]
pub struct Headers {
    pub metadata: Option<MediaPacket>,
    pub video: Option<MediaPacket>,
    pub audio: Option<MediaPacket>,
    pub vod_audio: Option<MediaPacket>,
}

impl Headers {
    /// Las cabeceras para un destino; la de la pista del VOD, solo si la recibe.
    fn all(&self, vod: bool) -> impl Iterator<Item = &MediaPacket> {
        [&self.metadata, &self.video, &self.audio, if vod { &self.vod_audio } else { &None }].into_iter().flatten()
    }

    /// Dónde se guarda la cabecera de ese tipo (las pistas solo para grabar no tienen).
    fn slot(&mut self, kind: PacketKind) -> Option<&mut Option<MediaPacket>> {
        match kind {
            PacketKind::Script => Some(&mut self.metadata),
            PacketKind::Video => Some(&mut self.video),
            PacketKind::Audio => Some(&mut self.audio),
            PacketKind::VodAudio => Some(&mut self.vod_audio),
            PacketKind::TrackAudio(_) | PacketKind::RecordVideo => None,
        }
    }

    fn update(&mut self, p: &MediaPacket) {
        if let Some(slot) = self.slot(p.kind) {
            *slot = Some(p.clone());
        }
    }
}

/// Si un destino recibe la pista del VOD: solo Twitch la entiende (como en OBS).
pub fn wants_vod_track(url: &str) -> bool {
    url.to_lowercase().contains("twitch.tv")
}

pub struct DestStatus {
    pub name: String,
    pub state: Mutex<DestState>,
    pub bytes_sent: AtomicU64,
    pub dropped_frames: AtomicU64,
    pub reconnects: AtomicU64,
    /// Si el hilo del destino cayó por un fallo inesperado (panic), el porqué: ya no envía nada.
    pub failure: Mutex<Option<String>>,
}

struct Worker {
    tx: Sender<MediaPacket>,
    /// Recibe la pista del VOD (Twitch).
    vod: bool,
    congested: Arc<AtomicBool>,
    status: Arc<DestStatus>,
}

/// El reparto a los destinos (lo que comparte el hilo del retardo).
struct Fanout {
    headers: Arc<Mutex<Headers>>,
    workers: Vec<Worker>,
    /// Prueba de conexión: bytes a los que se rellena cada frame de vídeo (0 = sin relleno).
    pad_frame_bytes: AtomicU32,
}

/// Retardo de la emisión: los paquetes esperan aquí y salen pasado `delay`.
struct DelayLine {
    tx: Option<Sender<(Instant, MediaPacket)>>,
    thread: Option<JoinHandle<()>>,
    started: Instant,
    delay: Duration,
}

pub struct Broadcaster {
    fanout: Arc<Fanout>,
    threads: Vec<(String, JoinHandle<()>)>,
    stop: Arc<AtomicBool>,
    delay: Option<DelayLine>,
}

/// Espera entre reintentos: 1, 2, 4, 8 y luego 10 s.
pub fn backoff(attempt: u32) -> Duration {
    Duration::from_secs(match attempt {
        0 | 1 => 1,
        2 => 2,
        3 => 4,
        4 => 8,
        _ => 10,
    })
}

impl Broadcaster {
    pub fn start(dests: Vec<Destination>) -> Self {
        Self::start_with(dests, backoff, Duration::ZERO)
    }

    /// Con retardo: lo que llega sale a los destinos `delay` después (contra el «stream
    /// sniping»). Los destinos no se conectan hasta que sale lo primero, para que el servidor
    /// no vea una conexión callada durante minutos.
    pub fn start_delayed(dests: Vec<Destination>, delay: Duration) -> Self {
        Self::start_with(dests, backoff, delay)
    }

    fn start_with(dests: Vec<Destination>, backoff: fn(u32) -> Duration, delay: Duration) -> Self {
        let headers = Arc::new(Mutex::new(Headers::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let workers = dests
            .into_iter()
            .map(|d| {
                let (tx, rx) = bounded(QUEUE_CAPACITY);
                let congested = Arc::new(AtomicBool::new(false));
                let status = Arc::new(DestStatus {
                    name: d.name.clone(),
                    state: Mutex::new(DestState::Connecting),
                    bytes_sent: AtomicU64::new(0),
                    dropped_frames: AtomicU64::new(0),
                    reconnects: AtomicU64::new(0),
                    failure: Mutex::new(None),
                });
                let vod = wants_vod_track(&d.url);
                let lazy = !delay.is_zero();
                let ctx = WorkerCtx { dest: d, rx, congested: congested.clone(), status: status.clone(), headers: headers.clone(), stop: stop.clone(), backoff, vod, lazy };
                let name = format!("destino {}", ctx.dest.name);
                let thread = std::thread::Builder::new().name(crate::threads::safe_name(&name)).spawn(move || run_guarded(ctx)).expect("hilo de destino");
                (Worker { tx, vod, congested, status }, (name, thread))
            })
            .collect::<Vec<_>>();
        let (workers, threads): (Vec<_>, Vec<_>) = workers.into_iter().unzip();
        let fanout = Arc::new(Fanout { headers, workers, pad_frame_bytes: AtomicU32::new(0) });
        let delay = (!delay.is_zero()).then(|| {
            let (tx, rx) = crossbeam_channel::unbounded::<(Instant, MediaPacket)>();
            let (f, stop2) = (fanout.clone(), stop.clone());
            let thread = std::thread::Builder::new()
                .name("retardo de la emisión".into())
                .spawn(move || {
                    for (at, p) in rx {
                        let due = at + delay;
                        while Instant::now() < due {
                            if stop2.load(Ordering::Relaxed) {
                                return;
                            }
                            std::thread::sleep((due - Instant::now()).min(Duration::from_millis(100)));
                        }
                        f.dispatch(&p);
                    }
                })
                .expect("hilo del retardo");
            DelayLine { tx: Some(tx), thread: Some(thread), started: Instant::now(), delay }
        });
        if let Some(d) = &delay {
            log::info!("emisión con {} s de retardo", d.delay.as_secs());
        }
        Self { fanout, threads, stop, delay }
    }

    /// Con retardo: cuánto falta para que empiece a salir (None si ya sale o no hay retardo).
    pub fn delay_remaining(&self) -> Option<Duration> {
        let d = self.delay.as_ref()?;
        d.delay.checked_sub(d.started.elapsed()).filter(|r| !r.is_zero())
    }

    pub fn statuses(&self) -> Vec<Arc<DestStatus>> {
        self.fanout.workers.iter().map(|w| w.status.clone()).collect()
    }

    /// Paquetes esperando en la cola del destino en directo más atascado.
    /// (Los que están reconectando no cuentan: su cola se vacía sola.)
    pub fn worst_backlog(&self) -> usize {
        self.fanout.workers.iter().filter(|w| matches!(*w.status.state.lock(), DestState::Live)).map(|w| w.tx.len()).max().unwrap_or(0)
    }

    /// Frames de vídeo tirados en total por todos los destinos.
    pub fn total_dropped(&self) -> u64 {
        self.fanout.workers.iter().map(|w| w.status.dropped_frames.load(Ordering::Relaxed)).sum()
    }

    /// Rellena los frames de vídeo hasta `kbps` (prueba de conexión). 0 lo apaga.
    pub fn set_padding(&self, kbps: u32, fps: u32) {
        self.fanout.pad_frame_bytes.store(kbps * 125 / fps.max(1), Ordering::Relaxed);
    }

    /// Si hay relleno, lo ajusta al bitrate en uso (el adaptativo puede haberlo bajado).
    pub fn follow_padding(&self, kbps: u32, fps: u32) {
        if self.fanout.pad_frame_bytes.load(Ordering::Relaxed) > 0 {
            self.set_padding(kbps, fps);
        }
    }

    pub fn push(&self, p: &MediaPacket) {
        match self.delay.as_ref().and_then(|d| d.tx.as_ref()) {
            Some(tx) => {
                let _ = tx.send((Instant::now(), p.clone()));
            }
            None => self.fanout.dispatch(p),
        }
    }

    pub fn stop(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // Lo que aún esperaba en el retardo no sale (pararía la emisión minutos después).
        if let Some(mut d) = self.delay.take() {
            d.tx = None;
            if let Some(t) = d.thread.take() {
                crate::threads::join_timeout(t, Duration::from_secs(2), "retardo de la emisión");
            }
        }
        for (name, t) in self.threads.drain(..) {
            // Un servidor que no contesta no debe colgar el botón de parar.
            crate::threads::join_timeout(t, Duration::from_secs(5), &name);
        }
    }
}

impl Fanout {
    fn dispatch(&self, p: &MediaPacket) {
        // Las pistas de audio aparte y el vídeo de la grabación en otro códec son solo para ella.
        if matches!(p.kind, PacketKind::TrackAudio(_) | PacketKind::RecordVideo) {
            return;
        }
        let pad = self.pad_frame_bytes.load(Ordering::Relaxed) as usize;
        if pad > 0
            && p.kind == PacketKind::Video
            && !p.is_header
            && let Some(data) = crate::flv::pad_avc(&p.data, pad)
        {
            return self.dispatch(&MediaPacket { data, ..p.clone() });
        }
        if p.is_header {
            // NVENC repite SPS/PPS en cada keyframe: solo se reenvía si cambió.
            let mut h = self.headers.lock();
            if h.slot(p.kind).is_some_and(|c| c.as_ref().is_some_and(|c| c.data == p.data)) {
                return;
            }
            h.update(p);
        }
        for w in &self.workers {
            if p.kind == PacketKind::VodAudio && !w.vod {
                continue;
            }
            match w.tx.try_send(p.clone()) {
                Ok(()) => {}
                Err(TrySendError::Full(_)) => {
                    if !w.congested.swap(true, Ordering::Relaxed) {
                        log::warn!("{}: no da abasto; se descartan frames hasta el próximo keyframe", w.status.name);
                    }
                    if p.kind == PacketKind::Video {
                        w.status.dropped_frames.fetch_add(1, Ordering::Relaxed);
                    }
                }
                Err(TrySendError::Disconnected(_)) => {}
            }
        }
    }
}

/// Corre el destino y, si su hilo cae por un panic, lo deja en el estado y en el registro en
/// vez de pararse en silencio (el resto de destinos y la grabación siguen).
fn run_guarded(ctx: WorkerCtx) {
    let status = ctx.status.clone();
    guarded(&status, || ctx.run());
}

fn guarded(status: &DestStatus, f: impl FnOnce()) {
    if let Err(p) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        let msg = crate::fault::panic_text(p.as_ref());
        log::error!("{}: el envío se ha parado por un fallo inesperado ({msg}); el resto de destinos sigue", status.name);
        *status.failure.lock() = Some(msg);
        *status.state.lock() = DestState::Stopped;
    }
}

struct WorkerCtx {
    dest: Destination,
    rx: Receiver<MediaPacket>,
    congested: Arc<AtomicBool>,
    status: Arc<DestStatus>,
    headers: Arc<Mutex<Headers>>,
    stop: Arc<AtomicBool>,
    backoff: fn(u32) -> Duration,
    vod: bool,
    /// Con retardo: no conectar hasta que llegue lo primero.
    lazy: bool,
}

impl WorkerCtx {
    fn set_state(&self, s: DestState) {
        *self.status.state.lock() = s;
    }

    fn run(self) {
        if self.lazy {
            // Esperar a lo primero que sale del retardo (sin consumirlo).
            while self.rx.is_empty() {
                if self.stop.load(Ordering::Relaxed) {
                    self.set_state(DestState::Stopped);
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        let mut attempt = 0u32;
        while !self.stop.load(Ordering::Relaxed) {
            self.set_state(if attempt == 0 { DestState::Connecting } else { self.status.state.lock().clone() });
            let err = match RtmpClient::publish_with(&self.dest.url, &self.dest.key, self.dest.video_fourcc) {
                Ok(client) => {
                    if attempt > 0 {
                        self.status.reconnects.fetch_add(1, Ordering::Relaxed);
                        log::info!("{}: reconectado", self.dest.name);
                    }
                    attempt = 0;
                    self.set_state(DestState::Live);
                    match self.stream(client) {
                        Ok(()) => break, // parada pedida
                        Err(e) => e,
                    }
                }
                Err(e) => e,
            };
            attempt += 1;
            let msg = format!("{err:#}");
            log::warn!("{}: {msg} (reintento {attempt})", self.dest.name);
            self.set_state(DestState::Reconnecting { attempt, error: msg });
            // Mientras espera, lo que llega no sirve: se tira para no reconectar con retraso.
            let until = Instant::now() + (self.backoff)(attempt);
            while Instant::now() < until && !self.stop.load(Ordering::Relaxed) {
                while self.rx.try_recv().is_ok() {}
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        self.set_state(DestState::Stopped);
    }

    /// Envía hasta que falla la conexión (Err) o se pide parar (Ok).
    fn stream(&self, mut client: RtmpClient) -> anyhow::Result<()> {
        let headers = self.headers.lock().clone();
        for h in headers.all(self.vod) {
            client.send(h)?;
        }
        client.flush()?;
        // Tras conectar (o tras atascarse) el vídeo arranca en un keyframe; el audio, a la vez.
        let mut need_keyframe = true;
        let mut last_poll = Instant::now();
        let mut sent_before = client.bytes_sent;
        loop {
            if self.stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            if crate::fault::fire_once(&crate::fault::Target::Destination) {
                panic!("fallo simulado del destino (STREAMINGO_SIMULAR_FALLOS)");
            }
            if self.congested.swap(false, Ordering::Relaxed) {
                let mut dropped = 0;
                while let Ok(p) = self.rx.try_recv() {
                    dropped += (p.kind == PacketKind::Video && !p.is_header) as u64;
                }
                self.status.dropped_frames.fetch_add(dropped, Ordering::Relaxed);
                need_keyframe = true;
            }
            let p = match self.rx.recv_timeout(Duration::from_millis(200)) {
                Ok(p) => p,
                Err(RecvTimeoutError::Timeout) => {
                    client.poll()?;
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            };
            if need_keyframe && !p.is_header {
                if p.kind == PacketKind::Video && p.keyframe {
                    need_keyframe = false;
                } else {
                    if p.kind == PacketKind::Video {
                        self.status.dropped_frames.fetch_add(1, Ordering::Relaxed);
                    }
                    continue;
                }
            }
            client.send(&p)?;
            if self.rx.is_empty() {
                client.flush()?;
            }
            self.status.bytes_sent.fetch_add(client.bytes_sent - sent_before, Ordering::Relaxed);
            sent_before = client.bytes_sent;
            if last_poll.elapsed() > Duration::from_secs(1) {
                last_poll = Instant::now();
                client.poll()?;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn la_pista_del_vod_solo_a_twitch() {
        assert!(wants_vod_track("rtmp://live.twitch.tv/app"));
        assert!(wants_vod_track("rtmps://ingest.global-contribute.live-video.net:443/app?x=Twitch.TV"));
        assert!(!wants_vod_track("rtmps://fa723fc1b171.global-contribute.live-video.net/app"));
        assert!(!wants_vod_track("rtmp://a.rtmp.youtube.com/live2"));
        // Y su cabecera solo se reenvía a quien la recibe.
        let vod = MediaPacket { kind: PacketKind::VodAudio, timestamp_ms: 0, keyframe: false, is_header: true, data: Bytes::from_static(&[0x95]) };
        let mut h = Headers::default();
        h.update(&vod);
        assert_eq!(h.all(true).count(), 1);
        assert_eq!(h.all(false).count(), 0);
    }
    use crate::rtmp::tests::{FakeServer, ServerEvent};
    use bytes::Bytes;

    fn pkt(kind: PacketKind, ts: u32, keyframe: bool, header: bool) -> MediaPacket {
        MediaPacket { kind, timestamp_ms: ts, keyframe, is_header: header, data: Bytes::from(vec![ts as u8; 8]) }
    }

    #[test]
    fn un_panic_queda_en_el_estado() {
        let st = DestStatus {
            name: "prueba".into(),
            state: Mutex::new(DestState::Live),
            bytes_sent: AtomicU64::new(0),
            dropped_frames: AtomicU64::new(0),
            reconnects: AtomicU64::new(0),
            failure: Mutex::new(None),
        };
        guarded(&st, || {});
        assert_eq!(*st.state.lock(), DestState::Live);
        assert!(st.failure.lock().is_none());
        guarded(&st, || panic!("índice fuera de rango"));
        assert_eq!(*st.state.lock(), DestState::Stopped);
        assert_eq!(st.failure.lock().as_deref(), Some("índice fuera de rango"));
    }

    #[test]
    fn esperas_de_reconexion() {
        let s: Vec<_> = (1..=6).map(|a| backoff(a).as_secs()).collect();
        assert_eq!(s, [1, 2, 4, 8, 10, 10]);
    }

    /// El servidor corta la primera conexión; el destino debe volver solo, reenviar
    /// las cabeceras y retomar en un keyframe.
    #[test]
    fn con_retardo_no_conecta_ni_envia_hasta_que_toca() {
        let server = FakeServer::start(1, |_, _| false);
        let delay = Duration::from_millis(600);
        let b = Broadcaster::start_with(vec![Destination { name: "prueba".into(), url: server.url(), key: "k".into(), video_fourcc: None }], |_| Duration::from_millis(50), delay);
        let st = b.statuses()[0].clone();
        let t0 = Instant::now();
        b.push(&pkt(PacketKind::Script, 0, false, true));
        b.push(&pkt(PacketKind::Video, 0, true, true));
        for i in 0..10u32 {
            b.push(&pkt(PacketKind::Video, i * 50, i % 5 == 0, false));
        }
        assert!(b.delay_remaining().is_some());
        // Durante el retardo ni siquiera se conecta.
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(*st.state.lock(), DestState::Connecting);
        assert_eq!(st.bytes_sent.load(Ordering::Relaxed), 0);
        let deadline = Instant::now() + Duration::from_secs(10);
        while st.bytes_sent.load(Ordering::Relaxed) == 0 {
            assert!(Instant::now() < deadline, "no envió nada");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(t0.elapsed() >= delay, "salió antes del retardo: {:?}", t0.elapsed());
        assert!(b.delay_remaining().is_none());
        std::thread::sleep(Duration::from_millis(200));
        b.stop();
        let events = server.finish();
        let frames = events.iter().filter(|e| matches!(e, ServerEvent::Media { kind: 9, .. })).count();
        assert!(frames >= 10, "llegaron {frames} paquetes de vídeo");
    }

    #[test]
    fn reconecta_y_reenvia_cabeceras() {
        let server = FakeServer::start(2, |conn, msg_index| conn == 0 && msg_index == 2);
        let b = Broadcaster::start_with(
            vec![Destination { name: "prueba".into(), url: server.url(), key: "k".into(), video_fourcc: None }],
            |_| Duration::from_millis(50),
            Duration::ZERO,
        );
        let st = b.statuses()[0].clone();
        b.push(&pkt(PacketKind::Script, 0, false, true));
        b.push(&pkt(PacketKind::Video, 0, true, true));
        let mut ts = 0;
        let deadline = Instant::now() + Duration::from_secs(10);
        while st.reconnects.load(Ordering::Relaxed) == 0 || ts < 2000 {
            assert!(Instant::now() < deadline, "no reconectó: {:?}", st.state.lock());
            b.push(&pkt(PacketKind::Video, ts, ts % 500 == 0, false));
            ts += 50;
            std::thread::sleep(Duration::from_millis(5));
        }
        b.stop();
        let events = server.finish();
        // Segunda conexión: lo primero que llega son metadatos y cabecera, luego un keyframe.
        let second: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                ServerEvent::Media { conn: 1, kind, payload, .. } => Some((*kind, payload.clone())),
                _ => None,
            })
            .collect();
        assert!(second.len() >= 3, "{second:?}");
        assert_eq!(second[0].0, 18);
        assert_eq!(second[1].0, 9);
        let first_frame_ts = events
            .iter()
            .find_map(|e| match e {
                ServerEvent::Media { conn: 1, kind: 9, timestamp, .. } if *timestamp > 0 => Some(*timestamp),
                _ => None,
            })
            .unwrap();
        assert_eq!(first_frame_ts % 500, 0, "debe retomar en un keyframe");
    }
}
