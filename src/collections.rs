//! Colecciones de escenas (como en OBS): cada una guarda sus escenas, fuentes y entradas de
//! audio, y sus escenas automáticas; el resto (vídeo, destinos, grabación, chat) es común.
//! Viven en `%APPDATA%\Streamingo\colecciones\<nombre>.json`; la activa está en config.json.

use crate::config::{AudioInputConfig, AutoScenes, Config, Scene, SourceConfig};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const DEFAULT: &str = "Principal";

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Collection {
    pub sources: Vec<SourceConfig>,
    pub scenes: Vec<Scene>,
    pub current_scene: String,
    pub inputs: Vec<AudioInputConfig>,
    pub auto_scenes: AutoScenes,
    pub vertical_scene: Option<String>,
}

impl Collection {
    pub fn of(c: &Config) -> Self {
        Self {
            sources: c.sources.clone(),
            scenes: c.scenes.clone(),
            current_scene: c.current_scene.clone(),
            inputs: c.audio.inputs.clone(),
            auto_scenes: c.auto_scenes.clone(),
            vertical_scene: c.vertical.scene.clone(),
        }
    }

    /// Pone esta colección en `c` (el resto de la configuración no cambia).
    pub fn apply(&self, c: &mut Config) {
        c.sources = self.sources.clone();
        c.scenes = self.scenes.clone();
        c.current_scene = self.current_scene.clone();
        c.audio.inputs = self.inputs.clone();
        c.auto_scenes = self.auto_scenes.clone();
        c.vertical.scene = self.vertical_scene.clone();
    }

    /// Una colección vacía: una escena sin nada y el micro.
    pub fn empty() -> Self {
        let d = Config::default();
        Self { scenes: vec![Scene { items: Vec::new(), ..d.scenes[0].clone() }], current_scene: d.current_scene.clone(), inputs: d.audio.inputs.clone(), ..Default::default() }
    }
}

pub fn dir() -> PathBuf {
    crate::config::config_dir().join("colecciones")
}

/// Un nombre que vale como archivo de Windows.
pub fn check_name(name: &str) -> Result<String> {
    let n = name.trim();
    if n.is_empty() {
        bail!("ponle un nombre a la colección");
    }
    if n.chars().any(|c| r#"\/:*?"<>|"#.contains(c) || c.is_control()) {
        bail!("el nombre no puede llevar \\ / : * ? \" < > |");
    }
    Ok(n.to_owned())
}

/// Las colecciones guardadas, por orden alfabético (la activa puede no estarlo aún).
pub fn list_in(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            (p.extension().is_some_and(|x| x == "json")).then(|| p.file_stem()?.to_str().map(str::to_owned)).flatten()
        })
        .collect();
    v.sort_by_key(|n| n.to_lowercase());
    v
}

pub fn save_in(dir: &Path, name: &str, col: &Collection) -> Result<()> {
    let name = check_name(name)?;
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!("{name}.json.tmp"));
    std::fs::write(&tmp, serde_json::to_string_pretty(col)?)?;
    std::fs::rename(&tmp, dir.join(format!("{name}.json")))?;
    Ok(())
}

pub fn load_in(dir: &Path, name: &str) -> Result<Collection> {
    let path = dir.join(format!("{}.json", check_name(name)?));
    let text = std::fs::read_to_string(&path).with_context(|| format!("no se pudo leer {}", path.display()))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    serde_json::from_str(text).with_context(|| format!("{} no es válida", path.display()))
}

/// Cambia a la colección `to`: guarda la actual con su nombre y carga la otra. Devuelve la
/// configuración resultante (sin tocar nada si la otra no se puede leer o no es válida).
pub fn switch_in(dir: &Path, cfg: &Config, to: &str) -> Result<Config> {
    let to = check_name(to)?;
    let next = load_in(dir, &to)?;
    let mut out = cfg.clone();
    next.apply(&mut out);
    out.collection = to;
    out.validate()?;
    save_in(dir, &cfg.collection, &Collection::of(cfg))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("streamingo-col-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn cambiar_de_coleccion_guarda_la_actual_y_carga_la_otra() {
        let dir = tmp();
        let mut cfg = Config { collection: DEFAULT.into(), ..Default::default() };
        cfg.video.kbps = 4321; // lo común no cambia
        // Una colección «Charla» con su escena.
        let mut charla = Collection::empty();
        charla.scenes[0].name = "Charlando".into();
        charla.current_scene = "Charlando".into();
        save_in(&dir, "Charla", &charla).unwrap();
        let next = switch_in(&dir, &cfg, "Charla").unwrap();
        assert_eq!(next.collection, "Charla");
        assert_eq!(next.current_scene, "Charlando");
        assert_eq!(next.video.kbps, 4321);
        // La de antes quedó guardada con su nombre y se puede volver.
        assert_eq!(list_in(&dir), ["Charla", "Principal"]);
        let back = switch_in(&dir, &next, DEFAULT).unwrap();
        assert_eq!(back.scenes, cfg.scenes);
        // Una que no existe no cambia nada.
        assert!(switch_in(&dir, &back, "No existe").is_err());
        assert!(check_name("a/b").is_err() && check_name("  ").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
