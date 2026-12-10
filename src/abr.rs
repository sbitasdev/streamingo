//! Bitrate adaptativo: si la conexión no da abasto (la cola de un destino en directo
//! crece o se tiran frames), baja el bitrate del codificador; cuando todo va fluido
//! un rato, lo devuelve poco a poco al configurado. Mejor bajar calidad que cortarse.
//!
//! Se llama una vez por segundo con el estado de las colas.

/// Segundos de retraso en cola a partir de los que se considera congestión.
const HIGH_BACKLOG_SECS: f32 = 1.0;
/// Por debajo de esto la conexión va holgada.
const LOW_BACKLOG_SECS: f32 = 0.25;
/// Segundos holgados antes de empezar a subir, y entre subidas.
const CALM_TO_RAISE: u32 = 10;
const CALM_BETWEEN_RAISES: u32 = 5;
/// Tras bajar, se espera a que la cola se vacíe antes de volver a bajar por retraso.
const COOLDOWN_SECS: u32 = 3;

pub struct BitrateController {
    pub target: u32,
    pub current: u32,
    min: u32,
    calm: u32,
    cooldown: u32,
    last_dropped: u64,
}

impl BitrateController {
    pub fn new(target_kbps: u32) -> Self {
        Self { target: target_kbps, current: target_kbps, min: (target_kbps / 4).max(500).min(target_kbps), calm: 0, cooldown: 0, last_dropped: 0 }
    }

    /// `backlog_secs`: retraso del destino en directo más atascado. `dropped_total`: frames
    /// tirados desde que empezó la emisión. Devuelve el bitrate nuevo si hay que cambiarlo.
    pub fn tick(&mut self, backlog_secs: f32, dropped_total: u64) -> Option<u32> {
        let dropped = dropped_total.saturating_sub(self.last_dropped);
        self.last_dropped = dropped_total;
        self.cooldown = self.cooldown.saturating_sub(1);
        let next = if dropped > 0 || (backlog_secs > HIGH_BACKLOG_SECS && self.cooldown == 0) {
            self.calm = 0;
            self.cooldown = COOLDOWN_SECS;
            ((self.current as f32 * 0.7) as u32).max(self.min)
        } else if backlog_secs < LOW_BACKLOG_SECS {
            self.calm += 1;
            if self.calm >= CALM_TO_RAISE && self.current < self.target {
                self.calm = CALM_TO_RAISE - CALM_BETWEEN_RAISES;
                (self.current + self.target / 10).min(self.target)
            } else {
                self.current
            }
        } else {
            self.calm = 0;
            self.current
        };
        (next != self.current).then(|| {
            self.current = next;
            next
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn baja_rapido_y_sube_despacio() {
        let mut c = BitrateController::new(6000);
        assert_eq!(c.tick(0.1, 0), None);
        // Congestión: baja un 30 %.
        assert_eq!(c.tick(2.0, 0), Some(4200));
        // La cola sigue llena mientras se vacía: no vuelve a bajar enseguida…
        assert_eq!(c.tick(1.8, 0), None);
        // …salvo que se tiren frames.
        assert_eq!(c.tick(1.5, 30), Some(2940));
        // Nunca por debajo del mínimo (1/4 del objetivo).
        for i in 0..20 {
            c.tick(0.5, 31 + i);
        }
        assert_eq!(c.current, 1500);
        // Diez segundos holgados para la primera subida, luego una cada cinco.
        let ups: Vec<u32> = (0..30).filter_map(|_| c.tick(0.0, 50)).collect();
        assert_eq!(ups, vec![2100, 2700, 3300, 3900, 4500]);
        let more: Vec<u32> = (0..30).filter_map(|_| c.tick(0.0, 50)).collect();
        assert_eq!(more.last(), Some(&6000));
        assert_eq!(c.tick(0.0, 50), None);
    }

    #[test]
    fn retraso_intermedio_no_sube() {
        let mut c = BitrateController::new(6000);
        c.tick(3.0, 0);
        for _ in 0..30 {
            assert_eq!(c.tick(0.5, 0), None);
        }
    }
}
