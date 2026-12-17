//! Filtros de audio por entrada, como los de OBS, en este orden: supresión de ruido (RNNoise),
//! ecualizador de 3 bandas, expansor, puerta de ruido, compresor y limitador.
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

/// Ecualizador de 3 bandas (como el de OBS): graves (estante bajo a 250 Hz), medios (campana a
/// 1,5 kHz) y agudos (estante alto a 5 kHz), en dB.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Eq3 {
    pub low_db: f32,
    pub mid_db: f32,
    pub high_db: f32,
}

/// Expansor: por debajo del umbral baja el volumen poco a poco (más suave que la puerta).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Expander {
    pub threshold_db: f32,
    /// 2 = por cada dB que baja del umbral, baja 2.
    pub ratio: f32,
}

impl Default for Expander {
    fn default() -> Self {
        Self { threshold_db: -40.0, ratio: 2.0 }
    }
}

/// Limitador: nunca pasa de este techo (dBFS), sin recortar la onda.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Limiter {
    pub ceiling_db: f32,
}

impl Default for Limiter {
    fn default() -> Self {
        Self { ceiling_db: -1.0 }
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eq: Option<Eq3>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expander: Option<Expander>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limiter: Option<Limiter>,
}

impl AudioFilters {
    pub fn is_empty(&self) -> bool {
        !self.denoise && self.gate.is_none() && self.compressor.is_none() && self.eq.is_none() && self.expander.is_none() && self.limiter.is_none()
    }
}

/// Coeficientes de un filtro biquad (fórmulas de R. Bristow-Johnson), normalizados.
#[derive(Clone, Copy)]
struct Biquad {
    b: [f32; 3],
    a: [f32; 2],
}

impl Biquad {
    fn shelf(freq: f32, gain_db: f32, high: bool) -> Self {
        let a = 10f32.powf(gain_db / 40.0);
        let w = std::f32::consts::TAU * freq / SAMPLE_RATE as f32;
        let (sin, cos) = w.sin_cos();
        let alpha = sin / 2.0 * std::f32::consts::SQRT_2; // pendiente 1
        let sq = 2.0 * a.sqrt() * alpha;
        let (b0, b1, b2, a0, a1, a2) = if high {
            (
                a * ((a + 1.0) + (a - 1.0) * cos + sq),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
                a * ((a + 1.0) + (a - 1.0) * cos - sq),
                (a + 1.0) - (a - 1.0) * cos + sq,
                2.0 * ((a - 1.0) - (a + 1.0) * cos),
                (a + 1.0) - (a - 1.0) * cos - sq,
            )
        } else {
            (
                a * ((a + 1.0) - (a - 1.0) * cos + sq),
                2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
                a * ((a + 1.0) - (a - 1.0) * cos - sq),
                (a + 1.0) + (a - 1.0) * cos + sq,
                -2.0 * ((a - 1.0) + (a + 1.0) * cos),
                (a + 1.0) + (a - 1.0) * cos - sq,
            )
        };
        Self { b: [b0 / a0, b1 / a0, b2 / a0], a: [a1 / a0, a2 / a0] }
    }

    fn peak(freq: f32, gain_db: f32, q: f32) -> Self {
        let a = 10f32.powf(gain_db / 40.0);
        let w = std::f32::consts::TAU * freq / SAMPLE_RATE as f32;
        let (sin, cos) = w.sin_cos();
        let alpha = sin / (2.0 * q);
        let a0 = 1.0 + alpha / a;
        Self { b: [(1.0 + alpha * a) / a0, -2.0 * cos / a0, (1.0 - alpha * a) / a0], a: [-2.0 * cos / a0, (1.0 - alpha / a) / a0] }
    }

    /// Una muestra, con el estado (forma directa II traspuesta).
    fn run(&self, z: &mut [f32; 2], x: f32) -> f32 {
        let y = self.b[0] * x + z[0];
        z[0] = self.b[1] * x - self.a[0] * y + z[1];
        z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

const EQ_LOW_HZ: f32 = 250.0;
const EQ_MID_HZ: f32 = 1500.0;
const EQ_HIGH_HZ: f32 = 5000.0;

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
    /// Estado del ecualizador: por canal, por banda.
    eq_z: [[[f32; 2]; 3]; CHANNELS],
    exp_env: f32,
    /// Ganancia del limitador (1 = sin tocar); se arrastra entre bloques.
    lim_gain: Option<f32>,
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
        if let Some(eq) = &f.eq {
            let bands = [Biquad::shelf(EQ_LOW_HZ, eq.low_db, false), Biquad::peak(EQ_MID_HZ, eq.mid_db, 0.7), Biquad::shelf(EQ_HIGH_HZ, eq.high_db, true)];
            for frame in samples.chunks_mut(CHANNELS) {
                for (ch, v) in frame.iter_mut().enumerate() {
                    for (b, z) in bands.iter().zip(self.eq_z[ch].iter_mut()) {
                        *v = b.run(z, *v);
                    }
                }
            }
        } else {
            self.eq_z = Default::default();
        }
        if f.gate.is_none() && f.compressor.is_none() && f.expander.is_none() && f.limiter.is_none() {
            return;
        }
        let (exp_attack, exp_release) = (coef(5.0), coef(120.0));
        let lim_release = coef(60.0);
        let (gate_attack, gate_release) = (coef(2.0), coef(80.0));
        let (comp_attack, comp_release) = (coef(5.0), coef(80.0));
        for frame in samples.chunks_mut(CHANNELS) {
            let level = frame.iter().fold(0f32, |m, v| m.max(v.abs()));
            let mut gain = 1.0;
            if let Some(e) = &f.expander {
                let k = if level > self.exp_env { exp_attack } else { exp_release };
                self.exp_env += (level - self.exp_env) * k;
                let under = e.threshold_db - db(self.exp_env);
                if under > 0.0 {
                    gain *= from_db(-(under * (e.ratio.max(1.0) - 1.0)).min(60.0));
                }
            }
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
            if let Some(l) = &f.limiter {
                // Ataque instantáneo (nunca pasa del techo) y vuelta suave.
                let ceiling = from_db(l.ceiling_db);
                let lg = self.lim_gain.get_or_insert(1.0);
                *lg += (1.0 - *lg) * lim_release;
                let out = level * gain;
                if out * *lg > ceiling {
                    *lg = ceiling / out;
                }
                gain *= *lg;
            } else {
                self.lim_gain = None;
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

    fn tone_hz(amp: f32, hz: f32, secs: f32) -> Vec<f32> {
        let n = (secs * SAMPLE_RATE as f32) as usize;
        (0..n)
            .flat_map(|i| {
                let v = amp * (i as f32 * hz * std::f32::consts::TAU / SAMPLE_RATE as f32).sin();
                [v, v]
            })
            .collect()
    }

    #[test]
    fn ecualizador_sube_graves_y_baja_agudos() {
        let f = AudioFilters { eq: Some(Eq3 { low_db: 6.0, mid_db: 0.0, high_db: -12.0 }), ..Default::default() };
        let gain_at = |hz: f32| {
            let mut s = tone_hz(0.1, hz, 0.5);
            FxState::default().process(&f, &mut s);
            db(peak(&s[s.len() / 2..]) / 0.1)
        };
        let (low, mid, high) = (gain_at(60.0), gain_at(1500.0), gain_at(12000.0));
        assert!((low - 6.0).abs() < 0.7, "graves {low:.1} dB");
        assert!(mid.abs() < 1.5, "medios {mid:.1} dB");
        assert!((high + 12.0).abs() < 1.0, "agudos {high:.1} dB");
    }

    #[test]
    fn expansor_baja_lo_flojo_y_deja_lo_fuerte() {
        let f = AudioFilters { expander: Some(Expander { threshold_db: -30.0, ratio: 3.0 }), ..Default::default() };
        let mut quiet = tone(0.01, 0.5); // −40 dB: 10 dB por debajo → baja 20 dB más
        FxState::default().process(&f, &mut quiet);
        let q = db(peak(&quiet[quiet.len() / 2..]) / 0.01);
        assert!((q + 20.0).abs() < 2.0, "flojo: {q:.1} dB");
        let mut loud = tone(0.3, 0.5);
        FxState::default().process(&f, &mut loud);
        assert!((peak(&loud[loud.len() / 2..]) - 0.3).abs() < 0.01);
    }

    #[test]
    fn limitador_nunca_pasa_del_techo() {
        let f = AudioFilters { limiter: Some(Limiter { ceiling_db: -6.0 }), ..Default::default() };
        let mut s = tone(0.9, 0.5);
        FxState::default().process(&f, &mut s);
        assert!(peak(&s) <= from_db(-6.0) + 1e-4, "pico {}", peak(&s));
        // Lo que no llega al techo pasa igual.
        let mut low = tone(0.2, 0.2);
        FxState::default().process(&f, &mut low);
        assert!((peak(&low) - 0.2).abs() < 1e-3);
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
