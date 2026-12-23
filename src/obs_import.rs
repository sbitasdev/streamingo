//! Importa una colección de escenas de OBS a la configuración de Streamingo.
//!
//!   streamingo import-obs [--coleccion Multistream] [--perfil Multistream] [--salida config.json] [--claves]
//!
//! - Escenas anidadas: se aplanan (Streamingo no anida); cada fuente hija se recoloca en la escena padre.
//! - Grupos: OBS guarda una copia de sus elementos en la escena (`group_item_backup`) con
//!   coordenadas absolutas; se usan esas y se ignora el grupo.
//! - Audio: todas las fuentes de audio pasan al mezclador global con su volumen.
//! - Atajos: cambiar a escena y silenciar (de la colección), emitir, grabar y guardar
//!   repetición (del perfil), si Streamingo puede registrarlos (con Ctrl/Alt/Shift/Win, o F13–F24
//!   y teclado numérico solos). Empezar y parar se juntan en un atajo, como en Streamingo.
//! - `--claves`: copia las claves de emisión de OBS (y las salidas de Aitum Multistream) al
//!   almacén cifrado de Streamingo. Nunca se muestran.

use crate::compositor::Rect;
use crate::config::{AudioInputConfig, AudioKind, Config, DestinationConfig, Scene, SceneItem, SourceConfig, SourceKind};
use crate::hotkeys::{Hotkey, HotkeyAction};
use crate::secrets::Secrets;
use anyhow::{Context, Result, anyhow, bail};
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;

fn obs_dir() -> PathBuf {
    PathBuf::from(std::env::var("APPDATA").unwrap_or_default()).join("obs-studio")
}

fn ini_value(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|l| l.strip_prefix(&format!("{key}=")).map(|v| v.trim().to_owned()))
}

/// Ejecutable de la cadena "Título:Clase:programa.exe" que guarda OBS.
pub fn exe_of(window: &str) -> Option<String> {
    let exe = window.rsplit(':').next()?.trim();
    exe.to_lowercase().ends_with(".exe").then(|| exe.to_owned())
}

/// Dónde está lo que nombra una colección.
#[derive(Debug, PartialEq)]
enum Place {
    /// Un disco de este PC, una dirección web o nada.
    Fine,
    /// Otro equipo de la red: Windows le mandaría tu usuario y tu contraseña cifrada al abrirlo.
    Network(String),
    /// Una ruta de dispositivo o a medias.
    Odd,
}

/// Direcciones que se abren sin pasar por las carpetas compartidas de Windows.
const WEB_SCHEMES: [&str; 8] = ["http", "https", "rtsp", "rtmp", "rtmps", "srt", "udp", "rtp"];

fn place_of(value: &str) -> Place {
    let v = value.trim().trim_matches('"').trim();
    if v.is_empty() || crate::profiles::is_local_path(v) {
        return Place::Fine;
    }
    let low = v.to_lowercase();
    if low.split_once("://").is_some_and(|(scheme, _)| WEB_SCHEMES.contains(&scheme)) {
        return Place::Fine;
    }
    // «file:///C:/…» es de este PC; «file://servidor/…», de otro.
    let (path, url) = match low.strip_prefix("file:") {
        Some(_) => (&v[5..], true),
        None => (v, false),
    };
    let slashes = path.replace('/', "\\");
    let rest = slashes.trim_start_matches('\\');
    if url && crate::profiles::is_local_path(rest) {
        return Place::Fine;
    }
    let start = slashes.len() - rest.len();
    let host = rest.split('\\').next().unwrap_or("");
    if start < 2 || host.is_empty() || host.starts_with(['?', '.']) || host.contains(':') {
        return Place::Odd;
    }
    Place::Network(host.to_owned())
}

/// La dirección de una página: como un archivo, pero además vale «ejemplo.com» sin nada delante.
fn place_of_url(value: &str) -> Place {
    let v = value.trim();
    let low = v.to_lowercase();
    let page = ["about:", "data:"].iter().any(|s| low.starts_with(s)) || (!low.starts_with("file:") && !v.contains('\\') && !v.starts_with('/'));
    if page && !low.contains("://") { Place::Fine } else { place_of(v) }
}

/// Un archivo de este PC o una dirección web, no uno de otro equipo de la red.
pub fn is_own_file(value: &str) -> bool {
    place_of(value) == Place::Fine
}

/// Lo mismo, para la dirección de una página.
pub fn is_own_url(value: &str) -> bool {
    place_of_url(value) == Place::Fine
}

/// Quita de una colección ajena los archivos de otros equipos y las rutas raras, antes de abrir
/// nada. Devuelve los equipos que nombraba; con `allow_network` se dejan (el usuario dijo que sí).
fn drop_foreign_paths(collection: &mut Value, allow_network: bool, warnings: &mut Vec<String>) -> Vec<String> {
    let mut hosts = Vec::new();
    let mut refuse = |owner: &str, value: &str, url: bool| -> bool {
        let place = if url { place_of_url(value) } else { place_of(value) };
        match place {
            Place::Fine => return false,
            Place::Network(host) => {
                if !hosts.contains(&host) {
                    hosts.push(host.clone());
                }
                if allow_network {
                    return false;
                }
                warn_once(warnings, format!("«{owner}»: usa un archivo de otro equipo de la red ({host}); no se ha abierto ni importado"));
            }
            Place::Odd => warn_once(warnings, format!("«{owner}»: usa un archivo que no está en un disco de este PC; no se ha importado")),
        }
        true
    };
    for key in ["sources", "groups", "transitions"] {
        for src in collection.get_mut(key).and_then(Value::as_array_mut).into_iter().flatten() {
            let owner = src["name"].as_str().unwrap_or("").to_owned();
            for (field, url) in [("file", false), ("text_file", false), ("local_file", false), ("input", false), ("path", false), ("url", true)] {
                if src["settings"][field].as_str().is_some_and(|v| refuse(&owner, v, url)) {
                    src["settings"][field] = Value::String(String::new());
                }
            }
            if let Some(files) = src.pointer_mut("/settings/files").and_then(Value::as_array_mut) {
                files.retain(|f| !f["value"].as_str().is_some_and(|v| refuse(&owner, v, false)));
            }
            if let Some(filters) = src.get_mut("filters").and_then(Value::as_array_mut) {
                filters.retain(|f| !f["settings"]["image_path"].as_str().is_some_and(|v| refuse(&owner, v, false)));
            }
        }
    }
    hosts
}

struct Obs<'a> {
    sources: HashMap<&'a str, &'a Value>,
    canvas: (f32, f32),
    image_sizes: HashMap<String, (f32, f32)>,
    warnings: Vec<String>,
}

/// Giro y volteo de un elemento, como en `SceneItem`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Turn {
    rotation: f32,
    flip_h: bool,
    flip_v: bool,
}

/// Gira `p` alrededor de `center`, en grados en sentido horario (con la y hacia abajo).
fn rotate(p: (f32, f32), center: (f32, f32), deg: f32) -> (f32, f32) {
    let (sin, cos) = deg.to_radians().sin_cos();
    let (dx, dy) = (p.0 - center.0, p.1 - center.1);
    (center.0 + dx * cos - dy * sin, center.1 + dx * sin + dy * cos)
}

fn v2(v: &Value) -> Option<(f32, f32)> {
    Some((v["x"].as_f64()? as f32, v["y"].as_f64()? as f32))
}

impl<'a> Obs<'a> {
    fn kind(&self, name: &str) -> &str {
        self.sources.get(name).and_then(|s| s["id"].as_str()).unwrap_or("")
    }

    /// Tamaño "natural" de una fuente (lo que mide sin escalar).
    fn source_size(&mut self, name: &str) -> (f32, f32) {
        let Some(src) = self.sources.get(name).copied() else { return self.canvas };
        let st = &src["settings"];
        match src["id"].as_str().unwrap_or("") {
            "browser_source" => (st["width"].as_f64().unwrap_or(800.0) as f32, st["height"].as_f64().unwrap_or(600.0) as f32),
            "image_source" => {
                let file = st["file"].as_str().unwrap_or("").to_owned();
                if let Some(s) = self.image_sizes.get(&file) {
                    return *s;
                }
                let size = crate::sources::load_image(&file).map(|(w, h, _)| (w as f32, h as f32)).unwrap_or(self.canvas);
                self.image_sizes.insert(file, size);
                size
            }
            "dshow_input" => st["resolution"].as_str().and_then(|r| r.split_once('x')).and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?))).unwrap_or((1920.0, 1080.0)),
            "scene" => self.scene_size(name),
            "ffmpeg_source" => obs_media_path(st).and_then(|p| crate::sources::media_size(&p)).map_or(self.canvas, |(w, h)| (w as f32, h as f32)),
            "slideshow" | "slideshow_v2" => {
                let (files, _, _, _, custom) = obs_slideshow(st);
                slideshow_size(&files, custom).map_or(self.canvas, |(w, h)| (w as f32, h as f32))
            }
            id if is_text(id) => {
                let (text, file, style, extents) = obs_text(id, st);
                extents
                    .or_else(|| crate::sources::measure_text(&crate::sources::text_content(&text, file.as_deref()).unwrap_or(text), &style).ok())
                    .map_or(self.canvas, |(w, h)| (w as f32, h as f32))
            }
            _ => self.canvas,
        }
    }

    /// Las escenas anidadas de OBS 30 pueden tener su propio tamaño (el `scale_ref` de sus elementos).
    fn scene_size(&self, scene: &str) -> (f32, f32) {
        let items = self.sources.get(scene).and_then(|s| s["settings"]["items"].as_array());
        items.and_then(|i| i.first()).and_then(|it| v2(&it["scale_ref"])).unwrap_or(self.canvas)
    }

    /// Rectángulo final de un elemento (en coordenadas de su escena), recorte de la fuente y
    /// giro/volteo. OBS gira y voltea alrededor de `pos` (la esquina de arriba a la
    /// izquierda); Streamingo, alrededor del centro: se recoloca el rectángulo para que quede igual.
    fn place(&mut self, it: &Value, scene_ref: (f32, f32)) -> (Rect, [u32; 4], Turn) {
        let (mut r, crop, pos) = self.place_unturned(it, scene_ref);
        let scale = v2(&it["scale"]).unwrap_or((1.0, 1.0));
        let turn = Turn { rotation: it["rot"].as_f64().unwrap_or(0.0) as f32, flip_h: scale.0 < 0.0, flip_v: scale.1 < 0.0 };
        // Con escala negativa la caja sale hacia el otro lado de `pos` (espejo sobre él).
        if turn.flip_h {
            r.x = 2.0 * pos.0 - r.x - r.w;
        }
        if turn.flip_v {
            r.y = 2.0 * pos.1 - r.y - r.h;
        }
        if turn.rotation != 0.0 {
            let (cx, cy) = rotate((r.x + r.w / 2.0, r.y + r.h / 2.0), pos, turn.rotation);
            (r.x, r.y) = (cx - r.w / 2.0, cy - r.h / 2.0);
        }
        (r, crop, turn)
    }

    fn place_unturned(&mut self, it: &Value, scene_ref: (f32, f32)) -> (Rect, [u32; 4], (f32, f32)) {
        let name = it["name"].as_str().unwrap_or("");
        let (sw, sh) = self.source_size(name);
        let sref = v2(&it["scale_ref"]).unwrap_or(scene_ref);
        // OBS 30: las coordenadas relativas mandan sobre las absolutas (en unidades de media altura).
        let rel = |v: (f32, f32), center: bool| -> (f32, f32) {
            let half = sref.1 / 2.0;
            if center { (v.0 * half + sref.0 / 2.0, v.1 * half + sref.1 / 2.0) } else { (v.0 * half, v.1 * half) }
        };
        let pos = v2(&it["pos_rel"]).map(|p| rel(p, true)).or_else(|| v2(&it["pos"])).unwrap_or((0.0, 0.0));
        let bounds = v2(&it["bounds_rel"]).map(|b| rel(b, false)).or_else(|| v2(&it["bounds"])).unwrap_or((0.0, 0.0));
        let scale = v2(&it["scale"]).map(|(x, y)| (x.abs(), y.abs())).unwrap_or((1.0, 1.0));
        let crop = ["crop_left", "crop_top", "crop_right", "crop_bottom"].map(|k| it[k].as_u64().unwrap_or(0) as u32);
        let (cw, ch) = ((sw - (crop[0] + crop[2]) as f32).max(1.0), (sh - (crop[1] + crop[3]) as f32).max(1.0));
        let bt = it["bounds_type"].as_u64().unwrap_or(0);
        if bt == 0 || bounds.0 <= 0.0 || bounds.1 <= 0.0 {
            return (Rect { x: pos.0, y: pos.1, w: cw * scale.0, h: ch * scale.1 }, crop, pos);
        }
        let (bw, bh) = bounds;
        match bt {
            // 1: estirar a la caja.
            1 => (Rect { x: pos.0, y: pos.1, w: bw, h: bh }, crop, pos),
            // 3: rellenar la caja recortando lo que sobra (centrado).
            3 => {
                let s = (bw / cw).max(bh / ch);
                let (extra_w, extra_h) = (((cw * s - bw) / s).max(0.0), ((ch * s - bh) / s).max(0.0));
                let c = [crop[0] + (extra_w / 2.0) as u32, crop[1] + (extra_h / 2.0) as u32, crop[2] + (extra_w / 2.0) as u32, crop[3] + (extra_h / 2.0) as u32];
                (Rect { x: pos.0, y: pos.1, w: bw, h: bh }, c, pos)
            }
            // 2 (y el resto): encajar dentro de la caja, centrado.
            _ => {
                let s = match bt {
                    4 => bw / cw,
                    5 => bh / ch,
                    6 => (bw / cw).min(bh / ch).min(1.0),
                    _ => (bw / cw).min(bh / ch),
                };
                let (w, h) = (cw * s, ch * s);
                (Rect { x: pos.0 + (bw - w) / 2.0, y: pos.1 + (bh - h) / 2.0, w, h }, crop, pos)
            }
        }
    }

    /// Elementos visuales de una escena, con las anidadas aplanadas.
    fn flatten(&mut self, scene: &str, depth: u32) -> Vec<SceneItem> {
        if depth > 8 {
            return Vec::new();
        }
        let items: Vec<Value> = self.sources.get(scene).and_then(|s| s["settings"]["items"].as_array()).cloned().unwrap_or_default();
        let scene_ref = self.scene_size(scene);
        let mut out = Vec::new();
        for it in &items {
            let name = it["name"].as_str().unwrap_or("").to_owned();
            let visible = it["visible"].as_bool().unwrap_or(true);
            let kind = self.kind(&name).to_owned();
            if kind.is_empty() || kind.starts_with("wasapi") || kind == "group" {
                continue; // grupos: ya vienen sus copias; audio: va al mezclador
            }
            let (rect, crop, turn) = self.place(it, scene_ref);
            if kind == "scene" {
                let (nw, _) = self.scene_size(&name);
                let s = rect.w / nw.max(1.0);
                let center = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
                for mut child in self.flatten(&name, depth + 1) {
                    child.x = rect.x + child.x * s;
                    child.y = rect.y + child.y * s;
                    child.w *= s;
                    child.h *= s;
                    child.visible &= visible;
                    // La escena anidada volteada o girada arrastra a sus elementos.
                    let mut c = (child.x + child.w / 2.0, child.y + child.h / 2.0);
                    if turn.flip_h {
                        c.0 = 2.0 * center.0 - c.0;
                        child.flip_h ^= true;
                    }
                    if turn.flip_v {
                        c.1 = 2.0 * center.1 - c.1;
                        child.flip_v ^= true;
                    }
                    if turn.flip_h != turn.flip_v {
                        child.rotation = -child.rotation;
                    }
                    c = rotate(c, center, turn.rotation);
                    child.rotation = (child.rotation + turn.rotation).rem_euclid(360.0);
                    (child.x, child.y) = (c.0 - child.w / 2.0, c.1 - child.h / 2.0);
                    out.push(child);
                }
                continue;
            }
            let (filters, opacity) = self.sources.get(name.as_str()).map(|s| video_filters(s, &mut self.warnings)).unwrap_or_default();
            out.push(SceneItem {
                source: name,
                x: rect.x.round(),
                y: rect.y.round(),
                w: rect.w.round(),
                h: rect.h.round(),
                crop,
                opacity,
                visible,
                filters,
                rotation: turn.rotation.rem_euclid(360.0),
                flip_h: turn.flip_h,
                flip_v: turn.flip_v,
                fade_ms: 0,
            });
        }
        out
    }

    fn source_config(&mut self, name: &str) -> Option<SourceKind> {
        let src = *self.sources.get(name)?;
        let st = &src["settings"];
        let id = src["id"].as_str()?;
        Some(match id {
            "image_source" => SourceKind::Image { path: st["file"].as_str()?.replace('/', "\\") },
            "dshow_input" => SourceKind::Camera { device: st["video_device_id"].as_str().map(|d| d.trim_end_matches(':').split(':').next().unwrap_or(d).to_owned()) },
            "monitor_capture" => SourceKind::Monitor { index: st["monitor"].as_u64().unwrap_or(0) as usize },
            "game_capture" | "window_capture" => match st["window"].as_str().and_then(exe_of) {
                Some(exe) => SourceKind::Window { matches: exe },
                None => {
                    self.warnings.push(format!("«{name}»: captura sin ventana elegida; se omite"));
                    return None;
                }
            },
            "browser_source" => SourceKind::Web {
                url: st["url"].as_str()?.to_owned(),
                width: st["width"].as_u64().unwrap_or(800) as u32,
                height: st["height"].as_u64().unwrap_or(600) as u32,
                css: st["css"].as_str().filter(|c| !c.trim().is_empty()).map(str::to_owned),
                shutdown: st["shutdown"].as_bool().unwrap_or(false),
            },
            "color_source" | "color_source_v3" => {
                let c = st["color"].as_u64().unwrap_or(0xFFFFFFFF) as u32; // ABGR
                SourceKind::Color { bgra: [(c >> 16) as u8, (c >> 8) as u8, c as u8, (c >> 24) as u8] }
            }
            "slideshow" | "slideshow_v2" => {
                let (files, interval_ms, looping, random, custom) = obs_slideshow(st);
                if files.is_empty() {
                    self.warnings.push(format!("«{name}»: presentación sin imágenes; se omite"));
                    return None;
                }
                let (width, height) = slideshow_size(&files, custom).unwrap_or((self.canvas.0 as u32, self.canvas.1 as u32));
                SourceKind::Slideshow { files, interval_ms, looping, random, width, height }
            }
            "ffmpeg_source" => match obs_media_path(st) {
                Some(path) => SourceKind::Media { path, looping: st["looping"].as_bool().unwrap_or(false) },
                None => {
                    self.warnings.push(format!("«{name}»: multimedia sin archivo; se omite"));
                    return None;
                }
            },
            id if is_text(id) => {
                let (text, file, style, extents) = obs_text(id, st);
                let (width, height) = match extents {
                    Some(e) => e,
                    None => {
                        let (w, h) = self.source_size(name);
                        (w as u32, h as u32)
                    }
                };
                SourceKind::Text { text, file, style, width, height }
            }
            other => {
                self.warnings.push(format!("«{name}»: tipo «{other}» aún no soportado; se omite"));
                return None;
            }
        })
    }
}

/// Kick (Amazon IVS) da el servidor sin aplicación; la suya es «app».
fn with_app(server: &str) -> String {
    let s = server.trim().trim_end_matches('/');
    let path = s.splitn(4, '/').nth(3).unwrap_or("");
    if path.is_empty() && s.contains("live-video.net") { format!("{s}/app") } else { s.to_owned() }
}

/// Fuente de texto de OBS (GDI+ y FreeType): texto, archivo, estilo y caja fija si la tiene.
fn obs_text(id: &str, st: &Value) -> (String, Option<String>, crate::text::TextStyle, Option<(u32, u32)>) {
    use crate::text::{TextAlign, TextStyle};
    let gdi = id.starts_with("text_gdiplus");
    let font = &st["font"];
    let flags = font["flags"].as_u64().unwrap_or(0);
    // Colores ABGR; en GDI+ la opacidad va aparte (0–100).
    let abgr = |c: u64, opacity: u64| -> [u8; 4] {
        let c = c as u32;
        let a = if gdi { (opacity.min(100) * 255 / 100) as u8 } else { (c >> 24) as u8 };
        [(c >> 16) as u8, (c >> 8) as u8, c as u8, a]
    };
    let (color, outline, outline_color) = if gdi {
        let outline = if st["outline"].as_bool() == Some(true) { st["outline_size"].as_u64().unwrap_or(2) as u32 } else { 0 };
        (
            abgr(st["color"].as_u64().unwrap_or(0xFFFFFF), st["opacity"].as_u64().unwrap_or(100)),
            outline,
            abgr(st["outline_color"].as_u64().unwrap_or(0xFFFFFF), st["outline_opacity"].as_u64().unwrap_or(100)),
        )
    } else {
        // FreeType: contorno negro de 2 px fijo; el color es el de arriba del degradado.
        let outline = if st["outline"].as_bool() == Some(true) { 2 } else { 0 };
        (abgr(st["color1"].as_u64().unwrap_or(0xFFFFFFFF), 0), outline, [0, 0, 0, 255])
    };
    let style = TextStyle {
        font: font["face"].as_str().unwrap_or("Arial").to_owned(),
        size: font["size"].as_u64().unwrap_or(if gdi { 36 } else { 32 }) as u32,
        bold: flags & 1 != 0,
        italic: flags & 2 != 0,
        color,
        outline,
        outline_color,
        align: TextAlign::from_obs(st["align"].as_str().unwrap_or("left")),
    };
    let (from_file, file_key) = if gdi { ("read_from_file", "file") } else { ("from_file", "text_file") };
    let file = (st[from_file].as_bool() == Some(true)).then(|| st[file_key].as_str().filter(|f| !f.is_empty()).map(|f| f.replace('/', "\\"))).flatten();
    let extents = (gdi && st["extents"].as_bool() == Some(true))
        .then(|| Some((st["extents_cx"].as_u64()? as u32, st["extents_cy"].as_u64()? as u32)))
        .flatten()
        .filter(|(w, h)| *w > 0 && *h > 0);
    (st["text"].as_str().unwrap_or("").to_owned(), file, style, extents)
}

/// Presentación de imágenes de OBS: archivos y carpetas, tiempo, bucle, azar y tamaño
/// propio (si no es «Automático»).
fn obs_slideshow(st: &Value) -> (Vec<String>, u32, bool, bool, Option<(u32, u32)>) {
    let files =
        st["files"].as_array().into_iter().flatten().filter(|f| f["hidden"].as_bool() != Some(true)).filter_map(|f| f["value"].as_str()).map(|f| f.replace('/', "\\")).collect();
    let size = st["use_custom_size"].as_str().and_then(|s| s.split_once('x')).and_then(|(w, h)| Some((w.trim().parse().ok()?, h.trim().parse().ok()?)));
    (files, st["slide_time"].as_u64().unwrap_or(8000) as u32, st["loop"].as_bool().unwrap_or(true), st["randomize"].as_bool().unwrap_or(false), size)
}

/// Tamaño de la caja de una presentación: el propio, o el de su primera imagen.
fn slideshow_size(files: &[String], custom: Option<(u32, u32)>) -> Option<(u32, u32)> {
    custom.or_else(|| crate::slides::expand(files).first().and_then(|f| crate::sources::load_image(f).ok()).map(|(w, h, _)| (w, h)))
}

/// Archivo (o dirección de red) de una fuente multimedia de OBS.
fn obs_media_path(st: &Value) -> Option<String> {
    if st["is_local_file"].as_bool() == Some(false) {
        st["input"].as_str().filter(|s| !s.is_empty()).map(str::to_owned)
    } else {
        st["local_file"].as_str().filter(|s| !s.is_empty()).map(|f| f.replace('/', "\\"))
    }
}

fn is_text(id: &str) -> bool {
    id.starts_with("text_gdiplus") || id.starts_with("text_ft2_source")
}

/// Filtros activos de una fuente de OBS: (id, ajustes, nombre visible).
fn obs_filters(src: &Value) -> Vec<(&str, &Value, &str)> {
    src["filters"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| f["enabled"].as_bool() != Some(false))
        .map(|f| (f["id"].as_str().unwrap_or(""), &f["settings"], f["name"].as_str().unwrap_or("")))
        .collect()
}

/// Filtros de audio y de vídeo que Streamingo entiende: una fuente multimedia tiene de los dos
/// y cada lado no avisa de los del otro.
const AUDIO_FILTERS: [&str; 6] = ["noise_suppress_filter", "noise_suppress_filter_v2", "noise_gate_filter", "compressor_filter", "gain_filter", "limiter_filter"];
const VIDEO_FILTERS: [&str; 10] = [
    "chroma_key_filter",
    "chroma_key_filter_v2",
    "color_filter",
    "color_filter_v2",
    "mask_filter",
    "mask_filter_v2",
    "scroll_filter",
    "sharpness_filter",
    "sharpness_filter_v2",
    "clut_filter",
];

fn warn_once(warnings: &mut Vec<String>, w: String) {
    if !warnings.contains(&w) {
        warnings.push(w);
    }
}

/// Croma y corrección de color de una fuente (OBS los pone en la fuente; Streamingo, en cada
/// elemento que la usa) y la opacidad del filtro de color.
fn video_filters(src: &Value, warnings: &mut Vec<String>) -> (crate::compositor::Filters, f32) {
    let mut f = crate::compositor::Filters::default();
    let mut opacity = 1.0;
    let name = src["name"].as_str().unwrap_or("");
    for (id, st, fname) in obs_filters(src) {
        let num = |k: &str, d: f64| st[k].as_f64().unwrap_or(d) as f32;
        match id {
            "chroma_key_filter" | "chroma_key_filter_v2" => {
                let color = match st["key_color_type"].as_str().unwrap_or("green") {
                    "blue" => [0, 0, 255],
                    "magenta" => [255, 0, 255],
                    "custom" => {
                        let c = st["key_color"].as_u64().unwrap_or(0x00FF00) as u32;
                        [c as u8, (c >> 8) as u8, (c >> 16) as u8]
                    }
                    _ => [0, 255, 0],
                };
                f.chroma = Some(crate::compositor::ChromaKey { color, similarity: num("similarity", 400.0) / 1000.0, smoothness: num("smoothness", 80.0) / 1000.0 });
            }
            "color_filter" | "color_filter_v2" => {
                // OBS: contraste y saturación van con 0 = igual; gamma en −3..3 con 0 = igual.
                f.brightness = num("brightness", 0.0);
                f.contrast = (num("contrast", 0.0) + 1.0).max(0.0);
                f.saturation = (num("saturation", 0.0) + 1.0).max(0.0);
                let g = num("gamma", 0.0);
                let exponent = if g < 0.0 { 1.0 - g } else { 1.0 / (g + 1.0) };
                f.gamma = 1.0 / exponent;
                let o = num("opacity", 1.0);
                opacity = if id == "color_filter" { o / 100.0 } else { o };
                if num("hue_shift", 0.0) != 0.0 {
                    warn_once(warnings, format!("«{name}»: el giro de tono de «{fname}» aún no está en Streamingo"));
                }
            }
            "mask_filter" | "mask_filter_v2" => {
                let kind = st["type"].as_str().unwrap_or("mask_color_filter.effect");
                match st["image_path"].as_str().filter(|p| !p.is_empty()) {
                    // Las de mezcla (blend_*) no recortan: Streamingo no las tiene.
                    Some(path) if kind.starts_with("mask_") => {
                        f.mask = Some(crate::compositor::Mask { path: path.replace('/', "\\"), luma: kind.starts_with("mask_color") });
                    }
                    _ => warn_once(warnings, format!("«{name}»: la máscara «{fname}» ({kind}) aún no está en Streamingo; se omite")),
                }
            }
            "scroll_filter" => {
                let (x, y) = (num("speed_x", 0.0), num("speed_y", 0.0));
                f.scroll = (x != 0.0 || y != 0.0).then_some(crate::compositor::Scroll { x, y });
            }
            "sharpness_filter" | "sharpness_filter_v2" => f.sharpen = num("sharpness", 0.08).clamp(0.0, 1.0),
            "clut_filter" => match st["image_path"].as_str().filter(|p| !p.is_empty()) {
                Some(path) => f.lut = Some(crate::compositor::Lut { path: path.replace('/', "\\"), amount: num("clut_amount", 1.0).clamp(0.0, 1.0) }),
                None => warn_once(warnings, format!("«{name}»: «{fname}» no tiene tabla de color; se omite")),
            },
            _ if AUDIO_FILTERS.contains(&id) => {}
            _ => warn_once(warnings, format!("«{name}»: el filtro «{fname}» ({id}) aún no está en Streamingo; se omite")),
        }
    }
    (f, opacity.clamp(0.0, 1.0))
}

/// Filtros de una entrada de audio de OBS y la ganancia que suman sus filtros de ganancia.
fn audio_filters(src: &Value, warnings: &mut Vec<String>) -> (crate::audio_fx::AudioFilters, f32) {
    use crate::audio_fx::{AudioFilters, Compressor, Eq3, Expander, Gate, Limiter};
    let mut f = AudioFilters::default();
    let mut gain = 0.0;
    let name = src["name"].as_str().unwrap_or("");
    for (id, st, fname) in obs_filters(src) {
        let num = |k: &str, d: f64| st[k].as_f64().unwrap_or(d) as f32;
        match id {
            "noise_suppress_filter" | "noise_suppress_filter_v2" => f.denoise = true,
            "noise_gate_filter" => f.gate = Some(Gate { threshold_db: num("open_threshold", -26.0), hold_ms: num("hold_time", 200.0) }),
            "compressor_filter" => f.compressor = Some(Compressor { threshold_db: num("threshold", -18.0), ratio: num("ratio", 10.0), makeup_db: num("output_gain", 0.0) }),
            "gain_filter" => gain += num("db", 0.0),
            "limiter_filter" => f.limiter = Some(Limiter { ceiling_db: num("threshold", -6.0) }),
            "expander_filter" => f.expander = Some(Expander { threshold_db: num("threshold", -40.0), ratio: num("ratio", 2.0) }),
            "basic_eq_filter" => f.eq = Some(Eq3 { low_db: num("low", 0.0), mid_db: num("mid", 0.0), high_db: num("high", 0.0) }),
            _ if VIDEO_FILTERS.contains(&id) => {}
            // Los de vídeo que no conoce ya avisan desde la imagen; aquí solo los de audio.
            _ if !id.contains("audio") && !id.contains("noise") && !id.contains("vst") && !id.contains("expander") => {}
            _ => warn_once(warnings, format!("«{name}»: el filtro de audio «{fname}» ({id}) aún no está en Streamingo; se omite")),
        }
    }
    (f, gain)
}

/// Transición activa de la colección: las de serie (corte y fundido) no salen en la lista
/// `transitions`, que solo tiene las que añadió el usuario.
fn import_transition(j: &Value, cfg: &mut Config, warnings: &mut Vec<String>) {
    use crate::transition::{Direction, TransitionKind};
    if let Some(ms) = j["transition_duration"].as_u64() {
        cfg.video.transition_ms = ms.min(5000) as u32;
    }
    let Some(name) = j["current_transition"].as_str() else { return };
    let added = j["transitions"].as_array().into_iter().flatten().find(|t| t["name"] == name);
    let kind = match added {
        Some(t) => TransitionKind::from_obs_kind(t["id"].as_str().unwrap_or("")),
        None => TransitionKind::from_name(name),
    };
    match kind {
        Some(k) => {
            cfg.video.transition = k;
            if let Some(d) = added.and_then(|t| t["settings"]["direction"].as_str()).and_then(Direction::from_obs) {
                cfg.video.transition_dir = d;
            }
            // Stinger: su vídeo y su punto de corte (OBS lo da en ms o en frames; aquí, en ms).
            if k == TransitionKind::Stinger
                && let Some(st) = added.map(|t| &t["settings"])
            {
                match st["path"].as_str().filter(|p| !p.is_empty()) {
                    Some(path) => {
                        let cut = st["transition_point"].as_u64().unwrap_or(500) as u32;
                        cfg.video.stinger = Some(crate::config::Stinger { path: path.to_owned(), cut_ms: cut });
                    }
                    None => {
                        cfg.video.transition = TransitionKind::Fade;
                        warnings.push(format!("transición «{name}»: el stinger no tiene vídeo; se usa fundido"));
                    }
                }
            }
        }
        None => warnings.push(format!("transición «{name}»: Streamingo aún no la tiene; se usa fundido")),
    }
}

/// Tecla de OBS ("OBS_KEY_1", "OBS_KEY_F9", "OBS_KEY_NUM3"…) con sus modificadores →
/// atajo de Streamingo ("Ctrl+Alt+1"). Err con el motivo si Streamingo no puede usarla.
fn obs_combo(c: &Value) -> Result<String> {
    let key = c["key"].as_str().unwrap_or("");
    let name = key.strip_prefix("OBS_KEY_").ok_or_else(|| anyhow!("Streamingo no usa «{key}» (solo teclas del teclado)"))?;
    let name = match name {
        "PAGEUP" => "PageUp".to_owned(),
        "PAGEDOWN" => "PageDown".to_owned(),
        n => match n.strip_prefix("NUM").filter(|d| d.len() == 1 && d.as_bytes()[0].is_ascii_digit()) {
            Some(d) => format!("NumPad{d}"),
            None => n.to_owned(),
        },
    };
    let mut parts = Vec::new();
    for (field, label) in [("control", "Ctrl"), ("alt", "Alt"), ("shift", "Shift"), ("command", "Win")] {
        if c[field].as_bool() == Some(true) {
            parts.push(label);
        }
    }
    parts.push(&name);
    crate::hotkeys::normalize(&parts.join("+"))
}

/// Añade el atajo de `action` con la primera combinación de OBS que Streamingo pueda usar.
/// Streamingo tiene un atajo por acción: las demás combinaciones salen como aviso.
fn push_binding(out: &mut Vec<Hotkey>, action: HotkeyAction, combos: &[Value], warnings: &mut Vec<String>) {
    for c in combos {
        let what = action.describe();
        match obs_combo(c) {
            // Empezar y parar con la misma tecla en OBS: en Streamingo es el mismo atajo.
            Ok(keys) if out.iter().any(|h| h.action == action && h.keys == keys) => {}
            Ok(keys) if out.iter().any(|h| h.action == action) => warnings.push(format!("{what}: Streamingo admite un solo atajo; se ignora {keys}")),
            Ok(keys) => match out.iter().find(|h| h.keys == keys) {
                Some(other) => warnings.push(format!("{what}: {keys} ya es el atajo de {}", other.action.describe())),
                None => out.push(Hotkey { keys, action: action.clone() }),
            },
            Err(e) => warnings.push(format!("atajo de {what} sin importar: {e:#}")),
        }
    }
}

/// Combinaciones de un atajo del perfil de OBS ([Hotkeys] de basic.ini). Es JSON en una
/// línea; las versiones antiguas de OBS escriben los saltos de línea como «\n» literal.
fn ini_bindings(ini: &str, key: &str) -> Vec<Value> {
    ini_value(ini, key).and_then(|v| serde_json::from_str::<Value>(&v.replace("\\n", " ")).ok()).and_then(|v| v["bindings"].as_array().cloned()).unwrap_or_default()
}

/// Atajos de OBS que Streamingo entiende: cambiar a escena, silenciar (de la colección),
/// emitir, grabar y guardar repetición (del perfil). Empezar y parar van al mismo atajo.
fn obs_hotkeys(all: &[Value], cfg: &Config, ini: &str, warnings: &mut Vec<String>) -> Vec<Hotkey> {
    let mut out: Vec<Hotkey> = Vec::new();
    let hotkeys_of = |name: &str, id: &str, key: &str| -> Vec<Value> {
        all.iter().find(|s| s["name"] == name && (id.is_empty() || s["id"] == id)).and_then(|s| s["hotkeys"][key].as_array().cloned()).unwrap_or_default()
    };
    for scene in &cfg.scenes {
        push_binding(&mut out, HotkeyAction::Scene { scene: scene.name.clone() }, &hotkeys_of(&scene.name, "scene", "OBSBasic.SelectScene"), warnings);
    }
    for input in &cfg.audio.inputs {
        let mut combos = hotkeys_of(&input.name, "", "libobs.mute");
        combos.extend(hotkeys_of(&input.name, "", "libobs.unmute"));
        push_binding(&mut out, HotkeyAction::ToggleMute { input: input.name.clone() }, &combos, warnings);
        for ptt in ["libobs.push-to-mute", "libobs.push-to-talk"] {
            if !hotkeys_of(&input.name, "", ptt).is_empty() {
                warnings.push(format!("«{}»: Streamingo no tiene pulsar para hablar/silenciar; ese atajo no se importa", input.name));
            }
        }
    }
    let profile = [
        (HotkeyAction::ToggleStream, ["OBSBasic.StartStreaming", "OBSBasic.StopStreaming"]),
        (HotkeyAction::ToggleRecord, ["OBSBasic.StartRecording", "OBSBasic.StopRecording"]),
        (HotkeyAction::ToggleRecordPause, ["OBSBasic.PauseRecording", "OBSBasic.UnpauseRecording"]),
        (HotkeyAction::SaveReplay, ["ReplayBuffer.Save", ""]),
        (HotkeyAction::Transition, ["OBSBasic.Transition", ""]),
        (HotkeyAction::Screenshot, ["OBSBasic.Screenshot", ""]),
    ];
    for (action, keys) in profile {
        let combos: Vec<Value> = keys.iter().filter(|k| !k.is_empty()).flat_map(|k| ini_bindings(ini, k)).collect();
        push_binding(&mut out, action, &combos, warnings);
    }
    out
}

/// Atajos tras importar: los de OBS, más los que ya tenía Streamingo que no sean de escenas
/// que desaparecen, de una escena que ya trae atajo ni de una tecla que ahora usa OBS.
fn merge_hotkeys(old: &[Hotkey], imported: &Config) -> Vec<Hotkey> {
    let mut out = imported.hotkeys.clone();
    for h in old {
        let keep = match &h.action {
            HotkeyAction::Scene { scene } => imported.scene(scene).is_some(),
            HotkeyAction::ToggleMute { input } => imported.audio.inputs.iter().any(|i| &i.name == input),
            _ => true,
        };
        if keep && !out.iter().any(|o| o.keys == h.keys || o.action == h.action) {
            out.push(h.clone());
        }
    }
    out
}

/// Pasa a la configuración importada lo que OBS no trae: idioma, alertas, chat, grabación,
/// colección y perfil activos… Lo que apunta a escenas solo se queda si la escena existe.
pub fn keep_own(old: &Config, imported: &mut Config) {
    imported.hotkeys = merge_hotkeys(&old.hotkeys, imported);
    imported.language = old.language.clone();
    imported.alerts = old.alerts.clone();
    imported.chat = old.chat.clone();
    imported.obs_websocket = old.obs_websocket;
    imported.recording = old.recording.clone();
    imported.collection = old.collection.clone();
    imported.profile = old.profile.clone();
    imported.stream_delay_secs = old.stream_delay_secs;
    imported.vertical = old.vertical.clone();
    imported.vertical.scene = old.vertical.scene.clone().filter(|s| imported.scene(s).is_some());
    let mut auto = old.auto_scenes.clone();
    auto.rules.retain(|r| imported.scene(&r.scene).is_some());
    auto.fallback = auto.fallback.filter(|s| imported.scene(s).is_some());
    auto.enabled &= !auto.rules.is_empty();
    imported.auto_scenes = auto;
}

pub struct Imported {
    pub config: Config,
    pub warnings: Vec<String>,
    pub keys: Vec<(String, String, String)>,
    /// Equipos de la red de los que la colección usa archivos.
    pub network_hosts: Vec<String>,
}

/// Convierte la colección. Lo que use de otros equipos de la red solo se abre con `allow_network`:
/// las colecciones se comparten, y abrir un archivo de un equipo ajeno le da tus credenciales.
pub fn import(collection: &str, profile: &str, allow_network: bool) -> Result<Imported> {
    let dir = obs_dir();
    let path = dir.join("basic/scenes").join(format!("{collection}.json"));
    let text = std::fs::read_to_string(&path).with_context(|| format!("no se pudo leer {}", path.display()))?;
    let mut j: Value = serde_json::from_str(&text)?;
    let mut warnings = Vec::new();
    let network_hosts = drop_foreign_paths(&mut j, allow_network, &mut warnings);
    let profile_dir = dir.join("basic/profiles").join(profile);
    let ini = std::fs::read_to_string(profile_dir.join("basic.ini")).unwrap_or_default();
    let canvas = (ini_value(&ini, "BaseCX").and_then(|v| v.parse().ok()).unwrap_or(1920.0), ini_value(&ini, "BaseCY").and_then(|v| v.parse().ok()).unwrap_or(1080.0));
    let fps: u32 = ini_value(&ini, "FPSInt").or_else(|| ini_value(&ini, "FPSCommon")).and_then(|v| v.parse().ok()).unwrap_or(60);
    let encoder: Value = std::fs::read_to_string(profile_dir.join("streamEncoder.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
    let kbps = encoder["bitrate"].as_u64().unwrap_or(6000) as u32;

    let all = j["sources"].as_array().ok_or_else(|| anyhow!("la colección no tiene fuentes"))?;
    let mut obs = Obs { sources: all.iter().filter_map(|s| Some((s["name"].as_str()?, s))).collect(), canvas, image_sizes: HashMap::new(), warnings };

    // Escenas "de verdad": las del orden de escenas de OBS (las anidadas también salen, como en OBS).
    let order: Vec<String> = j["scene_order"].as_array().map(|a| a.iter().filter_map(|s| s["name"].as_str().map(str::to_owned)).collect()).unwrap_or_default();
    let mut cfg = Config { sources: Vec::new(), scenes: Vec::new(), ..Config::default() };
    cfg.video.width = canvas.0 as u32;
    cfg.video.height = canvas.1 as u32;
    cfg.video.fps = fps;
    cfg.video.kbps = kbps;
    // Las escenas que solo se usan dentro de otras (marcos de cámara, audio) se aplanan
    // allí y no hace falta listarlas aparte.
    let nested: Vec<String> = order
        .iter()
        .flat_map(|s| obs.sources.get(s.as_str()).and_then(|v| v["settings"]["items"].as_array()).cloned().unwrap_or_default())
        .filter_map(|it| it["name"].as_str().map(str::to_owned))
        .filter(|n| obs.kind(n) == "scene")
        .collect();
    for name in order.iter().filter(|n| !nested.contains(n)) {
        let items = obs.flatten(name, 0);
        cfg.scenes.push(Scene { name: name.clone(), items, vertical: false, pair: None, group: false });
    }
    // Fuentes usadas por alguna escena.
    let mut used: Vec<String> = Vec::new();
    for s in &cfg.scenes {
        for it in &s.items {
            if !used.contains(&it.source) {
                used.push(it.source.clone());
            }
        }
    }
    for name in &used {
        if let Some(kind) = obs.source_config(name) {
            cfg.sources.push(SourceConfig { name: name.clone(), kind, delay_ms: 0 });
        }
    }
    for s in &mut cfg.scenes {
        s.items.retain(|it| cfg.sources.iter().any(|src| src.name == it.source));
    }

    // Audio: todas las fuentes de audio, con su volumen y silencio.
    cfg.audio.inputs.clear();
    for src in all {
        let (Some(id), Some(name)) = (src["id"].as_str(), src["name"].as_str()) else { continue };
        let kind = match id {
            // OBS guarda el id del dispositivo de Windows: Streamingo lo entiende tal cual.
            "wasapi_input_capture" => AudioKind::Mic { device: src["settings"]["device_id"].as_str().filter(|d| *d != "default").map(str::to_owned) },
            "wasapi_output_capture" => AudioKind::Desktop,
            "wasapi_process_output_capture" => match src["settings"]["window"].as_str().and_then(exe_of) {
                Some(exe) => AudioKind::App { exe },
                None => continue,
            },
            // El sonido de los vídeos que se importaron (las que no se usan no están).
            "ffmpeg_source" if cfg.sources.iter().any(|s| s.name == name) => AudioKind::Media { source: name.to_owned() },
            _ => continue,
        };
        let vol = src["volume"].as_f64().unwrap_or(1.0).max(1e-5);
        let kind_is_desktop = kind == AudioKind::Desktop;
        let (filters, extra_gain) = audio_filters(src, &mut obs.warnings);
        cfg.audio.inputs.push(AudioInputConfig {
            name: name.to_owned(),
            kind,
            gain_db: (20.0 * vol.log10()) as f32 + extra_gain,
            muted: src["muted"].as_bool().unwrap_or(false),
            delay_ms: (src["sync"].as_i64().unwrap_or(0).max(0) / 1_000_000) as u32,
            filters,
            // «Supervisión de audio» de OBS: 1 = solo escuchar, 2 = escuchar y emitir.
            monitor: matches!(src["monitoring_type"].as_i64(), Some(1 | 2)) && !kind_is_desktop,
            live_only: false,
        });
    }
    crate::editor::sync_media_audio(&mut cfg);
    if all.iter().any(|s| s["id"] == "browser_source" && s["settings"]["reroute_audio"].as_bool() == Some(true)) {
        cfg.audio.inputs.push(AudioInputConfig {
            name: "Fuentes web".into(),
            kind: AudioKind::Web,
            gain_db: 0.0,
            muted: false,
            delay_ms: 0,
            filters: Default::default(),
            monitor: false,
            live_only: false,
        });
    }

    import_transition(&j, &mut cfg, &mut obs.warnings);
    cfg.hotkeys = obs_hotkeys(all, &cfg, &ini, &mut obs.warnings);

    let current = j["current_program_scene"].as_str().or(j["current_scene"].as_str()).unwrap_or("");
    cfg.current_scene = if cfg.scene(current).is_some() { current.to_owned() } else { cfg.scenes.first().map(|s| s.name.clone()).unwrap_or_default() };

    // Destinos: el servicio de OBS y las salidas de Aitum. Las claves solo se devuelven aparte.
    let mut keys = Vec::new();
    cfg.destinations.clear();
    if let Some(svc) = std::fs::read_to_string(profile_dir.join("service.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
        let st = &svc["settings"];
        let name = destination_name(st["service"].as_str().unwrap_or("Principal"));
        let server = st["server"].as_str().unwrap_or("");
        let server = if server.starts_with("rtmp") {
            crate::rtmp::secure_url(server)
        } else if name.to_lowercase().contains("twitch") {
            "rtmps://live.twitch.tv/app".into()
        } else {
            String::new()
        };
        if !server.is_empty() {
            if let Some(k) = st["key"].as_str().filter(|k| !k.is_empty()) {
                obs.warnings.extend(crate::rtmp::twitch_key_warning(&name, &server, k));
                keys.push((name.clone(), server.clone(), k.to_owned()));
            }
            cfg.destinations.push(DestinationConfig { name, url: server, enabled: true, vertical: false });
        }
    }
    let aitum = dir.join("plugin_config/aitum-multistream/config.json");
    if let Some(a) = std::fs::read_to_string(aitum).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
        // Las salidas van por perfil de OBS.
        let outputs = a["profiles"].as_array().into_iter().flatten().filter(|p| p["name"] == profile).flat_map(|p| p["outputs"].as_array().cloned().unwrap_or_default());
        for o in outputs.chain(a["outputs"].as_array().cloned().unwrap_or_default()) {
            let (Some(name), Some(server)) = (o["name"].as_str(), o["stream_server"].as_str().or(o["server"].as_str())) else { continue };
            if o["vertical"].as_bool() == Some(true) || !server.starts_with("rtmp") {
                continue;
            }
            let (name, server) = (&destination_name(name), &crate::rtmp::secure_url(&with_app(server)));
            if let Some(k) = o["stream_key"].as_str().or(o["key"].as_str()).filter(|k| !k.is_empty()) {
                obs.warnings.extend(crate::rtmp::twitch_key_warning(name, server, k));
                keys.push((name.to_owned(), server.to_owned(), k.to_owned()));
            }
            cfg.destinations.push(DestinationConfig { name: name.to_owned(), url: server.to_owned(), enabled: true, vertical: false });
        }
    }
    cfg.validate()?;
    Ok(Imported { config: cfg, warnings: obs.warnings, keys, network_hosts })
}

/// Colección de escenas y perfil que OBS tiene abiertos (si OBS está instalado y se ha usado).
pub fn current() -> Option<(String, String)> {
    let global = std::fs::read_to_string(obs_dir().join("user.ini")).or_else(|_| std::fs::read_to_string(obs_dir().join("global.ini"))).ok()?;
    let collection = ini_value(&global, "SceneCollectionFile").map(|f| f.trim_end_matches(".json").to_owned())?;
    let profile = ini_value(&global, "Profile")?;
    obs_dir().join("basic/scenes").join(format!("{collection}.json")).is_file().then_some((collection, profile))
}

/// Los nombres «chat.…» son los de las sesiones del chat en el almacén de claves.
fn destination_name(name: &str) -> String {
    if name.starts_with("chat.") { format!("OBS {name}") } else { name.to_owned() }
}

/// Guarda las claves importadas en el almacén cifrado de Streamingo. Devuelve cuántas.
pub fn save_keys(imported: &Imported) -> Result<usize> {
    let mut secrets = Secrets::load().unwrap_or_default();
    for (name, server, key) in &imported.keys {
        secrets.set_stream_key(name, server, key)?;
    }
    secrets.save()?;
    Ok(imported.keys.len())
}

pub fn run(args: &[String]) -> Result<()> {
    let (mut collection, mut profile) = match current() {
        Some((c, p)) => (Some(c), Some(p)),
        None => (None, None),
    };
    let mut out: Option<PathBuf> = None;
    let (mut with_keys, mut allow_network) = (false, false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--coleccion" => collection = it.next().cloned(),
            "--perfil" => profile = it.next().cloned(),
            "--salida" => out = it.next().map(PathBuf::from),
            "--claves" => with_keys = true,
            "--carpetas-de-red" => allow_network = true,
            other => bail!("opción desconocida: {other}"),
        }
    }
    let collection = collection.ok_or_else(|| anyhow!("no encuentro la colección de escenas de OBS; usa --coleccion"))?;
    let profile = profile.ok_or_else(|| anyhow!("no encuentro el perfil de OBS; usa --perfil"))?;
    let imported = import(&collection, &profile, allow_network)?;
    let cfg = &imported.config;
    let path = out.unwrap_or_else(|| crate::config::config_dir().join("config.json"));
    if path.exists() {
        let backup = path.with_extension(format!("json.bak-{}", std::process::id()));
        std::fs::copy(&path, &backup)?;
        println!("Copia de la configuración anterior: {}", backup.display());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&path, serde_json::to_string_pretty(cfg)?)?;
    println!("Importado «{collection}» (perfil «{profile}») → {}", path.display());
    println!("Lienzo {}x{} a {} fps, {} kbps", cfg.video.width, cfg.video.height, cfg.video.fps, cfg.video.kbps);
    for s in &cfg.scenes {
        println!("  escena «{}»: {} elementos", s.name, s.items.len());
    }
    println!(
        "  {} fuentes, {} entradas de audio, destinos: {}",
        cfg.sources.len(),
        cfg.audio.inputs.len(),
        cfg.destinations.iter().map(|d| d.name.as_str()).collect::<Vec<_>>().join(", ")
    );
    for h in &cfg.hotkeys {
        println!("  atajo {} → {}", h.keys, h.action.describe());
    }
    for w in &imported.warnings {
        println!("  aviso: {w}");
    }
    if !allow_network && !imported.network_hosts.is_empty() {
        println!("  usa archivos de otros equipos ({}); si son tuyos, repite con --carpetas-de-red", imported.network_hosts.join(", "));
    }
    if with_keys {
        println!("  {} claves copiadas al almacén cifrado de Streamingo", save_keys(&imported)?);
    } else if !imported.keys.is_empty() {
        println!("  hay {} claves en OBS; repite con --claves para copiarlas (cifradas)", imported.keys.len());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn importing_keeps_what_obs_does_not_have() {
        use crate::config::{AutoSceneRule, AutoScenes};
        let scene = |n: &str| Scene { name: n.into(), items: Vec::new(), vertical: false, pair: None, group: false };
        let rule = |s: &str| AutoSceneRule { exe: "juego.exe".into(), scene: s.into() };
        let mut old = Config { language: Some("en".into()), collection: "Mía".into(), profile: "Noche".into(), stream_delay_secs: 7, obs_websocket: false, ..Config::default() };
        old.alerts.gap_ms = 1234;
        old.chat.twitch = Some("mi_canal".into());
        old.vertical.kbps = 6000;
        old.vertical.scene = Some("Vertical".into());
        old.auto_scenes = AutoScenes { enabled: true, rules: vec![rule("Juego"), rule("Ya no está")], fallback: Some("Ya no está".into()) };
        let mut cfg = Config { scenes: vec![scene("Juego")], ..Config::default() };
        keep_own(&old, &mut cfg);
        assert_eq!((cfg.language.as_deref(), cfg.collection.as_str(), cfg.profile.as_str()), (Some("en"), "Mía", "Noche"));
        assert_eq!((&cfg.alerts, &cfg.chat, &cfg.recording), (&old.alerts, &old.chat, &old.recording));
        assert_eq!((cfg.stream_delay_secs, cfg.obs_websocket, cfg.vertical.kbps), (7, false, 6000));
        // Las escenas son las de OBS: nada queda apuntando a una que ya no existe.
        assert_eq!(cfg.vertical.scene, None);
        assert_eq!(cfg.auto_scenes, AutoScenes { enabled: true, rules: vec![rule("Juego")], fallback: None });
        assert_eq!(cfg.scenes.len(), 1);
    }

    #[test]
    fn servidor_de_kick() {
        assert_eq!(with_app("rtmps://fa723fc1b171.global-contribute.live-video.net"), "rtmps://fa723fc1b171.global-contribute.live-video.net/app");
        assert_eq!(with_app("rtmps://x.live-video.net/app/"), "rtmps://x.live-video.net/app");
        assert_eq!(with_app("rtmp://live.twitch.tv/app"), "rtmp://live.twitch.tv/app");
    }

    #[test]
    fn ejecutable_de_ventana() {
        assert_eq!(exe_of("League of Legends (TM) Client:RiotWindowClass:League of Legends.exe").as_deref(), Some("League of Legends.exe"));
        assert_eq!(exe_of("@Y… - Discord:Chrome_WidgetWin_1:Discord.exe").as_deref(), Some("Discord.exe"));
        assert_eq!(exe_of(""), None);
    }

    fn obs_with(sources: &[Value]) -> (Vec<Value>, (f32, f32)) {
        (sources.to_vec(), (1920.0, 1080.0))
    }

    #[test]
    fn coloca_relativo_caja_y_anidadas() {
        let (srcs, canvas) = obs_with(&[
            serde_json::json!({"id":"browser_source","name":"Web","settings":{"width":400,"height":200}}),
            serde_json::json!({"id":"browser_source","name":"Cam","settings":{"width":1280,"height":720}}),
            serde_json::json!({"id":"scene","name":"Hija","settings":{"items":[
                {"name":"Cam","visible":true,"pos_rel":{"x":-1.581027626991272,"y":-0.8893280625343323},"bounds_type":3,
                 "bounds_rel":{"x":3.162055253982544,"y":1.7786561250686646},"scale_ref":{"x":428,"y":253}}]}}),
            serde_json::json!({"id":"scene","name":"Madre","settings":{"items":[
                {"name":"Web","visible":true,"pos_rel":{"x":0.9814814925193787,"y":-0.5925925970077515},"scale":{"x":1,"y":1},"bounds_type":0,"scale_ref":{"x":1920,"y":1080}},
                {"name":"Hija","visible":true,"pos":{"x":100,"y":100},"bounds_type":1,"bounds":{"x":856,"y":506},"scale_ref":{"x":1920,"y":1080}}]}}),
        ]);
        let mut obs = Obs { sources: srcs.iter().map(|s| (s["name"].as_str().unwrap(), s)).collect(), canvas, image_sizes: HashMap::new(), warnings: vec![] };
        let items = obs.flatten("Madre", 0);
        assert_eq!(items.len(), 2);
        assert_eq!((items[0].x, items[0].y, items[0].w, items[0].h), (1490.0, 220.0, 400.0, 200.0));
        // La cámara (14,14 400x225 dentro de una escena de 428 de ancho) escalada ×2 y desplazada 100.
        assert_eq!((items[1].x, items[1].y, items[1].w, items[1].h), (128.0, 128.0, 800.0, 450.0));
    }

    #[test]
    fn atajos_de_escena() {
        let all = vec![
            serde_json::json!({"id":"scene","name":"Juego","hotkeys":{"OBSBasic.SelectScene":[
                {"key":"OBS_KEY_1","control":true,"alt":true},
                {"key":"OBS_KEY_F1","shift":true}]}}),
            serde_json::json!({"id":"scene","name":"Charla","hotkeys":{"OBSBasic.SelectScene":[{"key":"OBS_KEY_NUM2","alt":true}]}}),
            serde_json::json!({"id":"scene","name":"Pausa","hotkeys":{"OBSBasic.SelectScene":[{"key":"OBS_KEY_P"}]}}),
            serde_json::json!({"id":"scene","name":"Final","hotkeys":{"OBSBasic.SelectScene":[{"key":"OBS_KEY_PAGEUP","control":true}]}}),
            serde_json::json!({"id":"scene","name":"Anidada","hotkeys":{"OBSBasic.SelectScene":[{"key":"OBS_KEY_9","control":true}]}}),
        ];
        let scene = |n: &str| Scene { name: n.into(), items: vec![], vertical: false, pair: None, group: false };
        let scenes = vec![scene("Juego"), scene("Charla"), scene("Pausa"), scene("Final")];
        let mut cfg = Config { scenes: scenes.clone(), ..Config::default() };
        cfg.audio.inputs.clear();
        let mut warnings = Vec::new();
        let hk = obs_hotkeys(&all, &cfg, "", &mut warnings);
        let got: Vec<(&str, String)> = hk.iter().map(|h| (h.keys.as_str(), h.action.describe())).collect();
        assert_eq!(got, vec![("Ctrl+Alt+1", "escena «Juego»".into()), ("Alt+NumPad2", "escena «Charla»".into()), ("Ctrl+Pageup", "escena «Final»".into())]);
        // El segundo atajo de «Juego» y la P sola de «Pausa» no se pueden usar.
        assert_eq!(warnings.len(), 2, "{warnings:?}");

        let mut cfg = Config { scenes, hotkeys: hk, ..Config::default() };
        cfg.audio.inputs.clear();
        let old = vec![
            Hotkey { keys: "Ctrl+Alt+R".into(), action: HotkeyAction::SaveReplay },
            Hotkey { keys: "Ctrl+Alt+1".into(), action: HotkeyAction::ToggleRecord },
            Hotkey { keys: "Ctrl+Alt+5".into(), action: HotkeyAction::Scene { scene: "Ya no existe".into() } },
            Hotkey { keys: "Ctrl+Alt+6".into(), action: HotkeyAction::Scene { scene: "Pausa".into() } },
            Hotkey { keys: "Ctrl+Alt+7".into(), action: HotkeyAction::Scene { scene: "Juego".into() } },
        ];
        cfg.hotkeys = merge_hotkeys(&old, &cfg);
        let keys: Vec<&str> = cfg.hotkeys.iter().map(|h| h.keys.as_str()).collect();
        assert_eq!(keys, vec!["Ctrl+Alt+1", "Alt+NumPad2", "Ctrl+Pageup", "Ctrl+Alt+R", "Ctrl+Alt+6"]);
    }

    #[test]
    fn atajos_de_silencio_y_del_perfil() {
        let all = vec![serde_json::json!({"id":"wasapi_input_capture","name":"Mic","hotkeys":{
            "libobs.mute":[{"key":"OBS_KEY_M","control":true,"alt":true}],
            "libobs.unmute":[{"key":"OBS_KEY_M","control":true,"alt":true}],
            "libobs.push-to-talk":[{"key":"OBS_KEY_T","control":true}]}})];
        let mut cfg = Config { scenes: vec![], ..Config::default() };
        cfg.audio.inputs = vec![AudioInputConfig {
            name: "Mic".into(),
            kind: AudioKind::Mic { device: None },
            gain_db: 0.0,
            muted: false,
            delay_ms: 0,
            filters: Default::default(),
            monitor: false,
            live_only: false,
        }];
        let ini = "[General]\nName=Directo\n\n[Hotkeys]\n\
            OBSBasic.StartStreaming={\"bindings\":[{\"control\":true,\"key\":\"OBS_KEY_F9\"}]}\n\
            OBSBasic.StopStreaming={\"bindings\":[{\"control\":true,\"key\":\"OBS_KEY_F9\"}]}\n\
            OBSBasic.StartRecording={\"bindings\":[{\"control\":true,\"key\":\"OBS_KEY_F10\"}]}\n\
            OBSBasic.StopRecording={\"bindings\":[{\"control\":true,\"key\":\"OBS_KEY_F11\"}]}\n\
            ReplayBuffer.Save={\\n    \"bindings\": [\\n        {\\n            \"alt\": true,\\n            \"key\": \"OBS_KEY_R\",\\n            \"shift\": true\\n        }\\n    ]\\n}\n";
        let mut warnings = Vec::new();
        let hk = obs_hotkeys(&all, &cfg, ini, &mut warnings);
        let got: Vec<(&str, HotkeyAction)> = hk.iter().map(|h| (h.keys.as_str(), h.action.clone())).collect();
        assert_eq!(
            got,
            vec![
                ("Ctrl+Alt+M", HotkeyAction::ToggleMute { input: "Mic".into() }),
                ("Ctrl+F9", HotkeyAction::ToggleStream),
                ("Ctrl+F10", HotkeyAction::ToggleRecord),
                ("Alt+Shift+R", HotkeyAction::SaveReplay),
            ]
        );
        // Pulsar para hablar no existe en Streamingo, y parar la grabación tenía otra tecla.
        assert_eq!(warnings.len(), 2, "{warnings:?}");
    }

    #[test]
    fn transicion() {
        use crate::transition::{Direction, TransitionKind};
        let mut cfg = Config::default();
        let mut w = Vec::new();
        let j = serde_json::json!({"current_transition":"Deslizar","transition_duration":500,
            "transitions":[{"name":"Deslizar","id":"slide_transition","settings":{"direction":"up"}}]});
        import_transition(&j, &mut cfg, &mut w);
        assert_eq!((cfg.video.transition, cfg.video.transition_dir, cfg.video.transition_ms), (TransitionKind::Slide, Direction::Up, 500));
        import_transition(&serde_json::json!({"current_transition":"Cut"}), &mut cfg, &mut w);
        assert_eq!(cfg.video.transition, TransitionKind::Cut);
        let j = serde_json::json!({"current_transition":"Logo","transitions":[{"name":"Logo","id":"obs_stinger_transition"}]});
        import_transition(&j, &mut cfg, &mut w);
        assert_eq!(w.len(), 1);
        assert_eq!(cfg.video.transition, TransitionKind::Fade);
        let j = serde_json::json!({"current_transition":"Logo","transitions":[{"name":"Logo","id":"obs_stinger_transition","settings":{"path":"C:/logo.webm","transition_point":700}}]});
        import_transition(&j, &mut cfg, &mut w);
        assert_eq!(cfg.video.transition, TransitionKind::Stinger);
        assert_eq!(cfg.video.stinger, Some(crate::config::Stinger { path: "C:/logo.webm".into(), cut_ms: 700 }));
    }

    #[test]
    fn giro_y_volteo() {
        let (srcs, canvas) = obs_with(&[
            serde_json::json!({"id":"browser_source","name":"Web","settings":{"width":200,"height":100}}),
            serde_json::json!({"id":"scene","name":"S","settings":{"items":[
                {"name":"Web","visible":true,"pos":{"x":100,"y":100},"rot":90.0,"scale":{"x":1,"y":1},"bounds_type":0,"scale_ref":{"x":1920,"y":1080}},
                {"name":"Web","visible":true,"pos":{"x":300,"y":0},"rot":0.0,"scale":{"x":-1,"y":1},"bounds_type":0,"scale_ref":{"x":1920,"y":1080}}]}}),
            serde_json::json!({"id":"scene","name":"Madre","settings":{"items":[
                {"name":"S","visible":true,"pos":{"x":1920,"y":0},"scale":{"x":-1,"y":1},"bounds_type":0,"scale_ref":{"x":1920,"y":1080}}]}}),
        ]);
        let mut obs = Obs { sources: srcs.iter().map(|s| (s["name"].as_str().unwrap(), s)).collect(), canvas, image_sizes: HashMap::new(), warnings: vec![] };
        let items = obs.flatten("S", 0);
        // Girada 90° sobre su esquina (100,100): ocupa x 0–100, y 100–300; centro (50,200).
        assert_eq!((items[0].x, items[0].y, items[0].w, items[0].h, items[0].rotation), (-50.0, 150.0, 200.0, 100.0, 90.0));
        // Espejo sobre x=300: la caja va de 100 a 300.
        assert_eq!((items[1].x, items[1].flip_h), (100.0, true));
        // Escena anidada volteada: sus elementos se reflejan sobre el centro del lienzo.
        let m = obs.flatten("Madre", 0);
        assert_eq!((m[1].x, m[1].flip_h), (1620.0, false));
        assert_eq!((m[0].x, m[0].rotation, m[0].flip_h), (1770.0, 270.0, true));
    }

    #[test]
    fn filtros() {
        let mut w = Vec::new();
        let cam = serde_json::json!({"name":"Cam","filters":[
            {"id":"chroma_key_filter_v2","name":"Croma","enabled":true,"settings":{"similarity":420}},
            {"id":"color_filter_v2","name":"Color","settings":{"contrast":0.5,"gamma":-1.0,"opacity":0.8}},
            {"id":"mask_filter_v2","name":"Máscara","settings":{"type":"mask_alpha_filter.effect","image_path":"C:/m/redonda.png"}},
            {"id":"scroll_filter","name":"Rótulo","settings":{"speed_x":120.0}},
            {"id":"sharpness_filter_v2","name":"Nitidez 2","settings":{"sharpness":0.2}},
            {"id":"clut_filter","name":"LUT","settings":{"image_path":"C:/luts/cine.cube","clut_amount":0.6}},
            {"id":"sharpen_ai_filter","name":"Raro","settings":{}},
            {"id":"sharpness_filter_v2","name":"Nitidez","enabled":false,"settings":{}}]});
        let (f, opacity) = video_filters(&cam, &mut w);
        let k = f.chroma.unwrap();
        assert_eq!((k.color, k.similarity, k.smoothness), ([0, 255, 0], 0.42, 0.08));
        assert_eq!((f.contrast, f.gamma, opacity), (1.5, 0.5, 0.8));
        assert_eq!(f.mask.as_ref().map(|m| (m.path.as_str(), m.luma)), Some(("C:\\m\\redonda.png", false)));
        assert_eq!(f.scroll.map(|s| (s.x, s.y)), Some((120.0, 0.0)));
        assert_eq!(f.sharpen, 0.2); // la encendida; la apagada no cuenta
        assert_eq!(f.lut, Some(crate::compositor::Lut { path: "C:\\luts\\cine.cube".into(), amount: 0.6 }));
        assert_eq!(w.len(), 1, "{w:?}"); // solo el filtro que Streamingo no conoce
        let mic = serde_json::json!({"name":"Mic","filters":[
            {"id":"noise_suppress_filter_v2","name":"Ruido","settings":{"method":"rnnoise"}},
            {"id":"noise_gate_filter","name":"Puerta","settings":{"open_threshold":-30.0}},
            {"id":"gain_filter","name":"Ganancia","settings":{"db":6.0}},
            {"id":"compressor_filter","name":"Comp","settings":{}}]});
        let (a, gain) = audio_filters(&mic, &mut w);
        assert!(a.denoise);
        assert_eq!(a.gate.unwrap().threshold_db, -30.0);
        assert_eq!(a.compressor.unwrap().ratio, 10.0);
        assert_eq!(gain, 6.0);
    }

    #[test]
    fn texto_de_obs() {
        let st = serde_json::json!({"text":"Hola","font":{"face":"Bahnschrift","size":72,"flags":1},"color":0xFF0000FFu32,"opacity":50,
            "outline":true,"outline_size":4,"outline_color":0,"align":"center","read_from_file":false,"extents":true,"extents_cx":600,"extents_cy":100});
        let (text, file, s, ext) = obs_text("text_gdiplus_v3", &st);
        assert_eq!((text.as_str(), file, ext), ("Hola", None, Some((600, 100))));
        assert_eq!((s.font.as_str(), s.size, s.bold, s.italic), ("Bahnschrift", 72, true, false));
        assert_eq!((s.color, s.outline, s.outline_color), ([0, 0, 255, 127], 4, [0, 0, 0, 255]));
        assert_eq!(s.align, crate::text::TextAlign::Center);
        let st = serde_json::json!({"from_file":true,"text_file":"C:/musica/ahora.txt","color1":0xFFFFFFFFu32,"font":{"face":"Arial","size":40}});
        let (_, file, s, ext) = obs_text("text_ft2_source_v2", &st);
        assert_eq!((file.as_deref(), s.color, ext), (Some("C:\\musica\\ahora.txt"), [255, 255, 255, 255], None));
    }

    #[test]
    fn multimedia_de_obs() {
        assert_eq!(obs_media_path(&serde_json::json!({"local_file":"C:/clips/intro.mp4","is_local_file":true})).as_deref(), Some("C:\\clips\\intro.mp4"));
        assert_eq!(obs_media_path(&serde_json::json!({"input":"https://x/y.m3u8","is_local_file":false})).as_deref(), Some("https://x/y.m3u8"));
        assert_eq!(obs_media_path(&serde_json::json!({"local_file":""})), None);
    }

    /// Importación completa desde una carpeta de OBS de mentira: escenas, texto, multimedia
    /// con su audio y filtros, micro, transición, atajos y destino.
    #[test]
    fn importa_una_coleccion_entera() {
        let dir = std::env::temp_dir().join(format!("streamingo-obs-{}", std::process::id()));
        let obs = dir.join("obs-studio");
        std::fs::create_dir_all(obs.join("basic/scenes")).unwrap();
        std::fs::create_dir_all(obs.join("basic/profiles/Directo")).unwrap();
        let collection = serde_json::json!({
            "current_scene": "Juego", "current_program_scene": "Juego",
            "current_transition": "Fade", "transition_duration": 400,
            "scene_order": [{"name": "Juego"}, {"name": "Pausa"}],
            "sources": [
                {"id": "scene", "name": "Juego", "hotkeys": {"OBSBasic.SelectScene": [{"key": "OBS_KEY_1", "control": true}]},
                 "settings": {"items": [
                    {"name": "Título", "visible": true, "pos": {"x": 10, "y": 20}, "scale": {"x": 1, "y": 1}, "bounds_type": 0, "rot": 0.0},
                    {"name": "Intro", "visible": true, "pos": {"x": 0, "y": 0}, "scale": {"x": 1, "y": 1}, "bounds_type": 2, "bounds": {"x": 1920, "y": 1080}}]}},
                {"id": "scene", "name": "Pausa", "settings": {"items": [{"name": "Título", "visible": true, "pos": {"x": 0, "y": 0}}]}},
                {"id": "text_gdiplus_v3", "name": "Título", "settings": {"text": "Hola", "extents": true, "extents_cx": 400, "extents_cy": 80, "font": {"face": "Arial", "size": 48}}},
                {"id": "ffmpeg_source", "name": "Intro", "volume": 0.5, "settings": {"local_file": "C:/v/intro.mp4", "looping": true},
                 "filters": [{"id": "gain_filter", "name": "Ganancia", "settings": {"db": 3.0}}, {"id": "chroma_key_filter_v2", "name": "Croma", "settings": {}}]},
                {"id": "wasapi_input_capture", "name": "Mic", "settings": {"device_id": "default"},
                 "filters": [{"id": "noise_suppress_filter_v2", "name": "Ruido", "settings": {}}]}
            ]
        });
        std::fs::write(obs.join("basic/scenes/Mi colección.json"), collection.to_string()).unwrap();
        std::fs::write(
            obs.join("basic/profiles/Directo/basic.ini"),
            "[Video]\nBaseCX=1920\nBaseCY=1080\nFPSCommon=60\n[Hotkeys]\nOBSBasic.StartStreaming={\"bindings\":[{\"control\":true,\"key\":\"OBS_KEY_F9\"}]}\n",
        )
        .unwrap();
        std::fs::write(obs.join("basic/profiles/Directo/service.json"), r#"{"settings":{"service":"Twitch","server":"auto","key":"live_123"}}"#).unwrap();
        // SAFETY: solo este test lee APPDATA.
        unsafe { std::env::set_var("APPDATA", &dir) };
        let imp = import("Mi colección", "Directo", false).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let c = &imp.config;
        assert_eq!(c.scenes.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Juego", "Pausa"]);
        assert_eq!((c.video.transition, c.video.transition_ms), (crate::transition::TransitionKind::Fade, 400));
        let title = c.sources.iter().find(|s| s.name == "Título").unwrap();
        assert!(matches!(&title.kind, SourceKind::Text { text, width: 400, height: 80, .. } if text == "Hola"));
        assert!(matches!(&c.sources.iter().find(|s| s.name == "Intro").unwrap().kind, SourceKind::Media { path, looping: true } if path == "C:\\v\\intro.mp4"));
        let juego = c.scene("Juego").unwrap();
        assert_eq!((juego.items[0].x, juego.items[0].y, juego.items[0].w), (10.0, 20.0, 400.0));
        assert!(juego.items[1].filters.chroma.is_some(), "el croma del vídeo va al elemento");
        let intro = c.audio.inputs.iter().find(|i| i.name == "Intro").unwrap();
        assert_eq!(intro.kind, AudioKind::Media { source: "Intro".into() });
        assert!((intro.gain_db - (-6.0206 + 3.0)).abs() < 0.01, "{}", intro.gain_db);
        assert!(c.audio.inputs.iter().find(|i| i.name == "Mic").unwrap().filters.denoise);
        let keys: Vec<&str> = c.hotkeys.iter().map(|h| h.keys.as_str()).collect();
        assert_eq!(keys, ["Ctrl+1", "Ctrl+F9"]);
        assert_eq!(c.destinations.len(), 1);
        assert_eq!(imp.keys.len(), 1);
        assert!(imp.warnings.is_empty(), "{:?}", imp.warnings);
    }

    #[test]
    fn de_donde_es_cada_archivo() {
        let net = |h: &str| Place::Network(h.into());
        for ok in ["", "C:/fotos/a.png", r"D:\a.png", "file:///C:/web/i.html", "file:/C:/web/i.html", "https://x.es/a.m3u8", "RTSP://camara/1"] {
            assert_eq!(place_of(ok), Place::Fine, "{ok}");
        }
        for (v, host) in [
            (r"\\nas\fotos\a.png", "nas"),
            ("//192.168.1.5/x/a.png", "192.168.1.5"),
            (r"/\nas/a.png", "nas"),
            (r"  \\nas\a.png", "nas"),
            (r"\\malo@80\x\a.png", "malo@80"),
            ("file://nas/a.html", "nas"),
            ("FILE:////nas/a.html", "nas"),
            (r"file:\\nas\a.html", "nas"),
        ] {
            assert_eq!(place_of(v), net(host), "{v}");
            assert_eq!(place_of_url(v), net(host), "{v}");
        }
        for odd in [r"\\?\UNC\nas\a.png", r"\\.\pipe\x", r"\??\UNC\nas\a", "a.png", r"C:a.png", r"\a.png", "smb://nas/a", "file:a.png"] {
            assert_eq!(place_of(odd), Place::Odd, "{odd}");
        }
        assert_eq!(place_of_url("ejemplo.com/overlay"), Place::Fine);
        assert_eq!(place_of_url("about:blank"), Place::Fine);
        assert_eq!(place_of_url("https://ejemplo.com"), Place::Fine);
    }

    #[test]
    fn una_coleccion_ajena_no_abre_otros_equipos() {
        let evil = r"\\malo\x\a.png";
        let make = || {
            serde_json::json!({
                "sources": [
                    {"id": "image_source", "name": "Foto", "settings": {"file": evil},
                     "filters": [{"id": "mask_filter_v2", "settings": {"image_path": "//malo/m.png"}}, {"id": "clut_filter", "settings": {"image_path": "C:/l.cube"}}]},
                    {"id": "text_gdiplus_v3", "name": "Texto", "settings": {"read_from_file": true, "file": evil, "text": "x"}},
                    {"id": "text_ft2_source_v2", "name": "Texto 2", "settings": {"from_file": true, "text_file": evil}},
                    {"id": "ffmpeg_source", "name": "Vídeo", "settings": {"local_file": evil}},
                    {"id": "ffmpeg_source", "name": "Red", "settings": {"is_local_file": false, "input": "file://nas/v.mp4"}},
                    {"id": "browser_source", "name": "Web", "settings": {"url": "file://malo/i.html"}},
                    {"id": "slideshow", "name": "Fotos", "settings": {"files": [{"value": "C:/fotos"}, {"value": "//malo/fotos"}]}}
                ],
                "transitions": [{"name": "Logo", "id": "obs_stinger_transition", "settings": {"path": evil}}]
            })
        };
        let (mut j, mut w) = (make(), Vec::new());
        assert_eq!(drop_foreign_paths(&mut j, false, &mut w), ["malo", "nas"]);
        let left = j.to_string();
        assert!(!left.contains("malo") && !left.contains("nas/"), "{left}");
        assert!(left.contains("C:/fotos") && left.contains("C:/l.cube"), "lo de este PC se queda");
        assert_eq!(w.len(), 8, "un aviso por fuente: {w:?}");
        assert_eq!(obs_text("text_gdiplus_v3", &j["sources"][1]["settings"]).1, None);
        // El usuario dice que son suyos: se quedan como estaban.
        let (mut j, mut w) = (make(), Vec::new());
        assert_eq!(drop_foreign_paths(&mut j, true, &mut w).len(), 2);
        assert_eq!((j, w.len()), (make(), 0));
    }

    #[test]
    fn presentacion_de_obs() {
        let st = serde_json::json!({"files":[{"value":"C:/fotos","hidden":false},{"value":"C:/x.png","hidden":true}],
            "slide_time":5000,"loop":false,"randomize":true,"use_custom_size":"1280x720"});
        let (files, ms, looping, random, size) = obs_slideshow(&st);
        assert_eq!((files, ms, looping, random, size), (vec!["C:\\fotos".to_owned()], 5000, false, true, Some((1280, 720))));
        let (_, ms, looping, _, size) = obs_slideshow(&serde_json::json!({"use_custom_size":"Automático"}));
        assert_eq!((ms, looping, size), (8000, true, None));
    }
}
