//! Prueba de conexión: emite unos segundos a Twitch en modo `bandwidthtest` (no sale en
//! directo) y mira si la conexión aguanta el bitrate configurado. Aquí solo la cuenta y el
//! veredicto, sin ventanas ni red, para poder probarlo.

use std::time::Duration;

/// Segundos que se emite una vez conectado.
pub const LIVE_SECS: u64 = 15;
/// Si en este tiempo no ha llegado a conectar, se da por fallida.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

/// Añade el modo prueba a una clave de Twitch.
pub fn test_key(key: &str) -> String {
    let key = key.trim();
    if key.contains("bandwidthtest") {
        key.to_owned()
    } else if key.contains('?') {
        format!("{key}&bandwidthtest=true")
    } else {
        format!("{key}?bandwidthtest=true")
    }
}

/// Lo que se va viendo durante la prueba (una muestra por segundo).
#[derive(Debug)]
pub struct ConnTest {
    pub target_kbps: u32,
    /// Lo más bajo que lo ha tenido que poner el bitrate adaptativo.
    pub min_kbps: u32,
    /// Segundos con el destino conectado.
    pub live_secs: u64,
    /// Bytes enviados al conectar y en la última muestra: lo que de verdad pasó por la conexión.
    first_bytes: Option<u64>,
    last_bytes: u64,
}

impl ConnTest {
    pub fn new(target_kbps: u32) -> Self {
        Self { target_kbps, min_kbps: target_kbps, live_secs: 0, first_bytes: None, last_bytes: 0 }
    }

    /// Una muestra: si está conectado, el bitrate de vídeo en uso y los bytes enviados en total.
    pub fn sample(&mut self, live: bool, kbps: u32, bytes_sent: u64) {
        if live {
            self.first_bytes.get_or_insert(bytes_sent);
            self.last_bytes = bytes_sent;
            self.live_secs += 1;
            if kbps > 0 {
                self.min_kbps = self.min_kbps.min(kbps);
            }
        }
    }

    /// Lo que pasó por la conexión (vídeo, audio y RTMP), en kbps. None con menos de 2 muestras.
    pub fn throughput_kbps(&self) -> Option<u32> {
        let first = self.first_bytes?;
        let secs = self.live_secs.checked_sub(1).filter(|s| *s > 0)?;
        Some((self.last_bytes.saturating_sub(first) * 8 / 1000 / secs) as u32)
    }

    pub fn finished(&self) -> bool {
        self.live_secs >= LIVE_SECS
    }

    /// El veredicto y, si hay que bajar, el bitrate que se propone.
    /// `audio_kbps`: lo que ocupa el audio, que también va por la conexión.
    pub fn verdict(&self, dropped: u64, reconnects: u64, failure: Option<&str>, audio_kbps: u32) -> (String, Option<u32>) {
        if let Some(f) = failure {
            return (format!("La prueba falló: {f}"), None);
        }
        if self.live_secs == 0 {
            return ("No llegó a conectar con Twitch. Revisa la clave de emisión (Claves y destinos) y tu conexión a internet.".into(), None);
        }
        let t = self.target_kbps;
        if self.min_kbps >= t && dropped == 0 && reconnects == 0 {
            return (format!("Tu conexión aguanta {t} kbps hacia Twitch sin problemas: puedes emitir con esta calidad."), None);
        }
        // Lo que de verdad pasó por la conexión, con un 15 % de margen y sin el audio,
        // redondeado a 500 por abajo. (El mínimo del adaptativo no vale: mientras vacía la
        // cola acumulada baja más de lo necesario.) Sin medida, un 25 % menos.
        let base = match self.throughput_kbps() {
            Some(k) => (k * 85 / 100).saturating_sub(audio_kbps),
            None => t * 3 / 4,
        };
        let suggested = (base.min(t * 9 / 10) / 500 * 500).max(1000);
        let mut what = Vec::new();
        if self.min_kbps < t {
            what.push(format!("Streamingo tuvo que bajar el vídeo hasta {} kbps", self.min_kbps));
        }
        if dropped > 0 {
            what.push(format!("se perdieron {dropped} {}", if dropped == 1 { "frame" } else { "frames" }));
        }
        if reconnects > 0 {
            what.push(format!("se cortó {reconnects} {}", if reconnects == 1 { "vez" } else { "veces" }));
        }
        (format!("Tu conexión no aguantó {t} kbps hacia Twitch: {}. Te propongo emitir a {suggested} kbps.", what.join(", ")), Some(suggested))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clave_en_modo_prueba() {
        assert_eq!(test_key(" live_1_abc "), "live_1_abc?bandwidthtest=true");
        assert_eq!(test_key("live_1_abc?x=1"), "live_1_abc?x=1&bandwidthtest=true");
        assert_eq!(test_key("live_1_abc?bandwidthtest=true"), "live_1_abc?bandwidthtest=true");
    }

    #[test]
    fn conexion_buena() {
        let mut t = ConnTest::new(6000);
        t.sample(false, 6000, 0);
        assert!(!t.finished());
        for i in 0..LIVE_SECS {
            t.sample(true, 6000, i * 770_000);
        }
        assert!(t.finished());
        assert_eq!(t.throughput_kbps(), Some(6160));
        let (text, s) = t.verdict(0, 0, None, 160);
        assert!(text.contains("aguanta 6000 kbps"), "{text}");
        assert_eq!(s, None);
    }

    #[test]
    fn conexion_que_no_da_abasto() {
        let mut t = ConnTest::new(6000);
        // Una subida de 3000 kbps: el adaptativo baja hasta 1500 mientras vacía la cola, pero lo
        // que pasó fueron 3000, y se propone 2500 - 160 de audio → 2000.
        for (i, k) in [6000, 4200, 2940, 2058, 1500].into_iter().enumerate() {
            t.sample(true, k, i as u64 * 375_000);
        }
        let (text, s) = t.verdict(3, 0, None, 160);
        assert!(text.contains("hasta 1500 kbps") && text.contains("3 frames"), "{text}");
        assert_eq!(s, Some(2000));
        // Sin medida (una sola muestra) y con frames perdidos: un 25 % menos.
        let mut t = ConnTest::new(6000);
        t.sample(true, 6000, 0);
        assert_eq!(t.verdict(1, 1, None, 160).1, Some(4500));
        assert!(t.verdict(1, 1, None, 160).0.contains("se cortó 1 vez"));
        // Nunca se propone más del 90 % de lo que no aguantó.
        let mut t = ConnTest::new(6000);
        for i in 0..5 {
            t.sample(true, 6000, i * 1_000_000);
        }
        assert_eq!(t.verdict(2, 0, None, 160).1, Some(5000));
    }

    #[test]
    fn sin_conectar_o_con_fallo() {
        let t = ConnTest::new(6000);
        assert!(t.verdict(0, 0, None, 160).0.contains("No llegó a conectar"));
        assert!(t.verdict(0, 0, Some("clave rechazada"), 160).0.contains("clave rechazada"));
    }
}
