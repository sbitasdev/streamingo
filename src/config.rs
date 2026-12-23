//! Configuración: escenas, fuentes, audio y destinos, en `%APPDATA%\Streamingo\config.json`.
//! Las claves de emisión no van aquí: ver `secrets.rs`.

use crate::compositor::{Crop, Filters, Rect};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Config {
    pub video: VideoSettings,
    pub audio: AudioSettings,
    pub sources: Vec<SourceConfig>,
    pub scenes: Vec<Scene>,
    pub current_scene: String,
    pub destinations: Vec<DestinationConfig>,
    pub recording: RecordingSettings,
    pub chat: ChatSettings,
    /// Atajos de teclado globales.
    pub hotkeys: Vec<crate::hotkeys::Hotkey>,
    /// Lienzo vertical (9:16) para TikTok, Shorts…: sus escenas llevan `vertical: true`.
    pub vertical: VerticalSettings,
    /// Cambiar de escena sola al abrir o cerrar un programa (el juego, su lanzador…).
    pub auto_scenes: AutoScenes,
    /// Retardo de la emisión en segundos (0 = sin retardo), contra el «stream sniping». La
    /// grabación y la repetición no se retrasan.
    #[serde(skip_serializing_if = "is_zero")]
    pub stream_delay_secs: u32,
    /// La colección de escenas activa (ver `collections.rs`).
    #[serde(default = "default_collection")]
    pub collection: String,
    /// El perfil de uso activo (ver `profiles.rs`).
    #[serde(default = "default_profile")]
    pub profile: String,
    /// Idioma de la interfaz: "es", "en" o ninguno (el de Windows). Cuenta al abrir Streamingo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// Mando externo: el servidor obs-websocket para el deck y las herramientas de OBS.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub obs_websocket: bool,
    /// Alertas en pantalla (seguidores, subs, bits, raids, Kicks…): ver `alerts.rs`.
    #[serde(default, skip_serializing_if = "crate::alerts::AlertsConfig::is_default")]
    pub alerts: crate::alerts::AlertsConfig,
}

fn is_true(v: &bool) -> bool {
    *v
}

fn default_collection() -> String {
    crate::collections::DEFAULT.to_owned()
}

fn default_profile() -> String {
    crate::profiles::DEFAULT.to_owned()
}

/// Escenas automáticas (ver `autoscene.rs`).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AutoScenes {
    pub enabled: bool,
    /// En orden: gana la primera cuyo programa está abierto.
    pub rules: Vec<AutoSceneRule>,
    /// Escena a la que volver cuando ya no hay abierto ningún programa de las reglas.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AutoSceneRule {
    /// Ejecutable, como «League of Legends.exe».
    pub exe: String,
    pub scene: String,
}

/// Segunda emisión en vertical: su tamaño, su bitrate y la escena vertical que sale.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct VerticalSettings {
    pub width: u32,
    pub height: u32,
    pub kbps: u32,
    /// La escena vertical en directo (None = la primera vertical).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scene: Option<String>,
}

impl Default for VerticalSettings {
    fn default() -> Self {
        Self { width: 1080, height: 1920, kbps: 4500, scene: None }
    }
}

/// Canales cuyo chat se muestra en la interfaz (solo lectura, sin cuentas).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ChatSettings {
    pub twitch: Option<String>,
    pub kick: Option<String>,
    /// Si la API de Kick no responde, el id del chatroom puesto a mano.
    pub kick_chatroom_id: Option<u64>,
    pub kick_pusher_key: String,
    /// Puerto local de la página de chat en pantalla (http://127.0.0.1:PUERTO/chat).
    pub overlay_port: u16,
    /// Para escribir en el chat: «client id» de tu aplicación pública de Twitch
    /// (dev.twitch.tv/console) y de tu aplicación de Kick (kick.com/settings/developer).
    /// No son secretos; la clave secreta de Kick y las sesiones van cifradas en secrets.bin.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub twitch_client_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kick_client_id: Option<String>,
    /// Puerto de la dirección de vuelta de Kick: http://localhost:PUERTO/callback.
    pub kick_redirect_port: u16,
    /// Dónde se escribe: "ambos", "twitch" o "kick".
    pub send_to: String,
}

impl Default for ChatSettings {
    fn default() -> Self {
        Self {
            twitch: None,
            kick: None,
            kick_chatroom_id: None,
            kick_pusher_key: "34bf7a0ff419a2a775b9".into(),
            overlay_port: crate::overlay::DEFAULT_PORT,
            twitch_client_id: None,
            kick_client_id: None,
            kick_redirect_port: 4467,
            send_to: "ambos".into(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct VideoSettings {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub kbps: u32,
    /// Bajar el bitrate solo si la conexión no da abasto (y volver a subirlo después).
    pub adaptive: bool,
    /// Duración de la transición al cambiar de escena, en milisegundos (0 = corte seco).
    pub transition_ms: u32,
    /// Corte, fundido, deslizar o barrido.
    pub transition: crate::transition::TransitionKind,
    /// Hacia dónde se mueve la imagen al deslizar o en el barrido.
    pub transition_dir: crate::transition::Direction,
    /// El vídeo de la transición «stinger» y cuándo cambia la escena.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stinger: Option<Stinger>,
    /// Códec de la emisión. Twitch y Kick solo aceptan H.264; HEVC y AV1 van por Enhanced
    /// RTMP (YouTube, por ejemplo).
    #[serde(default, skip_serializing_if = "VideoCodec::is_h264")]
    pub codec: VideoCodec,
}

/// Códec de vídeo. HEVC y AV1 solo si la gráfica los codifica.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VideoCodec {
    #[default]
    H264,
    Hevc,
    Av1,
}

impl VideoCodec {
    pub const ALL: [VideoCodec; 3] = [VideoCodec::H264, VideoCodec::Hevc, VideoCodec::Av1];

    pub fn is_h264(&self) -> bool {
        *self == VideoCodec::H264
    }

    pub fn label(self) -> &'static str {
        match self {
            VideoCodec::H264 => "H.264",
            VideoCodec::Hevc => "HEVC (H.265)",
            VideoCodec::Av1 => "AV1",
        }
    }

    /// Identificador de Enhanced RTMP y del MP4 (`None` en H.264, que va por el FLV de siempre).
    pub fn fourcc(self) -> Option<[u8; 4]> {
        match self {
            VideoCodec::H264 => None,
            VideoCodec::Hevc => Some(*b"hvc1"),
            VideoCodec::Av1 => Some(*b"av01"),
        }
    }
}

/// Pasa a `rtmps://` las direcciones de los servicios que lo admiten (hasta la 1.9.0 las de
/// Twitch y YouTube iban sin cifrar).
pub fn secure_destinations(list: &mut [DestinationConfig]) {
    for d in list {
        d.url = crate::rtmp::secure_url(&d.url);
    }
}

/// Twitch y Kick no aceptan HEVC ni AV1 en su servidor normal.
pub fn h264_only(url: &str) -> bool {
    let u = url.to_ascii_lowercase();
    u.contains("twitch.tv") || u.contains("kick.com") || u.contains("live-video.net")
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Stinger {
    pub path: String,
    /// Punto de corte: a los cuántos ms del vídeo cambia la escena por debajo.
    pub cut_ms: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AudioSettings {
    pub kbps: u32,
    pub inputs: Vec<AudioInputConfig>,
    /// Salida por la que se escucha (id o parte del nombre); sin ella, la predeterminada.
    /// Si es otra que la predeterminada, también se puede escuchar el sonido del escritorio.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub monitor_device: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AudioKind {
    /// `device`: id o parte del nombre; sin él, el micro predeterminado de Windows.
    Mic {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        device: Option<String>,
    },
    Desktop,
    App {
        exe: String,
    },
    /// El sonido de las fuentes web (alertas, música de los overlays).
    Web,
    /// El sonido de una fuente multimedia (vídeo o audio de un archivo).
    Media {
        source: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AudioInputConfig {
    pub name: String,
    #[serde(flatten)]
    pub kind: AudioKind,
    #[serde(default)]
    pub gain_db: f32,
    #[serde(default)]
    pub muted: bool,
    /// Retraso en milisegundos (como «Desfase de sincronización» de OBS), para cuadrar
    /// el micro con la cámara. Máximo 2000.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub delay_ms: u32,
    /// Puerta de ruido y compresor.
    #[serde(default, skip_serializing_if = "crate::audio_fx::AudioFilters::is_empty")]
    pub filters: crate::audio_fx::AudioFilters,
    /// Escuchar esta entrada por los cascos (la salida de audio predeterminada).
    #[serde(default, skip_serializing_if = "is_false")]
    pub monitor: bool,
    /// Solo en directo: no va a la pista del VOD de Twitch ni a la grabación (la música con
    /// derechos, para que no silencien el vídeo).
    #[serde(default, skip_serializing_if = "is_false")]
    pub live_only: bool,
}

fn is_false(v: &bool) -> bool {
    !v
}

fn is_zero(v: &u32) -> bool {
    *v == 0
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SourceKind {
    /// Monitor por índice (0 = principal).
    Monitor {
        index: usize,
    },
    /// Ventana de un programa («algo.exe», entero) o con ese texto en el título.
    Window {
        matches: String,
    },
    Camera {
        device: Option<String>,
    },
    Image {
        path: String,
    },
    Color {
        bgra: [u8; 4],
    },
    Web {
        url: String,
        width: u32,
        height: u32,
        /// CSS que se inyecta en la página (el "CSS personalizado" de OBS).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        css: Option<String>,
        /// Como «apagar la fuente cuando no está visible» de OBS: solo existe mientras
        /// se ve en la escena activa (ahorra memoria y conexiones).
        #[serde(default)]
        shutdown: bool,
    },
    /// Vídeo o audio de un archivo (mp4, mkv, mov, webm, mp3…). Solo suena y se mueve
    /// mientras se ve en la escena activa, y empieza desde el principio cada vez que
    /// aparece (como «Reiniciar cuando se active» de OBS). Su sonido es la entrada de
    /// audio `AudioKind::Media` con su nombre.
    Media {
        path: String,
        #[serde(default = "yes")]
        looping: bool,
    },
    /// Otra escena entera, como una fuente más (la «Cámara» con su marco que se usa en
    /// varias escenas): se cambia una vez y cambia en todas. Mide lo mismo que el lienzo.
    Scene {
        scene: String,
    },
    /// Presentación de imágenes: archivos o carpetas (todas sus imágenes), una cada
    /// `interval_ms`, encajadas en una caja de `width`×`height`. Como las multimedia,
    /// solo avanza mientras se ve y empieza de nuevo al aparecer.
    Slideshow {
        files: Vec<String>,
        #[serde(default = "slide_ms")]
        interval_ms: u32,
        #[serde(default = "yes")]
        looping: bool,
        #[serde(default)]
        random: bool,
        width: u32,
        height: u32,
    },
    /// Texto escrito o leído de un archivo (se vuelve a leer cuando cambia), dentro de
    /// una caja fija de `width`×`height`: si el texto crece no se estira, se parte en líneas.
    Text {
        #[serde(default)]
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<String>,
        #[serde(flatten)]
        style: crate::text::TextStyle,
        width: u32,
        height: u32,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SourceConfig {
    pub name: String,
    #[serde(flatten)]
    pub kind: SourceKind,
    /// Retardo de la imagen en milisegundos (como el filtro «Retraso de renderizado» de OBS),
    /// para cuadrar una cámara que va adelantada respecto al juego o al audio. Máximo 2000.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub delay_ms: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Scene {
    pub name: String,
    pub items: Vec<SceneItem>,
    /// Escena del lienzo vertical (sus coordenadas son las de ese lienzo).
    #[serde(default, skip_serializing_if = "is_false")]
    pub vertical: bool,
    /// En una vertical: la escena horizontal con la que va. Al poner esa, sale también esta
    /// en vertical (la misma escena en los dos formatos).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pair: Option<String>,
    /// Un grupo de fuentes: una escena interna, puesta dentro de otra como un solo elemento.
    /// No sale en la lista de escenas.
    #[serde(default, skip_serializing_if = "is_false")]
    pub group: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SceneItem {
    pub source: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    #[serde(default)]
    pub crop: [u32; 4],
    #[serde(default = "one")]
    pub opacity: f32,
    #[serde(default = "yes")]
    pub visible: bool,
    #[serde(default, skip_serializing_if = "Filters::is_neutral")]
    pub filters: Filters,
    /// Giro en grados, en sentido horario, alrededor del centro.
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub rotation: f32,
    /// Volteo horizontal (espejo) y vertical.
    #[serde(default, skip_serializing_if = "is_false")]
    pub flip_h: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub flip_v: bool,
    /// Fundido al mostrar u ocultar el elemento, en milisegundos (0 = de golpe).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub fade_ms: u32,
}

fn is_zero_f32(v: &f32) -> bool {
    *v == 0.0
}

fn one() -> f32 {
    1.0
}

fn slide_ms() -> u32 {
    8000
}

fn yes() -> bool {
    true
}

impl SceneItem {
    pub fn rect(&self) -> Rect {
        Rect { x: self.x, y: self.y, w: self.w, h: self.h }
    }

    pub fn crop(&self) -> Crop {
        let [left, top, right, bottom] = self.crop;
        Crop { left, top, right, bottom }
    }

    pub fn xform(&self) -> crate::compositor::Xform {
        crate::compositor::Xform { rotation: self.rotation, flip_h: self.flip_h, flip_v: self.flip_v, pivot: None, time: 0.0 }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct DestinationConfig {
    pub name: String,
    pub url: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Recibe la emisión vertical en vez de la horizontal.
    #[serde(default, skip_serializing_if = "is_false")]
    pub vertical: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct RecordingSettings {
    pub folder: String,
    /// Segundos que guarda la repetición instantánea.
    pub replay_secs: u32,
    /// Activar la repetición sola al empezar el directo (solo gasta memoria: ~25 MB a 6000 kbps).
    pub replay_with_stream: bool,
    /// Grabar también el lienzo vertical, en otro archivo «… (vertical).mp4».
    #[serde(default, skip_serializing_if = "is_false")]
    pub vertical: bool,
    /// La grabación y la repetición sin las entradas «solo en directo» (como el VOD de Twitch).
    #[serde(default = "yes")]
    pub without_live_only: bool,
    /// Grabar además cada entrada de audio en su propia pista (para editar).
    #[serde(default, skip_serializing_if = "is_false")]
    pub separate_tracks: bool,
    /// Códec de la grabación y la repetición; sin él, el de la emisión. Si no coinciden, se
    /// codifica aparte mientras se graba.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codec: Option<VideoCodec>,
    /// Bitrate de la grabación y la repetición; sin él, el de la emisión. Con él se codifica
    /// aparte, así que tampoco baja si la conexión no da abasto.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kbps: Option<u32>,
}

impl Config {
    /// Códec y bitrate del codificador aparte de la grabación, si hace falta uno: en otro códec
    /// que `main` (el de la sesión) o con bitrate propio.
    pub fn record_video_apart(&self, main: VideoCodec) -> Option<(VideoCodec, u32)> {
        let codec = self.recording.codec.unwrap_or(self.video.codec);
        (codec != main || self.recording.kbps.is_some()).then(|| (codec, self.recording.kbps.unwrap_or(self.video.kbps)))
    }
}

impl Default for VideoSettings {
    fn default() -> Self {
        Self {
            width: 1920,
            height: 1080,
            fps: 60,
            kbps: 6000,
            adaptive: true,
            transition_ms: 300,
            transition: Default::default(),
            transition_dir: Default::default(),
            stinger: None,
            codec: VideoCodec::H264,
        }
    }
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self {
            kbps: 160,
            inputs: vec![AudioInputConfig {
                name: "Micro".into(),
                kind: AudioKind::Mic { device: None },
                gain_db: 0.0,
                muted: false,
                delay_ms: 0,
                filters: Default::default(),
                monitor: false,
                live_only: false,
            }],
            monitor_device: None,
        }
    }
}

impl Default for RecordingSettings {
    fn default() -> Self {
        let videos = std::env::var("USERPROFILE").map(|p| format!("{p}\\Videos")).unwrap_or_else(|_| ".".into());
        Self { folder: videos, replay_secs: 30, replay_with_stream: true, vertical: false, without_live_only: true, separate_tracks: false, codec: None, kbps: None }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            video: VideoSettings::default(),
            audio: AudioSettings::default(),
            sources: vec![SourceConfig { name: "Pantalla".into(), kind: SourceKind::Monitor { index: 0 }, delay_ms: 0 }],
            scenes: vec![Scene {
                name: "Escena".into(),
                items: vec![SceneItem {
                    source: "Pantalla".into(),
                    x: 0.0,
                    y: 0.0,
                    w: 1920.0,
                    h: 1080.0,
                    crop: [0; 4],
                    opacity: 1.0,
                    visible: true,
                    filters: Filters::default(),
                    rotation: 0.0,
                    flip_h: false,
                    flip_v: false,
                    fade_ms: 0,
                }],
                vertical: false,
                pair: None,
                group: false,
            }],
            current_scene: "Escena".into(),
            destinations: vec![
                DestinationConfig { name: "Twitch".into(), url: "rtmps://live.twitch.tv/app".into(), enabled: true, vertical: false },
                DestinationConfig { name: "Kick".into(), url: "rtmps://fa723fc1b171.global-contribute.live-video.net/app".into(), enabled: false, vertical: false },
            ],
            recording: RecordingSettings::default(),
            chat: ChatSettings::default(),
            hotkeys: Vec::new(),
            vertical: VerticalSettings::default(),
            auto_scenes: AutoScenes::default(),
            stream_delay_secs: 0,
            language: None,
            obs_websocket: true,
            collection: default_collection(),
            profile: default_profile(),
            alerts: crate::alerts::AlertsConfig::default(),
        }
    }
}

pub fn config_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("STREAMINGO_CONFIG_DIR") {
        return d.into();
    }
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| ".".into());
    base.join("Streamingo")
}

impl Config {
    pub fn load_from(path: &std::path::Path) -> Result<Self> {
        let text = std::fs::read_to_string(path).with_context(|| format!("no se pudo leer {}", path.display()))?;
        // Un editor que guarda con BOM (marca UTF-8 al principio) no debe romperla.
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        let mut cfg: Config = serde_json::from_str(text).with_context(|| format!("{} no es válido", path.display()))?;
        secure_destinations(&mut cfg.destinations);
        cfg.validate()?;
        Ok(cfg)
    }

    /// Carga la configuración; si no existe, crea la de por defecto.
    pub fn load() -> Result<Self> {
        let path = config_dir().join("config.json");
        if !path.exists() {
            let cfg = Config::default();
            cfg.save()?;
            return Ok(cfg);
        }
        Self::load_from(&path)
    }

    /// Copia diaria de config.json en `copias\` (se guardan las 10 últimas).
    pub fn backup_daily() -> Result<()> {
        Self::backup_daily_in(&config_dir(), &crate::engine::today())
    }

    fn backup_daily_in(dir: &std::path::Path, today: &str) -> Result<()> {
        let src = dir.join("config.json");
        if !src.exists() {
            return Ok(());
        }
        let backups = dir.join("copias");
        std::fs::create_dir_all(&backups)?;
        let dst = backups.join(format!("config-{today}.json"));
        if !dst.exists() {
            std::fs::copy(&src, &dst)?;
        }
        let mut all = Self::backups_in(dir);
        while all.len() > 10 {
            let _ = std::fs::remove_file(all.remove(all.len() - 1));
        }
        Ok(())
    }

    /// Copias de seguridad, la más nueva primero.
    fn backups_in(dir: &std::path::Path) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = std::fs::read_dir(dir.join("copias"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("config-") && n.ends_with(".json")))
            .collect();
        v.sort();
        v.reverse();
        v
    }

    /// Carga la configuración; si está dañada, aparta la dañada y usa la copia más nueva
    /// que funcione. Devuelve también un aviso para el usuario si pasó eso.
    pub fn load_or_recover() -> Result<(Self, Option<String>)> {
        if !config_dir().join("config.json").exists() {
            return Ok((Self::load()?, None));
        }
        Self::load_or_recover_in(&config_dir())
    }

    fn load_or_recover_in(dir: &std::path::Path) -> Result<(Self, Option<String>)> {
        let err = match Self::load_from(&dir.join("config.json")) {
            Ok(c) => return Ok((c, None)),
            Err(e) => e,
        };
        for b in Self::backups_in(dir) {
            if let Ok(c) = Self::load_from(&b) {
                let damaged = dir.join("config.dañada.json");
                let _ = std::fs::rename(dir.join("config.json"), &damaged);
                let tmp = dir.join("config.json.tmp");
                std::fs::write(&tmp, serde_json::to_string_pretty(&c)?)?;
                std::fs::rename(&tmp, dir.join("config.json"))?;
                let when = b.file_stem().and_then(|s| s.to_str()).unwrap_or("").trim_start_matches("config-").to_owned();
                return Ok((
                    c,
                    Some(format!("La configuración no se podía leer ({err:#}).\n\nSe ha recuperado la copia del {when}. La dañada se guardó como {}.", damaged.display())),
                ));
            }
        }
        Err(err)
    }

    /// Guarda de forma atómica (archivo temporal + renombrar): nunca queda a medias.
    pub fn save(&self) -> Result<()> {
        let dir = config_dir();
        std::fs::create_dir_all(&dir)?;
        let tmp = dir.join("config.json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        std::fs::rename(&tmp, dir.join("config.json"))?;
        Ok(())
    }

    pub fn validate(&self) -> Result<()> {
        for s in &self.scenes {
            for i in &s.items {
                if !self.sources.iter().any(|src| src.name == i.source) {
                    anyhow::bail!("la escena «{}» usa la fuente «{}», que no existe", s.name, i.source);
                }
            }
        }
        for s in &self.scenes {
            if self.nests(&s.name, &s.name, 0) {
                anyhow::bail!("la escena «{}» acaba conteniéndose a sí misma", s.name);
            }
        }
        if !self.scenes.iter().any(|s| s.name == self.current_scene) && !self.scenes.is_empty() {
            anyhow::bail!("la escena actual «{}» no existe", self.current_scene);
        }
        Ok(())
    }

    /// Si `scene` es una escena del lienzo vertical.
    pub fn is_vertical(&self, scene: &str) -> bool {
        self.scene(scene).is_some_and(|s| s.vertical)
    }

    /// Tamaño del lienzo en el que se coloca una escena.
    pub fn canvas_of(&self, scene: &str) -> (u32, u32) {
        if self.is_vertical(scene) { (self.vertical.width, self.vertical.height) } else { (self.video.width, self.video.height) }
    }

    /// Si `scene` es un grupo de fuentes (una escena interna que no sale por sí sola).
    pub fn is_group(&self, scene: &str) -> bool {
        self.scene(scene).is_some_and(|s| s.group)
    }

    /// La versión vertical de una escena horizontal, si tiene.
    pub fn paired_vertical(&self, horizontal: &str) -> Option<&str> {
        self.scenes.iter().find(|s| s.vertical && s.pair.as_deref() == Some(horizontal)).map(|s| s.name.as_str())
    }

    /// La escena vertical en directo: la elegida, o la primera vertical. None si no hay ninguna.
    pub fn vertical_program(&self) -> Option<&str> {
        self.vertical.scene.as_deref().filter(|s| self.is_vertical(s)).or_else(|| self.scenes.iter().find(|s| s.vertical).map(|s| s.name.as_str()))
    }

    /// Escenas que `scene` pone dentro como fuente (directamente).
    pub fn nested_scenes<'a>(&'a self, scene: &str) -> impl Iterator<Item = &'a str> + 'a {
        let items: Vec<&str> = self.scene(scene).map(|s| s.items.iter().map(|i| i.source.as_str()).collect()).unwrap_or_default();
        self.sources.iter().filter(move |s| items.contains(&s.name.as_str())).filter_map(|s| match &s.kind {
            SourceKind::Scene { scene } => Some(scene.as_str()),
            _ => None,
        })
    }

    /// Si `scene` contiene a `target` (a cualquier profundidad).
    pub fn nests(&self, scene: &str, target: &str, depth: u32) -> bool {
        depth < 16 && self.nested_scenes(scene).any(|n| n == target || self.nests(n, target, depth + 1))
    }

    pub fn scene(&self, name: &str) -> Option<&Scene> {
        self.scenes.iter().find(|s| s.name == name)
    }

    pub fn scene_mut(&mut self, name: &str) -> Option<&mut Scene> {
        self.scenes.iter_mut().find(|s| s.name == name)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn copias_y_recuperacion() {
        let dir = std::env::temp_dir().join(format!("streamingo-copias-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let good = serde_json::to_string(&Config::default()).unwrap();
        std::fs::write(dir.join("config.json"), &good).unwrap();
        // Doce días de copias: se quedan las 10 más nuevas.
        for d in 1..=12 {
            Config::backup_daily_in(&dir, &format!("2026-12-{d:02}")).unwrap();
        }
        let b = Config::backups_in(&dir);
        assert_eq!(b.len(), 10);
        assert!(b[0].ends_with("config-2026-12-12.json"));
        // Se estropea el archivo: se recupera la copia más nueva y se aparta el dañado.
        std::fs::write(dir.join("config.json"), "{ esto no es json").unwrap();
        let (cfg, msg) = Config::load_or_recover_in(&dir).unwrap();
        assert_eq!(cfg, Config::default());
        assert!(msg.unwrap().contains("2026-12-12"));
        assert!(dir.join("config.dañada.json").exists());
        assert!(Config::load_from(&dir.join("config.json")).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn micro_antiguo_y_concreto() {
        let old: AudioInputConfig = serde_json::from_str(r#"{"name":"Micro","kind":"mic"}"#).unwrap();
        assert_eq!(old.kind, AudioKind::Mic { device: None });
        let new: AudioInputConfig = serde_json::from_str(r#"{"name":"Micro","kind":"mic","device":"NVIDIA Broadcast"}"#).unwrap();
        assert_eq!(new.kind, AudioKind::Mic { device: Some("NVIDIA Broadcast".into()) });
        // Sin dispositivo no se escribe el campo: el JSON queda como antes.
        assert!(!serde_json::to_string(&old).unwrap().contains("device"));
    }

    use super::*;

    #[test]
    fn json_ida_y_vuelta() {
        let mut cfg = Config::default();
        cfg.sources.push(SourceConfig { name: "Cam".into(), kind: SourceKind::Camera { device: Some("NVIDIA".into()) }, delay_ms: 0 });
        cfg.audio.inputs.push(AudioInputConfig {
            name: "Juego".into(),
            kind: AudioKind::App { exe: "League of Legends.exe".into() },
            gain_db: -6.0,
            muted: false,
            delay_ms: 0,
            filters: Default::default(),
            monitor: false,
            live_only: false,
        });
        let text = serde_json::to_string_pretty(&cfg).unwrap();
        assert!(text.contains("\"kind\": \"camera\""));
        assert!(text.contains("\"exe\": \"League of Legends.exe\""));
        let back: Config = serde_json::from_str(&text).unwrap();
        assert_eq!(back, cfg);
    }

    #[test]
    fn campos_que_faltan_toman_su_valor_por_defecto() {
        let cfg: Config = serde_json::from_str(
            r#"{"sources":[{"name":"P","kind":"monitor","index":0}],
            "scenes":[{"name":"A","items":[{"source":"P","x":0,"y":0,"w":10,"h":10}]}],"current_scene":"A"}"#,
        )
        .unwrap();
        assert_eq!(cfg.video.fps, 60);
        assert_eq!(cfg.scenes[0].items[0].opacity, 1.0);
        assert!(cfg.scenes[0].items[0].visible);
        cfg.validate().unwrap();
    }

    #[test]
    fn detecta_fuentes_que_no_existen() {
        let mut cfg = Config::default();
        cfg.scenes[0].items[0].source = "Nada".into();
        assert!(cfg.validate().is_err());
    }
}
