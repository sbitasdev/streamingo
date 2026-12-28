//! Paneles de la ventana principal: dónde va cada uno y cuánto ocupa (`interfaz.json`), mover
//! los huecos y los títulos, colocar los controles y el menú de paneles.

use super::*;

/// Alto de la barra de estado (px lógicos).
const STATUS_H: i32 = 30;
/// Lo menos que mide de ancho la vista previa (px lógicos).
const MIN_VIEW_W: i32 = 420;
/// Ancho de la columna en el reparto «Paneles en dos columnas» (px lógicos).
const TWO_COLUMNS_W: i32 = 480;
/// Los botones del panel de emisión.
const CONTROL_IDS: [i32; 4] = [ID_STREAM, ID_RECORD, ID_KEYS, ID_RELOAD];
const TRANSITION_IDS: [i32; 4] = [ID_TRANS_KIND, ID_TRANS_TIME, ID_TRANS_STUDIO, ID_TRANS_GO];
const MENU_PANEL_HIDE: u32 = 3500;
const MENU_PANEL_SIDE: u32 = 3501;
const MENU_PANEL_RESET: u32 = 3502;
pub(super) const MENU_PANEL_TWO: u32 = 3504;
const MENU_MIXER_VERTICAL: u32 = 3503;
const MENU_PANEL_SHOW: u32 = 3510; // 3510–3519: uno por panel oculto

/// Qué panel va dónde y cuánto ocupa (el usuario lo cambia arrastrando títulos y huecos).
/// Se guarda en `interfaz.json` (px lógicos y fracciones; ver `panels.rs`).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(super) struct UiLayout {
    /// Ancho de cada columna y alto de la franja de abajo.
    left: i32,
    right: i32,
    bottom: i32,
    pub(super) panels: Arrangement,
    /// Los medidores y deslizadores del mezclador, de abajo arriba y uno al lado de otro.
    pub(super) mixer_vertical: bool,
    /// Hasta la 1.9.1, el ancho de la única columna; solo se lee.
    #[serde(skip_serializing)]
    side: Option<i32>,
    /// De antes de poder mover paneles (cortes de la columna derecha); solo se leen.
    #[serde(skip_serializing)]
    scenes: Option<f32>,
    #[serde(skip_serializing)]
    sources: Option<f32>,
    /// Posición y tamaño de la ventana (izquierda, arriba, derecha, abajo) y si estaba maximizada.
    pub(super) window: Option<[i32; 4]>,
    pub(super) maximized: bool,
}

impl Default for UiLayout {
    fn default() -> Self {
        Self { left: 340, right: 340, bottom: 210, panels: Arrangement::default(), mixer_vertical: false, side: None, scenes: None, sources: None, window: None, maximized: false }
    }
}

impl UiLayout {
    fn path() -> std::path::PathBuf {
        crate::config::config_dir().join("interfaz.json")
    }

    pub(super) fn load() -> Self {
        Self::from_json(&std::fs::read(Self::path()).unwrap_or_default())
    }

    fn from_json(bytes: &[u8]) -> Self {
        let mut ui: Self = serde_json::from_slice(bytes).unwrap_or_default();
        // Un interfaz.json de antes: los tamaños de la columna pasan al reparto nuevo.
        if let Some(side) = ui.side.take() {
            (ui.left, ui.right) = (side, side);
        }
        if let (Some(a), Some(b)) = (ui.scenes.take(), ui.sources.take())
            && ui.panels == Arrangement::default()
        {
            ui.panels = Arrangement::first(a, b);
        }
        ui.panels.normalize();
        ui
    }

    pub(super) fn save(&self) {
        if let Ok(json) = serde_json::to_vec_pretty(self)
            && let Err(e) = std::fs::write(Self::path(), json)
        {
            log::warn!("guardar interfaz.json: {e}");
        }
    }
}

pub(super) struct PanelDrag {
    pub(super) panel: Panel,
    pub(super) from: (i32, i32),
    /// Se ha movido lo bastante para que cuente como arrastrar (y no como clic).
    pub(super) active: bool,
    pub(super) target: Option<(panels::Drop, RECT)>,
}

/// Pone el corte `i` en `v` sin dejar que se cruce con sus vecinos.
fn set_cut(cuts: &mut [f32], i: usize, v: f32) {
    let lo = if i == 0 { 0.03 } else { cuts[i - 1] + 0.03 };
    let hi = cuts.get(i + 1).map_or(0.97, |n| n - 0.03);
    if let Some(c) = cuts.get_mut(i) {
        *c = v.clamp(lo, hi.max(lo));
    }
}

fn inset(r: RECT, l: i32, t: i32, rr: i32, b: i32) -> RECT {
    RECT { left: r.left + l, top: r.top + t, right: r.right - rr, bottom: r.bottom - b }
}

/// Recorta `area` a la proporción del lienzo (más 1 px de borde por lado) y la centra, para que la
/// vista previa no deje bandas vacías dentro de su marco.
fn fit_aspect(area: RECT, canvas: (u32, u32)) -> RECT {
    let (aw, ah) = ((area.right - area.left - 2).max(1) as f32, (area.bottom - area.top - 2).max(1) as f32);
    let s = (aw / canvas.0.max(1) as f32).min(ah / canvas.1.max(1) as f32);
    let (w, h) = ((canvas.0 as f32 * s).round() as i32 + 2, (canvas.1 as f32 * s).round() as i32 + 2);
    let (x, y) = (area.left + (area.right - area.left - w) / 2, area.top + (area.bottom - area.top - h) / 2);
    RECT { left: x, top: y, right: x + w, bottom: y + h }
}

impl App {
    pub(super) fn geometry(&self) -> panels::Geo {
        let (w, h) = self.client();
        let m = panels::Metrics {
            top: self.px(barra::BAR_H),
            gap: self.px(8),
            status_h: self.px(STATUS_H),
            sizes: [self.ui.left, self.ui.right, self.ui.bottom].map(|v| self.px(v)),
            min_side: self.px(250),
            min_view_w: self.px(MIN_VIEW_W),
            min_bottom: self.px(140),
            min_view_h: self.px(260),
            min_panel_h: self.px(90),
            min_panel_w: self.px(200),
        };
        panels::geometry(w, h, &self.ui.panels, &m)
    }

    /// La vista previa dentro de su sitio, con la proporción del lienzo.
    pub(super) fn preview_rect(&self, geo: &panels::Geo) -> RECT {
        fit_aspect(geo.view, self.engine.edit_canvas_size())
    }

    pub(super) fn split_at(&self, x: i32, y: i32) -> Option<Split> {
        self.geometry().splits.iter().find(|(_, r)| contains(r, x, y)).map(|(s, _)| *s)
    }

    /// Panel cuyo título está en (x, y): por ahí se arrastra y se abre su menú.
    pub(super) fn header_at(&self, x: i32, y: i32) -> Option<Panel> {
        let head = self.px(theme::HEADER);
        self.geometry().panels.iter().find(|(_, r)| contains(&RECT { bottom: r.top + head, ..*r }, x, y)).map(|(p, _)| *p)
    }

    /// Botón de cabecera en (x, y), con su sitio (para abrir el menú debajo).
    pub(super) fn header_button_at(&self, x: i32, y: i32) -> Option<(Panel, panels::HeaderButton, RECT)> {
        self.geometry().panels.iter().find_map(|(p, r)| {
            let b = p.buttons();
            theme::header_buttons(*r, b.len()).into_iter().zip(b).find(|(br, _)| contains(br, x, y)).map(|(br, k)| (*p, *k, br))
        })
    }

    /// Clic en un botón de cabecera: el menú de añadir o el de opciones, debajo del botón.
    pub(super) fn header_button(&mut self, panel: Panel, button: panels::HeaderButton, r: RECT) {
        use panels::HeaderButton::*;
        let mut pt = POINT { x: r.left, y: r.bottom + self.px(2) };
        unsafe {
            let _ = ClientToScreen(self.hwnd, &mut pt);
        }
        let at = (pt.x, pt.y);
        match (panel, button) {
            (Panel::Scenes, Add) => self.scene_menu(at, true, true),
            (Panel::Scenes, More) => self.scene_menu(at, true, false),
            (Panel::Sources, Add) => self.source_menu(at, true, true),
            (Panel::Sources, More) => self.source_menu(at, true, false),
            (Panel::Mixer, Add) => self.audio_menu(0, at, true),
            (Panel::Mixer, More) => self.panel_menu(Some(Panel::Mixer), at),
            (Panel::Chat, _) => self.chat_menu(at),
            (Panel::Controls, _) => self.preview_menu(at),
            (Panel::Transitions, _) => self.transition_more_menu(at),
        }
    }

    pub(super) fn drag_split(&mut self, split: Split, x: i32, y: i32) {
        let geo = self.geometry();
        let (w, h) = self.client();
        let g = self.px(8);
        let part = |v: i32, a: i32, b: i32| (v - a) as f32 / (b - a).max(1) as f32;
        match split {
            Split::Edge(area) => {
                // Al ensanchar una columna no se encoge la otra: el tope es lo que esta deja.
                let room = w - self.px(MIN_VIEW_W);
                let size = match area {
                    Area::Left => x.min(room - geo.sizes[1]),
                    Area::Right => (w - x).min(room - geo.sizes[0]),
                    Area::Bottom => h - self.px(STATUS_H) - y,
                };
                self.set_zone_size(area, size);
            }
            Split::Rows(area, i) => {
                let Some(z) = geo.zone(area) else { return };
                let zone = self.ui.panels.zone_mut(area);
                zone.cuts = geo.row_cuts(zone, z, g);
                set_cut(&mut zone.cuts, i, part(y, z.top, z.bottom));
            }
            Split::Panels(area, r, i) => {
                let Some(z) = geo.zone(area) else { return };
                let Some(row) = self.ui.panels.zone_mut(area).rows.get_mut(r) else { return };
                row.cuts = geo.panel_cuts(row, z, g);
                set_cut(&mut row.cuts, i, part(x, z.left, z.right));
            }
        }
        self.layout();
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn set_zone_size(&mut self, area: Area, px: i32) {
        let v = (px as f32 / self.scale).round() as i32;
        match area {
            Area::Left => self.ui.left = v,
            Area::Right => self.ui.right = v,
            Area::Bottom => self.ui.bottom = v,
        }
    }

    /// Al soltar: lo que se guarda es lo que se ve (ya ajustado a los mínimos). Solo lo que se
    /// ha arrastrado: lo demás conserva lo pedido, aunque ahora no quepa.
    pub(super) fn end_split_drag(&mut self, split: Split) {
        let geo = self.geometry();
        let g = self.px(8);
        match split {
            Split::Edge(area) => self.set_zone_size(area, geo.sizes[area as usize]),
            Split::Rows(area, _) => {
                if let Some(z) = geo.zone(area) {
                    let zone = self.ui.panels.zone_mut(area);
                    zone.cuts = geo.row_cuts(zone, z, g);
                }
            }
            Split::Panels(area, r, _) => {
                if let (Some(z), Some(row)) = (geo.zone(area), self.ui.panels.zone_mut(area).rows.get_mut(r)) {
                    row.cuts = geo.panel_cuts(row, z, g);
                }
            }
        }
        self.ui.save();
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    pub(super) fn drag_panel(&mut self, x: i32, y: i32) {
        let geo = self.geometry();
        let threshold = self.px(6);
        let arr = self.ui.panels.clone();
        let bar = self.px(2);
        let Some(d) = self.panel_drag.as_mut() else { return };
        if !d.active && (x - d.from.0).abs().max((y - d.from.1).abs()) < threshold {
            return;
        }
        d.active = true;
        d.target = panels::drop_at(&geo, &arr, d.panel, x, y, bar);
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    /// Cambia el reparto de paneles, lo guarda y lo aplica.
    pub(super) fn set_panels(&mut self, f: impl FnOnce(&mut Arrangement)) {
        f(&mut self.ui.panels);
        self.ui.panels.normalize();
        self.ui.save();
        self.layout();
        // Cada control cambia de sitio: se repinta todo, también los hijos.
        unsafe {
            let _ = RedrawWindow(Some(self.hwnd), None, None, RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_UPDATENOW);
        }
    }

    pub(super) fn layout(&self) {
        let geo = self.geometry();
        let (w, _) = self.client();
        // SWP_NOCOPYBITS: al mover un control, Windows copia sus píxeles del sitio viejo, y si
        // otro panel ya se había movido allí, el control enseña lo del otro (la lista de
        // fuentes dentro del chat). Así se repinta en su sitio nuevo.
        let mv = |id: i32, r: RECT| unsafe {
            let flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS;
            let _ = SetWindowPos(item(self.hwnd, id), None, r.left, r.top, (r.right - r.left).max(1), (r.bottom - r.top).max(1), flags);
        };
        let show = |id: i32, on: bool| unsafe {
            let _ = ShowWindow(item(self.hwnd, id), if on { SW_SHOWNA } else { SW_HIDE });
        };
        if let Some(p) = &self.preview {
            let r = inset(self.preview_rect(&geo), 1, 1, 1, 1);
            unsafe {
                let _ = MoveWindow(p.hwnd, r.left, r.top, (r.right - r.left).max(1), (r.bottom - r.top).max(1), true);
            }
        }
        let body = |r: RECT| inset(r, self.px(6), self.px(theme::HEADER), self.px(6), self.px(6));
        // Los paneles ocultos se quedan donde estaban, sin verse.
        for (panel, ids) in [
            (Panel::Scenes, &[ID_SCENES][..]),
            (Panel::Sources, &[ID_SOURCES]),
            (Panel::Chat, &[ID_CHAT, ID_CHAT_INPUT]),
            (Panel::Controls, &CONTROL_IDS),
            (Panel::Transitions, &TRANSITION_IDS),
        ] {
            let r = geo.rect(panel);
            for id in ids {
                show(*id, r.is_some());
            }
            if let Some(r) = r
                && panel != Panel::Controls
                && panel != Panel::Transitions
            {
                mv(ids[0], body(r));
            }
        }
        // El chat deja abajo la caja para escribir.
        if let Some(r) = geo.rect(Panel::Chat) {
            let b = body(r);
            let ih = self.px(28);
            mv(ID_CHAT, RECT { bottom: (b.bottom - ih - self.px(6)).max(b.top + 1), ..b });
            mv(ID_CHAT_INPUT, RECT { top: b.bottom - ih, ..b });
        }
        self.fit_source_column();
        let mixer = geo.rect(Panel::Mixer);
        // Mezclador, como en OBS: nombre, medidor con el deslizador de volumen debajo, dB y
        // silencio. Si no caben todas las filas se reparten en columnas; si aun así no caben,
        // las que sobran se ocultan.
        let m = inset(body(mixer.unwrap_or_default()), self.px(6), 0, self.px(6), 0);
        // Estrecho (en la columna): cada entrada en dos líneas, el nombre arriba y el
        // medidor con el deslizador debajo, a todo lo ancho.
        let compact = m.right - m.left < self.px(430);
        let (row, gap, col_gap) = (self.px(if compact { 62 } else { 34 }), self.px(6), self.px(24));
        let n = self.audio_rows as i32;
        if self.ui.mixer_vertical {
            self.layout_mixer_vertical(m, mixer.is_some(), &mv);
        }
        let n = if self.ui.mixer_vertical { 0 } else { n };
        let fit_rows = ((m.bottom - m.top + self.px(4) + gap) / (row + gap)).max(1);
        let max_cols = ((m.right - m.left + col_gap) / (self.px(430) + col_gap)).max(1);
        let cols = ((n + fit_rows - 1) / fit_rows).clamp(1, max_cols);
        let per_col = ((n + cols - 1) / cols).max(1);
        let col_w = (m.right - m.left - (cols - 1) * col_gap) / cols;
        let mut hidden = 0;
        for i in 0..n {
            let (c, r) = (i / per_col, i % per_col);
            let fits = r < fit_rows && mixer.is_some();
            hidden += usize::from(!fits && mixer.is_some());
            for base in AUDIO_PARTS {
                unsafe {
                    let _ = ShowWindow(item(self.hwnd, base + i), if fits { SW_SHOWNA } else { SW_HIDE });
                }
            }
            let (x0, y) = (m.left + c * (col_w + col_gap), m.top + r * (row + gap));
            let x1 = x0 + col_w;
            // Con dos paneles por fila no cabe el texto de silencio: solo el icono.
            let mute_w = self.px(if col_w < self.px(270) { 34 } else { 112 });
            let db_w = self.px(62);
            if compact {
                let line = self.px(30);
                let db_x = x1 - mute_w - db_w - self.px(4);
                mv(ID_AUDIO_LABEL + i, RECT { left: x0, top: y, right: db_x - self.px(4), bottom: y + line });
                mv(ID_AUDIO_DB + i, RECT { left: db_x, top: y, right: db_x + db_w, bottom: y + line });
                mv(ID_AUDIO_MUTE + i, RECT { left: x1 - mute_w, top: y + self.px(1), right: x1, bottom: y + line - self.px(1) });
                mv(ID_AUDIO_METER + i, RECT { left: x0, top: y + line + self.px(4), right: x1, bottom: y + line + self.px(12) });
                mv(ID_AUDIO_FADER + i, RECT { left: x0, top: y + line + self.px(14), right: x1, bottom: y + line + self.px(30) });
                continue;
            }
            let label_w = self.px(150).min(col_w / 3);
            mv(ID_AUDIO_LABEL + i, RECT { left: x0, top: y, right: x0 + label_w, bottom: y + row });
            let (mx0, mx1) = (x0 + label_w + self.px(8), x1 - mute_w - db_w - self.px(14));
            mv(ID_AUDIO_METER + i, RECT { left: mx0, top: y + self.px(5), right: mx1, bottom: y + self.px(13) });
            mv(ID_AUDIO_FADER + i, RECT { left: mx0, top: y + self.px(16), right: mx1, bottom: y + self.px(32) });
            mv(ID_AUDIO_DB + i, RECT { left: mx1 + self.px(4), top: y, right: mx1 + self.px(4) + db_w, bottom: y + row });
            mv(ID_AUDIO_MUTE + i, RECT { left: x1 - mute_w, top: y + self.px(1), right: x1, bottom: y + row - self.px(1) });
        }
        // Al mover filas de sitio pueden quedar restos de texto: se repinta el panel entero.
        if let Some(mixer) = mixer {
            unsafe {
                let _ = RedrawWindow(Some(self.hwnd), Some(&mixer), None, RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN);
            }
        }
        if !self.ui.mixer_vertical {
            self.mixer_hidden.set(hidden);
        }
        // Emisión y transiciones: los botones en filas que se encogen si el panel es bajo. En un
        // panel estrecho (dos por fila) y con alto, cada botón va en su fila.
        let gap = self.px(8);
        let half = |r: RECT, i: i32| {
            let mid = (r.left + r.right) / 2;
            if i == 0 { RECT { right: mid - gap / 2, ..r } } else { RECT { left: mid + gap / 2, ..r } }
        };
        let narrow = |r: RECT| r.right - r.left < self.px(300);
        // Cuántas filas de alto `min` caben, y la fila `i` de `rows` con el alto entre `min` y `max`.
        let fit = |r: RECT, min: i32| (r.bottom - r.top + gap) / (self.px(min) + gap);
        let line = |r: RECT, rows: i32, i: i32, min: i32, max: i32| {
            let g = if fit(r, min) < rows { gap / 2 } else { gap };
            let bh = ((r.bottom - r.top - (rows - 1) * g) / rows).clamp(self.px(16), self.px(max));
            RECT { top: r.top + i * (bh + g), bottom: r.top + i * (bh + g) + bh, ..r }
        };
        let c = inset(body(geo.rect(Panel::Controls).unwrap_or_default()), self.px(4), 0, self.px(4), 0);
        let row = |rows: i32, i: i32| line(c, rows, i, 26, 42);
        let spots = match fit(c, 26) {
            4.. if narrow(c) => [row(4, 0), row(4, 1), row(4, 2), row(4, 3)],
            3.. => [row(3, 0), half(row(3, 1), 0), half(row(3, 1), 1), row(3, 2)],
            _ => [half(row(2, 0), 0), half(row(2, 0), 1), half(row(2, 1), 0), half(row(2, 1), 1)],
        };
        // «Ajustes» está en Herramientas, en la barra de menús.
        for (id, r) in CONTROL_IDS.into_iter().zip(spots) {
            mv(id, r);
        }
        // Tipo y duración arriba; modo estudio y pasar a directo debajo.
        let t = inset(body(geo.rect(Panel::Transitions).unwrap_or_default()), self.px(4), 0, self.px(4), 0);
        let row = |rows: i32, i: i32| line(t, rows, i, 24, 36);
        let spots = match fit(t, 24) {
            4.. if narrow(t) => [row(4, 0), row(4, 1), row(4, 2), row(4, 3)],
            3 if narrow(t) => [half(row(3, 0), 0), half(row(3, 0), 1), row(3, 1), row(3, 2)],
            _ => {
                let (r, x) = (row(2, 0), t.left + (t.right - t.left) * 3 / 5);
                [RECT { right: x - gap / 2, ..r }, RECT { left: x + gap / 2, ..r }, half(row(2, 1), 0), half(row(2, 1), 1)]
            }
        };
        for (id, r) in TRANSITION_IDS.into_iter().zip(spots) {
            mv(id, r);
        }
        // Barra de estado, con el botón de actualizar a la derecha si hay versión nueva.
        let st = geo.status;
        let up_w = self.px(210);
        let up_visible = unsafe { IsWindowVisible(item(self.hwnd, ID_UPDATE)) }.as_bool();
        mv(ID_STATUS, RECT { left: self.px(12), top: st.top, right: w - self.px(12) - if up_visible { up_w + self.px(10) } else { 0 }, bottom: st.bottom });
        mv(ID_UPDATE, RECT { left: w - self.px(12) - up_w, top: st.top + self.px(3), right: w - self.px(12), bottom: st.bottom - self.px(3) });
        // Si cambia el ancho del chat, los mensajes ocupan otras líneas: se vuelven a medir.
        let chat = body(geo.rect(Panel::Chat).unwrap_or_default());
        let chat_w = chat.right - chat.left;
        if chat_w > 0 && chat_w != self.chat_w.get() {
            self.chat_w.set(chat_w);
            self.remeasure_chat();
        }
    }

    /// «Mezclador en vertical», marcado si lo está (en el menú del panel y en Ver).
    pub(super) fn add_mixer_item(&self, menu: HMENU) {
        menu_add(menu, MENU_MIXER_VERTICAL, "Mezclador en vertical", true);
        if self.ui.mixer_vertical {
            unsafe {
                let _ = CheckMenuItem(menu, MENU_MIXER_VERTICAL, MF_CHECKED.0);
            }
        }
    }

    /// Mezclador vertical: cada entrada es una tira (nombre, dB, deslizador con su medidor y
    /// silencio), una al lado de otra; si no caben a lo ancho y hay alto, en más filas.
    fn layout_mixer_vertical(&self, m: RECT, shown: bool, mv: &dyn Fn(i32, RECT)) {
        let n = self.audio_rows as i32;
        let gap = self.px(8);
        let (w, h) = (m.right - m.left, m.bottom - m.top);
        let g = panels::strips(n, w, h, (self.px(66), self.px(120)), self.px(150), gap);
        for i in 0..n {
            let fits = shown && i < g.cols * g.rows;
            for base in AUDIO_PARTS {
                unsafe {
                    let _ = ShowWindow(item(self.hwnd, base + i), if fits { SW_SHOWNA } else { SW_HIDE });
                }
            }
            if !fits {
                continue;
            }
            let left = m.left + (i % g.cols) * (g.w + gap);
            let top = m.top + (i / g.cols) * (g.h + gap);
            let r = RECT { left, top, right: left + g.w, bottom: top + g.h };
            let (label, db, mute) = (self.px(24), self.px(18), self.px(28));
            mv(ID_AUDIO_LABEL + i, RECT { bottom: r.top + label, ..r });
            mv(ID_AUDIO_DB + i, RECT { top: r.top + label, bottom: r.top + label + db, ..r });
            let mute_w = g.w.min(self.px(112));
            let mx = r.left + (g.w - mute_w) / 2;
            mv(ID_AUDIO_MUTE + i, RECT { left: mx, top: r.bottom - mute, right: mx + mute_w, bottom: r.bottom });
            let (y0, y1) = (r.top + label + db + self.px(4), r.bottom - mute - self.px(6));
            let (fader, space, meter) = (self.px(18), self.px(5), self.px(10));
            let x = r.left + (g.w - fader - space - meter) / 2;
            mv(ID_AUDIO_FADER + i, RECT { left: x, top: y0, right: x + fader, bottom: y1 });
            mv(ID_AUDIO_METER + i, RECT { left: x + fader + space, top: y0, right: x + fader + space + meter, bottom: y1 });
        }
        self.mixer_hidden.set(if shown { (n - g.cols * g.rows).max(0) as usize } else { 0 });
    }

    /// Cambiar de lado la columna (o las dos entre sí), el reparto en dos columnas y restablecer.
    pub(super) fn add_arrange_items(&self, menu: HMENU) {
        let arr = &self.ui.panels;
        let (left, right) = (!arr.left.rows.is_empty(), !arr.right.rows.is_empty());
        let swap = match (left, right) {
            (true, true) => "Intercambiar las columnas",
            (true, false) => "Columna a la derecha",
            _ => "Columna a la izquierda",
        };
        menu_add(menu, MENU_PANEL_SIDE, swap, left || right);
        menu_add(menu, MENU_PANEL_TWO, "Paneles en dos columnas", true);
        menu_add(menu, MENU_PANEL_RESET, "Restablecer paneles", true);
    }

    /// Ocultar el panel `clicked`, mostrar los ocultos y cambiar el reparto.
    pub(super) fn add_panel_items(&self, menu: HMENU, clicked: Option<Panel>) {
        let arr = &self.ui.panels;
        if clicked == Some(Panel::Mixer) {
            self.add_mixer_item(menu);
            menu_sep(menu);
        }
        if let Some(p) = clicked {
            menu_add(menu, MENU_PANEL_HIDE, &format!("Ocultar «{}»", p.name()), true);
        }
        let hidden = arr.hidden();
        let show = unsafe { CreatePopupMenu().unwrap_or_default() };
        for (i, p) in hidden.iter().enumerate() {
            menu_add(show, MENU_PANEL_SHOW + i as u32, p.name(), true);
        }
        if hidden.is_empty() {
            menu_add(show, 0, "(no hay ninguno oculto)", false);
        }
        menu_sub(menu, show, "Mostrar panel");
        menu_sep(menu);
        self.add_arrange_items(menu);
        menu_sep(menu);
        menu_add(menu, 0, "Arrastra el título de un panel para moverlo", false);
    }

    pub(super) fn on_panel_cmd(&mut self, cmd: u32, clicked: Option<Panel>) -> bool {
        let hidden = self.ui.panels.hidden();
        match cmd {
            MENU_PANEL_HIDE => {
                if let Some(p) = clicked {
                    self.set_panels(|a| a.hide(p));
                }
            }
            MENU_PANEL_SIDE => {
                std::mem::swap(&mut self.ui.left, &mut self.ui.right);
                self.set_panels(|a| std::mem::swap(&mut a.left, &mut a.right));
            }
            MENU_PANEL_TWO => {
                self.ui.right = TWO_COLUMNS_W;
                self.set_panels(|a| *a = Arrangement::two_columns());
            }
            MENU_PANEL_RESET => {
                let d = UiLayout::default();
                (self.ui.left, self.ui.right, self.ui.bottom) = (d.left, d.right, d.bottom);
                let turned = std::mem::take(&mut self.ui.mixer_vertical);
                self.set_panels(|a| *a = Arrangement::default());
                if turned {
                    self.rebuild_audio();
                }
            }
            MENU_MIXER_VERTICAL => {
                self.ui.mixer_vertical = !self.ui.mixer_vertical;
                self.ui.save();
                self.rebuild_audio();
            }
            _ if (MENU_PANEL_SHOW..MENU_PANEL_SHOW + 10).contains(&cmd) => {
                if let Some(p) = hidden.get((cmd - MENU_PANEL_SHOW) as usize).copied() {
                    self.set_panels(|a| a.show(p));
                }
            }
            _ => return false,
        }
        true
    }

    pub(super) fn panel_menu(&mut self, clicked: Option<Panel>, at: (i32, i32)) {
        let cmd = unsafe {
            let menu = CreatePopupMenu().unwrap_or_default();
            self.add_panel_items(menu, clicked);
            popup(self.hwnd, menu, at)
        };
        self.on_panel_cmd(cmd, clicked);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interfaz_json_de_antes_conserva_los_tamanos() {
        let ui = UiLayout::from_json(br#"{"side": 360, "bottom": 200, "scenes": 0.3, "sources": 0.6, "window": [1, 2, 3, 4], "maximized": false}"#);
        assert_eq!((ui.right, ui.bottom, ui.window), (360, 200, Some([1, 2, 3, 4])));
        assert_eq!(ui.panels.right.rows, Arrangement::default().right.rows);
        assert_eq!(ui.panels.right.cuts[..2], [0.3, 0.6]);
        assert_eq!(ui.panels.right.cuts.len(), 3);
        // Al guardar ya no se escriben los campos viejos, y al volver a leer sale lo mismo.
        let json = serde_json::to_vec(&ui).unwrap();
        let text = String::from_utf8_lossy(&json);
        assert!(!text.contains("scenes") && !text.contains("side"));
        assert_eq!(UiLayout::from_json(&json), ui);
        assert_eq!(UiLayout::from_json(b"basura"), UiLayout::default());
        assert_eq!(UiLayout::from_json(b""), UiLayout::default());
    }

    #[test]
    fn interfaz_json_de_la_1_9_1() {
        let ui = UiLayout::from_json(
            br#"{"side": 410, "bottom": 260, "panels": {"column_left": true, "column": ["Sources", "Chat"], "bottom": ["Mixer", "Scenes", "Controls"],
                "column_cuts": [0.4], "bottom_cuts": [0.5, 0.7], "seen": ["Scenes", "Sources", "Transitions", "Chat", "Mixer", "Controls"]},
                "mixer_vertical": true, "window": [10, 20, 1300, 800], "maximized": true}"#,
        );
        assert_eq!((ui.left, ui.bottom, ui.mixer_vertical, ui.window, ui.maximized), (410, 260, true, Some([10, 20, 1300, 800]), true));
        assert!(ui.panels.right.rows.is_empty());
        assert_eq!((ui.panels.left.rows.len(), &ui.panels.left.cuts), (2, &vec![0.4]));
        assert_eq!((ui.panels.strip.rows.len(), &ui.panels.strip.rows[0].cuts), (1, &vec![0.5, 0.7]));
        assert_eq!(ui.panels.hidden(), [Panel::Transitions]);
        assert_eq!(UiLayout::from_json(&serde_json::to_vec(&ui).unwrap()), ui);
    }

    #[test]
    fn preview_sin_bandas() {
        // Área más alta que 16:9: el marco se ajusta al lienzo y queda centrado en vertical.
        let r = fit_aspect(RECT { left: 8, top: 8, right: 1002, bottom: 700 }, (1920, 1080));
        let (w, h) = (r.right - r.left - 2, r.bottom - r.top - 2);
        assert_eq!(w, 992);
        assert!((w as f32 / h as f32 - 16.0 / 9.0).abs() < 0.01);
        assert!(r.top > 8 && r.bottom < 700);
        // Área más ancha: se centra en horizontal.
        let r = fit_aspect(RECT { left: 0, top: 0, right: 2000, bottom: 562 }, (1920, 1080));
        assert_eq!((r.bottom - r.top, r.left), (562, (2000 - (r.right - r.left)) / 2));
    }
}
