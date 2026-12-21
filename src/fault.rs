//! Fallos simulados, para probar la recuperación sin desenchufar nada de verdad.
//!
//! Se piden con la variable de entorno `STREAMINGO_SIMULAR_FALLOS`, separados por comas:
//!
//!   STREAMINGO_SIMULAR_FALLOS="micro@10+2,salida@20,camara@30+3,gpu@40,destino@50,grabacion@60"
//!
//! - `<entrada>@T+D`: la entrada de audio cuya etiqueta contiene `<entrada>` («micro»,
//!   «escritorio», el nombre de un programa…) da AUDCLNT_E_DEVICE_INVALIDATED a los T s y su
//!   dispositivo falta durante D s (abrirlo falla); luego vuelve.
//! - `salida@T` / `entrada@T`: cambia la salida (o la entrada) de audio predeterminada a los T s.
//! - `camara@T+D`: la cámara deja de entregar frames a los T s (sin dar error) y falta D s.
//! - `gpu@T` o `gpu@T+D`: se pierde el dispositivo D3D11 a los T s, como en un reinicio del controlador
//!   (TDR); con `+D`, los dispositivos nuevos vuelven a funcionar pasados D s (para probar la recuperación).
//! - `destino@T`, `grabacion@T`: el hilo de los destinos (o de la grabación) cae por un panic.
//!
//! Los tiempos cuentan desde que arranca el motor. Sin la variable, todo esto no hace nada.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// Una entrada de audio, por parte de su etiqueta.
    Audio(String),
    DefaultOutput,
    DefaultInput,
    Camera,
    Gpu,
    Destination,
    Recording,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Fault {
    pub target: Target,
    pub at: Duration,
    pub lasting: Duration,
}

impl Fault {
    /// Si el fallo está en curso a los `t` desde el arranque.
    pub fn active(&self, t: Duration) -> bool {
        t >= self.at && t < self.at + self.lasting
    }
}

/// Lee la lista de fallos (formato de arriba).
pub fn parse(s: &str) -> Result<Vec<Fault>, String> {
    s.split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (name, when) = p.split_once('@').ok_or_else(|| format!("«{p}»: falta @segundos"))?;
            let (at, lasting) = match when.split_once('+') {
                Some((a, d)) => (a, Some(d)),
                None => (when, None),
            };
            let secs = |v: &str| v.trim().parse::<f64>().ok().filter(|x| *x >= 0.0).map(Duration::from_secs_f64).ok_or_else(|| format!("«{p}»: «{v}» no es un número de segundos"));
            let at = secs(at)?;
            let name = name.trim().to_lowercase();
            let target = match name.as_str() {
                "salida" => Target::DefaultOutput,
                "entrada" => Target::DefaultInput,
                "camara" | "cámara" => Target::Camera,
                "gpu" => Target::Gpu,
                "destino" => Target::Destination,
                "grabacion" | "grabación" => Target::Recording,
                "" => return Err(format!("«{p}»: falta qué falla")),
                _ => Target::Audio(name),
            };
            // Lo que no dura (un cambio, un panic) se marca con un instante; la GPU no vuelve.
            let lasting = match (lasting, &target) {
                (Some(d), _) => secs(d)?,
                (None, Target::Gpu) => Duration::MAX / 4,
                (None, _) => Duration::from_millis(1),
            };
            Ok(Fault { target, at, lasting })
        })
        .collect()
}

struct State {
    start: Instant,
    faults: Vec<Fault>,
    /// Los que ya saltaron (para los de una sola vez: panics).
    fired: Vec<AtomicBool>,
}

static STATE: OnceLock<Option<State>> = OnceLock::new();

/// Arranca el reloj de los fallos (al arrancar el motor). Avisa en el registro de lo que se simula.
pub fn init() {
    STATE.get_or_init(|| {
        let raw = std::env::var("STREAMINGO_SIMULAR_FALLOS").ok()?;
        match parse(&raw) {
            Ok(faults) if !faults.is_empty() => {
                log::warn!("FALLOS SIMULADOS (STREAMINGO_SIMULAR_FALLOS): {faults:?}");
                let fired = faults.iter().map(|_| AtomicBool::new(false)).collect();
                Some(State { start: Instant::now(), faults, fired })
            }
            Ok(_) => None,
            Err(e) => {
                log::error!("STREAMINGO_SIMULAR_FALLOS no vale: {e}");
                None
            }
        }
    });
}

fn state() -> Option<&'static State> {
    STATE.get().and_then(Option::as_ref)
}

fn matches(target: &Target, wanted: &Target) -> bool {
    match (target, wanted) {
        (Target::Audio(part), Target::Audio(label)) => label.to_lowercase().contains(part.as_str()),
        (a, b) => a == b,
    }
}

/// Si ahora mismo está en curso un fallo de ese tipo.
pub fn active(wanted: &Target) -> bool {
    state().is_some_and(|s| {
        let t = s.start.elapsed();
        s.faults.iter().any(|f| matches(&f.target, wanted) && f.active(t))
    })
}

/// Cuántos fallos de ese tipo han empezado ya (para los cambios de predeterminado).
pub fn started(wanted: &Target) -> u32 {
    state().map_or(0, |s| {
        let t = s.start.elapsed();
        s.faults.iter().filter(|f| matches(&f.target, wanted) && t >= f.at).count() as u32
    })
}

/// Verdadero una sola vez por fallo, cuando le llega la hora (para los panics).
pub fn fire_once(wanted: &Target) -> bool {
    state().is_some_and(|s| {
        let t = s.start.elapsed();
        s.faults.iter().zip(&s.fired).any(|(f, done)| matches(&f.target, wanted) && t >= f.at && !done.swap(true, Ordering::Relaxed))
    })
}

/// El texto de un panic recogido con `catch_unwind` (para el estado y el registro).
pub fn panic_text(p: &(dyn std::any::Any + Send)) -> String {
    p.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.downcast_ref::<String>().cloned()).unwrap_or_else(|| "fallo sin mensaje".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lee_la_lista() {
        let f = parse("micro@10+2, salida@20,camara@30.5+3,gpu@40,destino@50,grabación@60").unwrap();
        assert_eq!(f[0], Fault { target: Target::Audio("micro".into()), at: Duration::from_secs(10), lasting: Duration::from_secs(2) });
        assert_eq!(f[1].target, Target::DefaultOutput);
        assert_eq!(f[2], Fault { target: Target::Camera, at: Duration::from_millis(30_500), lasting: Duration::from_secs(3) });
        assert!(f[3].active(Duration::from_secs(100_000)), "la GPU perdida no vuelve sola");
        assert_eq!(f[5].target, Target::Recording);
        assert!(parse("micro").is_err());
        assert!(parse("micro@x").is_err());
        assert!(parse("@3").is_err());
        assert!(parse("").unwrap().is_empty());
    }

    #[test]
    fn ventana_del_fallo() {
        let f = Fault { target: Target::Camera, at: Duration::from_secs(10), lasting: Duration::from_secs(2) };
        assert!(!f.active(Duration::from_millis(9_999)));
        assert!(f.active(Duration::from_secs(10)));
        assert!(f.active(Duration::from_millis(11_999)));
        assert!(!f.active(Duration::from_secs(12)));
    }

    #[test]
    fn entrada_por_etiqueta() {
        let t = Target::Audio("micro".into());
        assert!(matches(&t, &Target::Audio("micro Yeti".into())));
        assert!(!matches(&t, &Target::Audio("escritorio".into())));
        assert!(!matches(&t, &Target::Camera));
    }

    #[test]
    fn texto_del_panic() {
        let p = std::panic::catch_unwind(|| panic!("roto {}", 3)).unwrap_err();
        assert_eq!(panic_text(p.as_ref()), "roto 3");
        let p = std::panic::catch_unwind(|| panic!("fijo")).unwrap_err();
        assert_eq!(panic_text(p.as_ref()), "fijo");
    }
}
