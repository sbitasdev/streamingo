//! Reparto de la ventana principal: qué panel va en qué sitio y cuánto ocupa.
//!
//! Hay dos zonas: una **columna** a un lado de la vista previa (paneles uno encima de otro)
//! y una **franja de abajo** a todo lo ancho (paneles uno al lado de otro). Cada panel está en
//! una de las dos o está oculto. Se cambia arrastrando el título de un panel; aquí solo está
//! la cuenta (sin Win32), para poder probarla.

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::RECT;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Panel {
    Scenes,
    Sources,
    Chat,
    Mixer,
    Controls,
    Transitions,
}

/// Botones de la cabecera de un panel: «+» para añadir y «⋯» para el resto de opciones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeaderButton {
    Add,
    More,
}

pub const ALL: [Panel; 6] = [Panel::Scenes, Panel::Sources, Panel::Transitions, Panel::Chat, Panel::Mixer, Panel::Controls];

/// Los que había antes de poder saber cuáles ha visto ya cada interfaz.json: los demás,
/// al llegar en una versión nueva, se ponen en su sitio aunque el archivo no los nombre.
const FIRST: [Panel; 5] = [Panel::Scenes, Panel::Sources, Panel::Chat, Panel::Mixer, Panel::Controls];

/// Alto de un panel nuevo al meterlo en la columna, en fracción.
const NEW_PANEL_H: f32 = 0.18;

impl Panel {
    pub fn title(self) -> &'static str {
        match self {
            Panel::Scenes => "ESCENAS",
            Panel::Sources => "FUENTES",
            Panel::Chat => "CHAT",
            Panel::Mixer => "MEZCLADOR",
            Panel::Controls => "EMISIÓN",
            Panel::Transitions => "TRANSICIONES",
        }
    }

    /// Nombre para los menús.
    pub fn name(self) -> &'static str {
        match self {
            Panel::Scenes => "Escenas",
            Panel::Sources => "Fuentes",
            Panel::Chat => "Chat",
            Panel::Mixer => "Mezclador",
            Panel::Controls => "Emisión (botones)",
            Panel::Transitions => "Transiciones",
        }
    }

    /// Botones de su cabecera, de izquierda a derecha.
    pub fn buttons(self) -> &'static [HeaderButton] {
        match self {
            Panel::Scenes | Panel::Sources | Panel::Mixer => &[HeaderButton::Add, HeaderButton::More],
            Panel::Chat | Panel::Controls | Panel::Transitions => &[HeaderButton::More],
        }
    }

    /// Dónde vuelve al mostrarlo: los anchos abajo, los altos en la columna.
    fn wide(self) -> bool {
        matches!(self, Panel::Mixer | Panel::Controls)
    }
}

/// Qué va en cada zona. Lo que no está en ninguna, oculto.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Arrangement {
    /// La columna a la izquierda de la vista previa (si no, a la derecha).
    pub column_left: bool,
    pub column: Vec<Panel>,
    pub bottom: Vec<Panel>,
    /// Dónde acaba cada panel de la columna menos el último, en fracción del alto. Vacío o
    /// de otra longitud: reparto por defecto.
    pub column_cuts: Vec<f32>,
    /// Lo mismo en la franja de abajo (fracción del ancho). Vacío: si son dos, el corte
    /// sigue al borde de la columna (como siempre ha sido); si no, a partes iguales.
    pub bottom_cuts: Vec<f32>,
    /// Paneles que este interfaz.json ya conoce (vacío: los de la primera versión). Uno
    /// nuevo se pone una vez; si luego se oculta, se queda oculto.
    #[serde(default)]
    pub seen: Vec<Panel>,
}

impl Default for Arrangement {
    fn default() -> Self {
        Self {
            column_left: false,
            column: vec![Panel::Scenes, Panel::Sources, Panel::Transitions, Panel::Chat],
            bottom: vec![Panel::Mixer, Panel::Controls],
            column_cuts: DEFAULT_CUTS_4.to_vec(),
            bottom_cuts: Vec::new(),
            seen: ALL.to_vec(),
        }
    }
}

const DEFAULT_CUTS_4: [f32; 3] = [0.25, 0.52, 0.70];

/// Dónde se suelta un panel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Drop {
    /// En la columna, en esa posición, y la columna a ese lado.
    Column {
        index: usize,
        left: bool,
    },
    Bottom {
        index: usize,
    },
}

impl Arrangement {
    /// Quita repetidos y paneles desconocidos (un interfaz.json editado a mano).
    pub fn normalize(&mut self) {
        let mut seen = Vec::new();
        for list in [&mut self.column, &mut self.bottom] {
            list.retain(|p| {
                let new = !seen.contains(p);
                seen.push(*p);
                new
            });
        }
        if !cuts_ok(&self.column_cuts, self.column.len()) {
            self.column_cuts.clear();
        }
        if !cuts_ok(&self.bottom_cuts, self.bottom.len()) {
            self.bottom_cuts.clear();
        }
        if self.seen.is_empty() {
            self.seen = FIRST.to_vec();
        }
        for p in ALL {
            if !self.seen.contains(&p) {
                self.seen.push(p);
                self.add_new(p);
            }
        }
    }

    /// Un panel que llega en una versión nueva: las transiciones, debajo de las fuentes (como
    /// en OBS, junto a las escenas), quitándole sitio al panel de debajo y no a los demás.
    fn add_new(&mut self, p: Panel) {
        if self.is_shown(p) {
            return;
        }
        let after = self.column.iter().position(|x| *x == Panel::Sources).map(|i| i + 1);
        let Some(pos) = after.filter(|_| p == Panel::Transitions) else {
            self.show(p);
            return;
        };
        if cuts_ok(&self.column_cuts, self.column.len()) {
            // `cuts[i]` es donde acaba el panel `i`.
            let cut = |i: usize| if i == 0 { 0.0 } else { self.column_cuts[i - 1] };
            if pos < self.column.len() {
                // Hay un panel debajo: le quita la parte de arriba.
                let (start, end) = (cut(pos), self.column_cuts.get(pos).copied().unwrap_or(1.0));
                self.column_cuts.insert(pos, (start + NEW_PANEL_H).min((start + end) / 2.0));
            } else {
                // Las fuentes son las últimas: les quita la parte de abajo.
                let start = cut(pos - 1);
                self.column_cuts.push((1.0 - NEW_PANEL_H).max((start + 1.0) / 2.0));
            }
        } else {
            self.column_cuts.clear();
        }
        self.column.insert(pos, p);
    }

    pub fn hidden(&self) -> Vec<Panel> {
        ALL.into_iter().filter(|p| !self.is_shown(*p)).collect()
    }

    pub fn is_shown(&self, p: Panel) -> bool {
        self.column.contains(&p) || self.bottom.contains(&p)
    }

    pub fn hide(&mut self, p: Panel) {
        if let Some(i) = self.column.iter().position(|x| *x == p) {
            self.column.remove(i);
            self.column_cuts.clear();
        }
        if let Some(i) = self.bottom.iter().position(|x| *x == p) {
            self.bottom.remove(i);
            self.bottom_cuts.clear();
        }
    }

    pub fn show(&mut self, p: Panel) {
        if self.is_shown(p) {
            return;
        }
        if p.wide() {
            self.bottom.push(p);
            self.bottom_cuts.clear();
        } else {
            self.column.push(p);
            self.column_cuts.clear();
        }
    }

    /// Mueve `p` a donde se ha soltado.
    pub fn apply(&mut self, p: Panel, drop: Drop) {
        let (from_col, from_idx) = match (self.column.iter().position(|x| *x == p), self.bottom.iter().position(|x| *x == p)) {
            (Some(i), _) => (Some(true), i),
            (None, Some(i)) => (Some(false), i),
            _ => (None, 0),
        };
        let (to_col, mut index) = match drop {
            Drop::Column { index, .. } => (true, index),
            Drop::Bottom { index } => (false, index),
        };
        // Soltarlo en su sitio no cambia nada (ni los tamaños).
        if from_col == Some(to_col) && (index == from_idx || index == from_idx + 1) {
            if let Drop::Column { left, .. } = drop {
                self.column_left = left;
            }
            return;
        }
        if from_col == Some(to_col) && index > from_idx {
            index -= 1;
        }
        self.hide(p);
        if let Drop::Column { left, .. } = drop {
            self.column_left = left;
        }
        let list = if to_col { &mut self.column } else { &mut self.bottom };
        list.insert(index.min(list.len()), p);
        if to_col {
            self.column_cuts.clear();
        } else {
            self.bottom_cuts.clear();
        }
    }
}

fn cuts_ok(cuts: &[f32], n: usize) -> bool {
    cuts.len() + 1 == n && cuts.iter().all(|c| c.is_finite() && *c > 0.0 && *c < 1.0) && cuts.windows(2).all(|w| w[0] < w[1])
}

/// Hueco entre paneles que se puede arrastrar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Split {
    /// Entre la vista previa y la columna.
    Side,
    /// Encima de la franja de abajo.
    Bottom,
    /// Entre el panel `i` y el `i + 1` de la columna.
    Column(usize),
    /// Entre el panel `i` y el `i + 1` de la franja de abajo.
    Row(usize),
}

impl Split {
    pub fn vertical(self) -> bool {
        matches!(self, Split::Side | Split::Row(_))
    }
}

/// Medidas en px físicos.
pub struct Metrics {
    /// Lo que ocupa arriba la barra de menús.
    pub top: i32,
    pub gap: i32,
    pub status_h: i32,
    /// Ancho de la columna y alto de la franja de abajo pedidos.
    pub side: i32,
    pub bottom: i32,
    pub min_side: i32,
    pub min_view_w: i32,
    pub min_bottom: i32,
    pub min_view_h: i32,
    pub min_panel_h: i32,
    pub min_panel_w: i32,
}

pub struct Geo {
    /// Sitio de la vista previa (antes de ajustarla a la proporción del lienzo).
    pub view: RECT,
    /// La columna entera, si hay.
    pub column: Option<RECT>,
    /// La franja de abajo entera, si hay.
    pub strip: Option<RECT>,
    pub panels: Vec<(Panel, RECT)>,
    pub splits: Vec<(Split, RECT)>,
    pub status: RECT,
}

impl Geo {
    pub fn rect(&self, p: Panel) -> Option<RECT> {
        self.panels.iter().find(|(x, _)| *x == p).map(|(_, r)| *r)
    }
}

fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT { left, top, right, bottom }
}

fn contains(r: &RECT, x: i32, y: i32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

/// Reparte `[start, end]` en `n` trozos con `cuts` (fracciones), dejando `gap` entre ellos y
/// al menos `min` para cada uno. Devuelve (inicio, fin) de cada trozo.
fn spans(start: i32, end: i32, n: usize, cuts: &[f32], gap: i32, min: i32) -> Vec<(i32, i32)> {
    let len = (end - start).max(1) as f32;
    let mut out = Vec::with_capacity(n);
    let mut top = start;
    for i in 0..n {
        if i + 1 == n {
            out.push((top, end.max(top + 1)));
            break;
        }
        let want = start + (len * cuts.get(i).copied().unwrap_or((i + 1) as f32 / n as f32)) as i32;
        let lb = top + min + gap / 2;
        let ub = end - (n - 1 - i) as i32 * (min + gap) + gap / 2;
        let cut = want.clamp(lb, ub.max(lb));
        out.push((top, cut - gap / 2));
        top = cut + gap / 2;
    }
    out
}

pub fn geometry(w: i32, h: i32, arr: &Arrangement, m: &Metrics) -> Geo {
    let g = m.gap;
    let edge = h - m.status_h;
    let has_col = !arr.column.is_empty();
    let has_strip = !arr.bottom.is_empty();
    let side = if has_col { m.side.clamp(m.min_side, (w - m.min_view_w).max(m.min_side)) } else { 0 };
    let bottom = if has_strip { m.bottom.clamp(m.min_bottom, (edge - m.top - m.min_view_h).max(m.min_bottom)) } else { 0 };
    let hy = edge - bottom; // donde empieza la franja de abajo
    let upper = if has_strip { hy - g / 2 } else { edge };
    let t = m.top + g;
    let (view, column) = match (has_col, arr.column_left) {
        (false, _) => (rect(g, t, w - g, upper), None),
        (true, false) => (rect(g, t, w - side - g / 2, upper), Some(rect(w - side + g / 2, t, w - g, upper))),
        (true, true) => (rect(side + g / 2, t, w - g, upper), Some(rect(g, t, side - g / 2, upper))),
    };
    let mut panels = Vec::new();
    let mut splits = Vec::new();
    if let Some(col) = column {
        let cuts = if cuts_ok(&arr.column_cuts, arr.column.len()) { arr.column_cuts.clone() } else { default_column_cuts(arr.column.len()) };
        let s = spans(col.top, col.bottom, arr.column.len(), &cuts, g, m.min_panel_h);
        for (i, (p, (a, b))) in arr.column.iter().zip(&s).enumerate() {
            panels.push((*p, rect(col.left, *a, col.right, *b)));
            if i + 1 < s.len() {
                splits.push((Split::Column(i), rect(col.left, b - 2, col.right, b + g + 2)));
            }
        }
        let x = if arr.column_left { col.right } else { col.left - g };
        splits.push((Split::Side, rect(x - 2, t, x + g + 2, upper)));
    }
    let strip = has_strip.then(|| rect(g, hy + g / 2, w - g, edge));
    if let Some(st) = strip {
        let n = arr.bottom.len();
        let cuts = if cuts_ok(&arr.bottom_cuts, n) {
            arr.bottom_cuts.clone()
        } else if n == 2 && has_col {
            // Como siempre: el corte sigue al borde de la columna.
            let x = if arr.column_left { side } else { w - side };
            vec![((x - st.left) as f32 / (st.right - st.left).max(1) as f32).clamp(0.05, 0.95)]
        } else {
            Vec::new()
        };
        let s = spans(st.left, st.right, n, &cuts, g, m.min_panel_w);
        for (i, (p, (a, b))) in arr.bottom.iter().zip(&s).enumerate() {
            panels.push((*p, rect(*a, st.top, *b, st.bottom)));
            if i + 1 < s.len() {
                splits.push((Split::Row(i), rect(b - 2, st.top, b + g + 2, st.bottom)));
            }
        }
        splits.push((Split::Bottom, rect(g, hy - g / 2 - 2, w - g, hy + g / 2 + 2)));
    }
    Geo { view, column, strip, panels, splits, status: rect(0, edge + g / 2, w, h) }
}

fn default_column_cuts(n: usize) -> Vec<f32> {
    match n {
        3 => vec![0.27, 0.58],
        4 => DEFAULT_CUTS_4.to_vec(),
        _ => (1..n).map(|i| i as f32 / n as f32).collect(),
    }
}

/// Dónde acaba cada panel de una zona (sin el último), en fracción, según lo que se ve.
pub fn cuts_of(geo: &Geo, list: &[Panel], zone: RECT, horizontal: bool, gap: i32) -> Vec<f32> {
    let (start, len) = if horizontal { (zone.left, zone.right - zone.left) } else { (zone.top, zone.bottom - zone.top) };
    list.iter()
        .take(list.len().saturating_sub(1))
        .filter_map(|p| geo.rect(*p))
        .map(|r| ((if horizontal { r.right } else { r.bottom }) + gap / 2 - start) as f32 / len.max(1) as f32)
        .collect()
}

/// Qué pasaría al soltar en (x, y), y una raya para marcarlo.
pub fn drop_at(geo: &Geo, arr: &Arrangement, x: i32, y: i32, bar: i32) -> Option<(Drop, RECT)> {
    for (i, p) in arr.column.iter().enumerate() {
        let Some(r) = geo.rect(*p) else { continue };
        if contains(&r, x, y) {
            let after = y > (r.top + r.bottom) / 2;
            let line = if after { r.bottom } else { r.top };
            return Some((Drop::Column { index: i + usize::from(after), left: arr.column_left }, rect(r.left, line - bar, r.right, line + bar)));
        }
    }
    for (i, p) in arr.bottom.iter().enumerate() {
        let Some(r) = geo.rect(*p) else { continue };
        if contains(&r, x, y) {
            let after = x > (r.left + r.right) / 2;
            let line = if after { r.right } else { r.left };
            return Some((Drop::Bottom { index: i + usize::from(after) }, rect(line - bar, r.top, line + bar, r.bottom)));
        }
    }
    // Sobre la vista previa: los bordes son la columna (a ese lado) y la franja de abajo.
    let v = geo.view;
    if !contains(&v, x, y) {
        return None;
    }
    let (vw, vh) = (v.right - v.left, v.bottom - v.top);
    if y > v.bottom - vh * 3 / 10 {
        let index = if x < v.left + vw / 2 { 0 } else { arr.bottom.len() };
        return Some((Drop::Bottom { index }, rect(v.left, v.bottom - bar * 2, v.right, v.bottom)));
    }
    if x < v.left + vw * 3 / 10 {
        let index = if arr.column_left { arr.column.len() } else { 0 };
        return Some((Drop::Column { index, left: true }, rect(v.left, v.top, v.left + bar * 2, v.bottom)));
    }
    if x > v.right - vw * 3 / 10 {
        let index = if arr.column_left { 0 } else { arr.column.len() };
        return Some((Drop::Column { index, left: false }, rect(v.right - bar * 2, v.top, v.right, v.bottom)));
    }
    None
}

/// Reparto de las tiras del mezclador vertical: cuántas por fila, cuántas filas y su tamaño.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Strips {
    pub cols: i32,
    pub rows: i32,
    pub w: i32,
    pub h: i32,
}

/// Mete `n` tiras en `w`×`h`. `min`: lo menos que ocupa una; `max_w`: lo más ancha que se pone.
/// Las que no quepan quedan fuera (`cols * rows < n`), pero siempre cabe una fila.
pub fn strips(n: i32, w: i32, h: i32, min: (i32, i32), max_w: i32, gap: i32) -> Strips {
    let n = n.max(1);
    let max_cols = ((w + gap) / (min.0 + gap)).max(1);
    let max_rows = ((h + gap) / (min.1 + gap)).max(1);
    let rows = ((n + max_cols - 1) / max_cols).min(max_rows);
    let cols = ((n + rows - 1) / rows).min(max_cols);
    Strips { cols, rows, w: ((w - (cols - 1) * gap) / cols).min(max_w).max(1), h: ((h - (rows - 1) * gap) / rows).max(1) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vertical_mixer_strips() {
        let at = |n, w, h| strips(n, w, h, (66, 120), 150, 8);
        // En la columna: cuatro en una fila; con más, dos filas si hay alto.
        assert_eq!(at(4, 320, 300), Strips { cols: 4, rows: 1, w: 74, h: 300 });
        assert_eq!(at(6, 320, 300), Strips { cols: 3, rows: 2, w: 101, h: 146 });
        // Sin alto para dos filas, sobran.
        assert_eq!(at(6, 320, 160), Strips { cols: 4, rows: 1, w: 74, h: 160 });
        // Ancho de sobra: no se estiran sin fin. Y nunca se queda sin ninguna.
        assert_eq!(at(2, 1200, 160).w, 150);
        assert_eq!(at(3, 40, 20), Strips { cols: 1, rows: 1, w: 40, h: 20 });
    }

    fn metrics() -> Metrics {
        Metrics { top: 0, gap: 8, status_h: 30, side: 340, bottom: 210, min_side: 250, min_view_w: 420, min_bottom: 140, min_view_h: 260, min_panel_h: 90, min_panel_w: 160 }
    }

    fn no_overlap(geo: &Geo) {
        for (i, (_, a)) in geo.panels.iter().enumerate() {
            assert!(a.right > a.left && a.bottom > a.top, "{a:?}");
            for (_, b) in &geo.panels[i + 1..] {
                let apart = a.right <= b.left || b.right <= a.left || a.bottom <= b.top || b.bottom <= a.top;
                assert!(apart, "{a:?} pisa {b:?}");
            }
            let v = geo.view;
            let apart = a.right <= v.left || v.right <= a.left || a.bottom <= v.top || v.bottom <= a.top;
            assert!(apart, "{a:?} pisa la vista previa {v:?}");
        }
    }

    #[test]
    fn por_defecto_es_el_reparto_de_siempre() {
        let geo = geometry(1400, 900, &Arrangement::default(), &metrics());
        no_overlap(&geo);
        let col = geo.column.unwrap();
        assert_eq!(col.right, 1392);
        assert_eq!(geo.rect(Panel::Scenes).unwrap().top, 8);
        // El mezclador queda bajo la vista previa y los botones bajo la columna.
        assert_eq!(geo.rect(Panel::Controls).unwrap().right, 1392);
        assert!((geo.rect(Panel::Mixer).unwrap().right - geo.view.right).abs() <= 2);
        assert_eq!(geo.splits.len(), 6);
    }

    #[test]
    fn la_barra_de_menus_empuja_todo_hacia_abajo() {
        let arr = Arrangement::default();
        let plain = geometry(1400, 900, &arr, &metrics());
        let geo = geometry(1400, 900, &arr, &Metrics { top: 28, ..metrics() });
        no_overlap(&geo);
        assert_eq!(geo.view.top, plain.view.top + 28);
        assert_eq!(geo.column.unwrap().top, plain.column.unwrap().top + 28);
        // Nada se mete en la barra, y la franja de abajo y la barra de estado siguen igual.
        assert!(geo.panels.iter().all(|(_, r)| r.top >= 28) && geo.splits.iter().all(|(_, r)| r.top >= 28));
        assert_eq!(geo.strip, plain.strip);
        assert_eq!(geo.status, plain.status);
    }

    #[test]
    fn columna_a_la_izquierda_y_sin_franja() {
        let arr = Arrangement { column_left: true, column: vec![Panel::Mixer, Panel::Scenes], bottom: vec![], ..Default::default() };
        let geo = geometry(1400, 900, &arr, &metrics());
        no_overlap(&geo);
        assert_eq!(geo.column.unwrap().left, 8);
        assert!(geo.view.left > geo.column.unwrap().right);
        assert_eq!(geo.view.bottom, 870); // llega a la barra de estado
        assert!(geo.strip.is_none());
    }

    #[test]
    fn sin_columna_la_vista_previa_ocupa_todo_el_ancho() {
        let arr = Arrangement { column: vec![], bottom: vec![Panel::Scenes, Panel::Sources, Panel::Mixer, Panel::Controls], ..Default::default() };
        let geo = geometry(1400, 900, &arr, &metrics());
        no_overlap(&geo);
        assert_eq!((geo.view.left, geo.view.right), (8, 1392));
        assert_eq!(geo.panels.len(), 4);
    }

    #[test]
    fn ventana_pequena_sin_paneles_negativos() {
        let arr = Arrangement { column: vec![Panel::Scenes, Panel::Sources, Panel::Chat, Panel::Mixer, Panel::Controls], bottom: vec![], ..Default::default() };
        for (w, h) in [(300, 200), (800, 400), (1920, 1080)] {
            let geo = geometry(w, h, &arr, &metrics());
            for (_, r) in &geo.panels {
                assert!(r.right > r.left && r.bottom > r.top, "{w}x{h}: {r:?}");
            }
        }
    }

    #[test]
    fn cortes_de_la_columna_respetan_el_minimo() {
        let arr = Arrangement { column_cuts: vec![0.01, 0.02], ..Default::default() };
        let geo = geometry(1400, 900, &arr, &metrics());
        no_overlap(&geo);
        for p in [Panel::Scenes, Panel::Sources, Panel::Chat] {
            let r = geo.rect(p).unwrap();
            assert!(r.bottom - r.top >= 90, "{p:?}: {r:?}");
        }
    }

    #[test]
    fn mover_dentro_de_la_columna() {
        let mut a = Arrangement::default();
        a.apply(Panel::Chat, Drop::Column { index: 0, left: false });
        assert_eq!(a.column, [Panel::Chat, Panel::Scenes, Panel::Sources, Panel::Transitions]);
        a.apply(Panel::Chat, Drop::Column { index: 4, left: false });
        assert_eq!(a.column, [Panel::Scenes, Panel::Sources, Panel::Transitions, Panel::Chat]);
        assert!(a.column_cuts.is_empty());
    }

    #[test]
    fn soltar_en_su_sitio_no_cambia_los_tamanos() {
        let mut a = Arrangement::default();
        a.apply(Panel::Sources, Drop::Column { index: 2, left: false });
        assert_eq!(a, Arrangement::default());
    }

    #[test]
    fn de_la_columna_a_la_franja_y_al_otro_lado() {
        let mut a = Arrangement::default();
        a.apply(Panel::Chat, Drop::Bottom { index: 1 });
        assert_eq!(a.column, [Panel::Scenes, Panel::Sources, Panel::Transitions]);
        assert_eq!(a.bottom, [Panel::Mixer, Panel::Chat, Panel::Controls]);
        a.apply(Panel::Controls, Drop::Column { index: 0, left: true });
        assert!(a.column_left);
        assert_eq!(a.column, [Panel::Controls, Panel::Scenes, Panel::Sources, Panel::Transitions]);
        assert_eq!(a.bottom, [Panel::Mixer, Panel::Chat]);
    }

    #[test]
    fn ocultar_y_mostrar() {
        let mut a = Arrangement::default();
        a.hide(Panel::Chat);
        a.hide(Panel::Mixer);
        assert_eq!(a.hidden(), [Panel::Chat, Panel::Mixer]);
        a.show(Panel::Mixer);
        a.show(Panel::Chat);
        assert_eq!(a.bottom, [Panel::Controls, Panel::Mixer]);
        assert_eq!(a.column, [Panel::Scenes, Panel::Sources, Panel::Transitions, Panel::Chat]);
        assert!(a.hidden().is_empty());
    }

    #[test]
    fn normalizar_quita_repetidos_y_cortes_malos() {
        let mut a = Arrangement { column: vec![Panel::Chat, Panel::Chat], bottom: vec![Panel::Chat, Panel::Mixer], column_cuts: vec![0.5, 0.2], ..Default::default() };
        a.normalize();
        assert_eq!(a.column, [Panel::Chat]);
        assert_eq!(a.bottom, [Panel::Mixer]);
        assert!(a.column_cuts.is_empty());
    }

    #[test]
    fn donde_cae_al_soltar() {
        let a = Arrangement::default();
        let geo = geometry(1400, 900, &a, &metrics());
        let s = geo.rect(Panel::Sources).unwrap();
        // Mitad de arriba de Fuentes: antes de Fuentes.
        assert_eq!(drop_at(&geo, &a, s.left + 10, s.top + 5, 2).unwrap().0, Drop::Column { index: 1, left: false });
        assert_eq!(drop_at(&geo, &a, s.left + 10, s.bottom - 5, 2).unwrap().0, Drop::Column { index: 2, left: false });
        // Borde izquierdo de la vista previa: la columna pasa a la izquierda.
        let v = geo.view;
        assert_eq!(drop_at(&geo, &a, v.left + 5, v.top + 50, 2).unwrap().0, Drop::Column { index: 0, left: true });
        // Parte de abajo de la vista previa: a la franja.
        assert_eq!(drop_at(&geo, &a, v.right - 300, v.bottom - 5, 2).unwrap().0, Drop::Bottom { index: 2 });
        // Centro de la vista previa: nada.
        assert!(drop_at(&geo, &a, (v.left + v.right) / 2, v.top + 50, 2).is_none());
    }

    #[test]
    fn cortes_de_lo_que_se_ve() {
        let a = Arrangement::default();
        let geo = geometry(1400, 900, &a, &metrics());
        let cuts = cuts_of(&geo, &a.column, geo.column.unwrap(), false, 8);
        assert_eq!(cuts.len(), 3);
        assert!(cuts.iter().zip(DEFAULT_CUTS_4).all(|(c, d)| (c - d).abs() < 0.01), "{cuts:?}");
    }

    #[test]
    fn transiciones_con_las_fuentes_al_final_de_la_columna() {
        for json in [
            r#"{"column":["Chat","Scenes","Sources"],"bottom":["Mixer","Controls"],"column_cuts":[0.3,0.6]}"#,
            r#"{"column":["Chat","Scenes","Sources"],"bottom":["Mixer","Controls"]}"#,
            r#"{"column":["Sources"],"bottom":["Mixer","Controls"]}"#,
            r#"{"column":["Scenes","Chat"],"bottom":["Sources","Mixer","Controls"]}"#,
            r#"{"column":[],"bottom":["Sources","Mixer","Controls"]}"#,
        ] {
            let mut a: Arrangement = serde_json::from_str(json).unwrap();
            a.normalize();
            assert!(a.is_shown(Panel::Transitions), "{json}");
            assert!(a.column_cuts.is_empty() || cuts_ok(&a.column_cuts, a.column.len()), "{json}: {:?}", a.column_cuts);
            no_overlap(&geometry(1400, 900, &a, &metrics()));
        }
        let mut a: Arrangement = serde_json::from_str(r#"{"column":["Chat","Scenes","Sources"],"column_cuts":[0.3,0.6]}"#).unwrap();
        a.normalize();
        assert_eq!(a.column, [Panel::Chat, Panel::Scenes, Panel::Sources, Panel::Transitions]);
        assert_eq!(a.column_cuts[..2], [0.3, 0.6]);
        assert!((a.column_cuts[2] - (1.0 - NEW_PANEL_H)).abs() < 1e-6);
    }

    #[test]
    fn transiciones_llegan_bajo_las_fuentes_sin_tocar_el_resto() {
        // Un interfaz.json de antes: sin «seen» y con la columna a medida.
        let mut a: Arrangement =
            serde_json::from_str(r#"{"column_left":false,"column":["Scenes","Sources","Chat"],"bottom":["Mixer","Controls"],"column_cuts":[0.3,0.6]}"#).unwrap();
        a.normalize();
        assert_eq!(a.column, vec![Panel::Scenes, Panel::Sources, Panel::Transitions, Panel::Chat]);
        assert_eq!(a.column_cuts.len(), 3);
        assert_eq!(a.column_cuts[..2], [0.3, 0.6]);
        assert!((a.column_cuts[2] - (0.6 + NEW_PANEL_H)).abs() < 1e-6);
        // Si luego lo oculta, no vuelve.
        a.hide(Panel::Transitions);
        let mut b: Arrangement = serde_json::from_str(&serde_json::to_string(&a).unwrap()).unwrap();
        b.normalize();
        assert!(!b.is_shown(Panel::Transitions));
        // Un panel oculto de antes (el chat) sigue oculto.
        let mut c: Arrangement = serde_json::from_str(r#"{"column":["Scenes","Sources"],"bottom":["Mixer","Controls"]}"#).unwrap();
        c.normalize();
        assert!(!c.is_shown(Panel::Chat));
        assert_eq!(c.column, vec![Panel::Scenes, Panel::Sources, Panel::Transitions]);
        let mut d = Arrangement::default();
        d.normalize();
        assert_eq!(d, Arrangement::default());
    }
}
