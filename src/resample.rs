//! Paso de cualquier frecuencia y número de canales a 48 kHz estéreo (lo que usa el
//! mezclador), por interpolación lineal y a trozos: para el audio de archivos multimedia
//! que Media Foundation no convierte.

use crate::audio::{CHANNELS, SAMPLE_RATE};

pub struct Resampler {
    rate: u32,
    channels: usize,
    /// Posición de la próxima muestra de salida, en muestras de entrada desde `prev`.
    pos: f64,
    /// Última muestra (estéreo) del trozo anterior, para interpolar entre trozos.
    prev: [f32; 2],
}

impl Resampler {
    pub fn new(rate: u32, channels: usize) -> Self {
        Self { rate: rate.max(1), channels: channels.max(1), pos: 0.0, prev: [0.0; 2] }
    }

    /// Lo de entrada (intercalado, `channels` canales) a estéreo intercalado a 48 kHz.
    /// Mono se duplica; con más de dos canales se usan los dos primeros (izquierda, derecha).
    pub fn process(&mut self, input: &[f32]) -> Vec<f32> {
        let frames: Vec<[f32; 2]> = input.chunks_exact(self.channels).map(|f| if self.channels == 1 { [f[0], f[0]] } else { [f[0], f[1]] }).collect();
        let step = self.rate as f64 / SAMPLE_RATE as f64;
        let mut out = Vec::with_capacity((frames.len() as f64 / step) as usize * CHANNELS + CHANNELS);
        // Índice -1 es `prev`; 0.. son las de este trozo.
        let at = |i: isize| if i < 0 { self.prev } else { frames[i as usize] };
        // Cada salida interpola entre la muestra floor(pos) − 1 y floor(pos): va una muestra
        // de entrada por detrás, así nunca hace falta la del trozo siguiente.
        while self.pos < frames.len() as f64 {
            let i = self.pos.floor() as isize - 1;
            let t = (self.pos - self.pos.floor()) as f32;
            let (a, b) = (at(i), at(i + 1));
            out.push(a[0] + (b[0] - a[0]) * t);
            out.push(a[1] + (b[1] - a[1]) * t);
            self.pos += step;
        }
        if let Some(last) = frames.last() {
            self.prev = *last;
            self.pos -= frames.len() as f64;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(rate: u32, channels: usize, freq: f32, secs: f32) -> Vec<f32> {
        (0..(rate as f32 * secs) as usize).flat_map(|i| std::iter::repeat_n((i as f32 * freq * std::f32::consts::TAU / rate as f32).sin(), channels)).collect()
    }

    #[test]
    fn de_44100_mono_a_48000_estereo() {
        let mut r = Resampler::new(44_100, 1);
        let input = sine(44_100, 1, 440.0, 1.0);
        // A trozos raros, como llegan del decodificador.
        let out: Vec<f32> = input.chunks(1000).flat_map(|c| r.process(c)).collect();
        let frames = out.len() / 2;
        assert!((frames as i64 - 48_000).abs() <= 2, "{frames}");
        // Misma frecuencia: 440 Hz a 48 kHz, con el retraso de una muestra de entrada.
        let delay = 1.0 / 44_100.0;
        let err = out.chunks(2).enumerate().skip(100).map(|(i, f)| (f[0] - ((i as f32 / 48_000.0 - delay) * 440.0 * std::f32::consts::TAU).sin()).abs()).fold(0f32, f32::max);
        assert!(err < 0.02, "error máximo {err}");
        // Los dos canales iguales (mono duplicado).
        assert!(out.chunks(2).all(|f| f[0] == f[1]));
    }

    #[test]
    fn misma_frecuencia_no_cambia() {
        let mut r = Resampler::new(48_000, 2);
        let input = sine(48_000, 2, 1000.0, 0.1);
        let out: Vec<f32> = input.chunks(333 * 2).flat_map(|c| r.process(c)).collect();
        // Va una muestra por detrás (la que se guarda para interpolar).
        assert_eq!(&out[2..], &input[..out.len() - 2]);
    }
}
