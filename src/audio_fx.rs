//! Filtros de audio por entrada: supresión de ruido (RNNoise), puerta de ruido y
//! compresor, como los de OBS, en ese orden.
//! Trabajan en estéreo enlazado (los dos canales con la misma ganancia) a 48 kHz.

use crate::audio::{CHANNELS, SAMPLE_RATE};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Gate {
    /// Se abre al pasar de este nivel (dBFS); se cierra 6 dB por debajo.
    pub threshold_db: f32,
    /// Tiempo que sigue abierta después de bajar (para no cortar finales de palabra).
    pub hold_ms: f32,
}

impl Default for Gate {
    fn default() -> Self {
        Self { threshold_db: -45.0, hold_ms: 200.0 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Compressor {
    pub threshold_db: f32,
    /// 4 = por cada 4 dB que pasa del umbral, solo sale 1.
    pub ratio: f32,
    /// Ganancia después de comprimir, para recuperar volumen.
    pub makeup_db: f32,
}

impl Default for Compressor {
    fn default() -> Self {
        Self { threshold_db: -18.0, ratio: 4.0, makeup_db: 3.0 }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioFilters {
    /// Supresión de ruido con RNNoise (ventilador, teclado, zumbido). Añade 10 ms de retraso.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub denoise: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gate: Option<Gate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compressor: Option<Compressor>,
}

impl AudioFilters {
    pub fn is_empty(&self) -> bool {
        !self.denoise && self.gate.is_none() && self.compressor.is_none()
    }
}

fn db(v: f32) -> f32 {
    20.0 * v.max(1e-9).log10()
}

fn from_db(d: f32) -> f32 {
    10f32.powf(d / 20.0)
}

/// Coeficiente de un seguidor exponencial que tarda `ms` en recorrer ~63 %.
fn coef(ms: f32) -> f32 {
    1.0 - (-1.0 / (ms.max(0.1) / 1000.0 * SAMPLE_RATE as f32)).exp()
}

/// Supresión de ruido: RNNoise trabaja en bloques de 480 muestras (10 ms) por canal, así
/// que se guarda lo que sobra y la salida va siempre 10 ms por detrás (retraso fijo).
pub struct Denoiser {
    states: Vec<Box<nnnoiseless::DenoiseState<'static>>>,
    input: Vec<f32>,
    output: std::collections::VecDeque<f32>,
}

const DENOISE_FRAME: usize = nnnoiseless::DenoiseState::FRAME_SIZE;

impl Denoiser {
    pub fn new() -> Self {
        Self {
            states: (0..CHANNELS).map(|_| nnnoiseless::DenoiseState::new()).collect(),
            input: Vec::with_capacity(DENOISE_FRAME * CHANNELS * 2),
            output: std::iter::repeat_n(0.0, DENOISE_FRAME * CHANNELS).collect(),
        }
    }

    /// Muestras intercaladas, en el sitio.
    pub fn process(&mut self, samples: &mut [f32]) {
        self.input.extend_from_slice(samples);
        let block = DENOISE_FRAME * CHANNELS;
        let (mut inp, mut out) = (vec![0f32; DENOISE_FRAME], vec![0f32; DENOISE_FRAME]);
        let mut done = 0;
        while self.input.len() - done >= block {
            let chunk = &self.input[done..done + block];
            let mut result = vec![0f32; block];
            for (ch, state) in self.states.iter_mut().enumerate() {
                // RNNoise espera la escala de 16 bits.
                for (i, v) in inp.iter_mut().enumerate() {
                    *v = chunk[i * CHANNELS + ch] * 32768.0;
                }
                state.process_frame(&mut out, &inp);
                for (i, v) in out.iter().enumerate() {
                    result[i * CHANNELS + ch] = v / 32768.0;
                }
            }
            self.output.extend(result);
            done += block;
        }
        self.input.drain(..done);
        for v in samples.iter_mut() {
            *v = self.output.pop_front().unwrap_or(0.0);
        }
    }
}

impl Default for Denoiser {
    fn default() -> Self {
        Self::new()
    }
}

/// Estado de los filtros de una entrada (envolventes): vive entre bloques.
#[derive(Default)]
pub struct FxState {
    gate_gain: f32,
    gate_open: bool,
    gate_hold: f32,
    comp_env: f32,
    denoiser: Option<Denoiser>,
}

impl FxState {
    /// Aplica los filtros a muestras intercaladas, en el sitio.
    pub fn process(&mut self, f: &AudioFilters, samples: &mut [f32]) {
        if f.is_empty() {
            return;
        }
        if f.denoise {
            self.denoiser.get_or_insert_with(Denoiser::new).process(samples);
        } else {
            self.denoiser = None;
        }
        if f.gate.is_none() && f.compressor.is_none() {
            return;
        }
        let (gate_attack, gate_release) = (coef(2.0), coef(80.0));
        let (comp_attack, comp_release) = (coef(5.0), coef(80.0));
        for frame in samples.chunks_mut(CHANNELS) {
            let level = frame.iter().fold(0f32, |m, v| m.max(v.abs()));
            let mut gain = 1.0;
            if let Some(g) = &f.gate {
                let open_at = from_db(g.threshold_db);
                let close_at = from_db(g.threshold_db - 6.0);
                if level >= open_at {
                    self.gate_open = true;
                    self.gate_hold = g.hold_ms / 1000.0 * SAMPLE_RATE as f32;
                } else if level < close_at {
                    if self.gate_hold > 0.0 {
                        self.gate_hold -= 1.0;
                    } else {
                        self.gate_open = false;
                    }
                }
                let target = if self.gate_open { 1.0 } else { 0.0 };
                let k = if target > self.gate_gain { gate_attack } else { gate_release };
                self.gate_gain += (target - self.gate_gain) * k;
                gain *= self.gate_gain;
            }
            if let Some(c) = &f.compressor {
                let k = if level > self.comp_env { comp_attack } else { comp_release };
                self.comp_env += (level - self.comp_env) * k;
                let over = db(self.comp_env) - c.threshold_db;
                let reduction = if over > 0.0 { over * (1.0 - 1.0 / c.ratio.max(1.0)) } else { 0.0 };
                gain *= from_db(c.makeup_db - reduction);
            }
            for v in frame {
                *v *= gain;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(amp: f32, secs: f32) -> Vec<f32> {
        let n = (secs * SAMPLE_RATE as f32) as usize;
        (0..n)
            .flat_map(|i| {
                let v = amp * (i as f32 * 440.0 * std::f32::consts::TAU / SAMPLE_RATE as f32).sin();
                [v, v]
            })
            .collect()
    }

    fn peak(s: &[f32]) -> f32 {
        s.iter().fold(0f32, |m, v| m.max(v.abs()))
    }

    #[test]
    fn puerta_corta_el_ruido_y_deja_pasar_la_voz() {
        let f = AudioFilters { gate: Some(Gate::default()), ..Default::default() };
        let mut st = FxState::default();
        // Ruido de fondo a −60 dBFS: se queda en silencio.
        let mut noise = tone(from_db(-60.0), 0.5);
        st.process(&f, &mut noise);
        assert!(peak(&noise[noise.len() / 2..]) < from_db(-90.0));
        // Voz a −20 dBFS: pasa entera (tras el ataque de 2 ms).
        let mut voice = tone(from_db(-20.0), 0.5);
        st.process(&f, &mut voice);
        let p = peak(&voice[voice.len() / 2..]);
        assert!((db(p) - (-20.0)).abs() < 0.5, "{}", db(p));
        // Al callar, aguanta abierta el tiempo de espera y luego cierra.
        let mut tail = tone(from_db(-60.0), 1.0);
        st.process(&f, &mut tail);
        assert!(peak(&tail[..2000]) > from_db(-62.0), "no debería cortar al instante");
        assert!(peak(&tail[tail.len() - 2000..]) < from_db(-90.0));
    }

    #[test]
    fn compresor_baja_lo_fuerte() {
        let f = AudioFilters { compressor: Some(Compressor { threshold_db: -20.0, ratio: 4.0, makeup_db: 0.0 }), ..Default::default() };
        let mut st = FxState::default();
        // Un grito a −4 dBFS (16 dB por encima del umbral) sale a −20 + 16/4 = −16 dBFS.
        let mut loud = tone(from_db(-4.0), 1.0);
        st.process(&f, &mut loud);
        let out = db(peak(&loud[loud.len() / 2..]));
        assert!((out - (-16.0)).abs() < 1.0, "{out}");
        // Por debajo del umbral no toca nada.
        let mut quiet = tone(from_db(-30.0), 1.0);
        let mut st = FxState::default();
        st.process(&f, &mut quiet);
        assert!((db(peak(&quiet[quiet.len() / 2..])) - (-30.0)).abs() < 0.3);
    }

    fn rms(s: &[f32]) -> f32 {
        (s.iter().map(|v| v * v).sum::<f32>() / s.len().max(1) as f32).sqrt()
    }

    /// Ruido blanco (generador congruencial: sin dependencias y siempre igual).
    fn noise(amp: f32, secs: f32) -> Vec<f32> {
        let mut x: u32 = 12345;
        (0..(secs * SAMPLE_RATE as f32) as usize)
            .flat_map(|_| {
                x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
                let v = amp * ((x >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0);
                [v, v]
            })
            .collect()
    }

    #[test]
    fn supresion_de_ruido_igual_que_rnnoise_con_10_ms_de_retraso() {
        let f = AudioFilters { denoise: true, ..Default::default() };
        let original = noise(0.05, 2.0);
        let mut n = original.clone();
        // En bloques de tamaño raro, como llegan del mezclador.
        let mut st = FxState::default();
        for chunk in n.chunks_mut(777) {
            st.process(&f, chunk);
        }
        // Lo mismo, a mano: un canal, bloques justos de 480 muestras.
        let mut state = nnnoiseless::DenoiseState::new();
        let mono: Vec<f32> = original.iter().step_by(CHANNELS).map(|v| v * 32768.0).collect();
        let mut expected = Vec::new();
        let mut out = vec![0f32; DENOISE_FRAME];
        for block in mono.as_chunks::<DENOISE_FRAME>().0 {
            state.process_frame(&mut out, block);
            expected.extend(out.iter().map(|v| v / 32768.0));
        }
        // Los primeros 10 ms son el retraso (silencio); después, idéntico en los dos canales.
        assert!(n[..DENOISE_FRAME * CHANNELS].iter().all(|v| *v == 0.0));
        let got: Vec<f32> = n[DENOISE_FRAME * CHANNELS..].chunks(CHANNELS).map(|f| f[0]).collect();
        assert_eq!(&got[..], &expected[..got.len()]);
        assert!(n[DENOISE_FRAME * CHANNELS..].chunks(CHANNELS).all(|f| f[0] == f[1]));
        // Y el ruido baja (RNNoise quita bastante menos al ruido blanco sintético que al real).
        assert!(db(rms(&n[n.len() / 2..])) < db(rms(&original[original.len() / 2..])) - 6.0);
    }
}
