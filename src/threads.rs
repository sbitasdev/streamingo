//! Esperar a que acabe un hilo sin quedarse colgado para siempre.
//!
//! Al parar el directo o cerrar Streamingo se espera a los hilos (destinos, mezclador, codificador,
//! reparto). Si uno se atasca (un servidor que no contesta, un controlador colgado), es mejor
//! soltarlo y seguir que dejar la app congelada: queda en el registro y el hilo muere con el proceso.

use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Un nombre de hilo válido: con un carácter nulo dentro (llegan de direcciones y nombres de
/// archivo) crear el hilo haría caer el programa.
pub fn safe_name(name: &str) -> String {
    name.chars().filter(|c| !c.is_control()).take(100).collect()
}

/// Espera como mucho `limit` a que `t` termine. Devuelve false (y lo registra) si no acabó:
/// entonces el hilo se suelta y sigue a su aire.
pub fn join_timeout<T>(t: JoinHandle<T>, limit: Duration, what: &str) -> bool {
    let start = Instant::now();
    while !t.is_finished() {
        if start.elapsed() >= limit {
            log::error!("el hilo de {what} no terminó en {} s: se suelta para no colgar Streamingo", limit.as_secs());
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let _ = t.join();
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn un_nombre_con_nulos_no_tumba_el_hilo() {
        let name = safe_name("web http://x/\0a\nb");
        assert_eq!(name, "web http://x/ab");
        std::thread::Builder::new().name(name).spawn(|| ()).unwrap().join().unwrap();
    }

    #[test]
    fn espera_al_que_acaba() {
        let t = std::thread::spawn(|| std::thread::sleep(Duration::from_millis(20)));
        assert!(join_timeout(t, Duration::from_secs(2), "prueba"));
    }

    #[test]
    fn suelta_al_que_se_atasca() {
        let t = std::thread::spawn(|| std::thread::sleep(Duration::from_secs(30)));
        let start = Instant::now();
        assert!(!join_timeout(t, Duration::from_millis(100), "prueba"));
        assert!(start.elapsed() < Duration::from_secs(2));
    }
}
