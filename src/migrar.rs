//! Streamingo se llamaba NoOBS: la primera vez que se abre, copia la configuración (escenas,
//! claves cifradas, sesiones del chat), los informes y los datos de las fuentes web de las
//! carpetas viejas a las nuevas. Se copia, no se mueve: las viejas quedan como copia de
//! seguridad.

use std::path::{Path, PathBuf};

const VIEJO: &str = "NoOBS";
const NUEVO: &str = "Streamingo";

/// Lo que se ha hecho, para el registro (que aún no está abierto cuando se llama).
pub fn desde_noobs() -> Vec<String> {
    // Con una carpeta de configuración a mano (pruebas) no se toca nada.
    if std::env::var_os("STREAMINGO_CONFIG_DIR").is_some() {
        return Vec::new();
    }
    ["APPDATA", "LOCALAPPDATA"].into_iter().filter_map(|var| std::env::var_os(var).map(PathBuf::from)).filter_map(|base| migrar(&base.join(VIEJO), &base.join(NUEVO))).collect()
}

/// Copia `viejo` en `nuevo` si `nuevo` aún no existe. Si algo falla a medias, lo copiado se
/// queda en una carpeta aparte y se reintenta en el siguiente arranque.
fn migrar(viejo: &Path, nuevo: &Path) -> Option<String> {
    if nuevo.exists() || !viejo.is_dir() {
        return None;
    }
    let temporal = nuevo.with_extension("migrando");
    let _ = std::fs::remove_dir_all(&temporal);
    let mut fallos = Vec::new();
    copiar(viejo, &temporal, &mut fallos);
    // Los archivos que no se pudieron copiar (la caché de una web abierta, por ejemplo) no
    // impiden el cambio, pero lo que importa sí: la configuración y las claves.
    let importante = fallos.iter().any(|f| f.ends_with("config.json") || f.ends_with("secrets.bin"));
    if importante {
        return Some(format!("no se pudo copiar {} a {}: {}", viejo.display(), nuevo.display(), fallos.join(", ")));
    }
    match std::fs::rename(&temporal, nuevo) {
        Ok(()) if fallos.is_empty() => Some(format!("copiado {} a {}", viejo.display(), nuevo.display())),
        Ok(()) => Some(format!(
            "copiado {} a {} ({} archivos sin copiar: {})",
            viejo.display(),
            nuevo.display(),
            fallos.len(),
            fallos.iter().take(3).cloned().collect::<Vec<_>>().join(", ")
        )),
        Err(e) => Some(format!("no se pudo dejar {} en {}: {e}", temporal.display(), nuevo.display())),
    }
}

fn copiar(de: &Path, a: &Path, fallos: &mut Vec<String>) {
    if let Err(e) = std::fs::create_dir_all(a) {
        fallos.push(format!("{} ({e})", a.display()));
        return;
    }
    let Ok(entradas) = std::fs::read_dir(de) else {
        fallos.push(de.display().to_string());
        return;
    };
    for e in entradas.flatten() {
        let (origen, destino) = (e.path(), a.join(e.file_name()));
        match e.file_type() {
            Ok(t) if t.is_dir() => copiar(&origen, &destino, fallos),
            Ok(t) if t.is_file() && std::fs::copy(&origen, &destino).is_err() => fallos.push(origen.display().to_string()),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copia_una_vez_y_deja_lo_viejo() {
        let base = std::env::temp_dir().join(format!("streamingo-migrar-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (viejo, nuevo) = (base.join(VIEJO), base.join(NUEVO));
        std::fs::create_dir_all(viejo.join("copias")).unwrap();
        std::fs::write(viejo.join("config.json"), "{}").unwrap();
        std::fs::write(viejo.join("copias").join("a.json"), "1").unwrap();
        assert!(migrar(&viejo, &nuevo).unwrap().starts_with("copiado"));
        assert_eq!(std::fs::read_to_string(nuevo.join("copias").join("a.json")).unwrap(), "1");
        assert!(viejo.join("config.json").exists());
        // Ya migrado: no se vuelve a tocar, aunque lo viejo cambie.
        std::fs::write(viejo.join("config.json"), "{\"x\":1}").unwrap();
        assert!(migrar(&viejo, &nuevo).is_none());
        assert_eq!(std::fs::read_to_string(nuevo.join("config.json")).unwrap(), "{}");
        // Sin carpeta vieja, nada.
        assert!(migrar(&base.join("nada"), &base.join("otra")).is_none());
        let _ = std::fs::remove_dir_all(&base);
    }
}
