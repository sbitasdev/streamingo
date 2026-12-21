//! Operaciones del editor de escenas sobre la configuración: añadir, quitar, ordenar y
//! renombrar fuentes y escenas. Son funciones puras (sin ventanas) para poder probarlas;
//! la interfaz las aplica con `Engine::update_config`.
//!
//! Los índices de elementos son los de `Scene::items`: el último se dibuja encima.

use crate::compositor::Filters;
use crate::config::{Config, Scene, SceneItem, SourceConfig};
use anyhow::{Result, anyhow, bail};

/// `base`, o `base 2`, `base 3`… el primero que no esté en `taken`.
pub fn unique_name<'a>(taken: impl Iterator<Item = &'a str> + Clone, base: &str) -> String {
    let base = base.trim();
    let base = if base.is_empty() { "Fuente" } else { base };
    let free = |n: &str| !taken.clone().any(|t| t == n);
    if free(base) {
        return base.to_owned();
    }
    (2..).map(|i| format!("{base} {i}")).find(|n| free(n)).unwrap()
}

/// Cada fuente multimedia tiene su entrada en el mezclador (como en OBS): se añade la que
/// falte y se quita la de las fuentes que ya no existen.
pub fn sync_media_audio(cfg: &mut Config) {
    use crate::config::{AudioInputConfig, AudioKind, SourceKind};
    let media: Vec<String> = cfg.sources.iter().filter(|s| matches!(s.kind, SourceKind::Media { .. })).map(|s| s.name.clone()).collect();
    cfg.audio.inputs.retain(|i| !matches!(&i.kind, AudioKind::Media { source } if !media.contains(source)));
    for name in media {
        if cfg.audio.inputs.iter().any(|i| i.kind == AudioKind::Media { source: name.clone() }) {
            continue;
        }
        let input_name = unique_name(cfg.audio.inputs.iter().map(|i| i.name.as_str()), &name);
        cfg.audio.inputs.push(AudioInputConfig {
            name: input_name,
            kind: AudioKind::Media { source: name },
            gain_db: 0.0,
            muted: false,
            delay_ms: 0,
            filters: Default::default(),
            monitor: false,
            live_only: false,
        });
    }
}

fn scene_mut<'a>(cfg: &'a mut Config, scene: &str) -> Result<&'a mut Scene> {
    cfg.scene_mut(scene).ok_or_else(|| anyhow!("no existe la escena «{scene}»"))
}

/// Rectángulo que cabe en el lienzo conservando la proporción, centrado.
pub fn fit(canvas: (u32, u32), size: (u32, u32)) -> (f32, f32, f32, f32) {
    let (cw, ch) = (canvas.0 as f32, canvas.1 as f32);
    let (w, h) = (size.0.max(1) as f32, size.1.max(1) as f32);
    let s = (cw / w).min(ch / h);
    let (w, h) = ((w * s).round(), (h * s).round());
    (((cw - w) / 2.0).round(), ((ch - h) / 2.0).round(), w, h)
}

fn new_item(source: &str, rect: (f32, f32, f32, f32)) -> SceneItem {
    SceneItem {
        source: source.to_owned(),
        x: rect.0,
        y: rect.1,
        w: rect.2,
        h: rect.3,
        crop: [0; 4],
        opacity: 1.0,
        visible: true,
        filters: Filters::default(),
        rotation: 0.0,
        flip_h: false,
        flip_v: false,
        fade_ms: 0,
    }
}

/// Crea una fuente nueva (con nombre único) y la pone encima de todo en la escena.
/// Devuelve el nombre que se le dio.
pub fn add_source(cfg: &mut Config, scene: &str, mut source: SourceConfig, rect: (f32, f32, f32, f32)) -> Result<String> {
    scene_mut(cfg, scene)?;
    source.name = unique_name(cfg.sources.iter().map(|s| s.name.as_str()), &source.name);
    let name = source.name.clone();
    cfg.sources.push(source);
    scene_mut(cfg, scene)?.items.push(new_item(&name, rect));
    sync_media_audio(cfg);
    Ok(name)
}

/// Pone en la escena una fuente que ya existe (por ejemplo, la cámara de otra escena).
pub fn add_existing(cfg: &mut Config, scene: &str, source: &str, rect: (f32, f32, f32, f32)) -> Result<()> {
    if !cfg.sources.iter().any(|s| s.name == source) {
        bail!("no existe la fuente «{source}»");
    }
    scene_mut(cfg, scene)?.items.push(new_item(source, rect));
    Ok(())
}

/// Quita el elemento de la escena. La fuente sigue existiendo para otras escenas;
/// si ya no la usa ninguna, se borra también (como hace OBS).
pub fn remove_item(cfg: &mut Config, scene: &str, index: usize) -> Result<()> {
    let s = scene_mut(cfg, scene)?;
    if index >= s.items.len() {
        bail!("elemento fuera de rango");
    }
    let removed = s.items.remove(index);
    if !cfg.scenes.iter().any(|sc| sc.items.iter().any(|i| i.source == removed.source)) {
        cfg.sources.retain(|src| src.name != removed.source);
        sync_media_audio(cfg);
    }
    Ok(())
}

/// Mueve el elemento `delta` posiciones hacia arriba (positivo = más encima). Devuelve su nuevo índice.
pub fn move_item(cfg: &mut Config, scene: &str, index: usize, delta: isize) -> Result<usize> {
    let s = scene_mut(cfg, scene)?;
    if index >= s.items.len() {
        bail!("elemento fuera de rango");
    }
    let to = (index as isize + delta).clamp(0, s.items.len() as isize - 1) as usize;
    let it = s.items.remove(index);
    s.items.insert(to, it);
    Ok(to)
}

/// Cambia el nombre de una fuente en todas las escenas que la usan.
pub fn rename_source(cfg: &mut Config, old: &str, new: &str) -> Result<()> {
    let new = new.trim();
    if new.is_empty() {
        bail!("el nombre no puede estar vacío");
    }
    if new == old {
        return Ok(());
    }
    if cfg.sources.iter().any(|s| s.name == new) {
        bail!("ya hay una fuente llamada «{new}»");
    }
    let src = cfg.sources.iter_mut().find(|s| s.name == old).ok_or_else(|| anyhow!("no existe la fuente «{old}»"))?;
    src.name = new.to_owned();
    for it in cfg.scenes.iter_mut().flat_map(|s| s.items.iter_mut()).filter(|i| i.source == old) {
        it.source = new.to_owned();
    }
    // Su entrada de audio (multimedia) va con ella; y se renombra si se llamaba igual.
    let free = !cfg.audio.inputs.iter().any(|i| i.name == new);
    for i in &mut cfg.audio.inputs {
        if let crate::config::AudioKind::Media { source } = &mut i.kind
            && source == old
        {
            *source = new.to_owned();
            if i.name == old && free {
                i.name = new.to_owned();
            }
        }
    }
    Ok(())
}

/// Escena nueva y vacía (o copia de `copy_of`). Devuelve su nombre.
pub fn add_scene(cfg: &mut Config, name: &str, copy_of: Option<&str>) -> Result<String> {
    let (items, vertical) = match copy_of {
        Some(src) => {
            let s = cfg.scene(src).ok_or_else(|| anyhow!("no existe la escena «{src}»"))?;
            (s.items.clone(), s.vertical)
        }
        None => (Vec::new(), false),
    };
    let name = unique_name(cfg.scenes.iter().map(|s| s.name.as_str()), name);
    cfg.scenes.push(Scene { name: name.clone(), items, vertical, pair: None, group: false });
    Ok(name)
}

/// Agrupa los elementos `indices` de `scene`: pasan a una escena-grupo (mismo lienzo, así no
/// se mueven) y en su lugar queda un solo elemento, encima de donde estaba el más alto.
/// Devuelve el nombre del grupo.
pub fn group_items(cfg: &mut Config, scene: &str, indices: &[usize], name: &str) -> Result<String> {
    let mut idx: Vec<usize> = indices.to_vec();
    idx.sort_unstable();
    idx.dedup();
    let s = cfg.scene(scene).ok_or_else(|| anyhow!("no existe la escena «{scene}»"))?;
    if idx.len() < 2 {
        bail!("elige al menos dos fuentes (Ctrl + clic) para agruparlas");
    }
    if idx.iter().any(|&i| i >= s.items.len()) {
        bail!("esa fuente ya no está en la escena");
    }
    let vertical = s.vertical;
    let (cw, ch) = cfg.canvas_of(scene);
    let group = unique_name(cfg.scenes.iter().map(|s| s.name.as_str()).chain(cfg.sources.iter().map(|s| s.name.as_str())), name);
    let parent = scene_mut(cfg, scene)?;
    let top = *idx.last().unwrap();
    let moved: Vec<SceneItem> = idx.iter().map(|&i| parent.items[i].clone()).collect();
    let mut kept = Vec::new();
    for (i, it) in std::mem::take(&mut parent.items).into_iter().enumerate() {
        if i == top {
            kept.push(SceneItem { source: group.clone(), x: 0.0, y: 0.0, w: cw as f32, h: ch as f32, ..new_item(&group, (0.0, 0.0, cw as f32, ch as f32)) });
        }
        if !idx.contains(&i) {
            kept.push(it);
        }
    }
    parent.items = kept;
    cfg.scenes.push(Scene { name: group.clone(), items: moved, vertical, pair: None, group: true });
    cfg.sources.push(SourceConfig { name: group.clone(), kind: crate::config::SourceKind::Scene { scene: group.clone() }, delay_ms: 0 });
    Ok(group)
}

/// Deshace un grupo: sus elementos vuelven a la escena donde estaba, en su sitio, con la
/// posición, escala, giro, volteo y opacidad que tenía el grupo ya aplicados.
pub fn ungroup(cfg: &mut Config, scene: &str, index: usize) -> Result<()> {
    let it = cfg.scene(scene).and_then(|s| s.items.get(index)).cloned().ok_or_else(|| anyhow!("ese elemento ya no está"))?;
    let group = match cfg.sources.iter().find(|s| s.name == it.source).map(|s| &s.kind) {
        Some(crate::config::SourceKind::Scene { scene: g }) if cfg.scene(g).is_some_and(|s| s.group) => g.clone(),
        _ => bail!("«{}» no es un grupo", it.source),
    };
    let (cw, ch) = cfg.canvas_of(&group);
    let inner = cfg.scene(&group).map(|s| s.items.clone()).unwrap_or_default();
    let placed: Vec<SceneItem> = inner
        .iter()
        .map(|c| {
            let mut n = nest(&it, c, (cw as f32, ch as f32));
            n.visible = c.visible && it.visible;
            n
        })
        .collect();
    let parent = scene_mut(cfg, scene)?;
    parent.items.splice(index..=index, placed);
    // El grupo ya no lo usa nadie más (si otra escena lo usaba, se queda).
    let used = cfg.scenes.iter().any(|s| s.items.iter().any(|i| i.source == it.source));
    if !used {
        cfg.scenes.retain(|s| s.name != group);
        cfg.sources.retain(|s| s.name != it.source);
    }
    Ok(())
}

/// Si el elemento es un grupo (para el menú).
pub fn is_group_item(cfg: &Config, item: &SceneItem) -> bool {
    matches!(cfg.sources.iter().find(|s| s.name == item.source).map(|s| &s.kind), Some(crate::config::SourceKind::Scene { scene }) if cfg.scene(scene).is_some_and(|s| s.group))
}

/// Qué es cada fila de la lista de escenas (en árbol: una horizontal con versión vertical
/// sale como grupo con sus dos formatos debajo).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SceneRowKind {
    /// Escena sin pareja.
    Single,
    /// Cabecera de una pareja: la escena horizontal (al pulsarla sale con su vertical).
    Group,
    /// La colocación horizontal de la pareja.
    Horizontal,
    /// La colocación vertical de la pareja (la última fila del grupo).
    Vertical,
}

/// Una fila de la lista de escenas: la escena que representa y qué es.
#[derive(Clone, Debug, PartialEq)]
pub struct SceneRow {
    pub scene: String,
    pub kind: SceneRowKind,
}

impl SceneRow {
    /// Lo que se lee en la fila.
    pub fn label(&self) -> &str {
        match self.kind {
            SceneRowKind::Single | SceneRowKind::Group => &self.scene,
            SceneRowKind::Horizontal => "Horizontal",
            SceneRowKind::Vertical => "Vertical (9:16)",
        }
    }
}

/// Las filas de la lista de escenas, en el orden de las escenas. Las verticales emparejadas
/// salen debajo de su horizontal y no sueltas.
pub fn scene_rows(cfg: &Config) -> Vec<SceneRow> {
    let paired = |s: &crate::config::Scene| s.vertical && s.pair.as_deref().is_some_and(|h| cfg.scene(h).is_some_and(|hs| !hs.vertical));
    let mut rows = Vec::new();
    for s in &cfg.scenes {
        if paired(s) || s.group {
            continue;
        }
        match (!s.vertical).then(|| cfg.paired_vertical(&s.name)).flatten() {
            Some(v) => {
                rows.push(SceneRow { scene: s.name.clone(), kind: SceneRowKind::Group });
                rows.push(SceneRow { scene: s.name.clone(), kind: SceneRowKind::Horizontal });
                rows.push(SceneRow { scene: v.to_owned(), kind: SceneRowKind::Vertical });
            }
            None => rows.push(SceneRow { scene: s.name.clone(), kind: SceneRowKind::Single }),
        }
    }
    rows
}

/// La fila que va marcada: la de la escena que se edita. De una pareja, su formato (la
/// cabecera no se marca: pulsarla es lo mismo que pulsar «Horizontal»).
pub fn selected_row(rows: &[SceneRow], current: &str) -> Option<usize> {
    rows.iter().position(|r| r.scene == current && r.kind != SceneRowKind::Group)
}

/// La versión vertical de una escena horizontal: una escena vertical con la horizontal dentro,
/// emparejada con ella (al poner la horizontal sale también esta en vertical).
pub fn add_vertical_version(cfg: &mut Config, horizontal: &str) -> Result<String> {
    if cfg.scene(horizontal).is_none_or(|s| s.vertical) {
        bail!("«{horizontal}» no es una escena horizontal");
    }
    if let Some(v) = cfg.paired_vertical(horizontal) {
        bail!("«{horizontal}» ya tiene versión vertical: «{v}»");
    }
    let name = add_vertical_scene(cfg, &format!("{horizontal} (9:16)"), Some(horizontal))?;
    if let Some(s) = cfg.scenes.iter_mut().find(|s| s.name == name) {
        s.pair = Some(horizontal.to_owned());
    }
    if cfg.current_scene == horizontal || cfg.vertical.scene.is_none() {
        cfg.vertical.scene = Some(name.clone());
    }
    Ok(name)
}

/// Empareja una escena vertical con una horizontal (o la suelta con None). Cada horizontal
/// tiene como mucho una versión vertical.
pub fn set_pair(cfg: &mut Config, vertical: &str, horizontal: Option<&str>) -> Result<()> {
    if let Some(h) = horizontal {
        if cfg.scene(h).is_none_or(|s| s.vertical) {
            bail!("«{h}» no es una escena horizontal");
        }
        for s in &mut cfg.scenes {
            if s.pair.as_deref() == Some(h) {
                s.pair = None;
            }
        }
    }
    let s = scene_mut(cfg, vertical)?;
    if !s.vertical {
        bail!("«{vertical}» no es una escena vertical");
    }
    s.pair = horizontal.map(str::to_owned);
    Ok(())
}

/// Escena vertical nueva con algo dentro para empezar: un fondo oscuro y la escena
/// horizontal `from` entera, a lo ancho, un poco por encima del centro. Devuelve su nombre.
pub fn add_vertical_scene(cfg: &mut Config, name: &str, from: Option<&str>) -> Result<String> {
    let name = add_scene(cfg, name, None)?;
    let (w, h) = (cfg.vertical.width as f32, cfg.vertical.height as f32);
    let item = |source: &str, rect: (f32, f32, f32, f32)| SceneItem {
        source: source.to_owned(),
        x: rect.0,
        y: rect.1,
        w: rect.2,
        h: rect.3,
        crop: [0; 4],
        opacity: 1.0,
        visible: true,
        filters: Filters::default(),
        rotation: 0.0,
        flip_h: false,
        flip_v: false,
        fade_ms: 0,
    };
    let bg = unique_name(cfg.sources.iter().map(|s| s.name.as_str()), "Fondo vertical");
    cfg.sources.push(SourceConfig { name: bg.clone(), kind: crate::config::SourceKind::Color { bgra: [16, 12, 10, 255] }, delay_ms: 0 });
    let mut items = vec![item(&bg, (0.0, 0.0, w, h))];
    if let Some(from) = from.filter(|f| cfg.scene(f).is_some_and(|s| !s.vertical)) {
        let src = unique_name(cfg.sources.iter().map(|s| s.name.as_str()), &format!("Escena {from}"));
        cfg.sources.push(SourceConfig { name: src.clone(), kind: crate::config::SourceKind::Scene { scene: from.to_owned() }, delay_ms: 0 });
        let sh = w * cfg.video.height as f32 / cfg.video.width.max(1) as f32;
        items.push(item(&src, (0.0, ((h - sh) * 0.4).round(), w, sh.round())));
    }
    let s = cfg.scenes.iter_mut().find(|s| s.name == name).unwrap();
    s.vertical = true;
    s.items = items;
    cfg.vertical.scene.get_or_insert_with(|| name.clone());
    Ok(name)
}

pub fn rename_scene(cfg: &mut Config, old: &str, new: &str) -> Result<()> {
    let new = new.trim();
    if new.is_empty() {
        bail!("el nombre no puede estar vacío");
    }
    if new == old {
        return Ok(());
    }
    if cfg.scene(new).is_some() {
        bail!("ya hay una escena llamada «{new}»");
    }
    scene_mut(cfg, old)?.name = new.to_owned();
    for s in &mut cfg.sources {
        if let crate::config::SourceKind::Scene { scene } = &mut s.kind
            && scene == old
        {
            *scene = new.to_owned();
        }
    }
    if cfg.current_scene == old {
        cfg.current_scene = new.to_owned();
    }
    for h in &mut cfg.hotkeys {
        if let crate::hotkeys::HotkeyAction::Scene { scene } = &mut h.action
            && scene == old
        {
            *scene = new.to_owned();
        }
    }
    if cfg.vertical.scene.as_deref() == Some(old) {
        cfg.vertical.scene = Some(new.to_owned());
    }
    for s in &mut cfg.scenes {
        if s.pair.as_deref() == Some(old) {
            s.pair = Some(new.to_owned());
        }
    }
    for r in &mut cfg.auto_scenes.rules {
        if r.scene == old {
            r.scene = new.to_owned();
        }
    }
    if cfg.auto_scenes.fallback.as_deref() == Some(old) {
        cfg.auto_scenes.fallback = Some(new.to_owned());
    }
    Ok(())
}

/// Borra la escena (no puede quedarse sin ninguna). Las fuentes que solo usaba ella se borran.
pub fn delete_scene(cfg: &mut Config, name: &str) -> Result<()> {
    if cfg.scenes.len() <= 1 {
        bail!("tiene que quedar al menos una escena");
    }
    let pos = cfg.scenes.iter().position(|s| s.name == name).ok_or_else(|| anyhow!("no existe la escena «{name}»"))?;
    let removed = cfg.scenes.remove(pos);
    cfg.hotkeys.retain(|h| h.action != crate::hotkeys::HotkeyAction::Scene { scene: name.to_owned() });
    cfg.auto_scenes.rules.retain(|r| r.scene != name);
    if cfg.auto_scenes.fallback.as_deref() == Some(name) {
        cfg.auto_scenes.fallback = None;
    }
    if cfg.vertical.scene.as_deref() == Some(name) {
        cfg.vertical.scene = None;
    }
    for s in &mut cfg.scenes {
        if s.pair.as_deref() == Some(name) {
            s.pair = None;
        }
    }
    // Las fuentes que eran esta escena desaparecen de las demás.
    let gone: Vec<String> = cfg.sources.iter().filter(|s| matches!(&s.kind, crate::config::SourceKind::Scene { scene } if scene == name)).map(|s| s.name.clone()).collect();
    cfg.sources.retain(|s| !gone.contains(&s.name));
    for s in &mut cfg.scenes {
        s.items.retain(|i| !gone.contains(&i.source));
    }
    let used = |n: &str| cfg.scenes.iter().any(|s| s.items.iter().any(|i| i.source == n));
    let orphans: Vec<String> = removed.items.iter().map(|i| i.source.clone()).filter(|n| !used(n)).collect();
    cfg.sources.retain(|s| !orphans.contains(&s.name));
    sync_media_audio(cfg);
    if cfg.current_scene == name {
        cfg.current_scene = cfg.scenes[pos.min(cfg.scenes.len() - 1)].name.clone();
    }
    Ok(())
}

pub fn move_scene(cfg: &mut Config, name: &str, delta: isize) -> Result<()> {
    let pos = cfg.scenes.iter().position(|s| s.name == name).ok_or_else(|| anyhow!("no existe la escena «{name}»"))?;
    let to = (pos as isize + delta).clamp(0, cfg.scenes.len() as isize - 1) as usize;
    let s = cfg.scenes.remove(pos);
    cfg.scenes.insert(to, s);
    Ok(())
}

/// "izq, arriba, der, abajo" → [u32; 4].
pub fn parse_crop(text: &str) -> Option<[u32; 4]> {
    let v: Vec<u32> = text.split([',', ';', ' ']).filter(|p| !p.trim().is_empty()).map(|p| p.trim().parse().ok()).collect::<Option<_>>()?;
    v.try_into().ok()
}

/// Rectángulo en el lienzo tras cambiar el recorte, sin cambiar la escala de la fuente:
/// lo que se recorta desaparece de ese borde en vez de estirarse lo que queda.
/// Sin el tamaño de la fuente (aún no hay imagen) se deja el rectángulo como estaba.
pub fn recrop_rect(rect: (f32, f32, f32, f32), old: [u32; 4], new: [u32; 4], source: Option<(u32, u32)>) -> (f32, f32, f32, f32) {
    let Some((sw, sh)) = source else { return rect };
    let (x, y, w, h) = rect;
    let vis = |size: u32, a: u32, b: u32| size.saturating_sub(a + b).max(1) as f32;
    let (old_w, old_h) = (vis(sw, old[0], old[2]), vis(sh, old[1], old[3]));
    let (sx, sy) = (w / old_w, h / old_h);
    let (new_w, new_h) = (vis(sw, new[0], new[2]), vis(sh, new[1], new[3]));
    let nx = x + (new[0] as f32 - old[0] as f32) * sx;
    let ny = y + (new[1] as f32 - old[1] as f32) * sy;
    (nx.round(), ny.round(), (new_w * sx).round(), (new_h * sy).round())
}

/// Bordes que se recortan al arrastrar con Alt, según dónde se agarró la fuente:
/// el tercio izquierdo mueve el borde izquierdo, el derecho el derecho, y lo mismo en vertical.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CropEdges {
    pub left: bool,
    pub top: bool,
    pub right: bool,
    pub bottom: bool,
}

pub fn crop_edges(rect: (f32, f32, f32, f32), at: (f32, f32)) -> CropEdges {
    let (x, y, w, h) = rect;
    let (fx, fy) = ((at.0 - x) / w.max(1.0), (at.1 - y) / h.max(1.0));
    CropEdges { left: fx < 1.0 / 3.0, right: fx > 2.0 / 3.0, top: fy < 1.0 / 3.0, bottom: fy > 2.0 / 3.0 }
}

/// Recorte al arrastrar `delta` (píxeles del lienzo) los bordes elegidos, sin cambiar la escala:
/// el borde sigue al ratón y lo que queda de la fuente no se mueve. Devuelve rectángulo y recorte.
pub fn drag_crop(rect: (f32, f32, f32, f32), crop: [u32; 4], source: (u32, u32), edges: CropEdges, delta: (f32, f32)) -> ((f32, f32, f32, f32), [u32; 4]) {
    const MIN_VISIBLE: i64 = 8;
    let (x, y, w, h) = rect;
    let (sw, sh) = (source.0 as i64, source.1 as i64);
    let [l, t, r, b] = crop.map(|v| v as i64);
    let (vis_w, vis_h) = ((sw - l - r).max(1), (sh - t - b).max(1));
    let (sx, sy) = (w / vis_w as f32, h / vis_h as f32);
    let mut c = [l, t, r, b];
    // Cuánto se puede recortar como mucho en cada eje sin que desaparezca la fuente.
    let room_x = sw - MIN_VISIBLE;
    let room_y = sh - MIN_VISIBLE;
    if edges.left {
        c[0] = (l + (delta.0 / sx).round() as i64).clamp(0, room_x - r);
    } else if edges.right {
        c[2] = (r - (delta.0 / sx).round() as i64).clamp(0, room_x - l);
    }
    if edges.top {
        c[1] = (t + (delta.1 / sy).round() as i64).clamp(0, room_y - b);
    } else if edges.bottom {
        c[3] = (b - (delta.1 / sy).round() as i64).clamp(0, room_y - t);
    }
    let nx = x + (c[0] - l) as f32 * sx;
    let ny = y + (c[1] - t) as f32 * sy;
    let nw = (sw - c[0] - c[2]) as f32 * sx;
    let nh = (sh - c[1] - c[3]) as f32 * sy;
    ((nx, ny, nw, nh), c.map(|v| v.max(0) as u32))
}

/// Escenas y fuentes: lo que se deshace (no el volumen, las claves ni los atajos).
#[derive(Clone, PartialEq, Debug)]
pub struct Layout {
    pub scenes: Vec<Scene>,
    pub sources: Vec<SourceConfig>,
}

impl Layout {
    pub fn of(c: &Config) -> Self {
        Self { scenes: c.scenes.clone(), sources: c.sources.clone() }
    }

    /// Lo vuelve a poner en `c`. Si la escena actual ya no existe, pasa a la primera.
    pub fn apply(self, c: &mut Config) {
        c.scenes = self.scenes;
        c.sources = self.sources;
        sync_media_audio(c);
        if c.scene(&c.current_scene).is_none()
            && let Some(first) = c.scenes.first()
        {
            c.current_scene = first.name.clone();
        }
    }
}

/// Historial para deshacer y rehacer cambios del editor.
#[derive(Default)]
pub struct History {
    undo: Vec<Layout>,
    redo: Vec<Layout>,
}

const HISTORY_MAX: usize = 100;

impl History {
    /// Apunta cómo estaba todo antes de un cambio. Un cambio nuevo borra lo que se podía rehacer.
    pub fn record(&mut self, before: Layout) {
        if self.undo.last() == Some(&before) {
            return;
        }
        self.undo.push(before);
        if self.undo.len() > HISTORY_MAX {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self, current: Layout) -> Option<Layout> {
        let prev = self.undo.pop()?;
        self.redo.push(current);
        Some(prev)
    }

    pub fn redo(&mut self, current: Layout) -> Option<Layout> {
        let next = self.redo.pop()?;
        self.undo.push(current);
        Some(next)
    }
}

/// Un elemento de una escena anidada, colocado en la escena de fuera: `parent` es el
/// elemento que pone la escena (del tamaño del lienzo `canvas`) dentro de la otra.
/// Escala, posición, giro, volteo y opacidad se combinan; el recorte del padre no.
pub fn nest(parent: &SceneItem, child: &SceneItem, canvas: (f32, f32)) -> SceneItem {
    let (sx, sy) = (parent.w / canvas.0.max(1.0), parent.h / canvas.1.max(1.0));
    let mut c = child.clone();
    c.x = parent.x + child.x * sx;
    c.y = parent.y + child.y * sy;
    c.w = child.w * sx;
    c.h = child.h * sy;
    c.opacity = child.opacity * parent.opacity;
    let center = (parent.x + parent.w / 2.0, parent.y + parent.h / 2.0);
    let mut cc = (c.x + c.w / 2.0, c.y + c.h / 2.0);
    if parent.flip_h {
        cc.0 = 2.0 * center.0 - cc.0;
        c.flip_h ^= true;
    }
    if parent.flip_v {
        cc.1 = 2.0 * center.1 - cc.1;
        c.flip_v ^= true;
    }
    if parent.flip_h != parent.flip_v {
        c.rotation = -c.rotation;
    }
    if parent.rotation != 0.0 {
        let (sin, cos) = parent.rotation.to_radians().sin_cos();
        let (dx, dy) = (cc.0 - center.0, cc.1 - center.1);
        cc = (center.0 + dx * cos - dy * sin, center.1 + dx * sin + dy * cos);
    }
    c.rotation = (c.rotation + parent.rotation).rem_euclid(360.0);
    (c.x, c.y) = (cc.0 - c.w / 2.0, cc.1 - c.h / 2.0);
    c
}

/// Cambia el tipo de una fuente cuyo tamaño pasa de `old` a `new` (un texto más largo):
/// sus elementos crecen igual, para que la letra no se estire ni encoja.
pub fn replace_source_kind(cfg: &mut Config, name: &str, kind: crate::config::SourceKind, old: (u32, u32), new: (u32, u32)) -> Result<()> {
    let src = cfg.sources.iter_mut().find(|s| s.name == name).ok_or_else(|| anyhow!("la fuente ya no existe"))?;
    src.kind = kind;
    if old != new {
        let (sx, sy) = (new.0 as f32 / old.0.max(1) as f32, new.1 as f32 / old.1.max(1) as f32);
        for it in cfg.scenes.iter_mut().flat_map(|s| s.items.iter_mut()).filter(|i| i.source == name) {
            it.w = (it.w * sx).round();
            it.h = (it.h * sy).round();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn recortar_arrastrando() {
        // Cámara de 1280x720 dibujada a 640x360 en (100, 100).
        let rect = (100.0, 100.0, 640.0, 360.0);
        let e = crop_edges(rect, (110.0, 280.0));
        assert_eq!(e, CropEdges { left: true, ..Default::default() });
        // Arrastrar 50 px a la derecha recorta 100 px de la fuente a la izquierda.
        let (r, c) = drag_crop(rect, [0; 4], (1280, 720), e, (50.0, 0.0));
        assert_eq!(c, [100, 0, 0, 0]);
        assert_eq!(r, (150.0, 100.0, 590.0, 360.0));
        // Hacia fuera no se puede recortar en negativo.
        let (r, c) = drag_crop(rect, [0; 4], (1280, 720), e, (-80.0, 0.0));
        assert_eq!((r, c), (rect, [0; 4]));
        // Esquina inferior derecha: recorta abajo y a la derecha a la vez, y nunca lo deja vacío.
        let e = crop_edges(rect, (730.0, 450.0));
        let (_, c) = drag_crop(rect, [0; 4], (1280, 720), e, (-5000.0, -5000.0));
        assert_eq!(c, [0, 0, 1272, 712]);
    }

    #[test]
    fn recorte_sin_deformar() {
        assert_eq!(parse_crop("0, 40,0 ,10"), Some([0, 40, 0, 10]));
        assert_eq!(parse_crop("1,2,3"), None);
        // Fuente de 1920x1080 dibujada a la mitad: recortar 100 px a la izquierda mueve el borde 50 px.
        let r = recrop_rect((0.0, 0.0, 960.0, 540.0), [0; 4], [100, 0, 0, 0], Some((1920, 1080)));
        assert_eq!(r, (50.0, 0.0, 910.0, 540.0));
        // Y quitar el recorte lo devuelve a como estaba.
        assert_eq!(recrop_rect(r, [100, 0, 0, 0], [0; 4], Some((1920, 1080))), (0.0, 0.0, 960.0, 540.0));
        assert_eq!(recrop_rect((1.0, 2.0, 3.0, 4.0), [0; 4], [5; 4], None), (1.0, 2.0, 3.0, 4.0));
    }

    use super::*;
    use crate::config::SourceKind;

    fn cfg() -> Config {
        Config::default()
    }

    fn color(name: &str) -> SourceConfig {
        SourceConfig { name: name.into(), kind: SourceKind::Color { bgra: [0, 0, 0, 255] }, delay_ms: 0 }
    }

    #[test]
    fn la_misma_escena_en_los_dos_formatos() {
        let mut c = cfg();
        let v = add_vertical_version(&mut c, "Escena").unwrap();
        assert_eq!(v, "Escena (9:16)");
        assert_eq!(c.paired_vertical("Escena"), Some("Escena (9:16)"));
        assert_eq!(c.vertical.scene.as_deref(), Some("Escena (9:16)"));
        c.validate().unwrap();
        // Solo una versión vertical por escena, y solo de horizontales.
        assert!(add_vertical_version(&mut c, "Escena").is_err());
        assert!(add_vertical_version(&mut c, "Escena (9:16)").is_err());
        // Renombrar la horizontal mantiene la pareja; borrarla la suelta.
        rename_scene(&mut c, "Escena", "Partida").unwrap();
        assert_eq!(c.paired_vertical("Partida"), Some("Escena (9:16)"));
        add_scene(&mut c, "Charla", None).unwrap();
        // Emparejar con otra horizontal quita la pareja anterior de esa horizontal.
        let v2 = add_vertical_scene(&mut c, "Charla vertical", None).unwrap();
        set_pair(&mut c, &v2, Some("Partida")).unwrap();
        assert_eq!(c.paired_vertical("Partida"), Some("Charla vertical"));
        assert!(c.scene("Escena (9:16)").unwrap().pair.is_none());
        assert!(set_pair(&mut c, "Partida", Some("Charla")).is_err());
        delete_scene(&mut c, "Partida").unwrap();
        assert!(c.scene("Charla vertical").unwrap().pair.is_none());
    }

    #[test]
    fn agrupar_y_desagrupar_sin_mover_nada() {
        let mut c = cfg();
        for (n, x) in [("A", 100.0), ("B", 300.0), ("C", 500.0)] {
            add_source(&mut c, "Escena", color(n), (x, 50.0, 100.0, 100.0)).unwrap();
        }
        // Pantalla, A, B, C → agrupar A y C.
        let g = group_items(&mut c, "Escena", &[3, 1], "Grupo").unwrap();
        c.validate().unwrap();
        let names = |c: &Config, s: &str| c.scene(s).unwrap().items.iter().map(|i| i.source.clone()).collect::<Vec<_>>();
        assert_eq!(names(&c, "Escena"), ["Pantalla", "B", "Grupo"]);
        assert_eq!(names(&c, &g), ["A", "C"]);
        assert!(c.scene(&g).unwrap().group);
        // No sale en la lista de escenas.
        assert!(scene_rows(&c).iter().all(|r| r.scene != g));
        let gi = c.scene("Escena").unwrap().items[2].clone();
        assert!(is_group_item(&c, &gi));
        assert_eq!((gi.x, gi.y, gi.w, gi.h), (0.0, 0.0, 1920.0, 1080.0));
        // Mover y encoger el grupo a la mitad, y desagrupar: las fuentes quedan donde se veían.
        {
            let it = &mut c.scenes.iter_mut().find(|s| s.name == "Escena").unwrap().items[2];
            (it.x, it.y, it.w, it.h) = (10.0, 20.0, 960.0, 540.0);
        }
        ungroup(&mut c, "Escena", 2).unwrap();
        c.validate().unwrap();
        let s = c.scene("Escena").unwrap();
        assert_eq!(names(&c, "Escena"), ["Pantalla", "B", "A", "C"]);
        assert_eq!((s.items[2].x, s.items[2].y, s.items[2].w, s.items[2].h), (60.0, 45.0, 50.0, 50.0));
        assert!(c.scene(&g).is_none() && !c.sources.iter().any(|s| s.name == g));
        // Con menos de dos no se agrupa.
        assert!(group_items(&mut c, "Escena", &[1], "G").is_err());
    }

    #[test]
    fn lista_de_escenas_en_arbol() {
        let mut c = cfg();
        add_scene(&mut c, "Charla", None).unwrap();
        let suelta = add_vertical_scene(&mut c, "TikTok", None).unwrap();
        add_vertical_version(&mut c, "Escena").unwrap();
        let rows = scene_rows(&c);
        let view: Vec<(&str, SceneRowKind)> = rows.iter().map(|r| (r.label(), r.kind)).collect();
        assert_eq!(
            view,
            vec![
                ("Escena", SceneRowKind::Group),
                ("Horizontal", SceneRowKind::Horizontal),
                ("Vertical (9:16)", SceneRowKind::Vertical),
                ("Charla", SceneRowKind::Single),
                (suelta.as_str(), SceneRowKind::Single),
            ]
        );
        // La pareja se queda debajo de su horizontal aunque la vertical esté al final.
        assert_eq!(rows[2].scene, "Escena (9:16)");
        // Se marca el formato que se edita, nunca la cabecera.
        assert_eq!(selected_row(&rows, "Escena"), Some(1));
        assert_eq!(selected_row(&rows, "Escena (9:16)"), Some(2));
        assert_eq!(selected_row(&rows, "Charla"), Some(3));
        // Al soltar la pareja, las dos vuelven a ser escenas sueltas.
        set_pair(&mut c, "Escena (9:16)", None).unwrap();
        assert!(scene_rows(&c).iter().all(|r| r.kind == SceneRowKind::Single));
        assert_eq!(scene_rows(&c).len(), 4);
    }

    #[test]
    fn las_escenas_automaticas_siguen_a_la_escena() {
        let mut c = cfg();
        add_scene(&mut c, "Partida", None).unwrap();
        c.auto_scenes.rules.push(crate::config::AutoSceneRule { exe: "juego.exe".into(), scene: "Partida".into() });
        c.auto_scenes.fallback = Some("Partida".into());
        rename_scene(&mut c, "Partida", "En partida").unwrap();
        assert_eq!(c.auto_scenes.rules[0].scene, "En partida");
        assert_eq!(c.auto_scenes.fallback.as_deref(), Some("En partida"));
        delete_scene(&mut c, "En partida").unwrap();
        assert!(c.auto_scenes.rules.is_empty() && c.auto_scenes.fallback.is_none());
    }

    #[test]
    fn nombres_unicos() {
        let taken = ["Cámara", "Cámara 2"];
        assert_eq!(unique_name(taken.iter().copied(), "Cámara"), "Cámara 3");
        assert_eq!(unique_name(taken.iter().copied(), "Web"), "Web");
        assert_eq!(unique_name(taken.iter().copied(), "  "), "Fuente");
    }

    #[test]
    fn ajustar_al_lienzo() {
        assert_eq!(fit((1920, 1080), (1280, 720)), (0.0, 0.0, 1920.0, 1080.0));
        assert_eq!(fit((1920, 1080), (1080, 1080)), (420.0, 0.0, 1080.0, 1080.0));
    }

    #[test]
    fn anadir_quitar_y_huerfanas() {
        let mut c = cfg();
        let n = add_source(&mut c, "Escena", color("Pantalla"), (0.0, 0.0, 10.0, 10.0)).unwrap();
        assert_eq!(n, "Pantalla 2");
        assert_eq!(c.scenes[0].items.last().unwrap().source, "Pantalla 2");
        c.validate().unwrap();
        // La segunda escena reutiliza la fuente: quitarla de una no la borra.
        add_scene(&mut c, "Otra", Some("Escena")).unwrap();
        remove_item(&mut c, "Escena", 1).unwrap();
        assert!(c.sources.iter().any(|s| s.name == "Pantalla 2"));
        remove_item(&mut c, "Otra", 1).unwrap();
        assert!(!c.sources.iter().any(|s| s.name == "Pantalla 2"));
        c.validate().unwrap();
    }

    #[test]
    fn ordenar_y_renombrar() {
        let mut c = cfg();
        add_source(&mut c, "Escena", color("A"), (0.0, 0.0, 1.0, 1.0)).unwrap();
        add_source(&mut c, "Escena", color("B"), (0.0, 0.0, 1.0, 1.0)).unwrap();
        assert_eq!(move_item(&mut c, "Escena", 2, -5).unwrap(), 0);
        let order: Vec<_> = c.scenes[0].items.iter().map(|i| i.source.as_str()).collect();
        assert_eq!(order, ["B", "Pantalla", "A"]);
        rename_source(&mut c, "B", "Fondo").unwrap();
        assert_eq!(c.scenes[0].items[0].source, "Fondo");
        assert!(rename_source(&mut c, "Fondo", "A").is_err());
        c.validate().unwrap();
    }

    #[test]
    fn escenas() {
        let mut c = cfg();
        let n = add_scene(&mut c, "Escena", None).unwrap();
        assert_eq!(n, "Escena 2");
        rename_scene(&mut c, "Escena", "Juego").unwrap();
        assert_eq!(c.current_scene, "Juego");
        move_scene(&mut c, "Escena 2", -1).unwrap();
        assert_eq!(c.scenes[0].name, "Escena 2");
        delete_scene(&mut c, "Juego").unwrap();
        assert_eq!(c.current_scene, "Escena 2");
        // «Pantalla» solo estaba en la escena borrada.
        assert!(c.sources.is_empty());
        assert!(delete_scene(&mut c, "Escena 2").is_err());
        c.validate().unwrap();
    }

    #[test]
    fn deshacer_y_rehacer() {
        let mut c = Config::default();
        let mut h = History::default();
        let start = Layout::of(&c);
        h.record(start.clone());
        add_scene(&mut c, "Nueva", None).unwrap();
        let after = Layout::of(&c);
        assert_ne!(start, after);
        // Deshacer vuelve a como estaba; rehacer, al cambio.
        let back = h.undo(after.clone()).unwrap();
        assert_eq!(back, start);
        back.apply(&mut c);
        assert!(c.scene("Nueva").is_none());
        let again = h.redo(Layout::of(&c)).unwrap();
        assert_eq!(again, after);
        assert!(h.redo(after.clone()).is_none());
        // Un cambio nuevo tras deshacer borra lo que se podía rehacer.
        h.undo(after.clone()).unwrap();
        h.record(start.clone());
        assert!(h.redo(start.clone()).is_none());
    }

    #[test]
    fn deshacer_borrar_la_escena_actual() {
        let mut c = Config::default();
        add_scene(&mut c, "Otra", None).unwrap();
        let before = Layout::of(&c);
        c.current_scene = "Otra".into();
        let mut later = before.clone();
        later.scenes.retain(|s| s.name != "Otra");
        later.apply(&mut c);
        assert_eq!(c.current_scene, c.scenes[0].name);
    }

    #[test]
    fn multimedia_con_su_audio() {
        use crate::config::{AudioKind, SourceKind};
        let mut c = cfg();
        let n = add_source(
            &mut c,
            "Escena",
            SourceConfig { name: "Intro".into(), kind: SourceKind::Media { path: "C:\\intro.mp4".into(), looping: false }, delay_ms: 0 },
            (0.0, 0.0, 10.0, 10.0),
        )
        .unwrap();
        assert!(c.audio.inputs.iter().any(|i| i.name == "Intro" && i.kind == AudioKind::Media { source: n.clone() }));
        rename_source(&mut c, "Intro", "Alerta").unwrap();
        assert!(c.audio.inputs.iter().any(|i| i.name == "Alerta" && i.kind == AudioKind::Media { source: "Alerta".into() }));
        let i = c.scene("Escena").unwrap().items.len() - 1;
        remove_item(&mut c, "Escena", i).unwrap();
        assert!(!c.audio.inputs.iter().any(|i| matches!(i.kind, AudioKind::Media { .. })));
    }

    #[test]
    fn escenas_anidadas() {
        use crate::config::SourceKind;
        let mut c = cfg();
        add_scene(&mut c, "Cámara", None).unwrap();
        add_source(&mut c, "Escena", SourceConfig { name: "Cámara".into(), kind: SourceKind::Scene { scene: "Cámara".into() }, delay_ms: 0 }, (0.0, 0.0, 960.0, 540.0)).unwrap();
        assert!(c.validate().is_ok());
        assert!(c.nests("Escena", "Cámara", 0));
        // Meter «Escena» dentro de «Cámara» haría un bucle.
        let mut bad = c.clone();
        add_source(&mut bad, "Cámara", SourceConfig { name: "Todo".into(), kind: SourceKind::Scene { scene: "Escena".into() }, delay_ms: 0 }, (0.0, 0.0, 10.0, 10.0)).unwrap();
        assert!(bad.validate().is_err());
        // Renombrar la escena arrastra la fuente; borrarla la quita de las demás.
        rename_scene(&mut c, "Cámara", "Cam").unwrap();
        assert!(c.sources.iter().any(|s| s.kind == SourceKind::Scene { scene: "Cam".into() }));
        delete_scene(&mut c, "Cam").unwrap();
        assert!(!c.sources.iter().any(|s| matches!(s.kind, SourceKind::Scene { .. })));
        assert!(c.scene("Escena").unwrap().items.iter().all(|i| i.source != "Cámara"));
        assert!(c.validate().is_ok());
    }

    #[test]
    fn colocar_dentro_de_la_escena() {
        let item = |x, y, w, h| new_item("x", (x, y, w, h));
        // La escena a la mitad, abajo a la derecha: un elemento a pantalla completa ocupa ese cuarto.
        let parent = item(960.0, 540.0, 960.0, 540.0);
        let child = item(0.0, 0.0, 1920.0, 1080.0);
        let n = nest(&parent, &child, (1920.0, 1080.0));
        assert_eq!((n.x, n.y, n.w, n.h), (960.0, 540.0, 960.0, 540.0));
        // Escena en espejo: lo de la izquierda pasa a la derecha y queda volteado.
        let parent = SceneItem { flip_h: true, ..item(0.0, 0.0, 1920.0, 1080.0) };
        let n = nest(&parent, &item(0.0, 0.0, 100.0, 100.0), (1920.0, 1080.0));
        assert_eq!((n.x, n.flip_h), (1820.0, true));
        // Escena con opacidad: se multiplica.
        let parent = SceneItem { opacity: 0.5, ..item(0.0, 0.0, 1920.0, 1080.0) };
        let child = SceneItem { opacity: 0.5, ..item(0.0, 0.0, 10.0, 10.0) };
        assert_eq!(nest(&parent, &child, (1920.0, 1080.0)).opacity, 0.25);
    }

    #[test]
    fn escena_vertical_nueva() {
        let mut c = Config::default();
        let name = add_vertical_scene(&mut c, "Vertical", Some("Escena")).unwrap();
        let s = c.scene(&name).unwrap();
        assert!(s.vertical && c.is_vertical(&name));
        assert_eq!(c.canvas_of(&name), (1080, 1920));
        assert_eq!(c.vertical_program(), Some(name.as_str()));
        // Fondo a pantalla completa y la escena horizontal a lo ancho, con su proporción.
        assert_eq!((s.items[0].w, s.items[0].h), (1080.0, 1920.0));
        let nested = &s.items[1];
        assert_eq!((nested.w, nested.h), (1080.0, 608.0));
        assert!(c.sources.iter().any(|src| src.name == nested.source && matches!(&src.kind, crate::config::SourceKind::Scene { scene } if scene == "Escena")));
        c.validate().unwrap();
        // Duplicarla da otra vertical; una horizontal no se mete en vertical como fondo.
        let copy = add_scene(&mut c, "Vertical 2", Some(&name)).unwrap();
        assert!(c.is_vertical(&copy));
        assert!(!c.is_vertical("Escena"));
    }
}
