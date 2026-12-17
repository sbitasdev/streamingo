//! Ajustes generales tal como se escriben en la ventana de Ajustes: se comprueban aquí
//! (sin ventanas, para poder probarlo) y se pasan a la configuración.

use crate::config::Config;
use anyhow::{Result, bail};

/// Lo que se ve en la ventana de Ajustes, como texto (lo que escribe el usuario).
#[derive(Clone, Debug, PartialEq)]
pub struct Form {
    pub resolution: String,
    pub fps: String,
    pub video_kbps: String,
    pub adaptive: bool,
    pub transition_ms: String,
    pub audio_kbps: String,
    pub folder: String,
    pub replay_secs: String,
    pub replay_with_stream: bool,
    pub vertical_resolution: String,
    pub vertical_kbps: String,
    pub record_vertical: bool,
    pub record_without_live_only: bool,
    pub stream_delay: String,
    pub separate_tracks: bool,
}

impl Form {
    pub fn of(c: &Config) -> Self {
        Self {
            resolution: format!("{}x{}", c.video.width, c.video.height),
            fps: c.video.fps.to_string(),
            video_kbps: c.video.kbps.to_string(),
            adaptive: c.video.adaptive,
            transition_ms: c.video.transition_ms.to_string(),
            audio_kbps: c.audio.kbps.to_string(),
            folder: c.recording.folder.clone(),
            replay_secs: c.recording.replay_secs.to_string(),
            replay_with_stream: c.recording.replay_with_stream,
            vertical_resolution: format!("{}x{}", c.vertical.width, c.vertical.height),
            vertical_kbps: c.vertical.kbps.to_string(),
            record_vertical: c.recording.vertical,
            record_without_live_only: c.recording.without_live_only,
            stream_delay: c.stream_delay_secs.to_string(),
            separate_tracks: c.recording.separate_tracks,
        }
    }

    /// Comprueba todo y lo pasa a `c`. Devuelve si hace falta reiniciar NoOBS (la
    /// resolución del lienzo solo se puede cambiar al arrancar).
    pub fn apply(&self, c: &mut Config) -> Result<bool> {
        let (w, h) = parse_resolution(&self.resolution)?;
        let fps = number(&self.fps, "Fotogramas por segundo", 10, 240)?;
        let video_kbps = number(&self.video_kbps, "Bitrate de vídeo", 500, 50_000)?;
        let transition_ms = number(&self.transition_ms, "Duración de la transición", 0, 5000)?;
        let audio_kbps = number(&self.audio_kbps, "Bitrate de audio", 64, 320)?;
        let replay_secs = number(&self.replay_secs, "Repetición instantánea", 5, 600)?;
        let (vw, vh) = parse_resolution(&self.vertical_resolution)?;
        let vertical_kbps = number(&self.vertical_kbps, "Bitrate de la emisión vertical", 500, 50_000)?;
        let stream_delay = number(&self.stream_delay, "Retardo de la emisión", 0, 900)?;
        let folder = self.folder.trim();
        if folder.is_empty() {
            bail!("Elige una carpeta para las grabaciones.");
        }
        let restart = (w, h) != (c.video.width, c.video.height);
        c.video.width = w;
        c.video.height = h;
        c.video.fps = fps;
        c.video.kbps = video_kbps;
        c.video.adaptive = self.adaptive;
        c.video.transition_ms = transition_ms;
        c.audio.kbps = audio_kbps;
        c.recording.folder = folder.to_owned();
        c.recording.replay_secs = replay_secs;
        c.recording.replay_with_stream = self.replay_with_stream;
        c.vertical.width = vw;
        c.vertical.height = vh;
        c.vertical.kbps = vertical_kbps;
        c.recording.vertical = self.record_vertical;
        c.recording.without_live_only = self.record_without_live_only;
        c.stream_delay_secs = stream_delay;
        c.recording.separate_tracks = self.separate_tracks;
        Ok(restart)
    }
}

/// «1920x1080», «1920 × 1080» o atajos como «1080p» / «720p».
fn parse_resolution(s: &str) -> Result<(u32, u32)> {
    let t = s.trim().to_lowercase().replace(['×', '*', ' '], "x");
    let named = match t.as_str() {
        "720p" => Some((1280, 720)),
        "1080p" => Some((1920, 1080)),
        "1440p" => Some((2560, 1440)),
        "2160p" | "4k" => Some((3840, 2160)),
        _ => None,
    };
    let (w, h) = match named {
        Some(r) => r,
        None => {
            let mut parts = t.split('x').filter(|p| !p.is_empty());
            match (parts.next().and_then(|p| p.parse().ok()), parts.next().and_then(|p| p.parse().ok()), parts.next()) {
                (Some(w), Some(h), None) => (w, h),
                _ => bail!("Resolución «{}»: escríbela como 1920x1080.", s.trim()),
            }
        }
    };
    if !(320..=7680).contains(&w) || !(240..=4320).contains(&h) {
        bail!("Resolución {w}x{h} fuera de lo admitido (de 320x240 a 7680x4320).");
    }
    // El codificador trabaja en bloques de 2 píxeles.
    if w % 2 != 0 || h % 2 != 0 {
        bail!("Resolución {w}x{h}: el ancho y el alto tienen que ser pares.");
    }
    Ok((w, h))
}

fn number(s: &str, what: &str, min: u32, max: u32) -> Result<u32> {
    let t = s.trim().trim_end_matches(|c: char| c.is_alphabetic() || c == ' ');
    match t.trim().parse::<u32>() {
        Ok(v) if (min..=max).contains(&v) => Ok(v),
        Ok(v) => bail!("{what}: {v} está fuera de lo admitido ({min} a {max})."),
        Err(_) => bail!("{what}: «{}» no es un número.", s.trim()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ida_y_vuelta_sin_cambios() {
        let mut c = Config::default();
        let before = c.clone();
        let restart = Form::of(&c).apply(&mut c).unwrap();
        assert!(!restart);
        assert_eq!(c, before);
    }

    #[test]
    fn cambiar_resolucion_pide_reiniciar() {
        let mut c = Config::default();
        let mut f = Form::of(&c);
        f.resolution = "720p".into();
        f.video_kbps = "4500 kbps".into();
        assert!(f.apply(&mut c).unwrap());
        assert_eq!((c.video.width, c.video.height, c.video.kbps), (1280, 720, 4500));
    }

    #[test]
    fn valores_invalidos() {
        let c = Config::default();
        let bad = |edit: fn(&mut Form)| {
            let mut f = Form::of(&c);
            edit(&mut f);
            f.apply(&mut c.clone()).unwrap_err().to_string()
        };
        assert!(bad(|f| f.resolution = "1921x1080".into()).contains("pares"));
        assert!(bad(|f| f.resolution = "grande".into()).contains("1920x1080"));
        assert!(bad(|f| f.fps = "1000".into()).contains("fuera"));
        assert!(bad(|f| f.video_kbps = "mucho".into()).contains("no es un número"));
        assert!(bad(|f| f.folder = " ".into()).contains("carpeta"));
        assert_eq!(parse_resolution("2560 × 1440").unwrap(), (2560, 1440));
    }
}
