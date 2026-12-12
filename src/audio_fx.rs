//! Filtros de audio por entrada: puerta de ruido y compresor, como los de OBS.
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gate: Option<Gate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compressor: Option<Compressor>,
}

impl AudioFilters {
    pub fn is_empty(&self) -> bool {
        self.gate.is_none() && self.compressor.is_none()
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

/// Estado de los filtros de una entrada (envolventes): vive entre bloques.
#[derive(Default)]
pub struct FxState {
    gate_gain: f32,
    gate_open: bool,
    gate_hold: f32,
    comp_env: f32,
}

impl FxState {
    pub fn new() -> Self {
        Self { gate_gain: 0.0, ..Default::default() }
    }

    /// Aplica los filtros a muestras intercaladas, en el sitio.
    pub fn process(&mut self, f: &AudioFilters, samples: &mut [f32]) {
        if f.is_empty() {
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
        (0..n).flat_map(|i| {
            let v = amp * (i as f32 * 440.0 * std::f32::consts::TAU / SAMPLE_RATE as f32).sin();
            [v, v]
        }).collect()
    }

    fn peak(s: &[f32]) -> f32 {
        s.iter().fold(0f32, |m, v| m.max(v.abs()))
    }

    #[test]
    fn puerta_corta_el_ruido_y_deja_pasar_la_voz() {
        let f = AudioFilters { gate: Some(Gate::default()), compressor: None };
        let mut st = FxState::new();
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
        let f = AudioFilters { gate: None, compressor: Some(Compressor { threshold_db: -20.0, ratio: 4.0, makeup_db: 0.0 }) };
        let mut st = FxState::new();
        // Un grito a −4 dBFS (16 dB por encima del umbral) sale a −20 + 16/4 = −16 dBFS.
        let mut loud = tone(from_db(-4.0), 1.0);
        st.process(&f, &mut loud);
        let out = db(peak(&loud[loud.len() / 2..]));
        assert!((out - (-16.0)).abs() < 1.0, "{out}");
        // Por debajo del umbral no toca nada.
        let mut quiet = tone(from_db(-30.0), 1.0);
        let mut st = FxState::new();
        st.process(&f, &mut quiet);
        assert!((db(peak(&quiet[quiet.len() / 2..])) - (-30.0)).abs() < 0.3);
    }
}
