//! Motor de directo: fuentes, escena activa, compositor, codificadores y salidas.
//!
//! Un hilo de vídeo compone la escena al ritmo del lienzo (y solo redibuja si alguna
//! fuente cambió). Mientras se emite o se graba, cada frame del lienzo pasa a NV12 y
//! va al codificador; el audio va por su propio hilo con el mismo reloj.

use crate::aac::AacEncoder;
use crate::abr::BitrateController;
use crate::audio::{self, AudioSource, CHANNELS, SAMPLE_RATE};
use crate::capture::{self, Target};
use crate::compositor::{Compositor, DrawItem};
use crate::config::{AudioKind, Config, SceneItem, SourceKind, VideoCodec};
use crate::convert::Converter;
use crate::encoder::{VideoConfig, VideoEncoder};
use crate::flv::{self, MediaPacket, PacketKind, StreamInfo};
use crate::gpu::Gpu;
use crate::output::{Broadcaster, DestState, DestStatus, Destination};
use crate::recorder::Recorder;
use crate::secrets::Secrets;
use crate::sources::{self, VideoSource};
use anyhow::{Context, Result, anyhow, bail};
use crossbeam_channel::{Receiver, Sender, unbounded};
use parking_lot::{Mutex, RwLock};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Direct3D11::{D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, ID3D11Texture2D, ID3D11Texture3D, ID3D11VideoProcessorOutputView};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_NV12;

const AAC_FRAME: usize = 1024;

/// Lo que pasa en el motor, para la interfaz y para obs-websocket.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    SceneChanged(String),
    StreamStarted,
    StreamStopped,
    RecordStarted(String),
    RecordStopped(String),
    RecordPaused(bool),
    /// Modo estudio: la escena en vista previa (la que se edita) cambió.
    PreviewSceneChanged(String),
    StudioMode(bool),
    ReplayStarted,
    ReplayStopped,
    ReplaySaved(String),
    /// Al parar la emisión: el informe de sesión (dónde se guardó y cuántos avisos tiene).
    ReportSaved {
        path: Option<String>,
        problems: usize,
    },
    SourceVisibility {
        scene: String,
        source: String,
        visible: bool,
    },
    InputMute {
        input: String,
        muted: bool,
    },
}

#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub fps: f64,
    pub render_ms: f64,
    pub frames_rendered: u64,
    pub frames_skipped_unchanged: u64,
    pub encoder_dropped: u64,
    /// Bitrate de vídeo en uso y el configurado (difieren si el adaptativo lo bajó).
    pub video_kbps: u32,
    pub video_target_kbps: u32,
    /// Lo más que ha tardado un frame entero (fuentes, dibujo y codificación) desde la última
    /// muestra del informe de sesión, que lo pone a cero cada segundo.
    pub frame_ms_peak: f64,
    /// Desfase entre vídeo y audio de lo que sale (vídeo menos audio, ms). Uno fijo es normal
    /// (el codificador de vídeo tarda unos frames); que cambie con el tiempo, no.
    pub av_offset_ms: Option<i64>,
}

/// Estado de una entrada de audio (ver `Engine::audio_input_status`).
#[derive(Clone, Debug)]
pub struct AudioInputStatus {
    pub name: String,
    /// Por qué no captura ahora mismo (None = captura bien).
    pub failure: Option<String>,
    /// Veces que se ha reabierto sola (dispositivo que vuelve, predeterminado que cambia).
    pub reopens: u32,
}

/// Codificador y reparto activos (mientras se emite o se graba).
struct Session {
    encoder: Option<VideoEncoder>,
    stop_audio: Arc<AtomicBool>,
    mixer: Option<JoinHandle<()>>,
    router: Option<JoinHandle<()>>,
    started: Instant,
    ring: Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>,
    converter: Converter,
    frame: u64,
    last_slot: i64,
    outputs: Arc<Outputs>,
    /// Copias del audio codificado para otras emisiones (la vertical): el mezclador es uno.
    audio_taps: Arc<Mutex<Vec<Sender<MediaPacket>>>>,
    /// Hacia el reparto: con él se conecta un codificador nuevo si se recupera la gráfica.
    /// Se suelta al cerrar la sesión (si no, el reparto no terminaría nunca).
    video_tx: Option<Sender<MediaPacket>>,
    /// Entradas que se graban cada una en su pista (fijas al empezar la sesión).
    track_names: Vec<String>,
    /// Códec del codificador principal (el de la emisión), fijo para toda la sesión.
    codec: VideoCodec,
    /// Codificador aparte para la grabación y la repetición, si van en otro códec o bitrate.
    record: Option<RecordVideo>,
}

impl Session {
    /// El codificador del que salen la grabación y la repetición.
    fn local_encoder(&self) -> Option<&VideoEncoder> {
        match &self.record {
            Some(r) => r.encoder.as_ref(),
            None => self.encoder.as_ref(),
        }
    }
}

/// El vídeo de la grabación en otro códec o bitrate que la emisión: el mismo lienzo, su propio
/// convertidor y codificador. Manda `RecordVideo` al mismo reparto que la sesión.
struct RecordVideo {
    encoder: Option<VideoEncoder>,
    ring: Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>,
    converter: Converter,
    frame: u64,
    codec: VideoCodec,
    kbps: u32,
    video_tx: Option<Sender<MediaPacket>>,
}

/// Pistas de audio aparte como mucho (además de la mezcla).
const MAX_AUDIO_TRACKS: usize = 5;

unsafe impl Send for Session {}

/// La emisión vertical: su propio codificador y reparto. El audio llega del mezclador de la
/// sesión principal (por `audio_taps`), así que va con ella y con su mismo reloj.
struct VerticalSession {
    encoder: Option<VideoEncoder>,
    router: Option<JoinHandle<()>>,
    ring: Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>,
    converter: Converter,
    frame: u64,
    last_slot: i64,
    outputs: Arc<Outputs>,
    video_tx: Option<Sender<MediaPacket>>,
}

unsafe impl Send for VerticalSession {}

/// Frames de vídeo en vuelo hacia el codificador (anillo de texturas NV12).
const MAIN_RING: usize = 12;
const VERTICAL_RING: usize = 8;

/// Convertidor a NV12, anillo de texturas y codificador de un lienzo: todo lo de la gráfica
/// que necesita una emisión (y lo que se rehace si se pierde). Lo codificado va a `video_tx`.
struct VideoPipeline {
    converter: Converter,
    ring: Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>,
    encoder: VideoEncoder,
}

/// `kind`: `Video` para la emisión (y la grabación si va en el mismo códec) o `RecordVideo`
/// para el codificador aparte de la grabación.
#[allow(clippy::too_many_arguments)]
fn video_pipeline(gpu: &Gpu, size: (u32, u32), fps: u32, kbps: u32, ring_len: usize, codec: VideoCodec, kind: PacketKind, video_tx: Sender<MediaPacket>) -> Result<VideoPipeline> {
    let converter = Converter::new(gpu, size, size, fps)?;
    let ring = (0..ring_len)
        .map(|_| -> Result<_> {
            let t = gpu.texture(size.0, size.1, DXGI_FORMAT_NV12, D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE)?;
            let view = converter.output_view(&t)?;
            Ok((t, view))
        })
        .collect::<Result<Vec<_>>>()?;
    let encoder = VideoEncoder::start(gpu, VideoConfig { width: size.0, height: size.1, fps, kbps, keyframe_secs: 2, codec }, move |frame| {
        let ts = (frame.pts_100ns / 10_000) as u32;
        let out = crate::codec::video_out(codec, &frame.data, frame.keyframe, frame.sequence_header.as_deref());
        if let Some(h) = out.header {
            let _ = video_tx.send(MediaPacket { kind, timestamp_ms: ts, keyframe: true, is_header: true, data: h });
        }
        if let Some(data) = out.frame {
            let _ = video_tx.send(MediaPacket { kind, timestamp_ms: ts, keyframe: out.keyframe, is_header: false, data });
        }
    })?;
    Ok(VideoPipeline { converter, ring, encoder })
}

/// Dónde van los paquetes: directo y/o grabación. Se pueden encender y apagar por separado.
#[derive(Default)]
struct Outputs {
    broadcaster: RwLock<Option<Broadcaster>>,
    recorder: Mutex<Option<Recorder>>,
    replay: Mutex<Option<crate::recorder::ReplayBuffer>>,
    headers: Mutex<Vec<MediaPacket>>,
    /// Marca de tiempo (ms) del último paquete de vídeo y de audio que pasó por el reparto
    /// (-1 = aún ninguno). Su diferencia es el desfase entre audio y vídeo que se manda.
    last_video_ms: AtomicI64,
    last_audio_ms: AtomicI64,
    /// Grabar (y guardar en la repetición) el audio del VOD en vez del completo: sin lo
    /// marcado «solo en directo».
    record_vod: AtomicBool,
    /// La grabación y la repetición toman el vídeo del codificador aparte (`RecordVideo`)
    /// y no el de la emisión.
    record_video_apart: AtomicBool,
}

impl Outputs {
    fn new() -> Self {
        Self { last_video_ms: AtomicI64::new(-1), last_audio_ms: AtomicI64::new(-1), ..Default::default() }
    }

    /// Cabeceras para la grabación y la repetición: con el vídeo del codificador que les toca.
    fn local_headers(&self) -> Vec<MediaPacket> {
        let apart = self.record_video_apart.load(Ordering::Relaxed);
        self.headers
            .lock()
            .iter()
            .filter_map(|h| match h.kind {
                PacketKind::Video if apart => None,
                PacketKind::RecordVideo if !apart => None,
                PacketKind::RecordVideo => Some(MediaPacket { kind: PacketKind::Video, ..h.clone() }),
                _ => Some(h.clone()),
            })
            .collect()
    }

    /// Olvida la cabecera del codificador aparte: la del siguiente puede ser otra (y el archivo
    /// se queda con la primera que le llega).
    fn forget_record_header(&self) {
        self.headers.lock().retain(|h| h.kind != PacketKind::RecordVideo);
    }

    /// Vídeo menos audio, en ms, con lo último que pasó por el reparto.
    fn av_offset_ms(&self) -> Option<i64> {
        let (v, a) = (self.last_video_ms.load(Ordering::Relaxed), self.last_audio_ms.load(Ordering::Relaxed));
        (v >= 0 && a >= 0).then_some(v - a)
    }
}

/// Tamaño de cada miniatura del multiview.
const MULTIVIEW_SIZE: (u32, u32) = (480, 270);

/// Un elemento de una escena: (escena, fuente, posición).
type ItemKey = (String, String, usize);

/// El vídeo de un stinger en marcha: de qué transición es (cuándo empezó), la fuente que lo
/// reproduce y su sonido, que entra en la mezcla mientras dura.
struct StingerPlay {
    started: Instant,
    /// None mientras se abre el archivo.
    media: Option<Arc<dyn VideoSource>>,
    /// No se pudo abrir: la transición sigue sin su vídeo.
    failed: bool,
    audio: Arc<audio::SourceBuffer>,
    /// Punto de corte (0–1 de la transición).
    cut: f32,
}

/// Una fuente de archivo que se está abriendo en su hilo, o que no se pudo abrir.
struct Opening {
    kind: SourceKind,
    id: u64,
    /// Cuándo falló (None: sigue abriéndose).
    failed: Option<Instant>,
}

/// Un archivo ya cargado, o que se está cargando en su hilo.
enum Loaded<T> {
    Loading,
    Ready(Option<T>),
}

type LoadedFiles<T> = Mutex<HashMap<String, Loaded<T>>>;

// SAFETY: las texturas de D3D11 se pueden usar y soltar desde cualquier hilo.
unsafe impl<T> Send for Loaded<T> {}

/// Un disco de red que no contesta puede tardar un minuto en dar error, así que los archivos se
/// abren en hilos aparte y el vídeo no los espera nunca. La interfaz sí, un momento: con un disco
/// normal, al volver ya está todo abierto.
const UI_WAIT: Duration = Duration::from_millis(300);
const START_WAIT: Duration = Duration::from_secs(2);
const OPEN_RETRY: Duration = Duration::from_millis(1900);

struct Inner {
    /// El dispositivo de la gráfica. Tras un TDR se cambia por uno nuevo (ver `recover_gpu`).
    gpu: RwLock<Gpu>,
    /// Sube cada vez que se cambia el dispositivo: quien guarde cosas de la gráfica (la vista
    /// previa de la interfaz) las rehace.
    gpu_generation: AtomicU64,
    config: RwLock<Config>,
    sources: RwLock<HashMap<String, Arc<dyn VideoSource>>>,
    audio: Mutex<Vec<(String, AudioSource)>>,
    /// Lo que lee el mezclador; se actualiza al cambiar las entradas, también en directo.
    mix_list: audio::MixList,
    /// Escucha por los cascos: solo existe mientras alguna entrada está marcada.
    /// Con la salida en la que suena (para reabrirla si se elige otra).
    monitor: Mutex<Option<(Option<String>, audio::Monitor)>>,
    /// Si la salida de escucha no es la predeterminada (se puede escuchar el escritorio).
    monitor_separate: AtomicBool,
    /// Para qué salida se miró `monitor_separate` (no se vuelve a preguntar si no cambia).
    monitor_checked: Mutex<Option<Option<String>>>,
    /// Cambios de la salida predeterminada ya atendidos (ver `audio::default_generation`).
    render_default_seen: AtomicU64,
    /// Si se perdió el dispositivo de la gráfica (TDR), el porqué: el vídeo se queda parado.
    gpu_lost: Mutex<Option<String>>,
    compositor: Mutex<Compositor>,
    /// Modo estudio: la escena en programa (la que sale). `config.current_scene` pasa a
    /// ser la de la vista previa, la que se edita. None = modo normal (las dos son la misma).
    studio: Mutex<Option<String>>,
    /// Lienzo de la vista previa en modo estudio.
    studio_comp: Mutex<Option<Compositor>>,
    /// Lienzo vertical (se dibuja solo si se emite en vertical o se edita una escena vertical).
    vertical_comp: Mutex<Option<Compositor>>,
    vertical_session: Mutex<Option<VerticalSession>>,
    /// La última escena horizontal en programa: sigue saliendo mientras se edita una vertical.
    last_horizontal: Mutex<String>,
    session: Mutex<Option<Session>>,
    subscribers: Mutex<Vec<Sender<Event>>>,
    stats: Mutex<Stats>,
    /// Sube con cada cambio de escena o de elementos: obliga a redibujar.
    revision: AtomicU64,
    stop: AtomicBool,
    stream_since: Mutex<Option<Instant>>,
    /// Informe de la emisión en curso (ver `report.rs`).
    report: Mutex<Option<crate::report::SessionReport>>,
    record_since: Mutex<Option<(Instant, String)>>,
    /// Pausa de la grabación: desde cuándo (si está en pausa) y lo que suman las anteriores.
    record_pause: Mutex<(Option<Instant>, Duration)>,
    /// Último error de cada fuente que no abre: solo se registra cuando cambia.
    source_errors: Mutex<HashMap<String, String>>,
    /// Con qué ajustes se abrió cada fuente: si cambian (otra URL, otra ventana), se reabre.
    opened_kinds: Mutex<HashMap<String, SourceKind>>,
    /// Fuentes de archivo que se están abriendo (o fallaron hace poco), por nombre.
    opening: Mutex<HashMap<String, Opening>>,
    next_opening: AtomicU64,
    /// Retardo de la imagen aplicado a cada fuente abierta (ver `sources::Delayed`).
    video_delays: Mutex<HashMap<String, u32>>,
    /// Fundido al mostrar u ocultar, por (escena, fuente, posición).
    item_fades: Mutex<HashMap<ItemKey, crate::transition::FadeState>>,
    /// El vídeo de la transición «stinger» mientras suena.
    stinger: Mutex<Option<StingerPlay>>,
    /// Multiview: con un proyector de multiview abierto, cada escena en miniatura.
    multiview: AtomicBool,
    multiview_comps: Mutex<Vec<(String, Compositor)>>,
    /// Búfer de audio de cada fuente multimedia (por nombre): lo llena la fuente y lo lee el
    /// mezclador como una entrada más. Existe aunque la fuente esté cerrada.
    media_audio: Mutex<HashMap<String, Arc<audio::SourceBuffer>>>,
    /// Imágenes de las máscaras, por ruta (sin textura si no se pudo cargar: no se reintenta).
    masks: LoadedFiles<ID3D11Texture2D>,
    /// Tablas de color (filtro LUT) ya cargadas, por ruta.
    luts: LoadedFiles<ID3D11Texture3D>,
    /// Reloj de los filtros que se mueven (desplazamiento).
    epoch: Instant,
    /// La repetición la encendió el directo (y la apagará al terminar).
    replay_auto: AtomicBool,
    transition: Mutex<TransitionState>,
}

/// Transición entre escenas: el último frame de la escena anterior, congelado, y la nueva
/// encima según el tipo (ver `transition.rs`).
#[derive(Default)]
struct TransitionState {
    scene: String,
    frozen: Option<ID3D11Texture2D>,
    next: Option<ID3D11Texture2D>,
    started: Option<Instant>,
}

unsafe impl Send for TransitionState {}

#[derive(Clone)]
pub struct Engine {
    inner: Arc<Inner>,
    thread: Arc<Mutex<Option<JoinHandle<()>>>>,
}

fn db_to_gain(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

/// Fuentes que leen de un archivo al abrirse (y pueden quedarse esperando al disco).
fn from_file(kind: &SourceKind) -> bool {
    matches!(kind, SourceKind::Image { .. } | SourceKind::Slideshow { .. } | SourceKind::Media { .. } | SourceKind::Text { file: Some(_), .. })
}

fn open_file_source(gpu: &Gpu, kind: &SourceKind, audio: Option<Arc<audio::SourceBuffer>>) -> Result<Arc<dyn VideoSource>> {
    let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED) };
    Ok(match kind {
        SourceKind::Image { path } => Arc::from(sources::image_source(gpu, path)?),
        SourceKind::Slideshow { files, interval_ms, looping, random, width, height } => {
            let params = sources::SlideshowParams { files, interval_ms: *interval_ms, looping: *looping, random: *random, width: *width, height: *height };
            Arc::new(sources::slideshow_source(gpu, params)?)
        }
        SourceKind::Media { path, looping } => Arc::new(sources::media_source(gpu, path, *looping, audio.unwrap_or_else(|| Arc::new(audio::SourceBuffer::new())))?),
        SourceKind::Text { text, file, style, width, height } => Arc::new(sources::text_source(gpu, text, file.as_deref(), style, *width, *height)?),
        _ => bail!("no es una fuente de archivo"),
    })
}

/// Suelta fuentes. Las que pueden estar esperando a un disco, en otro hilo.
fn close_sources(list: impl IntoIterator<Item = Arc<dyn VideoSource>>) {
    let slow: Vec<_> = list.into_iter().filter(|s| s.close_later()).collect();
    if !slow.is_empty() {
        std::thread::spawn(move || drop(slow));
    }
}

impl Engine {
    pub fn start(config: Config) -> Result<Self> {
        crate::fault::init();
        crate::encoder::startup()?;
        let gpu = Gpu::new()?;
        let compositor = Compositor::new(&gpu, config.video.width, config.video.height)?;
        let inner = Arc::new(Inner {
            gpu: RwLock::new(gpu),
            gpu_generation: AtomicU64::new(0),
            config: RwLock::new(config),
            sources: RwLock::new(HashMap::new()),
            audio: Mutex::new(Vec::new()),
            mix_list: Arc::new(Mutex::new(Vec::new())),
            monitor: Mutex::new(None),
            monitor_separate: AtomicBool::new(false),
            monitor_checked: Mutex::new(None),
            render_default_seen: AtomicU64::new(audio::default_generation(true) as u64),
            gpu_lost: Mutex::new(None),
            compositor: Mutex::new(compositor),
            studio: Mutex::new(None),
            studio_comp: Mutex::new(None),
            vertical_comp: Mutex::new(None),
            vertical_session: Mutex::new(None),
            last_horizontal: Mutex::new(String::new()),
            session: Mutex::new(None),
            subscribers: Mutex::new(Vec::new()),
            stats: Mutex::new(Stats::default()),
            revision: AtomicU64::new(1),
            stop: AtomicBool::new(false),
            stream_since: Mutex::new(None),
            report: Mutex::new(None),
            record_since: Mutex::new(None),
            record_pause: Mutex::new((None, Duration::ZERO)),
            source_errors: Mutex::new(HashMap::new()),
            opened_kinds: Mutex::new(HashMap::new()),
            opening: Mutex::new(HashMap::new()),
            next_opening: AtomicU64::new(0),
            video_delays: Mutex::new(HashMap::new()),
            item_fades: Mutex::new(HashMap::new()),
            stinger: Mutex::new(None),
            multiview: AtomicBool::new(false),
            multiview_comps: Mutex::new(Vec::new()),
            media_audio: Mutex::new(HashMap::new()),
            masks: Mutex::new(HashMap::new()),
            luts: Mutex::new(HashMap::new()),
            epoch: Instant::now(),
            replay_auto: AtomicBool::new(false),
            transition: Mutex::new(TransitionState::default()),
        });
        inner.open_audio();
        inner.update_monitor();
        inner.open_missing_sources(START_WAIT);
        let i2 = inner.clone();
        let thread = std::thread::Builder::new().name("vídeo".into()).spawn(move || i2.video_loop())?;
        let engine = Self { inner, thread: Arc::new(Mutex::new(Some(thread))) };
        let e2 = engine.clone();
        std::thread::Builder::new().name("escenas automáticas".into()).spawn(move || e2.auto_scene_loop())?;
        Ok(engine)
    }

    /// El dispositivo actual (cambia si se recupera la gráfica tras un TDR).
    pub fn gpu(&self) -> Gpu {
        self.inner.gpu()
    }

    /// Cuántas veces se ha cambiado el dispositivo de la gráfica.
    pub fn gpu_generation(&self) -> u64 {
        self.inner.gpu_generation.load(Ordering::Relaxed)
    }

    pub fn config(&self) -> Config {
        self.inner.config.read().clone()
    }

    /// Solo las alertas (la interfaz las mira en cada vuelta: no copia toda la configuración).
    pub fn alerts_config(&self) -> crate::alerts::AlertsConfig {
        self.inner.config.read().alerts.clone()
    }

    pub fn canvas(&self) -> ID3D11Texture2D {
        self.inner.compositor.lock().canvas.clone()
    }

    /// Tamaño del lienzo de la escena que se edita (el vertical si es una escena vertical).
    pub fn edit_canvas_size(&self) -> (u32, u32) {
        let cfg = self.inner.config.read();
        cfg.canvas_of(&cfg.current_scene)
    }

    /// Si se está editando una escena vertical.
    pub fn editing_vertical(&self) -> bool {
        let cfg = self.inner.config.read();
        cfg.is_vertical(&cfg.current_scene) && !cfg.is_group(&cfg.current_scene)
    }

    /// Multiview: dibujar (o dejar de dibujar) cada escena en miniatura.
    pub fn set_multiview(&self, on: bool) {
        if !self.inner.multiview.swap(on, Ordering::Relaxed) && on {
            self.inner.revision.fetch_add(1, Ordering::Relaxed);
        }
        if !on {
            self.inner.multiview_comps.lock().clear();
        }
    }

    /// Guarda cada miniatura del multiview como PNG en `dir` (pruebas). Devuelve cuántas.
    pub fn save_multiview(&self, dir: &str) -> Result<usize> {
        std::fs::create_dir_all(dir)?;
        let comps = self.inner.multiview_comps.lock();
        for (name, c) in comps.iter() {
            let px = c.read_pixels()?;
            sources::save_png(&std::path::Path::new(dir).join(format!("{name}.png")).display().to_string(), c.width, c.height, &px)?;
        }
        Ok(comps.len())
    }

    /// Las miniaturas del multiview: (escena, lienzo), en el orden de las escenas.
    pub fn multiview_scenes(&self) -> Vec<(String, ID3D11Texture2D)> {
        self.inner.multiview_comps.lock().iter().map(|(n, c)| (n.clone(), c.canvas.clone())).collect()
    }

    /// Si se está editando un grupo de fuentes (se ve aparte, sin que salga).
    pub fn editing_group(&self) -> bool {
        let cfg = self.inner.config.read();
        cfg.is_group(&cfg.current_scene)
    }

    pub fn canvas_size(&self) -> (u32, u32) {
        let c = self.inner.compositor.lock();
        (c.width, c.height)
    }

    pub fn stats(&self) -> Stats {
        self.inner.stats.lock().clone()
    }

    pub fn subscribe(&self) -> Receiver<Event> {
        let (tx, rx) = unbounded();
        self.inner.subscribers.lock().push(tx);
        rx
    }

    fn emit(&self, e: Event) {
        self.inner.emit(e);
    }

    /// Cambia la configuración entera (editor de escenas) y la guarda.
    pub fn update_config(&self, f: impl FnOnce(&mut Config)) -> Result<()> {
        self.update_config_with(f, true)
    }

    /// Igual, pero sin escribir a disco (arrastrar en la vista previa: se guarda al soltar).
    pub fn update_config_with(&self, f: impl FnOnce(&mut Config), save: bool) -> Result<()> {
        let mut cfg = self.inner.config.read().clone();
        f(&mut cfg);
        cfg.validate()?;
        let audio_changed = cfg.audio != self.inner.config.read().audio;
        *self.inner.config.write() = cfg.clone();
        self.inner.revision.fetch_add(1, Ordering::Relaxed);
        if save && std::env::var_os("STREAMINGO_NO_SAVE").is_none() {
            cfg.save()?;
        }
        if audio_changed {
            self.inner.apply_audio_settings();
        }
        self.inner.open_missing_sources(UI_WAIT);
        Ok(())
    }

    /// Guarda la configuración actual (tras un arrastre, por ejemplo).
    /// Códecs que la gráfica sabe codificar (H.264 siempre el primero). Se mira una vez.
    pub fn available_codecs(&self) -> Vec<VideoCodec> {
        static CODECS: std::sync::OnceLock<Vec<VideoCodec>> = std::sync::OnceLock::new();
        CODECS.get_or_init(|| crate::encoder::available(&self.gpu())).clone()
    }

    pub fn save_config(&self) -> Result<()> {
        if std::env::var_os("STREAMINGO_NO_SAVE").is_some() {
            return Ok(());
        }
        self.inner.config.read().save()
    }

    /// Tamaño del último frame de una fuente (None si aún no hay imagen).
    pub fn source_size(&self, name: &str) -> Option<(u32, u32)> {
        if self.inner.config.read().sources.iter().any(|s| s.name == name && matches!(s.kind, SourceKind::Scene { .. })) {
            return Some(self.canvas_size());
        }
        let src = self.inner.sources.read().get(name).cloned()?;
        src.frame().map(|(t, _)| crate::gpu::texture_size(&t))
    }

    /// Vuelve a abrir una fuente: una multimedia empieza desde el principio.
    pub fn restart_source(&self, name: &str) {
        self.inner.restart_source(name);
    }

    /// Por qué no se ve una fuente, si falla al abrir.
    pub fn source_error(&self, name: &str) -> Option<String> {
        self.inner.source_errors.lock().get(name).cloned()
    }

    /// La escena que se edita (en modo estudio, la de la vista previa).
    pub fn current_scene(&self) -> String {
        self.inner.config.read().current_scene.clone()
    }

    /// La escena que sale en el directo.
    pub fn program_scene(&self) -> String {
        self.inner.program(&self.inner.config.read())
    }

    /// Escenas automáticas: una vez por segundo mira qué programas hay abiertos (ver `autoscene.rs`).
    fn auto_scene_loop(&self) {
        let mut switcher = crate::autoscene::AutoSwitcher::default();
        let mut errors = RepeatedLog::new("escenas automáticas");
        while !self.inner.stop.load(Ordering::Relaxed) {
            let auto = self.inner.config.read().auto_scenes.clone();
            let wanted: Vec<String> = auto.rules.iter().map(|r| crate::autoscene::normalize(&r.exe)).collect();
            let running = if auto.enabled && !wanted.is_empty() { audio::running_programs(&wanted) } else { Vec::new() };
            if let Some(scene) = switcher.tick(&auto, &running) {
                match self.set_program_scene(&scene) {
                    Ok(()) => log::info!("escena automática: «{scene}»"),
                    Err(e) => {
                        errors.report(&format!("{e:#}"));
                    }
                }
            }
            for _ in 0..10 {
                if self.inner.stop.load(Ordering::Relaxed) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }

    /// Cambia la escena que se edita: en modo normal sale ya; en modo estudio queda en la
    /// vista previa hasta pasarla a directo.
    pub fn set_scene(&self, name: &str) -> Result<()> {
        if self.inner.config.read().scene(name).is_none() {
            bail!("no existe la escena «{name}»");
        }
        self.update_config(|c| {
            c.current_scene = name.to_owned();
            // Una escena vertical elegida pasa a ser la que sale en vertical; una horizontal con
            // versión vertical se lleva también esa. Un grupo solo se edita.
            if c.is_group(name) {
                // Un grupo solo se edita: no cambia lo que sale en vertical.
            } else if c.is_vertical(name) {
                c.vertical.scene = Some(name.to_owned());
            } else if let Some(v) = c.paired_vertical(name).map(str::to_owned) {
                c.vertical.scene = Some(v);
            }
        })?;
        if self.studio_mode() {
            self.emit(Event::PreviewSceneChanged(name.to_owned()));
        } else {
            self.emit(Event::SceneChanged(name.to_owned()));
        }
        Ok(())
    }

    /// Pone una escena en programa (con la transición), también en modo estudio.
    pub fn set_program_scene(&self, name: &str) -> Result<()> {
        if !self.studio_mode() {
            return self.set_scene(name);
        }
        if self.inner.config.read().scene(name).is_none() {
            bail!("no existe la escena «{name}»");
        }
        *self.inner.studio.lock() = Some(name.to_owned());
        let paired = self.inner.config.read().paired_vertical(name).map(str::to_owned);
        if let Some(v) = paired {
            self.update_config(|c| c.vertical.scene = Some(v))?;
        }
        self.inner.revision.fetch_add(1, Ordering::Relaxed);
        self.inner.open_missing_sources(UI_WAIT);
        self.emit(Event::SceneChanged(name.to_owned()));
        Ok(())
    }

    pub fn studio_mode(&self) -> bool {
        self.inner.studio.lock().is_some()
    }

    /// Modo estudio: lo que se edita no sale hasta pasarlo a directo. Al salir, la escena
    /// de programa pasa a ser la que se edita.
    pub fn set_studio_mode(&self, on: bool) -> Result<()> {
        if on == self.studio_mode() {
            return Ok(());
        }
        if on {
            *self.inner.studio.lock() = Some(self.current_scene());
        } else {
            let program = self.inner.studio.lock().take();
            *self.inner.studio_comp.lock() = None;
            if let Some(p) = program.filter(|p| *p != self.current_scene()) {
                self.update_config(|c| c.current_scene = p.clone())?;
                self.emit(Event::SceneChanged(p));
            }
        }
        self.inner.revision.fetch_add(1, Ordering::Relaxed);
        self.inner.open_missing_sources(UI_WAIT);
        log::info!("modo estudio {}", if on { "activado" } else { "desactivado" });
        self.emit(Event::StudioMode(on));
        Ok(())
    }

    /// Modo estudio: pasa la vista previa al directo, con la transición.
    pub fn studio_transition(&self) -> Result<()> {
        if !self.studio_mode() {
            bail!("el modo estudio no está activado");
        }
        self.set_program_scene(&self.current_scene())
    }

    /// Lienzo de la vista previa en modo estudio (None en modo normal o si aún no hay).
    pub fn preview_canvas(&self) -> Option<ID3D11Texture2D> {
        self.inner.studio_comp.lock().as_ref().map(|c| c.canvas.clone())
    }

    pub fn set_item_visible(&self, scene: &str, source: &str, visible: bool) -> Result<()> {
        let mut found = false;
        self.update_config(|c| {
            if let Some(s) = c.scene_mut(scene) {
                for i in s.items.iter_mut().filter(|i| i.source == source) {
                    i.visible = visible;
                    found = true;
                }
            }
        })?;
        if !found {
            bail!("«{source}» no está en «{scene}»");
        }
        self.emit(Event::SourceVisibility { scene: scene.into(), source: source.into(), visible });
        Ok(())
    }

    /// Nivel de pico reciente de cada entrada de audio (0–1).
    pub fn audio_levels(&self) -> Vec<(String, f32)> {
        self.inner.audio.lock().iter().map(|(n, s)| (n.clone(), f32::from_bits(s.buffer.peak.load(Ordering::Relaxed)))).collect()
    }

    /// Cómo está cada entrada de audio: si ahora mismo no captura (da silencio) y por qué
    /// (micro desconectado, programa cerrado…), y cuántas veces se ha reabierto sola. La
    /// interfaz puede marcar en el mezclador las que fallan.
    pub fn audio_input_status(&self) -> Vec<AudioInputStatus> {
        self.inner
            .audio
            .lock()
            .iter()
            .map(|(n, s)| AudioInputStatus { name: n.clone(), failure: s.buffer.failure.lock().clone(), reopens: s.buffer.reopens.load(Ordering::Relaxed) })
            .collect()
    }

    pub fn set_audio_muted(&self, input: &str, muted: bool) -> Result<()> {
        if !self.inner.config.read().audio.inputs.iter().any(|i| i.name == input) {
            bail!("no existe la entrada de audio «{input}»");
        }
        self.update_config(|c| {
            for i in c.audio.inputs.iter_mut().filter(|i| i.name == input) {
                i.muted = muted;
            }
        })?;
        self.emit(Event::InputMute { input: input.into(), muted });
        Ok(())
    }

    /// Si se puede escuchar el sonido del escritorio (la salida de escucha no es la predeterminada).
    pub fn desktop_monitor_ok(&self) -> bool {
        self.inner.monitor_separate.load(Ordering::Relaxed)
    }

    pub fn set_audio_volume_db(&self, input: &str, db: f32) -> Result<()> {
        self.set_audio_volume(input, db, true)
    }

    /// Igual, eligiendo si se guarda a disco (al arrastrar el deslizador solo se guarda al soltar).
    pub fn set_audio_volume(&self, input: &str, db: f32, save: bool) -> Result<()> {
        if !self.inner.config.read().audio.inputs.iter().any(|i| i.name == input) {
            bail!("no existe la entrada de audio «{input}»");
        }
        self.update_config_with(
            |c| {
                for i in c.audio.inputs.iter_mut().filter(|i| i.name == input) {
                    i.gain_db = db.clamp(-100.0, 26.0);
                }
            },
            save,
        )
    }

    pub fn set_audio_delay_ms(&self, input: &str, ms: u32) -> Result<()> {
        if !self.inner.config.read().audio.inputs.iter().any(|i| i.name == input) {
            bail!("no existe la entrada de audio «{input}»");
        }
        self.update_config(|c| {
            for i in c.audio.inputs.iter_mut().filter(|i| i.name == input) {
                i.delay_ms = ms.min(audio::MAX_DELAY_MS);
            }
        })
    }

    /// Desde cuándo se emite (None si no se emite).
    pub fn stream_since(&self) -> Option<Instant> {
        *self.inner.stream_since.lock()
    }

    pub fn record_since(&self) -> Option<(Instant, String)> {
        self.inner.record_since.lock().clone()
    }

    /// Lo grabado hasta ahora, sin contar las pausas.
    pub fn record_duration(&self) -> Option<Duration> {
        let since = self.inner.record_since.lock().as_ref()?.0;
        let (now_paused, before) = *self.inner.record_pause.lock();
        let paused = before + now_paused.map_or(Duration::ZERO, |p| p.elapsed());
        Some(since.elapsed().saturating_sub(paused))
    }

    pub fn is_recording_paused(&self) -> bool {
        self.inner.record_pause.lock().0.is_some()
    }

    /// Pausa o reanuda la grabación (el archivo sigue siendo uno, sin huecos).
    pub fn set_recording_paused(&self, paused: bool) -> Result<()> {
        let session = self.inner.session.lock();
        let rec = session.as_ref().map(|s| s.outputs.recorder.lock());
        let Some(Some(r)) = rec.as_deref() else { bail!("no se está grabando") };
        r.set_paused(paused);
        if !paused && let Some(e) = session.as_ref().and_then(|s| s.local_encoder()) {
            e.force_keyframe();
        }
        drop(rec);
        drop(session);
        if let Some(v) = self.inner.vertical_session.lock().as_ref()
            && let Some(r) = v.outputs.recorder.lock().as_ref()
        {
            r.set_paused(paused);
        }
        if !paused {
            self.inner.force_vertical_keyframe();
        }
        let mut p = self.inner.record_pause.lock();
        match (paused, p.0) {
            (true, None) => p.0 = Some(Instant::now()),
            (false, Some(since)) => *p = (None, p.1 + since.elapsed()),
            _ => return Ok(()),
        }
        drop(p);
        log::info!("grabación {}", if paused { "en pausa" } else { "reanudada" });
        self.emit(Event::RecordPaused(paused));
        Ok(())
    }

    pub fn is_streaming(&self) -> bool {
        self.inner.session.lock().as_ref().is_some_and(|s| s.outputs.broadcaster.read().is_some())
    }

    /// Si se perdió el dispositivo de la gráfica (reinicio del controlador, TDR), el porqué. El
    /// lienzo se queda parado (los espectadores ven la imagen congelada) pero el audio, la
    /// emisión y la grabación siguen; para recuperar la imagen hay que reiniciar Streamingo. La
    /// interfaz debería avisar con un cartel bien visible.
    pub fn gpu_lost(&self) -> Option<String> {
        self.inner.gpu_lost.lock().clone()
    }

    /// Si la grabación en curso se paró sola (disco lleno, fallo inesperado), el porqué. La
    /// interfaz debería avisar: el archivo vale hasta ese momento, pero ya no crece.
    pub fn recording_failure(&self) -> Option<String> {
        self.inner.session.lock().as_ref().and_then(|s| s.outputs.recorder.lock().as_ref().and_then(|r| r.failure()))
    }

    pub fn is_recording(&self) -> bool {
        self.inner.session.lock().as_ref().is_some_and(|s| s.outputs.recorder.lock().is_some())
    }

    pub fn stream_statuses(&self) -> Vec<Arc<DestStatus>> {
        let mut all = self.inner.session.lock().as_ref().and_then(|s| s.outputs.broadcaster.read().as_ref().map(|b| b.statuses())).unwrap_or_default();
        if let Some(v) = self.inner.vertical_session.lock().as_ref() {
            all.extend(v.outputs.broadcaster.read().as_ref().map(|b| b.statuses()).unwrap_or_default());
        }
        all
    }

    pub fn start_stream(&self) -> Result<()> {
        if self.is_streaming() {
            return Ok(());
        }
        let cfg = self.config();
        let secrets = Secrets::load()?;
        let (mut dests, mut vertical) = (Vec::new(), Vec::new());
        // Si ya se está grabando, la emisión va en el códec con el que empezó la sesión.
        let codec = self.inner.session.lock().as_ref().map_or(cfg.video.codec, |s| s.codec);
        for d in cfg.destinations.iter().filter(|d| d.enabled) {
            let key = secrets.stream_key(&d.name, &d.url)?;
            if !d.vertical && codec != VideoCodec::H264 && crate::config::h264_only(&d.url) {
                bail!(
                    "{} solo acepta H.264 y la emisión va en {}: cámbialo en Ajustes → Códec de la emisión (la grabación puede seguir en {})",
                    d.name,
                    codec.label(),
                    codec.label()
                );
            }
            let video_fourcc = if d.vertical { None } else { codec.fourcc() };
            let dest = Destination { name: d.name.clone(), url: d.url.clone(), key: key.to_owned(), video_fourcc };
            if d.vertical { vertical.push(dest) } else { dests.push(dest) }
        }
        if dests.is_empty() && vertical.is_empty() {
            bail!("no hay ningún destino activado");
        }
        if !vertical.is_empty() && cfg.vertical_program().is_none() {
            bail!("hay destinos verticales pero ninguna escena vertical (clic derecho en Escenas → Nueva escena vertical)");
        }
        self.start_with_destinations(dests)?;
        if !vertical.is_empty()
            && let Err(e) = self.inner.start_vertical(vertical)
        {
            log::error!("emisión vertical: {e:#}");
            self.stop_stream();
            return Err(e.context("emisión vertical"));
        }
        Ok(())
    }

    /// Emisión vertical a destinos concretos (pruebas y `streamingo run`).
    pub fn start_vertical_with(&self, dests: Vec<Destination>) -> Result<()> {
        if self.config().vertical_program().is_none() {
            bail!("no hay ninguna escena vertical");
        }
        self.inner.start_vertical(dests)
    }

    /// Si se está emitiendo también en vertical.
    pub fn is_streaming_vertical(&self) -> bool {
        self.inner.vertical_session.lock().as_ref().is_some_and(|v| v.outputs.broadcaster.read().is_some())
    }

    /// Si se está grabando también en vertical.
    pub fn is_recording_vertical(&self) -> bool {
        self.inner.vertical_session.lock().as_ref().is_some_and(|v| v.outputs.recorder.lock().is_some())
    }

    /// El lienzo vertical (None si no se está dibujando).
    pub fn vertical_canvas(&self) -> Option<(ID3D11Texture2D, (u32, u32))> {
        self.inner.vertical_comp.lock().as_ref().map(|c| (c.canvas.clone(), (c.width, c.height)))
    }

    /// Emite a destinos concretos (también para pruebas y para `streamingo run`).
    pub fn start_with_destinations(&self, dests: Vec<Destination>) -> Result<()> {
        let delay = Duration::from_secs(self.config().stream_delay_secs as u64);
        self.start_broadcast(dests, delay)
    }

    /// Lo que falta para que la emisión con retardo empiece a salir (None si ya sale o no hay).
    pub fn stream_delay_remaining(&self) -> Option<Duration> {
        self.inner.session.lock().as_ref().and_then(|s| s.outputs.broadcaster.read().as_ref().and_then(|b| b.delay_remaining()))
    }

    fn start_broadcast(&self, dests: Vec<Destination>, delay: Duration) -> Result<()> {
        let outputs = self.inner.ensure_session()?;
        let b = Broadcaster::start_delayed(dests, delay);
        for h in outputs.headers.lock().iter() {
            b.push(h);
        }
        *outputs.broadcaster.write() = Some(b);
        *self.inner.stream_since.lock() = Some(Instant::now());
        let st = self.stats();
        let reopens = self.device_reopens();
        *self.inner.report.lock() = Some(crate::report::SessionReport::start(chrono_like_now(), self.config().video.fps, &st, reopens));
        log::info!("emisión iniciada");
        self.emit(Event::StreamStarted);
        if self.config().recording.replay_with_stream && !self.is_replay_active() {
            match self.start_replay() {
                Ok(()) => self.inner.replay_auto.store(true, Ordering::Relaxed),
                Err(e) => log::warn!("repetición: {e:#}"),
            }
        }
        Ok(())
    }

    /// Prueba de conexión (ver `conntest`): emite como siempre, pero sin informe de sesión.
    pub fn start_test(&self, dest: Destination) -> Result<()> {
        if self.is_streaming() {
            bail!("ya se está emitiendo");
        }
        // Sin retardo: la prueba mide la conexión ahora.
        self.start_broadcast(vec![dest], Duration::ZERO)?;
        *self.inner.report.lock() = None;
        // Con la imagen quieta el codificador apenas manda nada: se rellena hasta el bitrate
        // configurado para medir de verdad si la conexión lo aguanta.
        let v = self.config().video;
        if let Some(s) = self.inner.session.lock().as_ref()
            && let Some(b) = s.outputs.broadcaster.read().as_ref()
        {
            b.set_padding(v.kbps, v.fps);
        }
        log::info!("prueba de conexión: emitiendo en modo bandwidthtest");
        Ok(())
    }

    /// Reaperturas de los micros y las salidas de audio (para el informe). Los programas y las
    /// fuentes web no cuentan: que «se abran» cuando arranca el juego o la página es lo normal.
    fn device_reopens(&self) -> Vec<(String, u32)> {
        let cfg = self.config();
        let is_device = |name: &str| cfg.audio.inputs.iter().any(|i| i.name == name && matches!(i.kind, crate::config::AudioKind::Mic { .. } | crate::config::AudioKind::Desktop));
        self.audio_input_status().into_iter().filter(|a| is_device(&a.name)).map(|a| (a.name, a.reopens)).collect()
    }

    pub fn stop_stream(&self) {
        self.inner.stop_vertical_stream();
        let b = self.inner.session.lock().as_ref().and_then(|s| s.outputs.broadcaster.write().take());
        if let Some(b) = b {
            *self.inner.stream_since.lock() = None;
            let dests: Vec<_> = b.statuses().iter().map(|s| dest_summary(s)).collect();
            b.stop();
            if let Some(r) = self.inner.report.lock().take() {
                let reopens = self.device_reopens();
                let (label, text) = r.finish(&dests, &reopens);
                let path = crate::report::save(&label, &text);
                match &path {
                    Some(p) => log::info!("informe de sesión en {p}:\n{text}"),
                    None => log::info!("informe de sesión:\n{text}"),
                }
                self.emit(Event::ReportSaved { path, problems: crate::report::problem_count(&text) });
            }
            log::info!("emisión detenida");
            self.emit(Event::StreamStopped);
        }
        // La repetición que se encendió con el directo se apaga con él.
        if self.inner.replay_auto.swap(false, Ordering::Relaxed) {
            self.stop_replay();
        }
        self.inner.end_session_if_idle();
    }

    pub fn start_recording(&self) -> Result<String> {
        if self.is_recording() {
            bail!("ya se está grabando");
        }
        let cfg = self.config();
        std::fs::create_dir_all(&cfg.recording.folder).ok();
        let name = chrono_like_now();
        let path = std::path::Path::new(&cfg.recording.folder).join(format!("Streamingo {name}.mp4"));
        let pressed = Instant::now();
        let outputs = self.inner.ensure_session()?;
        outputs.record_vod.store(cfg.recording.without_live_only, Ordering::Relaxed);
        self.inner.ensure_record_video(&cfg)?;
        let t = Instant::now();
        let tracks = self.inner.session.lock().as_ref().map(|s| s.track_names.clone()).unwrap_or_default();
        let rec = Recorder::create(&path, cfg.video.width, cfg.video.height, cfg.video.fps, SAMPLE_RATE, CHANNELS as u16, pressed, tracks.clone())?;
        if !tracks.is_empty() {
            log::info!("grabación con pistas aparte: {}", tracks.join(", "));
        }
        log::info!("tiempos: Recorder::create {} ms", t.elapsed().as_millis());
        for h in outputs.local_headers() {
            rec.push(&h);
        }
        *outputs.recorder.lock() = Some(rec);
        // Si ya se estaba emitiendo (o con la repetición), el siguiente keyframe del GOP podría
        // tardar hasta 2 s.
        if let Some(e) = self.inner.session.lock().as_ref().and_then(|s| s.local_encoder()) {
            e.force_keyframe();
        }
        // También en vertical, en otro archivo, si se pidió y hay escena vertical. Si falla,
        // la grabación horizontal sigue igual.
        if cfg.recording.vertical
            && cfg.vertical_program().is_some()
            && let Err(e) = self.start_vertical_recording(&cfg, &name, pressed)
        {
            log::error!("grabación vertical: {e:#}");
        }
        let p = path.display().to_string();
        *self.inner.record_since.lock() = Some((Instant::now(), p.clone()));
        *self.inner.record_pause.lock() = (None, Duration::ZERO);
        log::info!("grabando en {p} (start_recording {} ms)", pressed.elapsed().as_millis());
        self.emit(Event::RecordStarted(p.clone()));
        Ok(p)
    }

    fn start_vertical_recording(&self, cfg: &Config, name: &str, pressed: Instant) -> Result<()> {
        let outputs = self.inner.ensure_vertical()?;
        outputs.record_vod.store(cfg.recording.without_live_only, Ordering::Relaxed);
        let path = std::path::Path::new(&cfg.recording.folder).join(format!("Streamingo {name} (vertical).mp4"));
        let tracks = self.inner.session.lock().as_ref().map(|s| s.track_names.clone()).unwrap_or_default();
        let rec = Recorder::create(&path, cfg.vertical.width, cfg.vertical.height, cfg.video.fps, SAMPLE_RATE, CHANNELS as u16, pressed, tracks)?;
        for h in outputs.headers.lock().iter() {
            rec.push(h);
        }
        *outputs.recorder.lock() = Some(rec);
        self.inner.force_vertical_keyframe();
        log::info!("grabando también en vertical en {}", path.display());
        Ok(())
    }

    /// Para la grabación vertical, si la hay, y devuelve su archivo.
    fn stop_vertical_recording(&self) -> Option<String> {
        let rec = self.inner.vertical_session.lock().as_ref().and_then(|v| v.outputs.recorder.lock().take());
        let path = rec.map(|r| r.finish());
        self.inner.end_vertical_if_idle();
        match path {
            Some(Ok(p)) => {
                log::info!("grabación vertical guardada en {p}");
                Some(p)
            }
            Some(Err(e)) => {
                log::error!("grabación vertical: {e:#}");
                None
            }
            None => None,
        }
    }

    pub fn stop_recording(&self) -> Option<String> {
        let pressed = Instant::now();
        // La vertical antes: su audio sale del mezclador de la sesión principal.
        self.stop_vertical_recording();
        let rec = self.inner.session.lock().as_ref().and_then(|s| s.outputs.recorder.lock().take());
        if rec.is_some() {
            *self.inner.record_since.lock() = None;
            *self.inner.record_pause.lock() = (None, Duration::ZERO);
        }
        let t = Instant::now();
        let path = rec.map(|r| r.finish());
        log::info!("tiempos: Recorder::finish {} ms", t.elapsed().as_millis());
        if let Some(Ok(p)) = &path {
            self.emit(Event::RecordStopped(p.clone()));
        }
        self.inner.end_record_video_if_idle();
        self.inner.end_session_if_idle();
        log::info!("tiempos: stop_recording {} ms", pressed.elapsed().as_millis());
        path.and_then(|r| r.map_err(|e| log::error!("grabación: {e:#}")).ok())
    }

    pub fn is_replay_active(&self) -> bool {
        self.inner.session.lock().as_ref().is_some_and(|s| s.outputs.replay.lock().is_some())
    }

    /// Empieza a guardar en memoria los últimos segundos (repetición instantánea).
    pub fn start_replay(&self) -> Result<()> {
        if self.is_replay_active() {
            return Ok(());
        }
        let rec = self.config().recording;
        let secs = rec.replay_secs;
        let outputs = self.inner.ensure_session()?;
        outputs.record_vod.store(rec.without_live_only, Ordering::Relaxed);
        self.inner.ensure_record_video(&self.config())?;
        *outputs.replay.lock() = Some(crate::recorder::ReplayBuffer::new(secs));
        self.inner.replay_auto.store(false, Ordering::Relaxed);
        log::info!("repetición instantánea activa ({secs} s)");
        self.emit(Event::ReplayStarted);
        Ok(())
    }

    pub fn stop_replay(&self) {
        let had = self.inner.session.lock().as_ref().and_then(|s| s.outputs.replay.lock().take()).is_some();
        if had {
            self.emit(Event::ReplayStopped);
        }
        self.inner.end_record_video_if_idle();
        self.inner.end_session_if_idle();
    }

    /// Guarda lo que hay en la repetición como MP4 en la carpeta de grabaciones.
    pub fn save_replay(&self) -> Result<String> {
        let cfg = self.config();
        let guard = self.inner.session.lock();
        let outputs = guard.as_ref().map(|s| s.outputs.clone()).ok_or_else(|| anyhow!("la repetición no está activa"))?;
        drop(guard);
        let headers = outputs.local_headers();
        let replay = outputs.replay.lock();
        let r = replay.as_ref().ok_or_else(|| anyhow!("la repetición no está activa"))?;
        std::fs::create_dir_all(&cfg.recording.folder).ok();
        let path = std::path::Path::new(&cfg.recording.folder).join(format!("Streamingo repetición {}.mp4", chrono_like_now()));
        r.save(&path, &headers, cfg.video.width, cfg.video.height, cfg.video.fps, SAMPLE_RATE, CHANNELS as u16)?;
        drop(replay);
        let p = path.display().to_string();
        log::info!("repetición guardada en {p}");
        self.emit(Event::ReplaySaved(p.clone()));
        Ok(p)
    }

    /// Captura del lienzo en la carpeta de las grabaciones («Streamingo captura <fecha>.png»), y
    /// también del vertical si se está dibujando. Devuelve la ruta de la horizontal.
    pub fn save_screenshot(&self) -> Result<String> {
        let folder = self.config().recording.folder;
        std::fs::create_dir_all(&folder).ok();
        let name = chrono_like_now();
        let path = std::path::Path::new(&folder).join(format!("Streamingo captura {name}.png")).display().to_string();
        self.snapshot(&path)?;
        if self.inner.vertical_comp.lock().is_some() {
            let v = std::path::Path::new(&folder).join(format!("Streamingo captura {name} (vertical).png")).display().to_string();
            if let Err(e) = self.snapshot_vertical(&v) {
                log::warn!("captura vertical: {e:#}");
            }
        }
        log::info!("captura guardada en {path}");
        Ok(path)
    }

    /// PNG del lienzo actual.
    pub fn snapshot(&self, path: &str) -> Result<()> {
        // Guardar puede tardar: sin el lienzo cogido, que el vídeo lo necesita.
        let (w, h, px) = {
            let comp = self.inner.compositor.lock();
            (comp.width, comp.height, comp.read_pixels()?)
        };
        sources::save_png(path, w, h, &px)
    }

    /// Guarda el lienzo vertical como PNG (si se está dibujando).
    pub fn snapshot_vertical(&self, path: &str) -> Result<()> {
        let (w, h, px) = {
            let vc = self.inner.vertical_comp.lock();
            let comp = vc.as_ref().context("el lienzo vertical no se está dibujando")?;
            (comp.width, comp.height, comp.read_pixels()?)
        };
        sources::save_png(path, w, h, &px)
    }

    pub fn shutdown(&self) {
        self.stop_stream();
        self.stop_recording();
        self.inner.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.lock().take() {
            crate::threads::join_timeout(t, Duration::from_secs(5), "vídeo");
        }
        self.inner.audio.lock().clear();
        // En otro hilo y con un límite: una fuente puede estar esperando a un disco que no contesta.
        let sources = std::mem::take(&mut *self.inner.sources.write());
        crate::threads::join_timeout(std::thread::spawn(move || drop(sources)), Duration::from_secs(5), "las fuentes");
    }
}

/// Cómo acabó un destino, para el informe de sesión. Cada cerrojo se toma una sola vez y se
/// suelta en el acto: tomar `failure` dos veces en la misma expresión dejaba la primera guarda
/// viva como temporal y la segunda se bloqueaba para siempre (los Mutex de parking_lot no son
/// reentrantes), y `streamingo run` se colgaba al parar.
fn dest_summary(s: &DestStatus) -> crate::report::DestSummary {
    let failure = s.failure.lock().clone();
    let state = s.state.lock().clone();
    let state = match (&failure, state) {
        (Some(e), _) => format!("caído por un fallo inesperado ({e})"),
        (None, DestState::Connecting) => "conectando".into(),
        (None, DestState::Live) => "en directo".into(),
        (None, DestState::Reconnecting { error, .. }) => format!("reconectando ({error})"),
        (None, DestState::Stopped) => "parado".into(),
    };
    crate::report::DestSummary {
        name: s.name.clone(),
        state,
        bytes_sent: s.bytes_sent.load(Ordering::Relaxed),
        dropped_frames: s.dropped_frames.load(Ordering::Relaxed),
        reconnects: s.reconnects.load(Ordering::Relaxed),
        failure,
    }
}

/// Un error que se repite en cada frame se registra la primera vez y luego como mucho cada
/// 10 s con cuántas veces se repitió (antes eran 60 líneas por segundo).
struct RepeatedLog {
    what: &'static str,
    last: Option<(String, Instant)>,
    repeats: u64,
}

impl RepeatedLog {
    fn new(what: &'static str) -> Self {
        Self { what, last: None, repeats: 0 }
    }

    /// Devuelve si se ha escrito en el registro (para los tests).
    fn report(&mut self, msg: &str) -> bool {
        self.report_at(msg, Instant::now())
    }

    fn report_at(&mut self, msg: &str, now: Instant) -> bool {
        match &self.last {
            Some((m, t)) if m == msg && now.saturating_duration_since(*t) < Duration::from_secs(10) => {
                self.repeats += 1;
                false
            }
            _ => {
                if self.repeats > 0 {
                    log::error!("{}: {msg} (el error anterior se repitió {} veces más)", self.what, self.repeats);
                } else {
                    log::error!("{}: {msg}", self.what);
                }
                self.last = Some((msg.to_owned(), now));
                self.repeats = 0;
                true
            }
        }
    }
}

/// Fecha y hora local para nombres de archivo (2026-12-10 17-30-05).
/// Fecha local como 2026-12-12.
pub fn today() -> String {
    chrono_like_now()[..10].to_owned()
}

fn chrono_like_now() -> String {
    use windows::Win32::System::SystemInformation::GetLocalTime;
    let t = unsafe { GetLocalTime() };
    format!("{:04}-{:02}-{:02} {:02}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

impl Inner {
    fn gpu(&self) -> Gpu {
        self.gpu.read().clone()
    }

    /// Tras perder la gráfica (TDR): crea un dispositivo nuevo y con él rehace lienzos,
    /// codificadores (que siguen mandando al mismo reparto, con el mismo reloj) y fuentes.
    /// El audio, los destinos y la grabación no se tocan. Si no se puede, se reintenta luego.
    fn recover_gpu(self: &Arc<Self>) -> Result<()> {
        let gpu = Gpu::new()?;
        if let Some(r) = gpu.removed_reason() {
            bail!("la gráfica nueva tampoco responde: {r}");
        }
        let cfg = self.config.read().clone();
        let (w, h) = {
            let c = self.compositor.lock();
            (c.width, c.height)
        };
        let compositor = Compositor::new(&gpu, w, h)?;
        // Lo nuevo se crea entero antes de cambiar nada: si algo falla, se reintenta luego.
        let kbps = self.stats.lock().video_kbps;
        let kbps = if kbps > 0 { kbps } else { cfg.video.kbps };
        let (main_tx, main_codec, record) = match self.session.lock().as_ref() {
            Some(s) => (s.video_tx.clone(), s.codec, s.record.as_ref().and_then(|r| Some((r.video_tx.clone()?, r.codec, r.kbps)))),
            None => (None, VideoCodec::H264, None),
        };
        let main = main_tx.map(|tx| video_pipeline(&gpu, (w, h), cfg.video.fps, kbps, MAIN_RING, main_codec, PacketKind::Video, tx)).transpose()?;
        let record = record.map(|(tx, codec, kbps)| video_pipeline(&gpu, (w, h), cfg.video.fps, kbps, MAIN_RING, codec, PacketKind::RecordVideo, tx)).transpose()?;
        let vertical_tx = self.vertical_session.lock().as_ref().and_then(|v| v.video_tx.clone());
        let vertical = vertical_tx
            .map(|tx| video_pipeline(&gpu, (cfg.vertical.width, cfg.vertical.height), cfg.video.fps, cfg.vertical.kbps, VERTICAL_RING, VideoCodec::H264, PacketKind::Video, tx))
            .transpose()?;

        // A partir de aquí no falla nada: se cambia todo. Los codificadores viejos se paran
        // fuera de los cerrojos (con la gráfica perdida pueden tardar).
        let mut old_encoders = Vec::new();
        if let Some(p) = main
            && let Some(s) = self.session.lock().as_mut()
        {
            old_encoders.extend(s.encoder.replace(p.encoder));
            s.converter = p.converter;
            s.ring = p.ring;
        }
        if let Some(p) = record
            && let Some(r) = self.session.lock().as_mut().and_then(|s| s.record.as_mut())
        {
            old_encoders.extend(r.encoder.replace(p.encoder));
            r.converter = p.converter;
            r.ring = p.ring;
        }
        if let Some(p) = vertical
            && let Some(v) = self.vertical_session.lock().as_mut()
        {
            old_encoders.extend(v.encoder.replace(p.encoder));
            v.converter = p.converter;
            v.ring = p.ring;
        }
        *self.compositor.lock() = compositor;
        *self.studio_comp.lock() = None;
        *self.vertical_comp.lock() = None;
        *self.transition.lock() = TransitionState::default();
        *self.gpu.write() = gpu;
        self.gpu_generation.fetch_add(1, Ordering::SeqCst);
        // Después de subir la generación: lo que se estuviera abriendo con la gráfica vieja, o ya
        // está aquí y se va ahora, o al terminar ve que es de otra y se tira.
        self.masks.lock().clear();
        self.luts.lock().clear();
        self.opening.lock().clear();
        let old_sources = std::mem::take(&mut *self.sources.write());
        self.opened_kinds.lock().clear();
        self.source_errors.lock().clear();
        self.revision.fetch_add(1, Ordering::Relaxed);
        close_sources(old_sources.into_values());
        for e in old_encoders {
            e.stop();
        }
        self.open_missing_sources(Duration::ZERO);
        *self.gpu_lost.lock() = None;
        log::warn!("gráfica recuperada: dispositivo, lienzos, codificadores y fuentes nuevos; la emisión y la grabación siguen");
        Ok(())
    }

    fn emit(&self, e: Event) {
        self.subscribers.lock().retain(|s| s.send(e.clone()).is_ok());
    }

    fn open_audio(&self) {
        self.refresh_monitor_separate();
        let cfg = self.config.read().audio.clone();
        let mut list = self.audio.lock();
        // Las entradas que no cambian siguen abiertas (el micro no se corta al añadir otra).
        let mut old: Vec<(String, AudioSource)> = std::mem::take(&mut *list);
        for input in &cfg.inputs {
            if let Some(pos) = old.iter().position(|(n, s)| *n == input.name && s.label == input_label(&input.kind)) {
                let (n, src) = old.remove(pos);
                apply_input(&src.buffer, input, self.monitor_separate.load(Ordering::Relaxed));
                list.push((n, src));
                continue;
            }
            let kind = match &input.kind {
                AudioKind::Media { source } => {
                    let src = AudioSource::external(input_label(&input.kind), self.media_buffer(source));
                    apply_input(&src.buffer, input, self.monitor_separate.load(Ordering::Relaxed));
                    list.push((input.name.clone(), src));
                    continue;
                }
                AudioKind::Mic { device } => audio::Input::Mic(device.clone()),
                AudioKind::Desktop => audio::Input::Desktop,
                AudioKind::App { exe } => audio::Input::App(exe.clone()),
                AudioKind::Web => audio::Input::Process(std::process::id()),
            };
            let src = AudioSource::start(kind);
            apply_input(&src.buffer, input, self.monitor_separate.load(Ordering::Relaxed));
            list.push((input.name.clone(), src));
        }
        *self.mix_list.lock() = list.iter().map(|(_, s)| s.buffer.clone()).collect();
        drop(list);
        // Las que sobran se cierran fuera del cerrojo (esperan a su hilo).
        drop(old);
    }

    /// Volumen y silencio se aplican en caliente; si cambian las entradas, se reabren.
    fn apply_audio_settings(&self) {
        self.refresh_monitor_separate();
        let cfg = self.config.read().audio.clone();
        let same_inputs = {
            let list = self.audio.lock();
            list.len() == cfg.inputs.len() && list.iter().zip(&cfg.inputs).all(|((n, s), i)| *n == i.name && s.label == input_label(&i.kind))
        };
        if same_inputs {
            for ((_, s), i) in self.audio.lock().iter().zip(&cfg.inputs) {
                apply_input(&s.buffer, i, self.monitor_separate.load(Ordering::Relaxed));
            }
        } else {
            self.open_audio();
        }
        self.update_monitor();
    }

    /// Enciende la escucha por cascos si alguna entrada la pide, y la apaga si ninguna.
    fn update_monitor(&self) {
        let audio = self.config.read().audio.clone();
        let separate = self.monitor_separate.load(Ordering::Relaxed);
        let wanted = audio.inputs.iter().any(|i| i.monitor && (i.kind != AudioKind::Desktop || separate));
        let mut m = self.monitor.lock();
        let same = m.as_ref().is_some_and(|(d, _)| *d == audio.monitor_device);
        if wanted && !same {
            // Otra salida (o ninguna abierta): la de antes se cierra fuera del cerrojo.
            let old = m.replace((audio.monitor_device.clone(), audio::Monitor::start(self.mix_list.clone(), audio.monitor_device.clone())));
            drop(m);
            drop(old);
        } else if !wanted {
            let old = m.take();
            drop(m);
            drop(old);
        }
    }

    /// Mira si se ha perdido el dispositivo de la gráfica y, si es así, lo deja dicho una vez.
    fn check_gpu(&self) {
        let Some(reason) = self.gpu().removed_reason() else { return };
        let mut lost = self.gpu_lost.lock();
        if lost.is_none() {
            log::error!(
                "GRÁFICA PERDIDA: {reason}. La imagen se queda congelada mientras se recupera; el audio, la emisión y la \
                 grabación siguen. Se intenta crear un dispositivo nuevo cada 2 s."
            );
            *lost = Some(reason);
        }
    }

    /// Si cambió la salida predeterminada (cascos ↔ altavoces), la captura del escritorio y la
    /// escucha ya se reabren solas en la nueva; aquí se vuelve a mirar si la salida de escucha
    /// sigue siendo distinta de la predeterminada (si pasa a ser la misma, escuchar el
    /// escritorio se oiría a sí mismo).
    fn follow_default_output(&self) {
        let now = audio::default_generation(true) as u64;
        if self.render_default_seen.swap(now, Ordering::Relaxed) == now {
            return;
        }
        *self.monitor_checked.lock() = None;
        self.apply_audio_settings();
        log::info!("audio: ha cambiado la salida predeterminada; la escucha {} es aparte", if self.monitor_separate.load(Ordering::Relaxed) { "sí" } else { "no" });
    }

    /// Mira si la salida de escucha es distinta de la predeterminada (cuesta preguntar a
    /// Windows: solo al cambiar el audio).
    fn refresh_monitor_separate(&self) {
        let device = self.config.read().audio.monitor_device.clone();
        let mut checked = self.monitor_checked.lock();
        if checked.as_ref() == Some(&device) {
            return;
        }
        self.monitor_separate.store(audio::monitor_is_separate(device.as_deref()), Ordering::Relaxed);
        *checked = Some(device);
    }

    /// La imagen de una máscara. None si aún se está cargando.
    fn mask_texture(self: &Arc<Self>, path: &str, done: Option<&Sender<()>>) -> Option<Option<ID3D11Texture2D>> {
        self.load_once(
            |i| &i.masks,
            "máscara",
            path,
            done,
            |gpu, path| {
                let (w, h, px) = sources::load_image(path)?;
                crate::compositor::texture_from_pixels(gpu, w, h, &px)
            },
        )
    }

    /// Una tabla de color. None si aún se está cargando.
    fn lut_texture(self: &Arc<Self>, path: &str, done: Option<&Sender<()>>) -> Option<Option<ID3D11Texture3D>> {
        self.load_once(|i| &i.luts, "LUT", path, done, |gpu, path| crate::compositor::lut_texture(gpu, &crate::lut::load(path)?))
    }

    /// Carga un archivo en su hilo la primera vez que se pide; mientras tanto devuelve None.
    fn load_once<T: Clone + 'static>(
        self: &Arc<Self>,
        cache: fn(&Inner) -> &LoadedFiles<T>,
        what: &'static str,
        path: &str,
        done: Option<&Sender<()>>,
        load: fn(&Gpu, &str) -> Result<T>,
    ) -> Option<Option<T>> {
        let mut map = cache(self).lock();
        match map.get(path) {
            Some(Loaded::Ready(t)) => return Some(t.clone()),
            Some(Loaded::Loading) => return None,
            None => {}
        }
        map.insert(path.to_owned(), Loaded::Loading);
        let generation = self.gpu_generation.load(Ordering::SeqCst);
        let (me, gpu, path, done) = (self.clone(), self.gpu(), path.to_owned(), done.cloned());
        let spawned = std::thread::Builder::new().name("cargar filtro".into()).spawn(move || {
            let _done = done;
            let loaded = load(&gpu, &path).map_err(|e| log::warn!("{what} {path}: {e:#}")).ok();
            let mut map = cache(&me).lock();
            if me.gpu_generation.load(Ordering::SeqCst) == generation {
                map.insert(path, Loaded::Ready(loaded));
                me.revision.fetch_add(1, Ordering::Relaxed);
            }
        });
        if let Err(e) = spawned {
            log::error!("cargar {what}: {e}");
        }
        None
    }

    /// La escena que sale: la de programa en modo estudio, si no la actual.
    fn program(&self, cfg: &Config) -> String {
        let p = self.studio.lock().clone().filter(|p| cfg.scene(p).is_some()).unwrap_or_else(|| cfg.current_scene.clone());
        // Una escena vertical no sale por el lienzo horizontal, ni un grupo que se edita: sigue
        // saliendo la última horizontal.
        let normal = |s: &str| cfg.scene(s).is_some_and(|s| !s.vertical && !s.group);
        if normal(&p) {
            *self.last_horizontal.lock() = p.clone();
            return p;
        }
        let last = self.last_horizontal.lock().clone();
        if normal(&last) {
            return last;
        }
        cfg.scenes.iter().find(|s| !s.vertical && !s.group).map(|s| s.name.clone()).unwrap_or(p)
    }

    /// Si hay que dibujar el lienzo vertical: se emite en vertical o se está editando una.
    fn vertical_needed(&self, cfg: &Config) -> bool {
        cfg.vertical_program().is_some() && (self.vertical_session.lock().is_some() || cfg.is_vertical(&cfg.current_scene))
    }

    /// Lo que se dibuja de una escena: sus elementos visibles con imagen. Con `hasher`, se
    /// apunta lo que cambia de un frame a otro (para no redibujar si nada cambió).
    fn scene_items(
        self: &Arc<Self>,
        cfg: &Config,
        scene: &str,
        sources: &HashMap<String, Arc<dyn VideoSource>>,
        time: f32,
        mut hasher: Option<&mut std::collections::hash_map::DefaultHasher>,
    ) -> Vec<DrawItem> {
        let mut flat = Vec::new();
        self.flatten_scene(cfg, scene, None, 0, &mut flat);
        let mut items = Vec::new();
        for it in &flat {
            let Some(src) = sources.get(&it.source) else { continue };
            let Some((texture, frame_id)) = src.frame() else { continue };
            if let Some(h) = hasher.as_deref_mut() {
                (it.source.as_str(), frame_id, it.opacity.to_bits()).hash(h);
                if it.filters.scroll.is_some() {
                    time.to_bits().hash(h); // corre: se redibuja cada frame
                }
            }
            // Mientras se carga su máscara (o su tabla de color) no se dibuja: saldría sin recortar.
            let Some(mask) = it.filters.mask.as_ref().map_or(Some(None), |m| self.mask_texture(&m.path, None)) else { continue };
            let Some(lut) = it.filters.lut.as_ref().map_or(Some(None), |l| self.lut_texture(&l.path, None)) else { continue };
            let mut xform = it.xform();
            xform.time = time;
            items.push(DrawItem { texture, rect: it.rect(), crop: it.crop(), opacity: it.opacity, filters: it.filters.clone(), xform, mask, lut });
        }
        items
    }

    /// Elementos visibles de una escena, con las escenas anidadas abiertas y colocadas dentro
    /// del elemento que las pone (`parent`).
    fn flatten_scene(&self, cfg: &Config, scene: &str, parent: Option<&SceneItem>, depth: u32, out: &mut Vec<SceneItem>) {
        let Some(s) = cfg.scene(scene) else { return };
        let (cw, ch) = cfg.canvas_of(scene);
        let canvas = (cw as f32, ch as f32);
        let now = Instant::now();
        for (idx, it) in s.items.iter().enumerate() {
            // Visible, oculto o a medio fundido (sigue dibujándose mientras se apaga).
            let shown = {
                let mut fades = self.item_fades.lock();
                let st = fades.entry((scene.to_owned(), it.source.clone(), idx)).or_default();
                crate::transition::item_fade(st, it.visible, it.fade_ms, now)
            };
            if shown <= 0.0 {
                continue;
            }
            let faded;
            let it = if shown < 1.0 {
                faded = SceneItem { opacity: it.opacity * shown, ..it.clone() };
                &faded
            } else {
                it
            };
            let placed = match parent {
                Some(p) => crate::editor::nest(p, it, canvas),
                None => it.clone(),
            };
            let nested = cfg.sources.iter().find(|src| src.name == it.source).and_then(|src| match &src.kind {
                SourceKind::Scene { scene } => Some(scene.clone()),
                _ => None,
            });
            match nested {
                Some(inner) if depth < 8 => self.flatten_scene(cfg, &inner, Some(&placed), depth + 1, out),
                Some(_) => {}
                None => out.push(placed),
            }
        }
    }

    fn media_buffer(&self, source: &str) -> Arc<audio::SourceBuffer> {
        self.media_audio.lock().entry(source.to_owned()).or_default().clone()
    }

    /// Vuelve a abrir una fuente (una multimedia empieza desde el principio).
    fn restart_source(self: &Arc<Self>, name: &str) {
        let old = self.sources.write().remove(name);
        close_sources(old);
        self.opening.lock().remove(name);
        self.open_missing_sources(UI_WAIT);
    }

    /// Abre lo que falta y cierra lo que sobra. Las fuentes de archivo se abren en sus hilos y se
    /// las espera `wait` como mucho.
    fn open_missing_sources(self: &Arc<Self>, wait: Duration) {
        // Cada hilo se lleva una copia de `done`: cuando no queda ninguna, han terminado todos.
        let (done, finished) = crossbeam_channel::bounded::<()>(0);
        let cfg = self.config.read().clone();
        // Lo que se ve ahora mismo: las fuentes web con «shutdown» solo viven mientras tanto.
        // En modo estudio se ven dos escenas: la de programa y la de la vista previa.
        let program = self.program(&cfg);
        let mut shown = Vec::new();
        for n in [program.as_str(), cfg.current_scene.as_str()] {
            self.flatten_scene(&cfg, n, None, 0, &mut shown);
        }
        if self.vertical_needed(&cfg)
            && let Some(v) = cfg.vertical_program()
        {
            self.flatten_scene(&cfg, v, None, 0, &mut shown);
        }
        let on_screen: Vec<&str> = shown.iter().map(|i| i.source.as_str()).collect();
        // Las multimedia también: solo suenan mientras se ven y empiezan de cero al aparecer.
        let lazy = |s: &crate::config::SourceConfig| {
            matches!(s.kind, SourceKind::Web { shutdown: true, .. } | SourceKind::Media { .. } | SourceKind::Slideshow { .. }) && !on_screen.contains(&s.name.as_str())
        };
        self.close_unless(|name| !cfg.sources.iter().any(|s| s.name == name && lazy(s)));
        {
            let kinds = self.opened_kinds.lock().clone();
            self.close_unless(|name| cfg.sources.iter().any(|s| s.name == name && kinds.get(name) == Some(&s.kind)));
        }
        self.opening.lock().retain(|name, o| cfg.sources.iter().any(|s| &s.name == name && s.kind == o.kind && !lazy(s)));
        // Las máscaras y tablas de color de todas las escenas, para que estén al mostrarlas.
        for it in cfg.scenes.iter().flat_map(|s| &s.items) {
            if let Some(m) = &it.filters.mask {
                self.mask_texture(&m.path, Some(&done));
            }
            if let Some(l) = &it.filters.lut {
                self.lut_texture(&l.path, Some(&done));
            }
        }
        // Ventanas capturadas que se cerraron: fuera, y se buscan de nuevo justo abajo.
        self.sources.write().retain(|name, src| {
            let ended = src.ended();
            if ended {
                log::info!("la ventana de «{name}» se cerró: se buscará de nuevo hasta que vuelva");
            }
            !ended
        });
        for s in &cfg.sources {
            // Una escena como fuente no se abre: se dibujan sus elementos (ver scene_items).
            if self.sources.read().contains_key(&s.name) || lazy(s) || matches!(s.kind, SourceKind::Scene { .. }) {
                continue;
            }
            if from_file(&s.kind) {
                self.open_in_background(s, &done);
                continue;
            }
            let opened: Result<Arc<dyn VideoSource>> = (|| {
                Ok(match &s.kind {
                    SourceKind::Monitor { index } => {
                        let m = *capture::monitors().get(*index).ok_or_else(|| anyhow!("no hay monitor {index}"))?;
                        Arc::from(sources::capture_source(&self.gpu(), Target::Monitor(m))?)
                    }
                    SourceKind::Window { matches } => {
                        let w = capture::find_window(matches).ok_or_else(|| anyhow!("no hay ninguna ventana de «{matches}»"))?;
                        Arc::from(sources::capture_source(&self.gpu(), Target::Window(w))?)
                    }
                    SourceKind::Camera { device } => Arc::new(sources::camera_source(&self.gpu(), device.as_deref())?) as Arc<dyn VideoSource>,
                    SourceKind::Color { bgra } => Arc::from(sources::color_source(&self.gpu(), *bgra)?),
                    SourceKind::Web { url, width, height, css, .. } => Arc::new(crate::web::WebSource::open(&self.gpu(), url, (*width, *height), css.as_deref(), cfg.video.fps)?),
                    SourceKind::Text { text, style, width, height, .. } => Arc::new(sources::text_source(&self.gpu(), text, None, style, *width, *height)?),
                    SourceKind::Scene { .. } | SourceKind::Image { .. } | SourceKind::Slideshow { .. } | SourceKind::Media { .. } => unreachable!("no se abren aquí"),
                })
            })();
            match opened {
                Ok(src) => self.source_opened(s, src),
                Err(e) => self.source_failed(&s.name, &e),
            }
        }
        drop(done);
        if !wait.is_zero() {
            let _ = finished.recv_timeout(wait);
        }
        self.apply_video_delays();
        // Fuentes que ya no están en la configuración.
        self.close_unless(|name| cfg.sources.iter().any(|s| s.name == name));
    }

    /// Cierra las fuentes abiertas que no cumplan `keep`.
    fn close_unless(&self, keep: impl Fn(&str) -> bool) {
        let mut out = Vec::new();
        self.sources.write().retain(|name, src| {
            let stays = keep(name);
            if !stays {
                out.push(src.clone());
            }
            stays
        });
        close_sources(out);
    }

    fn source_opened(&self, s: &crate::config::SourceConfig, src: Arc<dyn VideoSource>) {
        log::info!("fuente «{}» abierta", s.name);
        self.source_errors.lock().remove(&s.name);
        self.opened_kinds.lock().insert(s.name.clone(), s.kind.clone());
        self.video_delays.lock().insert(s.name.clone(), 0);
        self.sources.write().insert(s.name.clone(), src);
    }

    fn source_failed(&self, name: &str, e: &anyhow::Error) {
        let msg = format!("{e:#}");
        if self.source_errors.lock().insert(name.to_owned(), msg.clone()).as_deref() != Some(msg.as_str()) {
            log::info!("fuente «{name}» no disponible: {msg} (se reintenta sola)");
        }
    }

    /// Abre una fuente de archivo en su propio hilo, si no se está abriendo ya.
    fn open_in_background(self: &Arc<Self>, s: &crate::config::SourceConfig, done: &Sender<()>) {
        let id = self.next_opening.fetch_add(1, Ordering::Relaxed);
        {
            let mut opening = self.opening.lock();
            if opening.get(&s.name).is_some_and(|o| o.kind == s.kind && o.failed.is_none_or(|t| t.elapsed() < OPEN_RETRY)) {
                return;
            }
            opening.insert(s.name.clone(), Opening { kind: s.kind.clone(), id, failed: None });
        }
        // La generación antes que la gráfica: si cambia entre medias, lo abierto se tira.
        let generation = self.gpu_generation.load(Ordering::SeqCst);
        let (me, s, gpu, done) = (self.clone(), s.clone(), self.gpu(), done.clone());
        let audio = matches!(s.kind, SourceKind::Media { .. }).then(|| self.media_buffer(&s.name));
        let name = s.name.clone();
        let spawned = std::thread::Builder::new().name("abrir fuente".into()).spawn(move || {
            let _done = done;
            let opened = open_file_source(&gpu, &s.kind, audio);
            let discarded = {
                let mut opening = me.opening.lock();
                // Mientras tanto se quitó, se ocultó, cambió de archivo o de gráfica: ya no vale.
                let current = opening.get(&s.name).is_some_and(|o| o.id == id) && me.gpu_generation.load(Ordering::SeqCst) == generation;
                match opened {
                    Ok(src) if current => {
                        opening.remove(&s.name);
                        me.source_opened(&s, src);
                        None
                    }
                    Ok(src) => Some(src),
                    Err(e) => {
                        if current {
                            me.source_failed(&s.name, &e);
                            opening.insert(s.name.clone(), Opening { kind: s.kind.clone(), id, failed: Some(Instant::now()) });
                        }
                        None
                    }
                }
            };
            if let Some(src) = discarded {
                src.close_later();
            } else {
                me.apply_video_delays();
            }
        });
        if let Err(e) = spawned {
            log::error!("abrir «{name}»: {e}");
            self.opening.lock().remove(&name);
        }
    }

    /// Retardo de la imagen: se pone o se quita sobre la fuente ya abierta, sin reabrirla.
    fn apply_video_delays(&self) {
        let cfg = self.config.read().clone();
        {
            let mut applied = self.video_delays.lock();
            let mut sources = self.sources.write();
            for s in &cfg.sources {
                let want = s.delay_ms.min(sources::MAX_VIDEO_DELAY_MS);
                let Some(cur) = sources.get(&s.name).cloned() else { continue };
                if applied.get(&s.name).copied().unwrap_or(0) == want {
                    continue;
                }
                let raw = cur.inner_source().unwrap_or(cur);
                let next: Arc<dyn VideoSource> = if want > 0 { Arc::new(sources::Delayed::new(raw, &self.gpu(), want)) } else { raw };
                sources.insert(s.name.clone(), next);
                applied.insert(s.name.clone(), want);
                log::info!("fuente «{}»: imagen con {want} ms de retardo", s.name);
            }
        }
    }

    /// Una vez por segundo: ajusta el bitrate a lo que aguanta la conexión (ver `abr.rs`).
    fn adapt_bitrate(&self, abr: &mut Option<BitrateController>) {
        let v = self.config.read().video.clone();
        let guard = self.session.lock();
        let Some(s) = guard.as_ref() else {
            *abr = None;
            return;
        };
        let b = s.outputs.broadcaster.read();
        let current = match (b.as_ref(), v.adaptive) {
            (Some(b), true) => {
                let ctl = abr.get_or_insert_with(|| BitrateController::new(v.kbps));
                let packets_per_sec = v.fps as f32 + SAMPLE_RATE as f32 / AAC_FRAME as f32;
                if let Some(k) = ctl.tick(b.worst_backlog() as f32 / packets_per_sec, b.total_dropped()) {
                    log::warn!("la conexión no da abasto: vídeo a {k} de {} kbps", v.kbps);
                    if let Some(e) = &s.encoder {
                        e.set_kbps(k);
                    }
                }
                ctl.current
            }
            _ => {
                // Sin emisión (solo grabando) o adaptativo apagado: bitrate completo.
                if abr.take().is_some_and(|c| c.current != v.kbps)
                    && let Some(e) = &s.encoder
                {
                    e.set_kbps(v.kbps);
                }
                v.kbps
            }
        };
        if let Some(b) = b.as_ref() {
            b.follow_padding(current, v.fps);
        }
        let mut st = self.stats.lock();
        st.video_kbps = current;
        st.video_target_kbps = v.kbps;
    }

    fn video_loop(self: Arc<Self>) {
        let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED) };
        let fps = self.config.read().video.fps.max(1);
        let frame_dur = Duration::from_nanos(1_000_000_000 / fps as u64);
        let start = Instant::now();
        let mut n: u64 = 0;
        let mut last_sig = 0u64;
        let mut last_retry = Instant::now();
        let mut window = (Instant::now(), 0u64);
        let mut abr: Option<BitrateController> = None;
        let mut errors = RepeatedLog::new("vídeo");
        let mut recover_errors = RepeatedLog::new("gráfica");
        while !self.stop.load(Ordering::Relaxed) {
            let due = start + frame_dur * n as u32;
            let now = Instant::now();
            if due > now {
                std::thread::sleep(due - now);
            } else if now - due > frame_dur * 4 {
                // Muy atrasados (PC suspendido, depurador…): se recoloca el reloj sin acumular.
                n = ((now - start).as_nanos() / frame_dur.as_nanos()) as u64;
            }
            n += 1;
            if last_retry.elapsed() > Duration::from_secs(2) {
                last_retry = Instant::now();
                if self.gpu_lost.lock().is_some()
                    && let Err(e) = self.recover_gpu()
                {
                    recover_errors.report(&format!("recuperar la gráfica: {e:#}"));
                }
                self.open_missing_sources(Duration::ZERO);
                self.follow_default_output();
            }
            let t = Instant::now();
            // Sin dispositivo no se dibuja nada más (todo lo creado con él falla o no hace nada);
            // el reloj sigue, y con él el audio, la emisión y la grabación.
            if self.gpu_lost.lock().is_none() {
                let res = self.tick(&mut last_sig);
                if res.is_err() || window.0.elapsed() >= Duration::from_secs(1) {
                    self.check_gpu();
                }
                if let Err(e) = res
                    && self.gpu_lost.lock().is_none()
                {
                    errors.report(&format!("{e:#}"));
                }
            }
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            {
                let mut st = self.stats.lock();
                st.frame_ms_peak = st.frame_ms_peak.max(ms);
            }
            // Sin gráfica no sale ningún frame: los fps bajan a 0 (y el informe de sesión lo dice).
            if self.gpu_lost.lock().is_none() {
                window.1 += 1;
            }
            if window.0.elapsed() >= Duration::from_secs(1) {
                self.stats.lock().fps = window.1 as f64 / window.0.elapsed().as_secs_f64();
                window = (Instant::now(), 0);
                self.adapt_bitrate(&mut abr);
                let peak = std::mem::take(&mut self.stats.lock().frame_ms_peak);
                let av = self.session.lock().as_ref().and_then(|s| s.outputs.av_offset_ms());
                let st = Stats { frame_ms_peak: peak, av_offset_ms: av, ..self.stats.lock().clone() };
                if let Some(r) = self.report.lock().as_mut() {
                    r.sample(&st);
                }
            }
        }
    }

    fn tick(self: &Arc<Self>, last_sig: &mut u64) -> Result<()> {
        let cfg = self.config.read();
        let sources = self.sources.read();
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.revision.load(Ordering::Relaxed).hash(&mut hasher);
        let time = self.epoch.elapsed().as_secs_f32();
        let scene_name = self.program(&cfg);
        scene_name.hash(&mut hasher);
        let items = self.scene_items(&cfg, &scene_name, &sources, time, Some(&mut hasher));
        // Modo estudio, o un grupo en edición: la escena que se edita, aparte, para la vista
        // previa (en su lienzo: el de un grupo vertical es el vertical).
        let editing_group = cfg.is_group(&cfg.current_scene);
        let preview =
            (self.studio.lock().is_some() || editing_group).then(|| (self.scene_items(&cfg, &cfg.current_scene, &sources, time, None), cfg.canvas_of(&cfg.current_scene)));
        let vertical = if self.vertical_needed(&cfg) {
            cfg.vertical_program().map(|v| (self.scene_items(&cfg, v, &sources, time, None), (cfg.vertical.width, cfg.vertical.height)))
        } else {
            None
        };
        // Multiview: las escenas normales (ni verticales ni grupos), en miniatura.
        let multiview: Vec<(String, Vec<DrawItem>)> = if self.multiview.load(Ordering::Relaxed) {
            cfg.scenes.iter().filter(|s| !s.vertical && !s.group).take(24).map(|s| (s.name.clone(), self.scene_items(&cfg, &s.name, &sources, time, None))).collect()
        } else {
            Vec::new()
        };
        let canvas = (cfg.video.width as f32, cfg.video.height as f32);
        let (mut kind, dir) = (cfg.video.transition, cfg.video.transition_dir);
        // Un stinger sin vídeo elegido hace de fundido.
        let stinger = cfg.video.stinger.clone().filter(|_| kind == crate::transition::TransitionKind::Stinger);
        if kind == crate::transition::TransitionKind::Stinger && stinger.is_none() {
            kind = crate::transition::TransitionKind::Fade;
        }
        let ms = if kind.animated() { cfg.video.transition_ms.min(5000) } else { 0 };
        let fade = Duration::from_millis(ms as u64);
        drop(sources);
        drop(cfg);
        let progress = self.transition_progress(&scene_name, fade)?;
        self.follow_stinger(progress.is_some(), stinger.as_ref(), ms);
        if let Some(st) = self.stinger.lock().as_ref()
            && let Some((_, id)) = st.media.as_ref().and_then(|m| m.frame())
        {
            id.hash(&mut hasher);
        }
        if let Some(p) = progress {
            p.to_bits().hash(&mut hasher); // en pleno fundido se redibuja cada frame
        }
        let sig = hasher.finish();
        let t = Instant::now();
        if sig != *last_sig {
            *last_sig = sig;
            self.render_frame(&items, progress, kind, dir)?;
            let mut st = self.stats.lock();
            st.frames_rendered += 1;
            st.render_ms = t.elapsed().as_secs_f64() * 1000.0;
        } else {
            self.stats.lock().frames_skipped_unchanged += 1;
        }
        if let Some((items, (w, h))) = preview {
            let mut sc = self.studio_comp.lock();
            if sc.as_ref().is_none_or(|c| (c.width, c.height) != (w, h)) {
                *sc = Some(Compositor::new(&self.gpu(), w, h)?);
            }
            sc.as_mut().unwrap().render(&items, [0.0, 0.0, 0.0, 1.0])?;
        }
        if !multiview.is_empty() {
            let (tw, th) = MULTIVIEW_SIZE;
            let k = tw as f32 / canvas.0.max(1.0);
            let order: Vec<String> = multiview.iter().map(|(n, _)| n.clone()).collect();
            let mut comps = self.multiview_comps.lock();
            comps.retain(|(n, _)| order.contains(n));
            for (name, items) in multiview {
                let i = match comps.iter().position(|(n, _)| *n == name) {
                    Some(i) => i,
                    None => {
                        comps.push((name.clone(), Compositor::new(&self.gpu(), tw, th)?));
                        comps.len() - 1
                    }
                };
                // Las coordenadas son del lienzo: a escala de la miniatura.
                let small: Vec<DrawItem> = items
                    .into_iter()
                    .map(|mut d| {
                        d.rect = crate::compositor::Rect { x: d.rect.x * k, y: d.rect.y * k, w: d.rect.w * k, h: d.rect.h * k };
                        d
                    })
                    .collect();
                comps[i].1.render(&small, [0.0, 0.0, 0.0, 1.0])?;
            }
            // Mismo orden que las escenas.
            comps.sort_by_key(|(n, _)| order.iter().position(|m| m == n));
        }
        if let Some((items, (w, h))) = vertical {
            let mut vc = self.vertical_comp.lock();
            if vc.as_ref().is_none_or(|c| (c.width, c.height) != (w, h)) {
                *vc = Some(Compositor::new(&self.gpu(), w, h)?);
            }
            vc.as_mut().unwrap().render(&items, [0.0, 0.0, 0.0, 1.0])?;
        }
        // El codificador recibe un frame en cada tick aunque no haya cambiado nada.
        let mut session = self.session.lock();
        if let Some(s) = session.as_mut() {
            let canvas = self.compositor.lock().canvas.clone();
            let (tex, view) = &s.ring[(s.frame % s.ring.len() as u64) as usize];
            s.converter.convert(&canvas, view)?;
            // PTS en la rejilla de frames del lienzo, siempre creciente: duraciones regulares.
            let fps = self.config.read().video.fps.max(1) as i64;
            let slot = (s.started.elapsed().as_nanos() as i64 * fps + 500_000_000) / 1_000_000_000;
            let slot = slot.max(s.last_slot + 1);
            s.last_slot = slot;
            let pts = slot * 10_000_000 / fps;
            if let Some(enc) = &s.encoder
                && !enc.push(tex.clone(), pts)
            {
                self.stats.lock().encoder_dropped += 1;
            }
            s.frame += 1;
            if let Some(r) = s.record.as_mut() {
                let (tex, view) = &r.ring[(r.frame % r.ring.len() as u64) as usize];
                r.converter.convert(&canvas, view)?;
                if let Some(enc) = &r.encoder
                    && !enc.push(tex.clone(), pts)
                {
                    self.stats.lock().encoder_dropped += 1;
                }
                r.frame += 1;
            }
            // La vertical, con el mismo reloj que la principal (y que el audio).
            let mut vs = self.vertical_session.lock();
            let vcanvas = self.vertical_comp.lock().as_ref().map(|c| c.canvas.clone());
            if let (Some(v), Some(vcanvas)) = (vs.as_mut(), vcanvas) {
                let (tex, view) = &v.ring[(v.frame % v.ring.len() as u64) as usize];
                v.converter.convert(&vcanvas, view)?;
                let slot = slot.max(v.last_slot + 1);
                v.last_slot = slot;
                if let Some(enc) = &v.encoder
                    && !enc.push(tex.clone(), slot * 10_000_000 / fps)
                {
                    self.stats.lock().encoder_dropped += 1;
                }
                v.frame += 1;
            }
        }
        Ok(())
    }

    /// Arranca la emisión vertical (con la sesión principal ya en marcha).
    fn start_vertical(&self, dests: Vec<Destination>) -> Result<()> {
        let outputs = self.ensure_vertical()?;
        if outputs.broadcaster.read().is_some() {
            return Ok(());
        }
        let delay = Duration::from_secs(self.config.read().stream_delay_secs as u64);
        let b = Broadcaster::start_delayed(dests, delay);
        for h in outputs.headers.lock().iter() {
            b.push(h);
        }
        *outputs.broadcaster.write() = Some(b);
        self.force_vertical_keyframe();
        log::info!("emisión vertical iniciada");
        Ok(())
    }

    fn force_vertical_keyframe(&self) {
        if let Some(e) = self.vertical_session.lock().as_ref().and_then(|v| v.encoder.as_ref()) {
            e.force_keyframe();
        }
    }

    /// El codificador y el reparto verticales (los comparten la emisión y la grabación
    /// verticales), con la sesión principal ya en marcha: el audio sale de su mezclador.
    fn ensure_vertical(&self) -> Result<Arc<Outputs>> {
        // Cerrojos de uno en uno y nunca el de la vertical antes que el de la sesión (el
        // dibujo de cada frame los toma en el otro orden).
        if let Some(v) = self.vertical_session.lock().as_ref() {
            return Ok(v.outputs.clone());
        }
        let cfg = self.config.read().clone();
        let v = &cfg.vertical;
        let (taps, started) = {
            let s = self.session.lock();
            let s = s.as_ref().context("no hay sesión principal")?;
            (s.audio_taps.clone(), s.started)
        };
        let outputs = Arc::new(Outputs::new());
        let info = StreamInfo {
            width: v.width,
            height: v.height,
            fps: cfg.video.fps as f64,
            video_kbps: v.kbps,
            audio_kbps: cfg.audio.kbps,
            sample_rate: SAMPLE_RATE,
            channels: CHANNELS as u8,
            video_fourcc: None,
        };
        *outputs.headers.lock() = vec![
            MediaPacket { kind: PacketKind::Script, timestamp_ms: 0, keyframe: false, is_header: true, data: flv::metadata(&info) },
            MediaPacket { kind: PacketKind::Audio, timestamp_ms: 0, keyframe: false, is_header: true, data: flv::aac_sequence_header(SAMPLE_RATE, CHANNELS as u8) },
        ];
        let (tx, rx) = unbounded::<MediaPacket>();
        let VideoPipeline { converter, ring, encoder } =
            video_pipeline(&self.gpu(), (v.width, v.height), cfg.video.fps, v.kbps, VERTICAL_RING, VideoCodec::H264, PacketKind::Video, tx.clone())
                .context("codificador de vídeo vertical")?;
        taps.lock().push(tx.clone());
        // Si la principal ya llevaba rato (grabando), la vertical empieza en 0 igualmente.
        let base_ms = started.elapsed().as_millis() as u32;
        let out2 = outputs.clone();
        let router = std::thread::Builder::new().name("reparto vertical".into()).spawn(move || route_from(rx, &out2, base_ms))?;
        *self.vertical_session.lock() =
            Some(VerticalSession { encoder: Some(encoder), router: Some(router), ring, converter, frame: 0, last_slot: -1, outputs: outputs.clone(), video_tx: Some(tx) });
        log::info!("vertical en marcha ({}x{}, {} kbps)", v.width, v.height, v.kbps);
        Ok(outputs)
    }

    /// Para la emisión vertical (la grabación vertical, si la hay, sigue).
    fn stop_vertical_stream(&self) {
        let b = self.vertical_session.lock().as_ref().and_then(|v| v.outputs.broadcaster.write().take());
        if let Some(b) = b {
            b.stop();
            log::info!("emisión vertical detenida");
        }
        self.end_vertical_if_idle();
    }

    /// Cierra el codificador y el reparto verticales si ya no los usa nadie.
    fn end_vertical_if_idle(&self) {
        let mut guard = self.vertical_session.lock();
        let idle = guard.as_ref().is_some_and(|v| v.outputs.broadcaster.read().is_none() && v.outputs.recorder.lock().is_none());
        if !idle {
            return;
        }
        let Some(mut v) = guard.take() else { return };
        drop(guard);
        if let Some(s) = self.session.lock().as_ref() {
            s.audio_taps.lock().clear();
        }
        if let Some(e) = v.encoder.take() {
            e.stop();
        }
        v.video_tx = None;
        if let Some(r) = v.router.take() {
            crate::threads::join_timeout(r, Duration::from_secs(5), "reparto vertical");
        }
        log::info!("vertical cerrada");
    }

    /// Si acaba de cambiar la escena, congela el último frame de la anterior. Devuelve el
    /// avance del fundido (0–1) mientras dura.
    fn transition_progress(&self, scene: &str, fade: Duration) -> Result<Option<f32>> {
        let mut tr = self.transition.lock();
        if tr.scene != scene {
            let first = tr.scene.is_empty();
            tr.scene = scene.to_owned();
            if first || fade.is_zero() {
                tr.started = None;
                return Ok(None);
            }
            let comp = self.compositor.lock();
            if tr.frozen.is_none() {
                let mk = || {
                    self.gpu().texture(
                        comp.width,
                        comp.height,
                        windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                        D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE,
                    )
                };
                tr.frozen = Some(mk()?);
                tr.next = Some(mk()?);
            }
            // El lienzo aún tiene el último frame de la escena anterior (o del fundido a medias).
            unsafe { self.gpu().context.CopyResource(tr.frozen.as_ref().unwrap(), &comp.canvas) };
            tr.started = Some(Instant::now());
        }
        Ok(match tr.started {
            Some(t0) if t0.elapsed() < fade => Some(t0.elapsed().as_secs_f32() / fade.as_secs_f32()),
            Some(_) => {
                tr.started = None;
                None
            }
            None => None,
        })
    }

    /// Arranca el vídeo del stinger al empezar su transición y lo quita al acabar.
    fn follow_stinger(self: &Arc<Self>, running: bool, cfg: Option<&crate::config::Stinger>, total_ms: u32) {
        let started = self.transition.lock().started;
        let mut st = self.stinger.lock();
        let wanted = match (running, cfg, started) {
            (true, Some(c), Some(t0)) => Some((c, t0)),
            _ => None,
        };
        if st.as_ref().map(|s| s.started) == wanted.map(|(_, t0)| t0) {
            return;
        }
        if let Some(old) = st.take() {
            let ptr = Arc::as_ptr(&old.audio);
            self.mix_list.lock().retain(|b| Arc::as_ptr(b) != ptr);
            close_sources(old.media);
        }
        let Some((c, t0)) = wanted else { return };
        let audio = Arc::new(audio::SourceBuffer::new());
        self.mix_list.lock().push(audio.clone());
        let cut = (c.cut_ms as f32 / total_ms.max(1) as f32).clamp(0.0, 1.0);
        *st = Some(StingerPlay { started: t0, media: None, failed: false, audio: audio.clone(), cut });
        drop(st);
        let (me, gpu, path) = (self.clone(), self.gpu(), c.path.clone());
        let spawned = std::thread::Builder::new().name("abrir stinger".into()).spawn(move || {
            let opened = sources::media_source(&gpu, &path, false, audio.clone());
            let mut st = me.stinger.lock();
            let play = st.as_mut().filter(|s| Arc::ptr_eq(&s.audio, &audio));
            match (opened, play) {
                (Ok(m), Some(s)) => s.media = Some(Arc::new(m)),
                // La transición ya acabó: se suelta sin el cerrojo cogido.
                (Ok(m), None) => {
                    drop(st);
                    drop(m);
                }
                (Err(e), play) => {
                    log::warn!("stinger {path}: {e:#}");
                    if let Some(s) = play {
                        s.failed = true;
                    }
                }
            }
        });
        if let Err(e) = spawned {
            log::error!("abrir el stinger: {e}");
        }
    }

    fn render_frame(&self, items: &[DrawItem], fade: Option<f32>, kind: crate::transition::TransitionKind, dir: crate::transition::Direction) -> Result<()> {
        let mut comp = self.compositor.lock();
        comp.render(items, [0.0, 0.0, 0.0, 1.0])?;
        let Some(p) = fade else { return Ok(()) };
        let tr = self.transition.lock();
        let (Some(frozen), Some(next)) = (tr.frozen.clone(), tr.next.clone()) else { return Ok(()) };
        unsafe { self.gpu().context.CopyResource(&next, &comp.canvas) };
        let (w, h) = (comp.width as f32, comp.height as f32);
        let stinger = self.stinger.lock().as_ref().filter(|s| !s.failed).map(|s| (s.cut, s.media.as_ref().and_then(|m| m.frame()).map(|(t, _)| t)));
        let geometry = match (kind, &stinger) {
            (crate::transition::TransitionKind::Stinger, Some((cut, _))) => vec![crate::transition::stinger_layer(p, *cut)],
            _ => crate::transition::layers(kind, dir, p, w, h),
        };
        let mut layers: Vec<DrawItem> = geometry
            .into_iter()
            .map(|l| DrawItem {
                texture: if l.new { next.clone() } else { frozen.clone() },
                rect: crate::compositor::Rect { x: l.x, y: l.y, w, h },
                crop: Default::default(),
                opacity: l.opacity,
                filters: Default::default(),
                xform: Default::default(),
                mask: None,
                lut: None,
            })
            .collect();
        // El vídeo del stinger, encima de todo, a lienzo completo.
        if let Some((_, Some(video))) = stinger {
            layers.push(DrawItem {
                texture: video,
                rect: crate::compositor::Rect { x: 0.0, y: 0.0, w, h },
                crop: Default::default(),
                opacity: 1.0,
                filters: Default::default(),
                xform: Default::default(),
                mask: None,
                lut: None,
            });
        }
        comp.render(&layers, [0.0, 0.0, 0.0, 1.0])
    }

    /// Arranca codificadores y reparto si no estaban ya (los comparten directo y grabación).
    fn ensure_session(&self) -> Result<Arc<Outputs>> {
        let mut guard = self.session.lock();
        if let Some(s) = guard.as_ref() {
            return Ok(s.outputs.clone());
        }
        let t_session = Instant::now();
        let cfg = self.config.read().clone();
        let v = &cfg.video;
        let outputs = Arc::new(Outputs::new());
        let info = StreamInfo {
            width: v.width,
            height: v.height,
            fps: v.fps as f64,
            video_kbps: v.kbps,
            audio_kbps: cfg.audio.kbps,
            sample_rate: SAMPLE_RATE,
            channels: CHANNELS as u8,
            video_fourcc: v.codec.fourcc(),
        };
        *outputs.headers.lock() = vec![
            MediaPacket { kind: PacketKind::Script, timestamp_ms: 0, keyframe: false, is_header: true, data: flv::metadata(&info) },
            MediaPacket { kind: PacketKind::Audio, timestamp_ms: 0, keyframe: false, is_header: true, data: flv::aac_sequence_header(SAMPLE_RATE, CHANNELS as u8) },
        ];
        let (tx, rx) = unbounded::<MediaPacket>();
        let started = Instant::now();
        let video_tx = tx.clone();
        let t_encoder = Instant::now();
        let VideoPipeline { converter, ring, encoder } =
            video_pipeline(&self.gpu(), (v.width, v.height), v.fps, v.kbps, MAIN_RING, v.codec, PacketKind::Video, video_tx.clone()).context("codificador de vídeo")?;
        log::info!("tiempos: VideoEncoder::start {} ms", t_encoder.elapsed().as_millis());
        let stop_audio = Arc::new(AtomicBool::new(false));
        let audio_taps: Arc<Mutex<Vec<Sender<MediaPacket>>>> = Default::default();
        // Pistas aparte en la grabación: las entradas de audio al empezar la sesión (como mucho
        // 5: con la mezcla son las 6 pistas de OBS).
        let track_names: Vec<String> = if cfg.recording.separate_tracks { cfg.audio.inputs.iter().take(MAX_AUDIO_TRACKS).map(|i| i.name.clone()).collect() } else { Vec::new() };
        // El mezclador corre siempre (silencio si no hay entradas): así se pueden añadir en directo.
        let mixer = {
            let mut aac = AacEncoder::new(SAMPLE_RATE, CHANNELS as u32, cfg.audio.kbps)?;
            // La pista del VOD (sin lo «solo en directo») se codifica aparte desde que alguna
            // entrada se marca así, y ya sigue hasta el final de la sesión (que Twitch no vea
            // aparecer y desaparecer la pista).
            let mut vod_aac: Option<AacEncoder> = None;
            let audio_kbps = cfg.audio.kbps;
            // Pistas aparte para la grabación: una por entrada, fijas para toda la sesión.
            let mut track_aac = track_names.iter().map(|n| Ok((n.clone(), AacEncoder::new(SAMPLE_RATE, CHANNELS as u32, audio_kbps)?))).collect::<Result<Vec<_>>>()?;
            let audio_tx = tx.clone();
            let taps = audio_taps.clone();
            let block = (AAC_FRAME as i64 * 10_000_000) / SAMPLE_RATE as i64;
            Some(audio::run_mixer(self.mix_list.clone(), AAC_FRAME, started, stop_audio.clone(), !track_aac.is_empty(), move |mix, pts| {
                let send = |p: MediaPacket| {
                    for t in taps.lock().iter() {
                        let _ = t.send(p.clone());
                    }
                    let _ = audio_tx.send(p);
                };
                for f in aac.encode(&mix.main, pts, block)? {
                    send(MediaPacket { kind: PacketKind::Audio, timestamp_ms: (f.pts_100ns / 10_000) as u32, keyframe: false, is_header: false, data: flv::aac_frame(&f.data) });
                }
                if vod_aac.is_none() && mix.any_live_only {
                    vod_aac = Some(AacEncoder::new(SAMPLE_RATE, CHANNELS as u32, audio_kbps)?);
                    log::info!("pista del VOD de Twitch: activa (sin las entradas «solo en directo»)");
                    send(MediaPacket {
                        kind: PacketKind::VodAudio,
                        timestamp_ms: (pts / 10_000) as u32,
                        keyframe: false,
                        is_header: true,
                        data: flv::vod_audio_header(SAMPLE_RATE, CHANNELS as u8),
                    });
                }
                if let Some(enc) = vod_aac.as_mut() {
                    for f in enc.encode(&mix.vod, pts, block)? {
                        send(MediaPacket {
                            kind: PacketKind::VodAudio,
                            timestamp_ms: (f.pts_100ns / 10_000) as u32,
                            keyframe: false,
                            is_header: false,
                            data: flv::vod_audio_frame(&f.data),
                        });
                    }
                }
                for (i, (name, enc)) in track_aac.iter_mut().enumerate() {
                    // Si la entrada no ha dado nada en este bloque (no está, o aún no suena), silencio.
                    let silence;
                    let pcm = match mix.per_input.iter().find(|(n, _)| n == name) {
                        Some((_, pcm)) => pcm,
                        None => {
                            silence = vec![0i16; mix.main.len()];
                            &silence
                        }
                    };
                    for f in enc.encode(pcm, pts, block)? {
                        send(MediaPacket {
                            kind: PacketKind::TrackAudio(i as u8),
                            timestamp_ms: (f.pts_100ns / 10_000) as u32,
                            keyframe: false,
                            is_header: false,
                            data: flv::aac_frame(&f.data),
                        });
                    }
                }
                Ok(())
            })?)
        };
        drop(tx);
        let out2 = outputs.clone();
        let router = std::thread::Builder::new().name("reparto".into()).spawn(move || route(rx, &out2))?;
        *guard = Some(Session {
            encoder: Some(encoder),
            stop_audio,
            mixer,
            router: Some(router),
            started,
            ring,
            converter,
            frame: 0,
            last_slot: -1,
            outputs: outputs.clone(),
            audio_taps,
            video_tx: Some(video_tx),
            track_names: track_names.clone(),
            codec: v.codec,
            record: None,
        });
        log::info!("tiempos: ensure_session {} ms", t_session.elapsed().as_millis());
        Ok(outputs)
    }

    /// Si la grabación va en otro códec o bitrate que la emisión, arranca su codificador aparte;
    /// si no, la grabación toma el vídeo de la emisión. Con una grabación en marcha no se toca
    /// nada; si solo está la repetición y los ajustes han cambiado, se cambia y empieza de nuevo
    /// (un archivo no puede mezclar vídeo de dos codificadores).
    fn ensure_record_video(&self, cfg: &Config) -> Result<()> {
        // None: no hay que cambiar nada.
        let change = |s: &Session| {
            let want = cfg.record_video_apart(s.codec);
            let same = s.outputs.recorder.lock().is_some() || s.record.as_ref().map(|r| (r.codec, r.kbps)) == want;
            (!same).then_some(want)
        };
        let (want, tx) = match self.session.lock().as_ref() {
            Some(s) => match change(s) {
                Some(want) => (want, s.video_tx.clone()),
                None => return Ok(()),
            },
            None => return Ok(()),
        };
        // Crear el codificador tarda decenas de ms: sin el cerrojo, para no frenar el directo.
        let new = match want {
            None => None,
            Some((codec, kbps)) => {
                let tx = tx.context("la sesión se está cerrando")?;
                let size = {
                    let c = self.compositor.lock();
                    (c.width, c.height)
                };
                let VideoPipeline { converter, ring, encoder } = video_pipeline(&self.gpu(), size, cfg.video.fps, kbps, MAIN_RING, codec, PacketKind::RecordVideo, tx.clone())
                    .with_context(|| format!("codificador {} de la grabación", codec.label()))?;
                log::info!("grabación en {} a {kbps} kbps con su propio codificador ({})", codec.label(), encoder.name);
                Some(RecordVideo { encoder: Some(encoder), ring, converter, frame: 0, codec, kbps, video_tx: Some(tx) })
            }
        };
        let mut guard = self.session.lock();
        let Some(s) = guard.as_mut().filter(|s| change(s) == Some(want)) else {
            // Otro hilo lo cambió entretanto: sobra este.
            drop(guard);
            if let Some(e) = new.and_then(|mut r| r.encoder.take()) {
                e.stop();
            }
            return Ok(());
        };
        s.outputs.record_video_apart.store(new.is_some(), Ordering::Relaxed);
        if let Some(e) = std::mem::replace(&mut s.record, new).and_then(|mut r| r.encoder.take()) {
            e.stop();
        }
        s.outputs.forget_record_header();
        if let Some(r) = s.outputs.replay.lock().as_mut() {
            r.clear();
            log::info!("la repetición empieza de nuevo: ha cambiado el códec o el bitrate de la grabación");
        }
        Ok(())
    }

    /// Para el codificador aparte de la grabación si ya no hay grabación ni repetición.
    fn end_record_video_if_idle(&self) {
        let mut guard = self.session.lock();
        let Some(s) = guard.as_mut() else { return };
        if s.outputs.recorder.lock().is_some() || s.outputs.replay.lock().is_some() {
            return;
        }
        s.outputs.record_video_apart.store(false, Ordering::Relaxed);
        if let Some(e) = s.record.take().and_then(|mut r| r.encoder.take()) {
            e.stop();
        }
        s.outputs.forget_record_header();
    }

    fn end_session_if_idle(&self) {
        let mut guard = self.session.lock();
        let idle = guard.as_ref().is_some_and(|s| s.outputs.broadcaster.read().is_none() && s.outputs.recorder.lock().is_none() && s.outputs.replay.lock().is_none());
        if !idle {
            return;
        }
        let mut s = guard.take().unwrap();
        drop(guard);
        s.stop_audio.store(true, Ordering::Relaxed);
        let t = Instant::now();
        if let Some(m) = s.mixer.take() {
            crate::threads::join_timeout(m, Duration::from_secs(3), "mezclador");
        }
        let mixer_ms = t.elapsed().as_millis();
        let t = Instant::now();
        if let Some(e) = s.encoder.take() {
            e.stop();
        }
        if let Some(mut r) = s.record.take() {
            if let Some(e) = r.encoder.take() {
                e.stop();
            }
            r.video_tx = None;
        }
        // Sin el último emisor de vídeo, el reparto termina.
        s.video_tx = None;
        let encoder_ms = t.elapsed().as_millis();
        let t = Instant::now();
        if let Some(r) = s.router.take() {
            crate::threads::join_timeout(r, Duration::from_secs(5), "reparto");
        }
        log::info!("tiempos: end_session_if_idle: mezclador {mixer_ms} ms, encoder.stop {encoder_ms} ms, reparto {} ms", t.elapsed().as_millis());
    }
}

/// Volumen, silencio, retraso, filtros y escucha de una entrada, en su búfer.
fn apply_input(buf: &audio::SourceBuffer, input: &crate::config::AudioInputConfig, monitor_separate: bool) {
    *buf.gain.lock() = db_to_gain(input.gain_db);
    buf.set_muted(input.muted);
    buf.delay_frames.store(audio::delay_frames(input.delay_ms), Ordering::Relaxed);
    buf.live_only.store(input.live_only, Ordering::Relaxed);
    *buf.label.lock() = input.name.clone();
    *buf.filters.lock() = input.filters;
    // El escritorio solo si se escucha por otra salida: si no, se oiría a sí mismo (lo que
    // suena por los cascos volvería a entrar).
    buf.monitor.store(input.monitor && (input.kind != AudioKind::Desktop || monitor_separate), Ordering::Relaxed);
}

fn input_label(kind: &AudioKind) -> String {
    match kind {
        AudioKind::Mic { device } => audio::Input::Mic(device.clone()).label(),
        AudioKind::Desktop => audio::Input::Desktop.label(),
        AudioKind::App { exe } => audio::Input::App(exe.clone()).label(),
        AudioKind::Web => audio::Input::Process(0).label(),
        AudioKind::Media { source } => format!("multimedia {source}"),
    }
}

/// Como `route`, pero con los tiempos contados desde `base_ms` (lo de antes se tira): para
/// una emisión que empieza con la sesión ya en marcha.
fn route_from(rx: Receiver<MediaPacket>, outputs: &Outputs, base_ms: u32) {
    let (tx, inner) = unbounded();
    let t = std::thread::spawn(move || {
        for mut p in rx {
            if !p.is_header {
                if p.timestamp_ms < base_ms {
                    continue;
                }
                p.timestamp_ms -= base_ms;
            } else {
                p.timestamp_ms = p.timestamp_ms.saturating_sub(base_ms);
            }
            if tx.send(p).is_err() {
                break;
            }
        }
    });
    route(inner, outputs);
    let _ = t.join();
}

/// Reparte cada paquete a la emisión y a la grabación. No sale nada hasta la primera cabecera AVC.
fn route(rx: Receiver<MediaPacket>, outputs: &Outputs) {
    let mut have_video_header = false;
    let mut local = LocalAudio::default();
    for p in rx {
        // La cabecera de la pista del VOD se guarda para los destinos que empiecen después y va
        // ya a los que hay (suele llegar antes que el primer frame de vídeo).
        if p.kind == PacketKind::VodAudio && p.is_header {
            {
                let mut h = outputs.headers.lock();
                h.retain(|x| x.kind != PacketKind::VodAudio);
                h.push(p.clone());
            }
            if let Some(b) = outputs.broadcaster.read().as_ref() {
                b.push(&p);
            }
            continue;
        }
        if p.kind == PacketKind::Video && p.is_header {
            have_video_header = true;
            let mut h = outputs.headers.lock();
            h.retain(|x| x.kind != PacketKind::Video);
            h.push(p.clone());
        } else if !have_video_header {
            continue;
        }
        if !p.is_header {
            match p.kind {
                PacketKind::Video => outputs.last_video_ms.store(p.timestamp_ms as i64, Ordering::Relaxed),
                PacketKind::Audio => outputs.last_audio_ms.store(p.timestamp_ms as i64, Ordering::Relaxed),
                _ => {}
            }
        }
        if p.kind == PacketKind::RecordVideo && p.is_header {
            let mut h = outputs.headers.lock();
            h.retain(|x| x.kind != PacketKind::RecordVideo);
            h.push(p.clone());
        }
        if let Some(b) = outputs.broadcaster.read().as_ref() {
            b.push(&p);
        }
        let Some(local) = local.pick(&p, outputs.record_vod.load(Ordering::Relaxed), outputs.record_video_apart.load(Ordering::Relaxed)) else { continue };
        if let Some(r) = outputs.recorder.lock().as_ref() {
            r.push(&local);
        }
        if let Some(r) = outputs.replay.lock().as_mut() {
            r.push(&local);
        }
    }
}

/// Qué audio va a la grabación y la repetición: el completo o, si se pide y existe, el del VOD
/// (convertido a audio normal). Al empezar la pista del VOD se salta su primer bloque, que es
/// el mismo momento que el último del completo ya grabado.
#[derive(Default)]
struct LocalAudio {
    vod_started: bool,
}

impl LocalAudio {
    /// `video_apart`: el vídeo de la grabación es el del codificador aparte (`RecordVideo`).
    fn pick(&mut self, p: &MediaPacket, record_vod: bool, video_apart: bool) -> Option<MediaPacket> {
        match p.kind {
            PacketKind::Video if video_apart => None,
            PacketKind::RecordVideo if !video_apart => None,
            PacketKind::RecordVideo => Some(MediaPacket { kind: PacketKind::Video, ..p.clone() }),
            PacketKind::VodAudio if p.is_header => None,
            PacketKind::VodAudio => {
                let first = !self.vod_started;
                self.vod_started = true;
                (record_vod && !first).then(|| flv::vod_to_plain(p)).flatten()
            }
            PacketKind::Audio if !p.is_header && record_vod && self.vod_started => None,
            _ => Some(p.clone()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(state: DestState, failure: Option<&str>) -> DestStatus {
        DestStatus {
            name: "Twitch".into(),
            state: Mutex::new(state),
            bytes_sent: AtomicU64::new(1000),
            dropped_frames: AtomicU64::new(2),
            reconnects: AtomicU64::new(1),
            failure: Mutex::new(failure.map(str::to_owned)),
        }
    }

    /// Con un fallo apuntado, antes se bloqueaba para siempre (el test no terminaba).
    /// Un «archivo» que se abre pero nunca contesta, como un disco de red colgado: una tubería sin
    /// nadie que escriba. Al soltarla, las lecturas pendientes dan error.
    struct StuckFile(windows::Win32::Foundation::HANDLE, String);

    impl StuckFile {
        fn new(name: &str) -> Self {
            #[link(name = "kernel32")]
            unsafe extern "system" {
                fn CreateNamedPipeW(name: *const u16, open: u32, mode: u32, max: u32, out: u32, inp: u32, timeout: u32, sec: *const std::ffi::c_void) -> isize;
            }
            let path = format!(r"\\.\pipe\streamingo-prueba-{name}-{}", std::process::id());
            let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
            // Solo de salida (2), de bytes, con sitio para varias conexiones.
            let h = unsafe { CreateNamedPipeW(wide.as_ptr(), 2, 0, 4, 64, 64, 0, std::ptr::null()) };
            assert_ne!(h, -1);
            Self(windows::Win32::Foundation::HANDLE(h as *mut _), path)
        }
    }

    impl Drop for StuckFile {
        fn drop(&mut self) {
            let _ = unsafe { windows::Win32::Foundation::CloseHandle(self.0) };
        }
    }

    #[test]
    fn un_disco_que_no_contesta_no_para_el_video() {
        let (text, lut) = (StuckFile::new("texto"), StuckFile::new("lut"));
        let ok = std::env::temp_dir().join(format!("streamingo-texto-{}.txt", std::process::id()));
        std::fs::write(&ok, "hola").unwrap();
        let from_file = |name: &str, file: String| crate::config::SourceConfig {
            name: name.into(),
            kind: SourceKind::Text { text: String::new(), file: Some(file), style: Default::default(), width: 64, height: 32 },
            delay_ms: 0,
        };
        let color = |name: &str| crate::config::SourceConfig { name: name.into(), kind: SourceKind::Color { bgra: [0, 0, 255, 255] }, delay_ms: 0 };
        let item = |source: &str| -> SceneItem { serde_json::from_value(serde_json::json!({"source": source, "x": 0, "y": 0, "w": 32, "h": 32})).unwrap() };
        let mut filtered = item("Con tabla");
        filtered.filters.lut = Some(crate::compositor::Lut { path: lut.1.clone(), amount: 1.0 });
        let mut cfg = Config {
            sources: vec![from_file("Colgado", text.1.clone()), from_file("Bueno", ok.to_string_lossy().into_owned()), color("Fondo"), color("Con tabla")],
            scenes: vec![crate::config::Scene {
                name: "S".into(),
                items: vec![item("Fondo"), filtered, item("Colgado"), item("Bueno")],
                vertical: false,
                pair: None,
                group: false,
            }],
            current_scene: "S".into(),
            ..Config::default()
        };
        cfg.audio.inputs.clear();
        (cfg.video.width, cfg.video.height, cfg.video.fps) = (64, 64, 30);
        let t = Instant::now();
        let engine = Engine::start(cfg).unwrap();
        // Espera un momento, no lo que tarde el disco. (La gráfica por programa de la CI va lenta.)
        assert!(t.elapsed() < Duration::from_secs(12), "{:?}", t.elapsed());
        let open = |n: &str| engine.inner.sources.read().contains_key(n);
        assert!(open("Bueno") && open("Fondo") && !open("Colgado"));
        // El vídeo sigue dibujando, sin lo que aún no tiene su tabla de color.
        let drawn = |scene: &str| engine.inner.scene_items(&engine.config(), scene, &engine.inner.sources.read(), 0.0, None).len();
        assert_eq!(drawn("S"), 2);
        let before = engine.inner.gpu_generation.load(Ordering::Relaxed);
        let t = Instant::now();
        engine.inner.tick(&mut 0).unwrap();
        engine.inner.open_missing_sources(Duration::ZERO);
        assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
        assert_eq!(engine.inner.opening.lock().len(), 1, "no se abre dos veces lo que ya se está abriendo");
        // Con el archivo cambiado, lo que llegue tarde del viejo se tira.
        let good = ok.to_string_lossy().into_owned();
        engine.update_config_with(|c| c.sources[0] = from_file("Colgado", good.clone()), false).unwrap();
        let wait_for = |what: &str, f: &dyn Fn() -> bool| {
            let t = Instant::now();
            while !f() {
                assert!(t.elapsed() < Duration::from_secs(10), "{what}");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        wait_for("se abre el nuevo", &|| open("Colgado"));
        // La tabla que no se pudo leer deja de esperarse: el elemento sale sin ella.
        drop(lut);
        wait_for("sale sin su tabla", &|| drawn("S") == 4);
        drop(text);
        std::thread::sleep(Duration::from_millis(50));
        assert!(open("Colgado") && engine.source_error("Colgado").is_none());
        assert_eq!(engine.inner.gpu_generation.load(Ordering::Relaxed), before);
        engine.shutdown();
        let _ = std::fs::remove_file(ok);
    }

    #[test]
    fn la_grabacion_coge_el_audio_del_vod_si_se_pide() {
        let pkt = |kind, ts, header, data: &[u8]| MediaPacket { kind, timestamp_ms: ts, keyframe: false, is_header: header, data: bytes::Bytes::copy_from_slice(data) };
        let audio = |ts| pkt(PacketKind::Audio, ts, false, &[0xAF, 1, 7]);
        let vod = |ts| pkt(PacketKind::VodAudio, ts, false, &flv::vod_audio_frame(&[9]));
        // Sin pedirlo: siempre el completo; la pista del VOD no se graba.
        let mut l = LocalAudio::default();
        assert!(l.pick(&audio(0), false, false).is_some());
        assert!(l.pick(&vod(0), false, false).is_none());
        assert!(l.pick(&audio(21), false, false).is_some());
        // Pidiéndolo: el completo hasta que empieza la pista del VOD; su primer bloque se salta
        // (ese momento ya está grabado del completo) y desde ahí solo el VOD, como audio normal.
        let mut l = LocalAudio::default();
        assert!(l.pick(&audio(0), true, false).is_some());
        assert!(l.pick(&pkt(PacketKind::VodAudio, 0, true, &flv::vod_audio_header(48000, 2)), true, false).is_none());
        assert!(l.pick(&vod(0), true, false).is_none());
        assert!(l.pick(&audio(21), true, false).is_none());
        let p = l.pick(&vod(21), true, false).unwrap();
        assert_eq!((p.kind, p.timestamp_ms, &p.data[..]), (PacketKind::Audio, 21, &[0xAF, 1, 9][..]));
        // El vídeo pasa siempre.
        assert!(l.pick(&pkt(PacketKind::Video, 21, false, &[0x27]), true, false).is_some());
        // Con la grabación en otro códec: el vídeo de la emisión no va a la grabación y el
        // del codificador aparte entra como vídeo normal.
        assert!(l.pick(&pkt(PacketKind::Video, 21, false, &[0x27]), true, true).is_none());
        assert!(l.pick(&pkt(PacketKind::RecordVideo, 21, false, &[0xA3]), true, false).is_none());
        let r = l.pick(&pkt(PacketKind::RecordVideo, 21, false, &[0xA3]), true, true).unwrap();
        assert_eq!(r.kind, PacketKind::Video);
    }

    #[test]
    fn resumen_del_destino_sin_interbloqueo() {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let caido = dest_summary(&status(DestState::Stopped, Some("roto")));
            let vivo = dest_summary(&status(DestState::Live, None));
            let _ = tx.send((caido, vivo));
        });
        let (caido, vivo) = rx.recv_timeout(Duration::from_secs(5)).expect("dest_summary se ha bloqueado");
        assert_eq!(caido.state, "caído por un fallo inesperado (roto)");
        assert_eq!(caido.failure.as_deref(), Some("roto"));
        assert_eq!((vivo.state.as_str(), vivo.failure, vivo.bytes_sent, vivo.dropped_frames, vivo.reconnects), ("en directo", None, 1000, 2, 1));
        // Los cerrojos quedan libres.
        let st = status(DestState::Live, Some("x"));
        dest_summary(&st);
        assert!(st.failure.try_lock().is_some() && st.state.try_lock().is_some());
    }

    #[test]
    fn un_error_repetido_no_llena_el_registro() {
        let mut r = RepeatedLog::new("prueba");
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        assert!(r.report_at("fallo", t0));
        // 60 por segundo durante casi 10 s: ninguno más.
        assert!((1..600).all(|i| !r.report_at("fallo", at(i * 16))));
        assert_eq!(r.repeats, 599);
        // Pasados 10 s se vuelve a escribir (con la cuenta) y se empieza de cero.
        assert!(r.report_at("fallo", at(10_001)));
        assert_eq!(r.repeats, 0);
        // Un error distinto se escribe al momento.
        assert!(r.report_at("otro", at(10_002)));
    }
}
