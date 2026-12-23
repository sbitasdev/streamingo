//! Asistente de primer arranque: lo que elige el usuario (plataforma, micro, pantalla y
//! calidad) y cómo queda la configuración. Sin ventanas, para poder probarlo; la ventana
//! está en `ui/asistente.rs`.

use crate::compositor::Filters;
use crate::config::{AudioInputConfig, AudioKind, Config, DestinationConfig, Scene, SceneItem, SourceConfig, SourceKind};
use anyhow::{Result, bail};

/// Una plataforma conocida: su servidor, dónde se saca la clave y el bitrate máximo que admite.
pub struct Platform {
    pub name: &'static str,
    pub url: &'static str,
    pub key_help: &'static str,
    pub max_kbps: u32,
}

pub const PLATFORMS: [Platform; 3] = [
    Platform { name: "Twitch", url: "rtmps://live.twitch.tv/app", key_help: "dashboard.twitch.tv → Ajustes → Transmisión", max_kbps: 6000 },
    Platform { name: "Kick", url: "rtmps://fa723fc1b171.global-contribute.live-video.net/app", key_help: "kick.com → Panel de creador → Ajustes → Stream", max_kbps: 8000 },
    Platform { name: "YouTube", url: "rtmps://a.rtmps.youtube.com/live2", key_help: "studio.youtube.com → Emitir en directo", max_kbps: 9000 },
];

/// Una calidad de emisión: lienzo, fotogramas, bitrate y la subida que hace falta.
pub struct Preset {
    pub label: &'static str,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub kbps: u32,
}

pub const PRESETS: [Preset; 4] = [
    Preset { label: "1080p · 60 fps · 6000 kbps (necesita unos 8 Mbps de subida)", width: 1920, height: 1080, fps: 60, kbps: 6000 },
    Preset { label: "1080p · 30 fps · 4500 kbps (unos 6 Mbps de subida)", width: 1920, height: 1080, fps: 30, kbps: 4500 },
    Preset { label: "720p · 60 fps · 4500 kbps (unos 6 Mbps de subida)", width: 1280, height: 720, fps: 60, kbps: 4500 },
    Preset { label: "720p · 30 fps · 3000 kbps (unos 4 Mbps de subida)", width: 1280, height: 720, fps: 30, kbps: 3000 },
];

/// La calidad que se propone: 1080p60 salvo que la pantalla sea más pequeña que 1080p.
pub fn recommended_preset(monitor: (u32, u32)) -> usize {
    if monitor.1 >= 1080 { 0 } else { 2 }
}

/// Dónde se emite: una plataforma de `PLATFORMS` o un servidor propio.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Known(usize),
    Custom { name: String, url: String },
}

/// Lo que se ha elegido en el asistente.
#[derive(Clone, Debug, PartialEq)]
pub struct Choices {
    pub target: Target,
    /// Micro: None = el predeterminado de Windows; Some(id) = ese; y `no_mic` para ninguno.
    pub mic: Option<String>,
    pub no_mic: bool,
    pub desktop_audio: bool,
    /// Índice en `capture::monitors()` (0 = la principal) y su tamaño en píxeles.
    pub monitor: usize,
    pub monitor_size: (u32, u32),
    pub preset: usize,
}

impl Choices {
    /// Nombre del destino, que es también con el que se guarda su clave.
    pub fn destination_name(&self) -> String {
        match &self.target {
            Target::Known(i) => PLATFORMS[*i].name.to_owned(),
            Target::Custom { name, .. } => name.trim().to_owned(),
        }
    }

    /// La configuración inicial con lo elegido (parte de la de por defecto).
    pub fn build(&self) -> Result<Config> {
        let preset = PRESETS.get(self.preset).ok_or_else(|| anyhow::anyhow!("calidad desconocida"))?;
        let mut c = Config::default();
        c.video.width = preset.width;
        c.video.height = preset.height;
        c.video.fps = preset.fps;
        c.video.kbps = preset.kbps;

        // Destinos: el elegido, encendido y primero; las otras plataformas, apagadas, para
        // poder activarlas luego sin buscar su dirección.
        let chosen = match &self.target {
            Target::Known(i) => {
                let p = PLATFORMS.get(*i).ok_or_else(|| anyhow::anyhow!("plataforma desconocida"))?;
                c.video.kbps = c.video.kbps.min(p.max_kbps);
                DestinationConfig { name: p.name.into(), url: p.url.into(), enabled: true, vertical: false }
            }
            Target::Custom { name, url } => {
                let name = name.trim();
                let url = url.trim();
                if name.is_empty() {
                    bail!("Ponle un nombre al servidor.");
                }
                if !(url.starts_with("rtmp://") || url.starts_with("rtmps://")) {
                    bail!("La dirección del servidor tiene que empezar por rtmp:// o rtmps://");
                }
                DestinationConfig { name: name.into(), url: url.into(), enabled: true, vertical: false }
            }
        };
        let mut dests = vec![chosen];
        for p in &PLATFORMS {
            if !dests.iter().any(|d| d.name.eq_ignore_ascii_case(p.name)) {
                dests.push(DestinationConfig { name: p.name.into(), url: p.url.into(), enabled: false, vertical: false });
            }
        }
        c.destinations = dests;

        // Audio: el micro elegido y, si se quiere, el sonido del PC.
        let template = c.audio.inputs.first().cloned().unwrap_or(AudioInputConfig {
            name: crate::i18n::t("Micro").into_owned(),
            kind: AudioKind::Mic { device: None },
            gain_db: 0.0,
            muted: false,
            delay_ms: 0,
            filters: Default::default(),
            monitor: false,
            live_only: false,
        });
        c.audio.inputs.clear();
        if !self.no_mic {
            c.audio.inputs.push(AudioInputConfig { kind: AudioKind::Mic { device: self.mic.clone() }, ..template.clone() });
        }
        if self.desktop_audio {
            c.audio.inputs.push(AudioInputConfig { name: crate::i18n::t("Escritorio").into_owned(), kind: AudioKind::Desktop, ..template });
        }

        // Imagen: la pantalla elegida, encajada en el lienzo sin deformarla.
        let (x, y, w, h) = fit(self.monitor_size, (preset.width, preset.height));
        c.sources = vec![SourceConfig { name: crate::i18n::t("Pantalla").into_owned(), kind: SourceKind::Monitor { index: self.monitor }, delay_ms: 0 }];
        c.scenes = vec![Scene {
            name: crate::i18n::t("Escena").into_owned(),
            items: vec![SceneItem {
                source: crate::i18n::t("Pantalla").into_owned(),
                x,
                y,
                w,
                h,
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
        }];
        c.current_scene = crate::i18n::t("Escena").into_owned();
        c.validate()?;
        Ok(c)
    }
}

/// Encaja un rectángulo de tamaño `src` en `canvas` sin deformarlo, centrado.
pub fn fit(src: (u32, u32), canvas: (u32, u32)) -> (f32, f32, f32, f32) {
    let (sw, sh) = (src.0.max(1) as f32, src.1.max(1) as f32);
    let (cw, ch) = (canvas.0 as f32, canvas.1 as f32);
    let k = (cw / sw).min(ch / sh);
    let (w, h) = ((sw * k).round(), (sh * k).round());
    (((cw - w) / 2.0).round(), ((ch - h) / 2.0).round(), w, h)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choices() -> Choices {
        Choices { target: Target::Known(0), mic: None, no_mic: false, desktop_audio: true, monitor: 0, monitor_size: (1920, 1080), preset: 0 }
    }

    #[test]
    fn twitch_1080p60_con_micro_y_escritorio() {
        let c = choices().build().unwrap();
        assert_eq!((c.video.width, c.video.height, c.video.fps, c.video.kbps), (1920, 1080, 60, 6000));
        assert_eq!(c.destinations[0].name, "Twitch");
        assert!(c.destinations[0].enabled);
        assert!(c.destinations[1..].iter().all(|d| !d.enabled));
        assert_eq!(c.destinations.len(), 3);
        assert_eq!(c.audio.inputs.len(), 2);
        assert_eq!(c.audio.inputs[0].kind, AudioKind::Mic { device: None });
        assert_eq!(c.audio.inputs[1].kind, AudioKind::Desktop);
        let it = &c.scenes[0].items[0];
        assert_eq!((it.x, it.y, it.w, it.h), (0.0, 0.0, 1920.0, 1080.0));
    }

    #[test]
    fn el_bitrate_no_pasa_del_maximo_de_la_plataforma() {
        // Ninguna calidad pasa hoy de 6000, pero si se añade una, Twitch la recorta.
        for (i, p) in PLATFORMS.iter().enumerate() {
            for k in 0..PRESETS.len() {
                let c = Choices { target: Target::Known(i), preset: k, ..choices() }.build().unwrap();
                assert!(c.video.kbps <= p.max_kbps);
            }
        }
    }

    #[test]
    fn servidor_propio_y_sin_micro() {
        let ch = Choices {
            target: Target::Custom { name: " Mi servidor ".into(), url: " rtmp://192.168.1.10/live ".into() },
            no_mic: true,
            desktop_audio: false,
            preset: 3,
            ..choices()
        };
        let c = ch.build().unwrap();
        assert_eq!(ch.destination_name(), "Mi servidor");
        assert_eq!(c.destinations[0].url, "rtmp://192.168.1.10/live");
        assert_eq!(c.destinations.len(), 4);
        assert!(c.audio.inputs.is_empty());
        assert_eq!((c.video.width, c.video.height), (1280, 720));
    }

    #[test]
    fn un_servidor_sin_rtmp_no_vale() {
        let ch = Choices { target: Target::Custom { name: "X".into(), url: "http://x".into() }, ..choices() };
        assert!(ch.build().is_err());
        let ch = Choices { target: Target::Custom { name: " ".into(), url: "rtmp://x/app".into() }, ..choices() };
        assert!(ch.build().is_err());
    }

    #[test]
    fn una_pantalla_ultrapanoramica_se_encaja_sin_deformar() {
        assert_eq!(fit((3440, 1440), (1920, 1080)), (0.0, 138.0, 1920.0, 804.0));
        assert_eq!(fit((2560, 1440), (1280, 720)), (0.0, 0.0, 1280.0, 720.0));
        assert_eq!(fit((1920, 1200), (1920, 1080)), (96.0, 0.0, 1728.0, 1080.0));
        let c = Choices { monitor_size: (3440, 1440), monitor: 1, ..choices() }.build().unwrap();
        assert_eq!(c.sources[0].kind, SourceKind::Monitor { index: 1 });
        assert_eq!(c.scenes[0].items[0].h, 804.0);
    }

    #[test]
    fn calidad_propuesta_segun_la_pantalla() {
        assert_eq!(recommended_preset((2560, 1440)), 0);
        assert_eq!(recommended_preset((1366, 768)), 2);
    }
}
