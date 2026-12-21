//! Ventana de las alertas en pantalla: un tipo a la izquierda (seguidores, subs, bits…) y sus
//! ajustes a la derecha (activada, texto, imagen o GIF, sonido, volumen, duración y mínimo),
//! con «Probar» para verla en el lienzo antes de guardar. Las imágenes y los sonidos elegidos
//! se copian a la carpeta `alertas\` de la configuración (ver `alerts::import_media`).

use super::*;
use crate::alerts::{AlertKind, AlertsConfig, MAX_DURATION_MS, MIN_DURATION_MS};

const ID_AL_TAB: i32 = 2300; // 2300–2306: uno por tipo
const ID_AL_ENABLED: i32 = 2310;
const ID_AL_TEXT: i32 = 2311;
const ID_AL_IMAGE: i32 = 2312;
const ID_AL_IMAGE_PICK: i32 = 2313;
const ID_AL_IMAGE_CLEAR: i32 = 2314;
const ID_AL_SOUND: i32 = 2315;
const ID_AL_SOUND_PICK: i32 = 2316;
const ID_AL_SOUND_CLEAR: i32 = 2317;
const ID_AL_VOLUME: i32 = 2318;
const ID_AL_DURATION: i32 = 2319;
const ID_AL_MIN_LABEL: i32 = 2320;
const ID_AL_MIN: i32 = 2321;
const ID_AL_TEST: i32 = 2322;
const ID_AL_RESET: i32 = 2323;
const ID_AL_GAP: i32 = 2324;
const ID_AL_ADD: i32 = 2325;
const ID_AL_TEST_ALL: i32 = 2326;
const ID_AL_SAVE: i32 = 2327;
const ID_AL_CANCEL: i32 = 2328;
const ID_AL_HOLES: i32 = 2329;
const ID_AL_CLEAR: i32 = 2330;
const ID_AL_PREVIEW: i32 = 2332;
const ID_AL_PREVIEW_SOUND: i32 = 2333;
const ID_AL_PREVIEW_BOX: i32 = 2334;
/// Mensaje a la propia ventana: abrir la vista previa cuando ya se ve la ventana (WebView2
/// tarda un momento en arrancar).
const WM_AL_OPEN_PREVIEW: u32 = WM_APP + 41;
/// Fondo de la vista previa, debajo de la página transparente (como un lienzo oscuro).
const PREVIEW_BG: [u8; 3] = [40, 50, 70];
/// WM_COMMAND a la ventana principal que abre esta ventana.
pub(super) const ID_ALERTS_OPEN: i32 = 2331;

const IMAGE_FILTER: &str = "Imágenes, GIF y vídeos\0*.gif;*.png;*.jpg;*.jpeg;*.webp;*.apng;*.svg;*.webm;*.mp4\0Todos\0*.*\0\0";
const SOUND_FILTER: &str = "Sonidos\0*.mp3;*.ogg;*.wav;*.m4a;*.aac;*.flac;*.opus\0Todos\0*.*\0\0";
/// Huecos que se pueden poner en el texto de una alerta.
const HOLES_ES: &str = "{usuario}, {meses}, {cantidad}, {espectadores}, {mensaje}, {plataforma}";
const HOLES_EN: &str = "{user}, {months}, {amount}, {viewers}, {message}, {platform}";

/// «2,5» o «2.5» segundos → milisegundos.
fn parse_secs(s: &str) -> Option<u32> {
    let v: f32 = s.trim().trim_end_matches('s').trim().replace(',', ".").parse().ok()?;
    (v.is_finite() && v >= 0.0).then(|| (v * 1000.0).round() as u32)
}

fn secs_text(ms: u32) -> String {
    let s = format!("{}", ms as f32 / 1000.0);
    if crate::i18n::is_english() { s } else { s.replace('.', ",") }
}

/// Lo que dicen los campos de un tipo, antes de comprobarlo.
struct KindForm {
    enabled: bool,
    text: String,
    image: String,
    sound: String,
    volume: String,
    duration: String,
    min: String,
}

impl KindForm {
    /// Pasa los campos a la configuración de ese tipo (o dice qué está mal).
    fn apply(&self, cfg: &mut AlertsConfig, k: AlertKind, english: bool) -> Result<()> {
        let volume: u8 = self.volume.trim().trim_end_matches('%').trim().parse().ok().filter(|n| *n <= 100).ok_or_else(|| anyhow::anyhow!("pon un volumen entre 0 y 100"))?;
        let duration = parse_secs(&self.duration)
            .filter(|ms| (MIN_DURATION_MS..=MAX_DURATION_MS).contains(ms))
            .ok_or_else(|| anyhow::anyhow!("pon una duración entre {} y {} segundos", MIN_DURATION_MS / 1000, MAX_DURATION_MS / 1000))?;
        let min: u64 = if k.amount_name().is_some() {
            let m = self.min.trim();
            if m.is_empty() { 0 } else { m.parse().map_err(|_| anyhow::anyhow!("el mínimo tiene que ser un número entero"))? }
        } else {
            0
        };
        let opt = |s: &str| Some(s.trim().to_owned()).filter(|s| !s.is_empty());
        let text = opt(&self.text).filter(|t| t != k.default_text(english));
        let st = cfg.style_mut(k);
        st.enabled = self.enabled;
        st.text = text;
        st.image = opt(&self.image);
        st.sound = opt(&self.sound);
        st.volume = volume;
        st.duration_ms = duration;
        st.min_amount = min;
        Ok(())
    }
}

impl App {
    /// La configuración de las alertas al servidor local (cada vuelta: solo cuesta si cambió).
    pub(super) fn sync_alerts(&self) {
        if let Some(o) = &self.overlay {
            o.set_alerts(&self.engine.alerts_config());
        }
    }

    /// Añade a la escena la fuente web de las alertas (todo el lienzo, sin tapar nada: el
    /// fondo es transparente).
    pub(super) fn add_alerts_source(&mut self) -> Result<()> {
        let Some(o) = &self.overlay else { return Ok(()) };
        let url = o.alerts_url();
        let scene = self.engine.config().current_scene;
        let canvas = self.engine.edit_canvas_size();
        let kind = SourceKind::Web { url, width: canvas.0, height: canvas.1, css: None, shutdown: false };
        let rect = (0.0, 0.0, canvas.0 as f32, canvas.1 as f32);
        self.edit(|c| editor::add_source(c, &scene, SourceConfig { name: "Alertas en pantalla".into(), kind, delay_ms: 0 }, rect))?;
        let n = self.engine.config().scene(&scene).map_or(0, |s| s.items.len());
        self.select_item(n.checked_sub(1));
        self.refresh_lists();
        self.flash("Alertas añadidas: pruébalas en la ventana de Alertas");
        Ok(())
    }

    /// La ventana de las alertas.
    pub(super) fn open_alerts(&mut self) {
        if let Some(h) = self.alerts_hwnd {
            unsafe {
                let _ = SetForegroundWindow(h);
            }
            return;
        }
        self.alerts_draft = self.engine.alerts_config();
        let (pad, gap, field, btn) = (self.px(16), self.px(8), self.px(26), self.px(32));
        let (cw, tab_w, label_w) = (self.px(800), self.px(180), self.px(130));
        let x0 = pad + tab_w + pad;
        let fx = x0 + label_w + gap;
        let fw = cw - fx - pad;
        // Las ayudas pueden ocupar dos líneas.
        let small = self.px(38);
        let row = field + gap;
        // Alto: la columna de la derecha manda.
        let form_h = row + 3 * (field + small + gap) + row * 3 + gap + btn;
        // La vista previa: el lienzo en pequeño, con su misma forma.
        let pw = cw - x0 - pad;
        let video = self.engine.config().video;
        let ph = (pw as f32 * video.height.max(1) as f32 / video.width.max(1) as f32).round() as i32;
        let ch = pad + form_h + gap + ph + pad + row + gap + btn + pad;
        let me = self as *mut App as isize;
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU;
        let mut outer = RECT { left: 0, top: 0, right: cw, bottom: ch };
        let has_overlay = self.overlay.is_some();
        unsafe {
            let _ = AdjustWindowRectEx(&mut outer, style, false, WS_EX_DLGMODALFRAME);
            let hwnd = CreateWindowExW(
                WS_EX_DLGMODALFRAME,
                w!("StreamingoAlerts"),
                &tw("Alertas en pantalla"),
                style | WS_VISIBLE,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                outer.right - outer.left,
                outer.bottom - outer.top,
                Some(self.hwnd),
                None,
                GetModuleHandleW(None).ok().map(|m| HINSTANCE(m.0)),
                None,
            )
            .unwrap_or_default();
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, me);
            let place = |c: HWND, x: i32, y: i32, w: i32, h: i32| {
                let _ = MoveWindow(c, x, y, w, h, true);
                c
            };
            let edit = |id: i32, cue: &str, x: i32, y: i32, w: i32| {
                let e = place(child(hwnd, w!("EDIT"), "", WS_BORDER | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32), id), x, y, w, field);
                theme::dark_edit(e);
                let cue: Vec<u16> = crate::i18n::t(cue).encode_utf16().chain([0]).collect();
                SendMessageW(e, EM_SETCUEBANNER, Some(WPARAM(1)), Some(LPARAM(cue.as_ptr() as isize)));
            };
            // SS_CENTERIMAGE: texto centrado en vertical con el campo de al lado.
            let label = |text: &str, id: i32, x: i32, y: i32, w: i32| place(child(hwnd, w!("STATIC"), text, WINDOW_STYLE(0x200), id), x, y, w, field);
            let hint = |text: &str, id: i32, y: i32| place(child(hwnd, w!("STATIC"), text, WINDOW_STYLE(0), id), fx, y, fw, small);
            // Los tipos, a la izquierda.
            for (i, k) in AlertKind::ALL.iter().enumerate() {
                place(theme::button(hwnd, k.label(), ID_AL_TAB + i as i32, Style::Neutral, None), pad, pad + i as i32 * (btn + gap), tab_w, btn);
            }
            // Los ajustes del tipo elegido, a la derecha.
            let mut y = pad;
            place(theme::button(hwnd, "Activada", ID_AL_ENABLED, Style::Toggle, None), x0, y, cw - x0 - pad, field);
            y += row;
            label("Texto", 0, x0, y, label_w);
            edit(ID_AL_TEXT, "", fx, y, fw);
            y += field;
            let holes = if crate::i18n::is_english() { HOLES_EN } else { HOLES_ES };
            hint(&format!("Huecos: {holes}"), ID_AL_HOLES, y);
            y += small + gap;
            let bw = self.px(84);
            for (name, id, pick, clear, note) in [
                ("Imagen o GIF", ID_AL_IMAGE, ID_AL_IMAGE_PICK, ID_AL_IMAGE_CLEAR, "Archivo o dirección https://. Vacío = el dibujo de serie."),
                ("Sonido", ID_AL_SOUND, ID_AL_SOUND_PICK, ID_AL_SOUND_CLEAR, "Archivo o dirección https://. Vacío = la campanita de serie."),
            ] {
                label(name, 0, x0, y, label_w);
                edit(id, "", fx, y, fw - 2 * (bw + gap));
                place(theme::button(hwnd, "Elegir…", pick, Style::Neutral, None), cw - pad - 2 * bw - gap, y, bw, field);
                place(theme::button(hwnd, "Quitar", clear, Style::Neutral, None), cw - pad - bw, y, bw, field);
                y += field;
                hint(note, 0, y);
                y += small + gap;
            }
            let short_w = self.px(120);
            label("Volumen (%)", 0, x0, y, label_w);
            edit(ID_AL_VOLUME, "0 = sin sonido", fx, y, short_w);
            y += row;
            label("Duración (s)", 0, x0, y, label_w);
            edit(ID_AL_DURATION, &format!("{}–{}", MIN_DURATION_MS / 1000, MAX_DURATION_MS / 1000), fx, y, short_w);
            y += row;
            label("Mínimo", ID_AL_MIN_LABEL, x0, y, label_w);
            edit(ID_AL_MIN, "0 = siempre", fx, y, short_w);
            y += row + gap;
            let (b1, b2, b3) = (self.px(130), self.px(160), self.px(150));
            place(theme::button(hwnd, "Vista previa", ID_AL_PREVIEW, Style::Neutral, None), x0, y, b1, btn);
            place(theme::button(hwnd, "Probar en el lienzo", ID_AL_TEST, Style::Neutral, None), x0 + b1 + gap, y, b2, btn);
            place(theme::button(hwnd, "Volver a lo de serie", ID_AL_RESET, Style::Neutral, None), x0 + b1 + b2 + 2 * gap, y, b3, btn);
            let sx = x0 + b1 + b2 + b3 + 3 * gap;
            let sound = place(theme::button(hwnd, "Sonido", ID_AL_PREVIEW_SOUND, Style::Toggle, None), sx, y + (btn - field) / 2, cw - pad - sx, field);
            theme::set_on(sound, !self.alerts_preview_muted);
            y += btn + gap;
            // Hueco de la vista previa: hasta que arranca (o si falla) dice por qué está vacío.
            place(child(hwnd, w!("STATIC"), "Cargando la vista previa…", WINDOW_STYLE(0x201), ID_AL_PREVIEW_BOX), x0, y, pw, ph);
            self.alerts_preview_rect = (x0, y, pw, ph);
            // Lo común a todas y los botones de abajo.
            let y = ch - pad - btn - gap - row;
            label("Pausa entre alertas (s)", 0, pad, y, tab_w + pad + label_w);
            edit(ID_AL_GAP, "0–10", fx, y, short_w);
            let _ = SetWindowTextW(item(hwnd, ID_AL_GAP), &HSTRING::from(secs_text(self.alerts_draft.gap_ms)));
            let by = ch - pad - btn;
            let aw = self.px(170);
            place(theme::button(hwnd, "Añadir a la escena", ID_AL_ADD, Style::Neutral, None), pad, by, aw, btn);
            place(theme::button(hwnd, "Probar todas en el lienzo", ID_AL_TEST_ALL, Style::Neutral, None), pad + aw + gap, by, self.px(200), btn);
            // Sin servidor local (puerto ocupado) no hay dónde enseñarlas.
            place(theme::button(hwnd, "Vaciar la cola", ID_AL_CLEAR, Style::Neutral, None), pad + aw + gap + self.px(200) + gap, by, self.px(130), btn);
            for id in [ID_AL_TEST, ID_AL_ADD, ID_AL_TEST_ALL, ID_AL_CLEAR] {
                let _ = EnableWindow(item(hwnd, id), has_overlay);
            }
            place(theme::button(hwnd, "Guardar", ID_AL_SAVE, Style::Primary, None), cw - pad - self.px(232), by, self.px(112), btn);
            place(theme::button(hwnd, "Cancelar", ID_AL_CANCEL, Style::Neutral, None), cw - pad - self.px(112), by, self.px(112), btn);
            theme::dark_window(hwnd);
            let _ = EnumChildWindows(Some(hwnd), Some(set_font_proc), LPARAM(self.font.0 as isize));
            self.alerts_hwnd = Some(hwnd);
            self.load_alert_kind(hwnd);
            let _ = PostMessageW(Some(hwnd), WM_AL_OPEN_PREVIEW, WPARAM(0), LPARAM(0));
        }
    }

    /// Arranca la vista previa (su propio WebView2) y enseña el tipo elegido.
    fn open_alert_preview(&mut self, dlg: HWND) {
        let Some(o) = &self.overlay else {
            set_text(item(dlg, ID_AL_PREVIEW_BOX), &crate::i18n::t("Sin vista previa: el servidor local de alertas no arrancó"));
            return;
        };
        let url = format!("{}{}", o.preview_url(), if self.alerts_preview_muted { "&mute=1" } else { "" });
        let (x, y, w, h) = self.alerts_preview_rect;
        let zoom = w as f64 / self.engine.config().video.width.max(1) as f64;
        match crate::web::EmbeddedView::open(dlg, (x, y, w, h), &url, zoom, PREVIEW_BG, item(dlg, ID_AL_PREVIEW_BOX)) {
            Ok(v) => {
                self.alerts_preview = Some(v);
                // Primera alerta cuando la página ya ha cargado (WebView2 tarda en arrancar).
                self.alerts_preview_pending = Some(Instant::now());
            }
            Err(e) => {
                log::warn!("vista previa de alertas: {e:#}");
                set_text(item(dlg, ID_AL_PREVIEW_BOX), &crate::i18n::t("Sin vista previa: WebView2 no arrancó (mira el registro)"));
            }
        }
    }

    /// La alerta del tipo elegido en la vista previa (con lo que hay escrito, sin guardar).
    fn show_alert_preview(&mut self, dlg: HWND) -> Result<()> {
        self.read_alert_kind(dlg)?;
        if let (Some(o), Some(_)) = (&self.overlay, &self.alerts_preview) {
            o.preview_alert(&self.alerts_draft, AlertKind::ALL[self.alerts_kind]);
        }
        Ok(())
    }

    /// Cada vuelta del bucle: la primera alerta de la vista previa, cuando la página ya cargó.
    pub(super) fn tick_alert_preview(&mut self) {
        if let (Some(t), Some(dlg)) = (self.alerts_preview_pending, self.alerts_hwnd)
            && t.elapsed().as_millis() > 2500
        {
            self.alerts_preview_pending = None;
            let _ = self.show_alert_preview(dlg);
        }
    }

    /// Rellena los campos con el tipo elegido.
    fn load_alert_kind(&self, dlg: HWND) {
        let k = AlertKind::ALL[self.alerts_kind];
        let st = self.alerts_draft.style(k);
        let english = crate::i18n::is_english();
        for i in 0..AlertKind::ALL.len() {
            let h = item(dlg, ID_AL_TAB + i as i32);
            theme::set_style(h, if i == self.alerts_kind { Style::Primary } else { Style::Neutral });
            unsafe {
                let _ = InvalidateRect(Some(h), None, false);
            }
        }
        let enabled = item(dlg, ID_AL_ENABLED);
        theme::set_on(enabled, st.enabled);
        let text = st.text.clone().filter(|t| !t.trim().is_empty()).unwrap_or_else(|| k.default_text(english).to_owned());
        let put = |id: i32, v: &str| unsafe {
            let _ = SetWindowTextW(item(dlg, id), &HSTRING::from(v));
        };
        put(ID_AL_TEXT, &text);
        put(ID_AL_IMAGE, st.image.as_deref().unwrap_or(""));
        put(ID_AL_SOUND, st.sound.as_deref().unwrap_or(""));
        put(ID_AL_VOLUME, &st.volume.to_string());
        put(ID_AL_DURATION, &secs_text(st.duration_ms));
        let what = k.amount_name();
        put(ID_AL_MIN, &what.map(|_| st.min_amount.to_string()).unwrap_or_default());
        let min_label = match what {
            Some(w) => crate::i18n::t(&format!("Mínimo de {}", crate::i18n::t(w))).into_owned(),
            None => crate::i18n::t("Mínimo").into_owned(),
        };
        put(ID_AL_MIN_LABEL, &min_label);
        unsafe {
            let show = if what.is_some() { SW_SHOW } else { SW_HIDE };
            let _ = ShowWindow(item(dlg, ID_AL_MIN), show);
            let _ = ShowWindow(item(dlg, ID_AL_MIN_LABEL), show);
            let _ = InvalidateRect(Some(enabled), None, false);
        }
    }

    /// Pasa los campos del tipo elegido (y la pausa) al borrador; dice qué está mal.
    fn read_alert_kind(&mut self, dlg: HWND) -> Result<()> {
        let text = |id: i32| get_text(item(dlg, id));
        let k = AlertKind::ALL[self.alerts_kind];
        let form = KindForm {
            enabled: theme::is_on(item(dlg, ID_AL_ENABLED)),
            text: text(ID_AL_TEXT),
            image: text(ID_AL_IMAGE),
            sound: text(ID_AL_SOUND),
            volume: text(ID_AL_VOLUME),
            duration: text(ID_AL_DURATION),
            min: text(ID_AL_MIN),
        };
        form.apply(&mut self.alerts_draft, k, crate::i18n::is_english())?;
        self.alerts_draft.gap_ms = parse_secs(&text(ID_AL_GAP)).filter(|ms| *ms <= 10_000).ok_or_else(|| anyhow::anyhow!("pon una pausa entre 0 y 10 segundos"))?;
        Ok(())
    }

    /// Un botón de la ventana de alertas.
    fn alerts_command(&mut self, dlg: HWND, id: i32) {
        let result: Result<()> = (|| {
            match id {
                _ if (ID_AL_TAB..ID_AL_TAB + AlertKind::ALL.len() as i32).contains(&id) => {
                    self.read_alert_kind(dlg)?;
                    self.alerts_kind = (id - ID_AL_TAB) as usize;
                    self.load_alert_kind(dlg);
                    self.show_alert_preview(dlg)?;
                }
                ID_AL_PREVIEW => self.show_alert_preview(dlg)?,
                ID_AL_PREVIEW_SOUND => {
                    self.alerts_preview_muted = !theme::is_on(item(dlg, ID_AL_PREVIEW_SOUND));
                    if let Some(o) = &self.overlay {
                        o.preview_mute(self.alerts_preview_muted);
                    }
                }
                ID_AL_IMAGE_PICK | ID_AL_SOUND_PICK => {
                    let image = id == ID_AL_IMAGE_PICK;
                    let Some(path) = pick_file(dlg, if image { IMAGE_FILTER } else { SOUND_FILTER }) else { return Ok(()) };
                    let k = AlertKind::ALL[self.alerts_kind];
                    let rel = crate::alerts::import_media(&crate::config::config_dir(), k, std::path::Path::new(&path))?;
                    unsafe {
                        let _ = SetWindowTextW(item(dlg, if image { ID_AL_IMAGE } else { ID_AL_SOUND }), &HSTRING::from(rel));
                    }
                    self.show_alert_preview(dlg)?;
                }
                ID_AL_IMAGE_CLEAR | ID_AL_SOUND_CLEAR => unsafe {
                    let _ = SetWindowTextW(item(dlg, if id == ID_AL_IMAGE_CLEAR { ID_AL_IMAGE } else { ID_AL_SOUND }), w!(""));
                },
                ID_AL_RESET => {
                    let k = AlertKind::ALL[self.alerts_kind];
                    *self.alerts_draft.style_mut(k) = AlertsConfig::default().style(k).clone();
                    self.load_alert_kind(dlg);
                    self.show_alert_preview(dlg)?;
                }
                ID_AL_TEST | ID_AL_TEST_ALL => {
                    self.read_alert_kind(dlg)?;
                    if let Some(o) = &self.overlay {
                        if id == ID_AL_TEST {
                            o.test_alert_with(&self.alerts_draft, AlertKind::ALL[self.alerts_kind]);
                        } else {
                            for k in AlertKind::ALL {
                                o.test_alert_with(&self.alerts_draft, k);
                            }
                        }
                    }
                }
                ID_AL_ADD => self.add_alerts_source()?,
                ID_AL_CLEAR => {
                    if let Some(o) = &self.overlay {
                        o.clear_alerts();
                    }
                }
                ID_AL_SAVE => {
                    self.read_alert_kind(dlg)?;
                    let draft = self.alerts_draft.clone();
                    self.engine.update_config(|c| c.alerts = draft)?;
                    self.sync_alerts();
                    unsafe {
                        let _ = DestroyWindow(dlg);
                    }
                }
                ID_AL_CANCEL => unsafe {
                    let _ = DestroyWindow(dlg);
                },
                _ => {}
            }
            Ok(())
        })();
        if let Err(e) = result {
            message_box(dlg, &format!("{e:#}"));
        }
    }
}

pub(super) unsafe extern "system" fn alerts_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut App;
        match msg {
            WM_COMMAND if !p.is_null() && hiword(wparam.0) as u32 == BN_CLICKED => {
                (*p).alerts_command(hwnd, loword(wparam.0) as i32);
                LRESULT(0)
            }
            WM_AL_OPEN_PREVIEW if !p.is_null() => {
                (*p).open_alert_preview(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => {
                if !p.is_null() {
                    (*p).alerts_hwnd = None;
                    (*p).alerts_preview = None;
                    (*p).alerts_preview_pending = None;
                }
                LRESULT(0)
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_DRAWITEM => dialog_colors(msg, wparam, lparam),
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form() -> KindForm {
        KindForm { enabled: true, text: String::new(), image: String::new(), sound: String::new(), volume: "70".into(), duration: "6".into(), min: String::new() }
    }

    #[test]
    fn segundos() {
        assert_eq!((parse_secs("2,5"), parse_secs("6 s"), parse_secs("0.8"), parse_secs("x"), parse_secs("-1")), (Some(2500), Some(6000), Some(800), None, None));
    }

    #[test]
    fn campos_de_la_ventana() {
        let mut cfg = AlertsConfig::default();
        // Vacío o igual que el de serie: sin texto propio; rutas con espacios, recortadas.
        let f = KindForm { text: AlertKind::Bits.default_text(false).into(), image: "  alertas\\bits-a.gif ".into(), min: "100".into(), duration: "7,5".into(), ..form() };
        f.apply(&mut cfg, AlertKind::Bits, false).unwrap();
        let b = &cfg.bits;
        assert_eq!((b.text.as_deref(), b.image.as_deref(), b.sound.as_deref(), b.min_amount, b.duration_ms), (None, Some("alertas\\bits-a.gif"), None, 100, 7500));
        let f = KindForm { enabled: false, text: "Hola {usuario}".into(), volume: "0 %".into(), min: "50".into(), ..form() };
        f.apply(&mut cfg, AlertKind::Follow, false).unwrap();
        // Los seguidores no tienen mínimo: se ignora.
        assert_eq!((cfg.follow.enabled, cfg.follow.text.as_deref(), cfg.follow.volume, cfg.follow.min_amount), (false, Some("Hola {usuario}"), 0, 0));
        for bad in [
            KindForm { volume: "101".into(), ..form() },
            KindForm { duration: "1".into(), ..form() },
            KindForm { duration: "61".into(), ..form() },
            KindForm { min: "x".into(), ..form() },
        ] {
            assert!(bad.apply(&mut cfg, AlertKind::Raid, false).is_err());
        }
    }
}
