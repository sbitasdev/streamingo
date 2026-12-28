//! Reparto de la ventana principal: qué panel va en qué sitio y cuánto ocupa.
//!
//! Hay tres zonas: una **columna** a cada lado de la vista previa y una **franja de abajo** a
//! todo lo ancho. Cada zona son filas, y cada fila tiene uno o varios paneles, uno al lado de
//! otro: uno solo ocupa todo el ancho. Un panel que no está en ninguna está oculto. Se cambia
//! arrastrando el título de un panel; aquí solo está la cuenta (sin Win32), para poder probarla.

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

/// Alto de un panel nuevo al meterlo en una columna, en fracción.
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

    /// Dónde vuelve al mostrarlo: los anchos abajo, los altos en una columna.
    fn wide(self) -> bool {
        matches!(self, Panel::Mixer | Panel::Controls)
    }
}

/// Una de las tres zonas donde caben paneles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Area {
    Left,
    Right,
    Bottom,
}

pub const AREAS: [Area; 3] = [Area::Left, Area::Right, Area::Bottom];

/// Una fila: uno o varios paneles, uno al lado de otro. Si hay uno solo, ocupa todo el ancho.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Row {
    pub panels: Vec<Panel>,
    /// Dónde acaba cada panel menos el último, en fracción del ancho. Vacío o de otra
    /// longitud: a partes iguales (en la franja de abajo, ver `geometry`).
    pub cuts: Vec<f32>,
}

impl Row {
    fn of(panels: &[Panel]) -> Self {
        Self { panels: panels.to_vec(), cuts: Vec::new() }
    }
}

/// Una zona: filas de arriba abajo.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Zone {
    pub rows: Vec<Row>,
    /// Dónde acaba cada fila menos la última, en fracción del alto. Vacío o de otra longitud:
    /// reparto por defecto.
    pub cuts: Vec<f32>,
}

impl Zone {
    fn new(rows: &[&[Panel]], cuts: &[f32]) -> Self {
        Self { rows: rows.iter().map(|r| Row::of(r)).collect(), cuts: cuts.to_vec() }
    }

    /// Quita las filas que se han quedado sin paneles.
    fn prune(&mut self) {
        if self.rows.iter().any(|r| r.panels.is_empty()) {
            self.rows.retain(|r| !r.panels.is_empty());
            self.cuts.clear();
        }
    }
}

/// Qué va en cada zona. Lo que no está en ninguna, oculto.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "Stored")]
pub struct Arrangement {
    pub left: Zone,
    pub right: Zone,
    pub strip: Zone,
    /// Paneles que este interfaz.json ya conoce (vacío: los de la primera versión). Uno
    /// nuevo se pone una vez; si luego se oculta, se queda oculto.
    pub seen: Vec<Panel>,
}

impl Default for Arrangement {
    fn default() -> Self {
        Self {
            left: Zone::default(),
            right: Zone::new(&[&[Panel::Scenes], &[Panel::Sources], &[Panel::Transitions], &[Panel::Chat]], &DEFAULT_CUTS_4),
            strip: Zone::new(&[&[Panel::Mixer, Panel::Controls]], &[]),
            seen: ALL.to_vec(),
        }
    }
}

const DEFAULT_CUTS_4: [f32; 3] = [0.25, 0.52, 0.70];

/// Lo que puede haber en interfaz.json: las filas de ahora o el reparto de hasta la 1.9.1.
#[derive(Deserialize)]
#[serde(untagged)]
enum Stored {
    Rows {
        left: Zone,
        right: Zone,
        strip: Zone,
        #[serde(default)]
        seen: Vec<Panel>,
    },
    Old(OldArrangement),
}

/// Hasta la 1.9.1: una sola columna, a un lado o al otro, con los paneles de uno en uno, y
/// la franja de abajo.
#[derive(Deserialize)]
#[serde(default)]
struct OldArrangement {
    column_left: bool,
    column: Vec<Panel>,
    bottom: Vec<Panel>,
    column_cuts: Vec<f32>,
    bottom_cuts: Vec<f32>,
    #[serde(default)]
    seen: Vec<Panel>,
}

impl Default for OldArrangement {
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

impl From<Stored> for Arrangement {
    fn from(s: Stored) -> Self {
        match s {
            Stored::Rows { left, right, strip, seen } => Self { left, right, strip, seen },
            Stored::Old(o) => {
                let column = Zone { rows: o.column.iter().map(|p| Row::of(&[*p])).collect(), cuts: o.column_cuts };
                let strip = Zone { rows: vec![Row { panels: o.bottom, cuts: o.bottom_cuts }], cuts: Vec::new() };
                let (left, right) = if o.column_left { (column, Zone::default()) } else { (Zone::default(), column) };
                Self { left, right, strip, seen: o.seen }
            }
        }
    }
}

/// Dónde se suelta un panel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Drop {
    /// En una fila nueva para él solo, delante de la fila `row`.
    Row { area: Area, row: usize },
    /// En la fila `row`, al lado de los que ya hay, en la posición `index`.
    Beside { area: Area, row: usize, index: usize },
}

impl Arrangement {
    /// Fuentes y Escenas juntas, el mezclador a todo lo ancho, Chat y Transiciones juntos y
    /// los botones de emisión debajo, todo en la columna derecha.
    pub fn two_columns() -> Self {
        use Panel::*;
        Self {
            left: Zone::default(),
            right: Zone::new(&[&[Sources, Scenes], &[Mixer], &[Chat, Transitions], &[Controls]], &[0.28, 0.53, 0.80]),
            strip: Zone::default(),
            seen: ALL.to_vec(),
        }
    }

    /// De antes de poder mover paneles: la columna de entonces, con sus dos cortes. Al
    /// normalizar llegan los paneles nuevos.
    pub fn first(scenes: f32, sources: f32) -> Self {
        Self { right: Zone::new(&[&[Panel::Scenes], &[Panel::Sources], &[Panel::Chat]], &[scenes, sources]), seen: Vec::new(), ..Default::default() }
    }

    pub fn zone(&self, area: Area) -> &Zone {
        match area {
            Area::Left => &self.left,
            Area::Right => &self.right,
            Area::Bottom => &self.strip,
        }
    }

    pub fn zone_mut(&mut self, area: Area) -> &mut Zone {
        match area {
            Area::Left => &mut self.left,
            Area::Right => &mut self.right,
            Area::Bottom => &mut self.strip,
        }
    }

    /// Quita repetidos, filas vacías y cortes sin sentido (un interfaz.json editado a mano).
    pub fn normalize(&mut self) {
        let mut found = Vec::new();
        for area in AREAS {
            let zone = self.zone_mut(area);
            for row in &mut zone.rows {
                row.panels.retain(|p| {
                    let new = !found.contains(p);
                    found.push(*p);
                    new
                });
                if !cuts_ok(&row.cuts, row.panels.len()) {
                    row.cuts.clear();
                }
            }
            zone.prune();
            if !cuts_ok(&zone.cuts, zone.rows.len()) {
                zone.cuts.clear();
            }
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
        let sources = self.find(Panel::Sources).filter(|(area, ..)| p == Panel::Transitions && *area != Area::Bottom);
        let Some((area, row, _)) = sources else {
            self.show(p);
            return;
        };
        let (zone, pos) = (self.zone_mut(area), row + 1);
        if cuts_ok(&zone.cuts, zone.rows.len()) {
            // `cuts[i]` es donde acaba la fila `i`.
            let cut = |i: usize| if i == 0 { 0.0 } else { zone.cuts[i - 1] };
            if pos < zone.rows.len() {
                // Hay una fila debajo: le quita la parte de arriba.
                let (start, end) = (cut(pos), zone.cuts.get(pos).copied().unwrap_or(1.0));
                zone.cuts.insert(pos, (start + NEW_PANEL_H).min((start + end) / 2.0));
            } else {
                // Las fuentes son las últimas: les quita la parte de abajo.
                let start = cut(pos - 1);
                zone.cuts.push((1.0 - NEW_PANEL_H).max((start + 1.0) / 2.0));
            }
        } else {
            zone.cuts.clear();
        }
        zone.rows.insert(pos, Row::of(&[p]));
    }

    /// Zona, fila y posición de un panel, si se ve.
    fn find(&self, p: Panel) -> Option<(Area, usize, usize)> {
        AREAS.into_iter().find_map(|a| self.zone(a).rows.iter().enumerate().find_map(|(r, row)| Some((a, r, row.panels.iter().position(|x| *x == p)?))))
    }

    pub fn hidden(&self) -> Vec<Panel> {
        ALL.into_iter().filter(|p| !self.is_shown(*p)).collect()
    }

    pub fn is_shown(&self, p: Panel) -> bool {
        self.find(p).is_some()
    }

    pub fn hide(&mut self, p: Panel) {
        if let Some((area, r, i)) = self.find(p) {
            let zone = self.zone_mut(area);
            zone.rows[r].panels.remove(i);
            zone.rows[r].cuts.clear();
            zone.prune();
        }
    }

    pub fn show(&mut self, p: Panel) {
        if self.is_shown(p) {
            return;
        }
        let drop = if p.wide() {
            // En la última fila de la franja, al final; si no hay franja, `apply` la crea.
            Drop::Beside { area: Area::Bottom, row: self.strip.rows.len().saturating_sub(1), index: usize::MAX }
        } else {
            let area = if self.right.rows.is_empty() && !self.left.rows.is_empty() { Area::Left } else { Area::Right };
            Drop::Row { area, row: usize::MAX }
        };
        self.apply(p, drop);
    }

    /// Mueve `p` a donde se ha soltado. Soltarlo en su sitio no cambia nada (ni los tamaños).
    pub fn apply(&mut self, p: Panel, drop: Drop) {
        let from = self.find(p);
        if let Some((a, r, i)) = from {
            let same = match drop {
                Drop::Row { area, row } => area == a && self.zone(a).rows[r].panels.len() == 1 && (row == r || row == r + 1),
                Drop::Beside { area, row, index } => (area, row) == (a, r) && (index == i || index == i + 1),
            };
            if same {
                return;
            }
            // La fila de la que sale se queda, aunque esté vacía, para que `drop` siga valiendo.
            let old = &mut self.zone_mut(a).rows[r];
            old.panels.remove(i);
            old.cuts.clear();
        }
        match drop {
            Drop::Row { area, row } => {
                let zone = self.zone_mut(area);
                zone.rows.insert(row.min(zone.rows.len()), Row::of(&[p]));
                zone.cuts.clear();
            }
            Drop::Beside { area, row, mut index } => {
                if from.is_some_and(|(a, r, i)| (a, r) == (area, row) && i < index) {
                    index -= 1;
                }
                let zone = self.zone_mut(area);
                match zone.rows.get_mut(row) {
                    Some(to) => {
                        to.panels.insert(index.min(to.panels.len()), p);
                        to.cuts.clear();
                    }
                    None => {
                        zone.rows.push(Row::of(&[p]));
                        zone.cuts.clear();
                    }
                }
            }
        }
        for a in AREAS {
            self.zone_mut(a).prune();
        }
    }
}

fn cuts_ok(cuts: &[f32], n: usize) -> bool {
    cuts.len() + 1 == n && cuts.iter().all(|c| c.is_finite() && *c > 0.0 && *c < 1.0) && cuts.windows(2).all(|w| w[0] < w[1])
}

/// Hueco que se puede arrastrar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Split {
    /// Entre la vista previa y una zona.
    Edge(Area),
    /// Entre la fila `i` y la `i + 1` de una zona.
    Rows(Area, usize),
    /// En una fila de una zona, entre el panel `i` y el `i + 1`.
    Panels(Area, usize, usize),
}

impl Split {
    /// La raya es vertical (se arrastra a los lados).
    pub fn vertical(self) -> bool {
        matches!(self, Split::Edge(Area::Left | Area::Right) | Split::Panels(..))
    }
}

/// Medidas en px físicos.
pub struct Metrics {
    /// Lo que ocupa arriba la barra de menús.
    pub top: i32,
    pub gap: i32,
    pub status_h: i32,
    /// Ancho de cada columna y alto de la franja de abajo pedidos, en el orden de `AREAS`.
    pub sizes: [i32; 3],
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
    /// Cada zona entera, si tiene paneles, y lo que ocupa de verdad (0 si no tiene), en el
    /// orden de `AREAS`.
    pub zones: [Option<RECT>; 3],
    pub sizes: [i32; 3],
    pub panels: Vec<(Panel, RECT)>,
    pub splits: Vec<(Split, RECT)>,
    pub status: RECT,
}

impl Geo {
    pub fn rect(&self, p: Panel) -> Option<RECT> {
        self.panels.iter().find(|(x, _)| *x == p).map(|(_, r)| *r)
    }

    pub fn zone(&self, area: Area) -> Option<RECT> {
        self.zones[area as usize]
    }

    /// Dónde acaba cada fila de una zona (sin la última), en fracción, según lo que se ve.
    pub fn row_cuts(&self, zone: &Zone, r: RECT, gap: i32) -> Vec<f32> {
        let ends = zone.rows.iter().filter_map(|row| Some(self.rect(*row.panels.first()?)?.bottom));
        fractions(ends.take(zone.rows.len().saturating_sub(1)), r.top, r.bottom, gap)
    }

    /// Dónde acaba cada panel de una fila (sin el último), en fracción, según lo que se ve.
    pub fn panel_cuts(&self, row: &Row, r: RECT, gap: i32) -> Vec<f32> {
        let ends = row.panels.iter().filter_map(|p| Some(self.rect(*p)?.right));
        fractions(ends.take(row.panels.len().saturating_sub(1)), r.left, r.right, gap)
    }
}

fn fractions(ends: impl Iterator<Item = i32>, start: i32, end: i32, gap: i32) -> Vec<f32> {
    ends.map(|e| (e + gap / 2 - start) as f32 / (end - start).max(1) as f32).collect()
}

fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT { left, top, right, bottom }
}

fn contains(r: &RECT, x: i32, y: i32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

/// Lo que ocupan dos zonas enfrentadas sin pasar de `room` entre las dos: lo que sobra sale
/// de lo que cada una tiene por encima de su mínimo y, si ni así caben, de los mínimos.
fn fit(want: [i32; 2], min: [i32; 2], room: i32) -> [i32; 2] {
    let room = room.max(1);
    let share = |total: i32, a: i32, b: i32| (total as i64 * a as i64 / (a as i64 + b as i64).max(1)) as i32;
    let size = |i: usize| if min[i] == 0 { 0 } else { want[i].clamp(min[i], room.max(min[i])) };
    let (a, b) = (size(0), size(1));
    let excess = a + b - room;
    if excess <= 0 {
        return [a, b];
    }
    let a = if min[0] + min[1] <= room { a - share(excess, a - min[0], b - min[1]) } else { share(room, min[0], min[1]) };
    [a, room - a]
}

/// Reparte `[start, end]` en `n` trozos con `cuts` (fracciones), dejando `gap` entre ellos y
/// al menos `min` para cada uno (menos, si no caben). Devuelve (inicio, fin) de cada trozo.
fn spans(start: i32, end: i32, n: usize, cuts: &[f32], gap: i32, min: i32) -> Vec<(i32, i32)> {
    let len = (end - start).max(1) as f32;
    let min = min.min((end - start - (n as i32 - 1) * gap) / n.max(1) as i32).max(1);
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
    // Lo menos que puede medir cada zona: una columna, lo que pida su fila con más paneles.
    let min_w = |z: &Zone| {
        let n = z.rows.iter().map(|r| r.panels.len()).max().unwrap_or(0) as i32;
        if n == 0 { 0 } else { m.min_side.max(n * (m.min_panel_w + g) + g / 2) }
    };
    let rows = arr.strip.rows.len() as i32;
    let min_h = if rows == 0 { 0 } else { rows * (m.min_bottom + g) - g };
    let [left, right] = fit([m.sizes[0], m.sizes[1]], [min_w(&arr.left), min_w(&arr.right)], (w - m.min_view_w).max(w / 2));
    let upper_h = edge - m.top;
    let [bottom, _] = fit([m.sizes[2], 0], [min_h, 0], (upper_h - m.min_view_h).max(upper_h / 2));

    let hy = edge - bottom; // donde empieza la franja de abajo
    let upper = if bottom > 0 { hy - g / 2 } else { edge };
    let t = m.top + g;
    let view = rect(if left > 0 { left + g / 2 } else { g }, t, if right > 0 { w - right - g / 2 } else { w - g }, upper);
    let zones = [
        (left > 0).then(|| rect(g, t, left - g / 2, upper)),
        (right > 0).then(|| rect(w - right + g / 2, t, w - g, upper)),
        (bottom > 0).then(|| rect(g, hy + g / 2, w - g, edge)),
    ];
    let mut panels = Vec::new();
    let mut splits = Vec::new();
    for (area, z) in AREAS.into_iter().zip(zones) {
        let (Some(z), zone) = (z, arr.zone(area)) else { continue };
        let n = zone.rows.len();
        let cuts = if cuts_ok(&zone.cuts, n) { zone.cuts.clone() } else { default_row_cuts(n) };
        for (i, (row, (a, b))) in zone.rows.iter().zip(spans(z.top, z.bottom, n, &cuts, g, m.min_panel_h)).enumerate() {
            if i + 1 < n {
                splits.push((Split::Rows(area, i), rect(z.left, b - 2, z.right, b + g + 2)));
            }
            let k = row.panels.len();
            let cuts = if cuts_ok(&row.cuts, k) {
                row.cuts.clone()
            } else if area == Area::Bottom && k == 2 && left + right > 0 {
                // Como siempre: abajo, el corte entre dos sigue al borde de la columna.
                let x = if right > 0 { w - right } else { left };
                vec![((x - z.left) as f32 / (z.right - z.left).max(1) as f32).clamp(0.05, 0.95)]
            } else {
                Vec::new()
            };
            // Una columna se hace con sitio para `min_panel_w` por panel, pero a mano se puede
            // estrechar uno algo más para darle sitio al de al lado.
            let min = if area == Area::Bottom { m.min_panel_w } else { m.min_panel_w * 3 / 4 };
            for (j, (p, (c, d))) in row.panels.iter().zip(spans(z.left, z.right, k, &cuts, g, min)).enumerate() {
                panels.push((*p, rect(c, a, d, b)));
                if j + 1 < k {
                    splits.push((Split::Panels(area, i, j), rect(d - 2, a, d + g + 2, b)));
                }
            }
        }
        let border = match area {
            Area::Left => rect(z.right - 2, t, z.right + g + 2, upper),
            Area::Right => rect(z.left - g - 2, t, z.left + 2, upper),
            Area::Bottom => rect(g, hy - g / 2 - 2, w - g, hy + g / 2 + 2),
        };
        splits.push((Split::Edge(area), border));
    }
    Geo { view, zones, sizes: [left, right, bottom], panels, splits, status: rect(0, edge + g / 2, w, h) }
}

fn default_row_cuts(n: usize) -> Vec<f32> {
    match n {
        3 => vec![0.27, 0.58],
        4 => DEFAULT_CUTS_4.to_vec(),
        _ => (1..n).map(|i| i as f32 / n as f32).collect(),
    }
}

/// Qué pasaría al soltar `p` en (x, y), y una raya para marcarlo: de lado a lado de la zona si
/// es una fila nueva, y de arriba abajo junto a un panel si va a su lado. Nada si no cambia.
pub fn drop_at(geo: &Geo, arr: &Arrangement, p: Panel, x: i32, y: i32, bar: i32) -> Option<(Drop, RECT)> {
    let (drop, line) = target_at(geo, arr, x, y, bar)?;
    let mut after = arr.clone();
    after.apply(p, drop);
    (after != *arr).then_some((drop, line))
}

fn target_at(geo: &Geo, arr: &Arrangement, x: i32, y: i32, bar: i32) -> Option<(Drop, RECT)> {
    let across = |z: RECT, y: i32| rect(z.left, y - bar, z.right, y + bar);
    for (area, z) in AREAS.into_iter().zip(geo.zones) {
        let Some(z) = z else { continue };
        for (row, line) in arr.zone(area).rows.iter().enumerate() {
            for (i, p) in line.panels.iter().enumerate() {
                let Some(r) = geo.rect(*p).filter(|r| contains(r, x, y)) else { continue };
                // En una columna lo normal es una fila nueva, y al lado se pone cerca de los
                // bordes laterales; en la franja de abajo, al revés.
                let near = |v: i32, a: i32, b: i32| (v - a).min(b - v) < (b - a) / 4;
                let beside = if area == Area::Bottom { !near(y, r.top, r.bottom) } else { near(x, r.left, r.right) };
                return Some(if beside {
                    let after = x > (r.left + r.right) / 2;
                    let e = if after { r.right } else { r.left };
                    (Drop::Beside { area, row, index: i + usize::from(after) }, rect(e - bar, r.top, e + bar, r.bottom))
                } else {
                    let after = y > (r.top + r.bottom) / 2;
                    (Drop::Row { area, row: row + usize::from(after) }, across(z, if after { r.bottom } else { r.top }))
                });
            }
        }
    }
    // Sobre la vista previa: cada borde es la zona de ese lado, que se crea si no la había; si
    // la hay, una fila nueva al final de la columna o encima de la franja. La raya va en el hueco: encima la taparía la propia vista.
    let v = geo.view;
    if !contains(&v, x, y) {
        return None;
    }
    let (vw, vh) = (v.right - v.left, v.bottom - v.top);
    if y > v.bottom - vh * 3 / 10 {
        return Some((Drop::Row { area: Area::Bottom, row: 0 }, rect(v.left, v.bottom + bar, v.right, v.bottom + bar * 3)));
    }
    let (area, edge) = if x < v.left + vw * 3 / 10 {
        (Area::Left, rect(v.left - bar * 3, v.top, v.left - bar, v.bottom))
    } else if x > v.right - vw * 3 / 10 {
        (Area::Right, rect(v.right + bar, v.top, v.right + bar * 3, v.bottom))
    } else {
        return None;
    };
    Some((Drop::Row { area, row: arr.zone(area).rows.len() }, geo.zone(area).map_or(edge, |z| across(z, z.bottom))))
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
        Metrics { top: 0, gap: 8, status_h: 30, sizes: [340, 340, 210], min_side: 250, min_view_w: 420, min_bottom: 140, min_view_h: 260, min_panel_h: 90, min_panel_w: 200 }
    }

    /// Ningún panel pisa a otro ni a la vista previa, y todos quedan dentro de la ventana.
    fn check(w: i32, h: i32, a: &Arrangement) -> Geo {
        let geo = geometry(w, h, a, &metrics());
        let mut all: Vec<RECT> = geo.panels.iter().map(|(_, r)| *r).collect();
        all.push(geo.view);
        for (i, a) in all.iter().enumerate() {
            assert!(a.right > a.left && a.bottom > a.top, "{w}x{h}: {a:?}");
            assert!(a.left >= 8 && a.right <= w - 8 && a.top >= 8 && a.bottom <= h - 30, "{w}x{h}: {a:?} se sale");
            for b in &all[i + 1..] {
                assert!(a.right <= b.left || b.right <= a.left || a.bottom <= b.top || b.bottom <= a.top, "{w}x{h}: {a:?} pisa {b:?}");
            }
        }
        geo
    }

    fn arr(left: &[&[Panel]], right: &[&[Panel]], strip: &[&[Panel]]) -> Arrangement {
        Arrangement { left: Zone::new(left, &[]), right: Zone::new(right, &[]), strip: Zone::new(strip, &[]), seen: ALL.to_vec() }
    }

    fn read(json: &str) -> Arrangement {
        let mut a: Arrangement = serde_json::from_str(json).unwrap();
        a.normalize();
        a
    }

    fn width(geo: &Geo, p: Panel) -> i32 {
        geo.rect(p).map_or(0, |r| r.right - r.left)
    }

    #[test]
    fn por_defecto_es_el_reparto_de_siempre() {
        let geo = check(1400, 900, &Arrangement::default());
        // Medidas de la 1.9.1 con esta misma ventana.
        for (p, r) in [
            (Panel::Scenes, (1064, 8, 1392, 166)),
            (Panel::Sources, (1064, 174, 1392, 340)),
            (Panel::Transitions, (1064, 348, 1392, 457)),
            (Panel::Chat, (1064, 465, 1392, 656)),
            (Panel::Mixer, (8, 664, 1056, 870)),
            (Panel::Controls, (1064, 664, 1392, 870)),
        ] {
            assert_eq!(geo.rect(p), Some(rect(r.0, r.1, r.2, r.3)), "{p:?}");
        }
        assert_eq!(geo.view, rect(8, 8, 1056, 656));
        assert_eq!(geo.splits.len(), 6);
    }

    #[test]
    fn la_barra_de_menus_empuja_todo_hacia_abajo() {
        let a = Arrangement::default();
        let plain = check(1400, 900, &a);
        let geo = geometry(1400, 900, &a, &Metrics { top: 28, ..metrics() });
        assert_eq!(geo.view.top, plain.view.top + 28);
        assert_eq!(geo.zone(Area::Right).unwrap().top, plain.zone(Area::Right).unwrap().top + 28);
        // Nada se mete en la barra, y la franja de abajo y la barra de estado siguen igual.
        assert!(geo.panels.iter().all(|(_, r)| r.top >= 28) && geo.splits.iter().all(|(_, r)| r.top >= 28));
        assert_eq!(geo.zone(Area::Bottom), plain.zone(Area::Bottom));
        assert_eq!(geo.status, plain.status);
    }

    #[test]
    fn columna_a_la_izquierda_y_sin_franja() {
        use Panel::*;
        let geo = check(1400, 900, &arr(&[&[Mixer], &[Scenes]], &[], &[]));
        assert_eq!(geo.zone(Area::Left).unwrap().left, 8);
        assert!(geo.view.left > geo.zone(Area::Left).unwrap().right);
        assert_eq!((geo.view.right, geo.view.bottom), (1392, 870));
        assert!(geo.zone(Area::Right).is_none() && geo.zone(Area::Bottom).is_none());
    }

    #[test]
    fn sin_columnas_la_vista_previa_ocupa_todo_el_ancho() {
        use Panel::*;
        let geo = check(1400, 900, &arr(&[], &[], &[&[Scenes, Sources, Mixer, Controls]]));
        assert_eq!((geo.view.left, geo.view.right), (8, 1392));
        assert_eq!(geo.panels.len(), 4);
    }

    #[test]
    fn dos_paneles_por_fila_ensanchan_la_columna() {
        let a = Arrangement::two_columns();
        let geo = check(1400, 900, &a);
        // Pedía 340 y no cabían dos paneles: crece lo justo.
        assert!(width(&geo, Panel::Sources) >= 200 && width(&geo, Panel::Scenes) >= 200);
        assert_eq!(geo.rect(Panel::Sources).unwrap().top, geo.rect(Panel::Scenes).unwrap().top);
        let col = geo.zone(Area::Right).unwrap();
        assert_eq!(width(&geo, Panel::Mixer), col.right - col.left);
        assert!(a.hidden().is_empty());
    }

    #[test]
    fn dos_laterales_no_se_comen_la_vista_previa() {
        use Panel::*;
        let a = arr(&[&[Scenes, Sources], &[Chat]], &[&[Mixer], &[Transitions, Controls]], &[]);
        for (w, sizes) in [(1400, [340, 340, 210]), (1400, [5000, 900, 210]), (1400, [i32::MAX, i32::MAX, i32::MAX]), (1000, [340, 340, 210])] {
            let geo = geometry(w, 900, &a, &Metrics { sizes, ..metrics() });
            assert!(geo.view.right - geo.view.left >= 420 - 8, "{w} {sizes:?}: {:?}", geo.view);
            if w == 1400 {
                assert!(ALL.iter().all(|p| width(&geo, *p) >= 199), "{sizes:?}");
            }
        }
    }

    #[test]
    fn ventana_pequena_sin_paneles_negativos_ni_pisados() {
        use Panel::*;
        for a in [
            Arrangement::default(),
            Arrangement::two_columns(),
            arr(&[], &[&[Scenes], &[Sources], &[Chat], &[Mixer], &[Controls], &[Transitions]], &[]),
            arr(&[&[Scenes, Sources, Chat]], &[&[Mixer, Controls, Transitions]], &[]),
            arr(&[&[Scenes, Sources]], &[&[Chat]], &[&[Mixer], &[Controls], &[Transitions]]),
            arr(&[], &[], &[&[Scenes, Sources, Chat, Mixer, Controls, Transitions]]),
        ] {
            for (w, h) in [(300, 300), (964, 601), (1400, 900), (3840, 2160)] {
                check(w, h, &a);
            }
        }
        geometry(0, 0, &Arrangement::two_columns(), &metrics());
    }

    #[test]
    fn cortes_de_la_columna_respetan_el_minimo() {
        let mut a = Arrangement::default();
        a.right.cuts = vec![0.01, 0.02, 0.03];
        let geo = check(1400, 900, &a);
        assert!(a.right.rows.iter().all(|r| geo.rect(r.panels[0]).is_some_and(|r| r.bottom - r.top >= 90)));
    }

    #[test]
    fn mover_dentro_de_la_columna() {
        use Panel::*;
        let mut a = Arrangement::default();
        a.apply(Chat, Drop::Row { area: Area::Right, row: 0 });
        assert_eq!(a.right, Zone::new(&[&[Chat], &[Scenes], &[Sources], &[Transitions]], &[]));
        a.apply(Chat, Drop::Row { area: Area::Right, row: 4 });
        assert_eq!(a.right, Zone::new(&[&[Scenes], &[Sources], &[Transitions], &[Chat]], &[]));
    }

    #[test]
    fn soltar_en_su_sitio_no_cambia_los_tamanos() {
        let a = Arrangement::default();
        for drop in [Drop::Row { area: Area::Right, row: 1 }, Drop::Row { area: Area::Right, row: 2 }, Drop::Beside { area: Area::Right, row: 1, index: 1 }] {
            let mut b = a.clone();
            b.apply(Panel::Sources, drop);
            assert_eq!(b, a);
        }
    }

    #[test]
    fn el_ejemplo_arrastrando() {
        use Panel::*;
        let mut a = arr(&[], &[&[Scenes], &[Sources], &[Transitions], &[Chat]], &[&[Mixer, Controls]]);
        let right = Area::Right;
        a.apply(Sources, Drop::Beside { area: right, row: 0, index: 0 });
        assert_eq!(a.right, Zone::new(&[&[Sources, Scenes], &[Transitions], &[Chat]], &[]));
        a.apply(Mixer, Drop::Row { area: right, row: 1 });
        a.apply(Chat, Drop::Beside { area: right, row: 2, index: 0 });
        assert_eq!(a.right, Zone::new(&[&[Sources, Scenes], &[Mixer], &[Chat, Transitions]], &[]));
        assert_eq!(a.strip, Zone::new(&[&[Controls]], &[]));
        // Cambiar el orden en la fila, sacar uno a su propia fila y crear la otra columna.
        a.apply(Sources, Drop::Beside { area: right, row: 0, index: 2 });
        assert_eq!(a.right.rows[0], Row::of(&[Scenes, Sources]));
        a.apply(Sources, Drop::Row { area: right, row: 1 });
        assert_eq!(a.right, Zone::new(&[&[Scenes], &[Sources], &[Mixer], &[Chat, Transitions]], &[]));
        a.apply(Controls, Drop::Row { area: Area::Left, row: 0 });
        assert_eq!((a.left.rows.len(), a.strip.rows.len()), (1, 0));
        assert!(a.hidden().is_empty());
    }

    #[test]
    fn poner_al_lado_conserva_los_altos() {
        let mut a = Arrangement::default();
        a.apply(Panel::Controls, Drop::Beside { area: Area::Right, row: 3, index: 1 });
        assert_eq!(a.right.cuts, DEFAULT_CUTS_4);
        assert_eq!(a.right.rows[3], Row::of(&[Panel::Chat, Panel::Controls]));
    }

    #[test]
    fn ocultar_y_mostrar() {
        use Panel::*;
        let mut a = Arrangement::default();
        a.hide(Chat);
        a.hide(Mixer);
        assert_eq!(a.hidden(), [Chat, Mixer]);
        a.show(Mixer);
        a.show(Chat);
        assert_eq!(a.strip, Zone::new(&[&[Controls, Mixer]], &[]));
        assert_eq!(a.right, Zone::new(&[&[Scenes], &[Sources], &[Transitions], &[Chat]], &[]));
        // Ocultarlos todos y volver a mostrarlos: ninguno se pierde.
        ALL.into_iter().for_each(|p| a.hide(p));
        assert_eq!(a.hidden(), ALL);
        assert!(check(1400, 900, &a).panels.is_empty());
        ALL.into_iter().for_each(|p| a.show(p));
        assert!(a.hidden().is_empty());
        check(1400, 900, &a);
        // Con la columna solo a la izquierda, vuelve a la izquierda.
        let mut b = arr(&[&[Scenes]], &[], &[]);
        b.show(Chat);
        assert_eq!(b.left, Zone::new(&[&[Scenes], &[Chat]], &[]));
    }

    #[test]
    fn archivo_editado_a_mano() {
        use Panel::*;
        let a = read(
            r#"{"left":{"rows":[{"panels":["Chat","Chat"],"cuts":[0.5]},{"panels":[]}],"cuts":[0.5]},
                "right":{"rows":[{"panels":["Chat","Mixer","Scenes"],"cuts":[0.9,0.2]},{}],"cuts":[7]},
                "strip":{},"seen":["Chat","Chat"]}"#,
        );
        assert_eq!(a.left, Zone::new(&[&[Chat]], &[]));
        assert_eq!(a.right.rows[0], Row::of(&[Mixer, Scenes]));
        // Los que no estaban en «seen» ni en ninguna zona llegan como nuevos.
        assert!(a.hidden().is_empty());
        check(1400, 900, &a);
        // Lo que no se entiende: el reparto por defecto.
        for json in [r#"{"left":{"rows":[{"panels":["Otro"]}]},"right":{},"strip":{}}"#, r#"{"left":3,"right":{},"strip":{},"seen":["Chat"]}"#, r#"{"left":{}}"#] {
            assert_eq!(read(json).hidden(), [], "{json}");
        }
        // Del formato viejo.
        let a = read(r#"{"column":["Chat","Chat"],"bottom":["Chat","Mixer"],"column_cuts":[0.5],"seen":["Scenes","Sources","Transitions","Chat","Mixer","Controls"]}"#);
        assert_eq!((&a.right, &a.strip), (&Zone::new(&[&[Chat]], &[]), &Zone::new(&[&[Mixer]], &[])));
        assert_eq!(a.hidden(), [Scenes, Sources, Transitions, Controls]);
    }

    #[test]
    fn guardar_y_volver_a_leer() {
        let mut a = Arrangement::two_columns();
        a.right.rows[0].cuts = vec![0.4];
        a.apply(Panel::Controls, Drop::Row { area: Area::Left, row: 0 });
        assert_eq!(read(&serde_json::to_string(&a).unwrap()), a);
    }

    #[test]
    fn donde_cae_al_soltar() {
        let a = Arrangement::default();
        let geo = check(1400, 900, &a);
        let at = |p, x, y| drop_at(&geo, &a, p, x, y, 2);
        let right = Area::Right;
        let s = geo.rect(Panel::Sources).unwrap();
        let mid = (s.left + s.right) / 2;
        // Por el medio, fila nueva encima o debajo, con la raya de lado a lado.
        let (drop, line) = at(Panel::Chat, mid, s.top + 5).unwrap();
        assert_eq!(drop, Drop::Row { area: right, row: 1 });
        assert_eq!((line.left, line.right), (s.left, s.right));
        assert_eq!(at(Panel::Chat, mid, s.bottom - 5).unwrap().0, Drop::Row { area: right, row: 2 });
        // Por los lados, junto a él, con la raya de arriba abajo.
        let (drop, line) = at(Panel::Chat, s.left + 10, s.top + 5).unwrap();
        assert_eq!(drop, Drop::Beside { area: right, row: 1, index: 0 });
        assert_eq!((line.top, line.bottom), (s.top, s.bottom));
        assert_eq!(at(Panel::Chat, s.right - 10, s.top + 5).unwrap().0, Drop::Beside { area: right, row: 1, index: 1 });
        // Sobre sí mismo no pasa nada, y no se marca.
        assert!(at(Panel::Sources, mid, s.top + 5).is_none() && at(Panel::Sources, s.left + 10, s.top + 5).is_none());
        // En la franja, al lado; cerca de arriba o de abajo, fila nueva.
        let m = geo.rect(Panel::Mixer).unwrap();
        assert_eq!(at(Panel::Chat, m.left + 300, (m.top + m.bottom) / 2).unwrap().0, Drop::Beside { area: Area::Bottom, row: 0, index: 0 });
        assert_eq!(at(Panel::Chat, m.left + 300, m.bottom - 5).unwrap().0, Drop::Row { area: Area::Bottom, row: 1 });
        // Bordes de la vista previa: crea la columna izquierda o añade a la que hay.
        let v = geo.view;
        assert_eq!(at(Panel::Chat, v.left + 5, v.top + 50).unwrap().0, Drop::Row { area: Area::Left, row: 0 });
        assert_eq!(at(Panel::Scenes, v.right - 5, v.top + 50).unwrap().0, Drop::Row { area: right, row: 4 });
        assert_eq!(at(Panel::Chat, v.right - 300, v.bottom - 5).unwrap().0, Drop::Row { area: Area::Bottom, row: 0 });
        // Centro de la vista previa: nada.
        assert!(at(Panel::Chat, (v.left + v.right) / 2, v.top + 50).is_none());
    }

    #[test]
    fn cortes_de_lo_que_se_ve() {
        let a = Arrangement::default();
        let geo = check(1400, 900, &a);
        let cuts = geo.row_cuts(&a.right, geo.zone(Area::Right).unwrap(), 8);
        assert!(cuts.len() == 3 && cuts.iter().zip(DEFAULT_CUTS_4).all(|(c, d)| (c - d).abs() < 0.01), "{cuts:?}");
        let cuts = geo.panel_cuts(&a.strip.rows[0], geo.zone(Area::Bottom).unwrap(), 8);
        assert!(cuts.len() == 1 && (cuts[0] - 1052.0 / 1384.0).abs() < 0.01, "{cuts:?}");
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
            let a = read(json);
            assert!(a.is_shown(Panel::Transitions), "{json}");
            assert!(a.right.cuts.is_empty() || cuts_ok(&a.right.cuts, a.right.rows.len()), "{json}: {:?}", a.right.cuts);
            check(1400, 900, &a);
        }
        let a = read(r#"{"column":["Chat","Scenes","Sources"],"column_cuts":[0.3,0.6]}"#);
        assert_eq!(a.right, Zone::new(&[&[Panel::Chat], &[Panel::Scenes], &[Panel::Sources], &[Panel::Transitions]], &[0.3, 0.6, 1.0 - NEW_PANEL_H]));
    }

    #[test]
    fn transiciones_llegan_bajo_las_fuentes_sin_tocar_el_resto() {
        // Un interfaz.json de antes: sin «seen» y con la columna a medida.
        let mut a = read(r#"{"column_left":false,"column":["Scenes","Sources","Chat"],"bottom":["Mixer","Controls"],"column_cuts":[0.3,0.6]}"#);
        assert_eq!(a.right, Zone::new(&[&[Panel::Scenes], &[Panel::Sources], &[Panel::Transitions], &[Panel::Chat]], &[0.3, 0.6, 0.6 + NEW_PANEL_H]));
        // Si luego lo oculta, no vuelve.
        a.hide(Panel::Transitions);
        assert!(!read(&serde_json::to_string(&a).unwrap()).is_shown(Panel::Transitions));
        // Un panel oculto de antes (el chat) sigue oculto.
        let c = read(r#"{"column":["Scenes","Sources"],"bottom":["Mixer","Controls"]}"#);
        assert_eq!(c.hidden(), [Panel::Chat]);
        assert_eq!(c.right, Zone::new(&[&[Panel::Scenes], &[Panel::Sources], &[Panel::Transitions]], &[]));
        let mut d = Arrangement::default();
        d.normalize();
        assert_eq!(d, Arrangement::default());
    }

    #[test]
    fn el_formato_de_la_1_9_1_se_ve_igual() {
        // A la izquierda, a medida y con un panel oculto; medidas sacadas de la 1.9.1.
        let a = read(
            r#"{"column_left":true,"column":["Chat","Sources","Transitions"],"bottom":["Controls","Mixer"],"column_cuts":[0.5,0.8],"bottom_cuts":[],
                "seen":["Scenes","Sources","Transitions","Chat","Mixer","Controls"]}"#,
        );
        assert_eq!(a.hidden(), [Panel::Scenes]);
        let geo = check(1400, 900, &a);
        for (p, r) in [
            (Panel::Chat, (8, 8, 336, 328)),
            (Panel::Sources, (8, 336, 336, 522)),
            (Panel::Transitions, (8, 530, 336, 656)),
            (Panel::Controls, (8, 664, 336, 870)),
            (Panel::Mixer, (344, 664, 1392, 870)),
        ] {
            assert_eq!(geo.rect(p), Some(rect(r.0, r.1, r.2, r.3)), "{p:?}");
        }
        assert_eq!(geo.view, rect(344, 8, 1392, 656));
    }
}
