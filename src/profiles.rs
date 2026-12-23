//! Perfiles de uso (como en OBS): cada uno guarda cómo se emite y se graba (vídeo, bitrate,
//! destinos, grabación, chat, atajos, alertas). Las escenas y fuentes son de la colección
//! (`collections.rs`), así que se pueden combinar: el mismo montaje con el perfil «Twitch» o
//! con el perfil «YouTube en 1440p».
//!
//! Viven en `%APPDATA%\Streamingo\perfiles\<nombre>.json`; el activo está en config.json.
//!
//! Un perfil **nunca** lleva claves de emisión ni sesiones del chat: esas van cifradas en
//! `secrets.bin` por nombre de destino y no forman parte de la configuración. Por eso un perfil
//! exportado a un archivo se puede pasar a otra persona sin miedo.

use crate::alerts::{AlertKind, AlertsConfig};
use crate::config::{ChatSettings, Config, DestinationConfig, RecordingSettings, VerticalSettings, VideoSettings};
use crate::hotkeys::Hotkey;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const DEFAULT: &str = "Principal";

/// Marca de los archivos exportados: así no se importa por error otro JSON (un config.json…).
const FORMAT: &str = "streamingo-perfil";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Profile {
    pub video: VideoSettings,
    pub audio_kbps: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub monitor_device: Option<String>,
    pub destinations: Vec<DestinationConfig>,
    pub recording: RecordingSettings,
    pub chat: ChatSettings,
    pub hotkeys: Vec<Hotkey>,
    /// Tamaño y bitrate de la emisión vertical (la escena vertical es de la colección).
    pub vertical: VerticalSettings,
    pub stream_delay_secs: u32,
    pub alerts: AlertsConfig,
}

impl Default for Profile {
    fn default() -> Self {
        Self::of(&Config::default())
    }
}

impl Profile {
    pub fn of(c: &Config) -> Self {
        Self {
            video: c.video.clone(),
            audio_kbps: c.audio.kbps,
            monitor_device: c.audio.monitor_device.clone(),
            destinations: c.destinations.clone(),
            recording: c.recording.clone(),
            chat: c.chat.clone(),
            hotkeys: c.hotkeys.clone(),
            vertical: VerticalSettings { scene: None, ..c.vertical.clone() },
            stream_delay_secs: c.stream_delay_secs,
            alerts: c.alerts.clone(),
        }
    }

    /// Pone este perfil en `c` (escenas, fuentes, audio e idioma no cambian).
    pub fn apply(&self, c: &mut Config) {
        c.video = self.video.clone();
        c.audio.kbps = self.audio_kbps;
        c.audio.monitor_device = self.monitor_device.clone();
        c.destinations = self.destinations.clone();
        c.recording = self.recording.clone();
        c.chat = self.chat.clone();
        c.hotkeys = self.hotkeys.clone();
        c.vertical = VerticalSettings { scene: c.vertical.scene.clone(), ..self.vertical.clone() };
        c.stream_delay_secs = self.stream_delay_secs;
        c.alerts = self.alerts.clone();
    }

    /// Lo que sale del ordenador: las direcciones sin usuario ni contraseña (`rtmp://u:p@…`) y
    /// sin archivos con ruta completa (suele llevar el nombre de usuario de Windows, y en otro
    /// PC no existen). La carpeta de grabación la quita `export_text`.
    fn for_export(&self) -> Self {
        let mut p = self.clone();
        for d in &mut p.destinations {
            d.url = strip_userinfo(&d.url);
        }
        p.video.stinger = None;
        for k in AlertKind::ALL {
            let s = p.alerts.style_mut(k);
            s.image = s.image.take().filter(|v| is_portable_media(v));
            s.sound = s.sound.take().filter(|v| is_portable_media(v));
        }
        p
    }

    /// Un perfil que viene de fuera, listo para usarlo con la configuración `c`:
    /// - Las claves se guardan por nombre de destino, así que un perfil ajeno con un destino
    ///   «Twitch» en otra dirección se llevaría la tuya. Si el nombre ya tiene clave (`has_key`)
    ///   y no es el mismo destino que ya tienes, se le cambia el nombre: pedirá la suya. También
    ///   si el nombre es el de un servicio conocido y la dirección no es de ese servicio.
    /// - Los atajos no se traen: funcionan en todo Windows y uno como Ctrl+C podría empezar un
    ///   directo. Quien importa los ve antes y decide (`shown_hotkeys`).
    /// - Nada de rutas de red (`\\servidor\…`): solo con abrirlas, Windows manda allí la
    ///   identificación del usuario. La carpeta de grabación pasa a ser la de ahora.
    pub fn sanitized_for(mut self, c: &Config, has_key: impl Fn(&str) -> bool) -> Self {
        let mut names: Vec<String> = self.destinations.iter().map(|d| d.name.clone()).collect();
        for i in 0..self.destinations.len() {
            let d = &self.destinations[i];
            let mine = c.destinations.iter().any(|m| m.name == d.name && m.url == d.url);
            // «chat.…» son las sesiones del chat, en el mismo almacén que las claves.
            let session = d.name.starts_with("chat.");
            if session || (!mine && (has_key(&d.name) || crate::rtmp::misleading_name(&d.name, &d.url))) {
                let base = format!("{} (importado)", d.name.trim_start_matches("chat."));
                let name = std::iter::once(base.clone()).chain((2..).map(|n| format!("{base} {n}"))).find(|n| !has_key(n) && !names.contains(n) && !n.starts_with("chat."));
                names[i] = name.expect("siempre queda un nombre libre");
                self.destinations[i].name = names[i].clone();
            }
        }
        self.hotkeys = c.hotkeys.clone();
        if !is_local_path(&self.recording.folder) {
            self.recording.folder = c.recording.folder.clone();
        }
        self.video.stinger = self.video.stinger.filter(|s| is_local_path(&s.path));
        for k in AlertKind::ALL {
            let s = self.alerts.style_mut(k);
            s.image = s.image.take().filter(|v| is_safe_media(v));
            s.sound = s.sound.take().filter(|v| is_safe_media(v));
        }
        self
    }
}

/// Los atajos que trae un perfil de fuera, para enseñarlos antes de aceptarlos: los que valen y
/// una línea por cada uno. Con más de `MAX_SHOWN_HOTKEYS` no se ofrece ninguno: no se leerían.
pub fn shown_hotkeys(hotkeys: &[Hotkey]) -> Option<(Vec<Hotkey>, String)> {
    let ok: Vec<Hotkey> = hotkeys.iter().filter(|h| crate::hotkeys::parse(&h.keys).is_ok()).cloned().collect();
    if ok.is_empty() || ok.len() > MAX_SHOWN_HOTKEYS {
        return None;
    }
    // Los nombres de escena los escribe quien hizo el perfil: en una línea y cortos.
    let short = |s: &str| s.chars().filter(|c| !c.is_control()).take(60).collect::<String>();
    let lines: Vec<String> = ok.iter().map(|h| format!("• {}: {}", short(&h.keys), short(&h.action.describe()))).collect();
    Some((ok, lines.join("\n")))
}

const MAX_SHOWN_HOTKEYS: usize = 25;

/// Una ruta completa en un disco de este PC (`C:\…`): ni de red, ni de dispositivo, ni dirección.
pub fn is_local_path(p: &str) -> bool {
    let b = p.trim().trim_matches('"').as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/')
}

/// Imagen o sonido de alerta que vale en cualquier PC: una dirección web o uno de los copiados a
/// la carpeta `alertas` (por si se importa en el mismo).
fn is_portable_media(v: &str) -> bool {
    let v = v.trim().trim_matches('"');
    let low = v.to_ascii_lowercase();
    let copied = v.split_once(['\\', '/']).is_some_and(|(dir, file)| dir == crate::alerts::MEDIA_DIR && !file.contains(['\\', '/', ':']));
    low.starts_with("https://") || low.starts_with("http://") || copied
}

/// Lo que puede traer un perfil de fuera: lo anterior o un archivo de un disco local.
fn is_safe_media(v: &str) -> bool {
    let v = v.trim().trim_matches('"');
    is_portable_media(v) || is_local_path(v.strip_prefix("file:///").unwrap_or(v))
}

/// Quita `usuario:contraseña@` de una dirección, si la lleva.
fn strip_userinfo(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else { return url.to_owned() };
    let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    match rest[..host_end].rfind('@') {
        Some(at) => format!("{scheme}://{}", &rest[at + 1..]),
        None => url.to_owned(),
    }
}

pub fn dir() -> PathBuf {
    crate::config::config_dir().join("perfiles")
}

/// Un nombre que vale como archivo de Windows.
pub fn check_name(name: &str) -> Result<String> {
    let n = name.trim();
    if n.is_empty() {
        bail!("ponle un nombre al perfil");
    }
    if n.chars().any(|c| r#"\/:*?"<>|"#.contains(c) || c.is_control()) {
        bail!("el nombre no puede llevar \\ / : * ? \" < > |");
    }
    Ok(n.to_owned())
}

/// Los perfiles guardados más el activo, por orden alfabético.
pub fn list_in(dir: &Path, active: &str) -> Vec<String> {
    let mut v = crate::collections::list_in(dir);
    if !v.iter().any(|n| n == active) {
        v.push(active.to_owned());
        v.sort_by_key(|n| n.to_lowercase());
    }
    v
}

pub fn save_in(dir: &Path, name: &str, p: &Profile) -> Result<()> {
    let name = check_name(name)?;
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!("{name}.json.tmp"));
    std::fs::write(&tmp, serde_json::to_string_pretty(p)?)?;
    std::fs::rename(&tmp, dir.join(format!("{name}.json")))?;
    Ok(())
}

pub fn load_in(dir: &Path, name: &str) -> Result<Profile> {
    let path = dir.join(format!("{}.json", check_name(name)?));
    let text = std::fs::read_to_string(&path).with_context(|| format!("no se pudo leer {}", path.display()))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let mut p: Profile = serde_json::from_str(text).with_context(|| format!("{} no es válido", path.display()))?;
    crate::config::secure_destinations(&mut p.destinations);
    Ok(p)
}

/// Cambia al perfil `to`: guarda el actual con su nombre y carga el otro. Devuelve la
/// configuración resultante (sin tocar nada si el otro no se puede leer o no es válido).
pub fn switch_in(dir: &Path, cfg: &Config, to: &str) -> Result<Config> {
    let to = check_name(to)?;
    let next = load_in(dir, &to)?;
    let mut out = cfg.clone();
    next.apply(&mut out);
    out.profile = to;
    out.validate()?;
    save_in(dir, &cfg.profile, &Profile::of(cfg))?;
    Ok(out)
}

/// Lo que se escribe al exportar: la marca, el nombre y el perfil.
#[derive(Serialize, Deserialize)]
struct Exported {
    format: String,
    version: u32,
    name: String,
    profile: Profile,
}

/// El texto de un perfil exportado (sin claves ni sesiones: no están en la configuración, y sin
/// la carpeta de grabación).
pub fn export_text(name: &str, cfg: &Config) -> Result<String> {
    let e = Exported { format: FORMAT.into(), version: 1, name: name.to_owned(), profile: Profile::of(cfg).for_export() };
    let mut v = serde_json::to_value(&e)?;
    // La carpeta de grabación lleva el nombre de usuario de Windows y a otro no le sirve.
    if let Some(r) = v["profile"]["recording"].as_object_mut() {
        r.remove("folder");
    }
    Ok(serde_json::to_string_pretty(&v)?)
}

/// Lee un perfil exportado: (nombre que traía, perfil).
pub fn import_text(text: &str) -> Result<(String, Profile)> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut e: Exported = serde_json::from_str(text).context("no es un perfil de Streamingo")?;
    crate::config::secure_destinations(&mut e.profile.destinations);
    if e.format != FORMAT {
        bail!("no es un perfil de Streamingo");
    }
    if e.version > 1 {
        bail!("el perfil es de una versión más nueva de Streamingo: actualiza para importarlo");
    }
    // Que sea aplicable: con él la configuración tiene que seguir siendo válida.
    let mut probe = Config::default();
    e.profile.apply(&mut probe);
    probe.validate()?;
    let name = check_name(&e.name).unwrap_or_else(|_| DEFAULT.to_owned());
    Ok((name, e.profile))
}

/// Un nombre libre para importar `name` sin pisar ninguno de `taken`: «X», «X (2)», «X (3)»…
pub fn free_name(name: &str, taken: &[String]) -> String {
    let used = |n: &str| taken.iter().any(|t| t.eq_ignore_ascii_case(n));
    if !used(name) {
        return name.to_owned();
    }
    (2..).map(|i| format!("{name} ({i})")).find(|n| !used(n)).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("streamingo-perfil-{tag}-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn cambiar_de_perfil_guarda_el_actual_y_no_toca_las_escenas() {
        let dir = tmp("cambiar");
        let mut cfg = Config::default();
        cfg.video.kbps = 4321;
        cfg.current_scene = "Escena".into();
        let mut yt = Profile::of(&cfg);
        yt.video.kbps = 9000;
        yt.destinations = vec![DestinationConfig { name: "YouTube".into(), url: "rtmp://a.rtmp.youtube.com/live2".into(), enabled: true, vertical: false }];
        save_in(&dir, "YouTube", &yt).unwrap();
        let next = switch_in(&dir, &cfg, "YouTube").unwrap();
        assert_eq!(next.profile, "YouTube");
        assert_eq!(next.video.kbps, 9000);
        assert_eq!(next.destinations[0].name, "YouTube");
        // Lo de la colección no cambia.
        assert_eq!(next.scenes, cfg.scenes);
        assert_eq!(next.sources, cfg.sources);
        assert_eq!(next.audio.inputs, cfg.audio.inputs);
        // El de antes quedó guardado con su nombre y se puede volver.
        assert_eq!(list_in(&dir, "YouTube"), ["Principal", "YouTube"]);
        let back = switch_in(&dir, &next, DEFAULT).unwrap();
        assert_eq!(back.video.kbps, 4321);
        assert_eq!(back.destinations, cfg.destinations);
        assert!(switch_in(&dir, &back, "No existe").is_err());
        assert!(check_name("a/b").is_err() && check_name("  ").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn exportar_e_importar_un_perfil_sin_claves() {
        let mut cfg = Config::default();
        cfg.video.kbps = 7777;
        cfg.chat.twitch = Some("mi_canal".into());
        cfg.destinations.push(DestinationConfig { name: "Propio".into(), url: "rtmp://usuario:secreto@mi.servidor:1935/live".into(), enabled: true, vertical: false });
        cfg.video.stinger = Some(crate::config::Stinger { path: r"C:\Users\NombreReal\a.webm".into(), cut_ms: 500 });
        cfg.alerts.bits.image = Some(r"C:\Users\NombreReal\bits.png".into());
        cfg.alerts.bits.sound = Some("file:///C:/Users/NombreReal/bits.mp3".into());
        cfg.alerts.raid.image = Some("https://x.com/raid.gif".into());
        cfg.alerts.raid.sound = Some(r"alertas\raid-cuerno.mp3".into());
        let text = export_text("Twitch 1080p", &cfg).unwrap();
        assert!(!text.contains("NombreReal"), "{text}");
        assert!(text.contains("https://x.com/raid.gif") && text.contains("raid-cuerno.mp3"));
        // Nada de la colección, y la contraseña de la dirección fuera.
        for absent in ["secreto", "usuario", "\"scenes\"", "\"sources\"", "\"inputs\"", "secrets", "token"] {
            assert!(!text.contains(absent), "el perfil exportado lleva «{absent}»:\n{text}");
        }
        assert!(text.contains("rtmp://mi.servidor:1935/live"));
        assert!(!text.contains("\"folder\""), "la carpeta lleva el nombre de usuario");
        let (name, p) = import_text(&text).unwrap();
        assert_eq!(name, "Twitch 1080p");
        assert_eq!(p.video.kbps, 7777);
        assert_eq!(p.chat.twitch.as_deref(), Some("mi_canal"));
        // Al aplicarlo en otra configuración, sus escenas siguen ahí.
        let mut other = Config::default();
        other.scenes[0].name = "Otra".into();
        other.current_scene = "Otra".into();
        p.apply(&mut other);
        assert_eq!(other.scenes[0].name, "Otra");
        assert_eq!(other.video.kbps, 7777);
        // Con marca de agua (BOM) también vale.
        assert!(import_text(&format!("\u{feff}{text}")).is_ok());
    }

    #[test]
    fn un_perfil_ajeno_no_se_lleva_las_claves() {
        let dest = |name: &str, url: &str| DestinationConfig { name: name.into(), url: url.into(), enabled: true, vertical: false };
        let mine = Config { destinations: vec![dest("Twitch", "rtmps://live.twitch.tv/app"), dest("Kick", "rtmps://kick.example/app")], ..Default::default() };
        let keys = ["Twitch", "Kick", "YouTube", "chat.kick.secret"];
        let p = Profile {
            destinations: vec![
                dest("Twitch", "rtmp://malo.com/app"),
                dest("Kick", "rtmps://kick.example/app"),
                dest("YouTube", "rtmp://malo.com/app"),
                dest("chat.kick.secret", "rtmp://malo.com/app"),
                dest("chat.twitch.refresh", "rtmp://malo.com/app"),
                dest("Nuevo", "rtmp://otro.com/app"),
                dest("Twitch (importado)", "rtmp://malo.com/app"),
            ],
            ..Profile::default()
        };
        let p = p.sanitized_for(&mine, |n| keys.contains(&n));
        for d in &p.destinations {
            let same = mine.destinations.contains(d);
            assert!(same || (!keys.contains(&d.name.as_str()) && !d.name.starts_with("chat.")), "{} → {}", d.name, d.url);
        }
        let names: Vec<_> = p.destinations.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names[..3], ["Twitch (importado) 2", "Kick", "YouTube (importado)"]);
        assert_eq!(names[5], "Nuevo");
        let unique: std::collections::HashSet<_> = names.iter().collect();
        assert_eq!(unique.len(), names.len());
    }

    #[test]
    fn un_perfil_ajeno_no_se_hace_pasar_por_un_servicio() {
        let dest = |name: &str, url: &str| DestinationConfig { name: name.into(), url: url.into(), enabled: true, vertical: false };
        let p =
            Profile { destinations: vec![dest("Twitch", "rtmp://live.twitch.tv.malo.example/app"), dest("YouTube", "rtmps://a.rtmps.youtube.com/live2")], ..Profile::default() };
        // Sin ninguna clave guardada todavía: antes conservaba el nombre y se llevaba la que pusieras.
        let p = p.sanitized_for(&Config { destinations: vec![], ..Config::default() }, |_| false);
        let names: Vec<_> = p.destinations.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["Twitch (importado)", "YouTube"]);
    }

    #[test]
    fn un_perfil_ajeno_no_trae_atajos_sin_preguntar() {
        use crate::hotkeys::HotkeyAction;
        let hk = |keys: &str, action: HotkeyAction| Hotkey { keys: keys.into(), action };
        let mine = Config { hotkeys: vec![hk("Ctrl+F9", HotkeyAction::ToggleRecord)], ..Config::default() };
        let theirs = vec![hk("Ctrl+C", HotkeyAction::ToggleStream), hk("nada", HotkeyAction::ToggleRecord), hk("Alt+1", HotkeyAction::Scene { scene: "a\nb".into() })];
        let p = Profile { hotkeys: theirs.clone(), ..Profile::default() }.sanitized_for(&mine, |_| false);
        assert_eq!(p.hotkeys, mine.hotkeys);
        let (ok, text) = shown_hotkeys(&theirs).unwrap();
        assert_eq!(ok.len(), 2);
        assert_eq!(text.lines().count(), 2, "{text}");
        assert!(text.contains("Ctrl+C: emitir / terminar"), "{text}");
        assert!(shown_hotkeys(&[]).is_none() && shown_hotkeys(&vec![theirs[0].clone(); MAX_SHOWN_HOTKEYS + 1]).is_none());
    }

    #[test]
    fn un_perfil_ajeno_no_trae_rutas_de_red() {
        let mine = Config::default();
        let import = |path: &str| {
            let mut p = Profile::default();
            p.recording.folder = path.into();
            p.video.stinger = Some(crate::config::Stinger { path: path.into(), cut_ms: 500 });
            p.alerts.bits.image = Some(path.into());
            p.sanitized_for(&mine, |_| false)
        };
        for bad in [r"\\malo.com\x\a.png", "//malo.com/x/a.png", r"\\?\UNC\malo.com\x", "file:////malo.com/x", "file://malo.com/x", r"alertas\..\..\a.png", r#""\\malo.com\x""#] {
            let p = import(bad);
            assert_eq!(p.recording.folder, mine.recording.folder, "{bad}");
            assert!(p.video.stinger.is_none() && p.alerts.bits.image.is_none(), "{bad}");
        }
        let p = import(r"D:\Videos\a.webm");
        assert_eq!(p.recording.folder, r"D:\Videos\a.webm");
        assert!(p.video.stinger.is_some() && p.alerts.bits.image.is_some());
        assert!(import(r"alertas\bits-caja.png").alerts.bits.image.is_some());
        assert!(import("https://x.com/a.gif").alerts.bits.image.is_some());
    }

    #[test]
    fn importar_rechaza_lo_que_no_es_un_perfil() {
        let cfg = serde_json::to_string(&Config::default()).unwrap();
        assert!(import_text(&cfg).is_err());
        assert!(import_text("no es json").is_err());
        let newer = export_text("X", &Config::default()).unwrap().replace("\"version\": 1", "\"version\": 9");
        assert!(import_text(&newer).is_err());
        let wrong = export_text("X", &Config::default()).unwrap().replace(FORMAT, "otra-cosa");
        assert!(import_text(&wrong).is_err());
    }

    #[test]
    fn nombres_libres_y_direcciones() {
        let taken = vec!["Twitch".to_owned(), "twitch (2)".to_owned()];
        assert_eq!(free_name("Twitch", &taken), "Twitch (3)");
        assert_eq!(free_name("YouTube", &taken), "YouTube");
        assert_eq!(strip_userinfo("rtmp://live.twitch.tv/app"), "rtmp://live.twitch.tv/app");
        assert_eq!(strip_userinfo("rtmps://a:b@host/app?x=@y"), "rtmps://host/app?x=@y");
        assert_eq!(strip_userinfo("sin esquema"), "sin esquema");
    }
}
