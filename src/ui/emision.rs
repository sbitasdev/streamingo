//! Emitir y grabar: barra de estado, botones, grabación en su hilo, ventana de claves y
//! destinos, y ventana de Ajustes.

use super::*;
use crate::obsws::PasswordFrom;

const ID_KEY_EDIT: i32 = 500;
const ID_KEY_URL: i32 = 600;
const ID_KEY_ON: i32 = 700;
const ID_KEY_SAVE: i32 = 800;
const ID_KEY_CANCEL: i32 = 801;
const ID_KEY_ADD: i32 = 802;
const ID_KEY_VERT: i32 = 1200;
const ID_KEY_DEL: i32 = 1300;
const ID_KEY_TEST: i32 = 803;
// Ventana de Ajustes.
const ID_SET_RES: i32 = 1100;
const ID_SET_REC_VERT: i32 = 1120;
const ID_SET_REC_NOLIVE: i32 = 1121;
const ID_SET_DELAY: i32 = 1122;
const ID_SET_TRACKS: i32 = 1123;
const ID_SET_CODEC: i32 = 1124;
const ID_SET_REC_CODEC: i32 = 1125;
const ID_SET_REC_KBPS: i32 = 1126;
const ID_SET_LANG: i32 = 1127;
const ID_SET_REMOTE: i32 = 1128;
const ID_SET_FPS: i32 = 1101;
const ID_SET_VKBPS: i32 = 1102;
const ID_SET_ADAPTIVE: i32 = 1103;
const ID_SET_FADE: i32 = 1104;
const ID_SET_AKBPS: i32 = 1105;
const ID_SET_FOLDER: i32 = 1106;
const ID_SET_BROWSE: i32 = 1107;
const ID_SET_REPLAY: i32 = 1108;
const ID_SET_REPLAY_AUTO: i32 = 1109;
const ID_SET_JSON: i32 = 1110;
const ID_SET_SAVE: i32 = 1111;
const ID_SET_CANCEL: i32 = 1112;
const ID_SET_VRES: i32 = 1113;
const ID_SET_VKBPS2: i32 = 1114;

fn remote_label(on: bool) -> &'static str {
    if on { "Encendido" } else { "Apagado" }
}

/// Copia un texto con la ayuda de un cuadro de texto que no se ve.
fn copy_text(owner: HWND, text: &str) {
    unsafe {
        let e = child(owner, w!("EDIT"), "", WINDOW_STYLE(ES_AUTOHSCROLL as u32), 0);
        let _ = ShowWindow(e, SW_HIDE);
        let _ = SetWindowTextW(e, &HSTRING::from(text));
        SendMessageW(e, windows::Win32::UI::Controls::EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
        SendMessageW(e, WM_COPY, None, None);
        let _ = DestroyWindow(e);
    }
}

/// Por qué de pronto hace falta contraseña, y qué hacer con un mando que no la manda.
pub(super) fn remote_explanation(from: PasswordFrom) -> &'static str {
    match from {
        PasswordFrom::Obs | PasswordFrom::ObsAuthOff => {
            "Streamingo pide ahora la contraseña de OBS a los mandos externos (el deck del móvil y otros programas), aunque en OBS esté desactivada: sin ella, una página web abierta en tu navegador podía controlar tu directo.\n\nSi tu mando deja de conectar: abre OBS, ve a Herramientas → Ajustes del servidor WebSocket, marca «Habilitar autenticación» y guarda. Después cierra OBS y vuelve a abrir Streamingo y el mando.\n\nSi no usas ninguno, puedes apagarlo en Ajustes → Mando externo."
        }
        PasswordFrom::Own | PasswordFrom::Temporary => {
            "Streamingo pide ahora una contraseña a los mandos externos (el deck del móvil y otros programas): sin ella, una página web abierta en tu navegador podía controlar tu directo. Como en OBS no había ninguna, se ha creado una.\n\nSi usas un mando, escríbele esa contraseña: puedes verla y copiarla en Ajustes → Mando externo. Si tu mando la lee de OBS, ponle una en OBS (Herramientas → Ajustes del servidor WebSocket, con «Habilitar autenticación») y vuelve a abrir Streamingo: usará esa.\n\nSi no usas ninguno, puedes apagarlo ahí mismo."
        }
    }
}

/// Lo que la barra de estado tiene que decir de los fallos del motor. Los graves (imagen
/// congelada, destino caído, grabación parada) van primero y con `theme::ALERT`, para que se
/// vean aunque la barra no quepa; el porqué va detrás, en texto normal.
pub(super) fn alert_parts(gpu_lost: Option<&str>, dests_down: &[(String, String)], recording_failure: Option<&str>, audio_failing: &[(String, String)]) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(why) = gpu_lost {
        out.push(format!("{}IMAGEN CONGELADA: recuperando la gráfica", theme::ALERT));
        out.push(format!("se perdió la gráfica ({why}); el audio y la emisión siguen. Si no vuelve en unos segundos, reinicia Streamingo"));
    }
    for (name, why) in dests_down {
        out.push(format!("{}{name} CAÍDO", theme::ALERT));
        out.push(format!("{name}: {why}"));
    }
    if let Some(why) = recording_failure {
        out.push(format!("{}GRABACIÓN PARADA", theme::ALERT));
        out.push(format!("el archivo vale hasta aquí: {why}"));
    }
    for (name, why) in audio_failing {
        out.push(format!("«{name}» sin señal, reintentando ({why})"));
    }
    out
}

impl App {
    pub(super) fn update_status(&self) {
        let e = &self.engine;
        let st = e.stats();
        let statuses = e.stream_statuses();
        let dests_down: Vec<(String, String)> = statuses.iter().filter_map(|d| d.failure.lock().clone().map(|f| (d.name.clone(), f))).collect();
        // Solo los dispositivos: que un programa o las fuentes web no suenen porque no están
        // abiertos es lo normal, no un fallo.
        let cfg = e.config();
        let is_device = |name: &str| cfg.audio.inputs.iter().any(|i| i.name == name && matches!(i.kind, crate::config::AudioKind::Mic { .. } | crate::config::AudioKind::Desktop));
        let audio_failing: Vec<(String, String)> = e.audio_input_status().into_iter().filter(|a| is_device(&a.name)).filter_map(|a| a.failure.map(|f| (a.name, f))).collect();
        let names: Vec<String> = audio_failing.iter().map(|(n, _)| n.clone()).collect();
        if *self.audio_failing.borrow() != names {
            *self.audio_failing.borrow_mut() = names;
            self.redraw_audio_labels();
        }
        let recording_failure = e.recording_failure();
        let alerts = alert_parts(e.gpu_lost().as_deref(), &dests_down, recording_failure.as_deref(), &audio_failing);
        let mut parts = if e.studio_mode() {
            vec![format!("MODO ESTUDIO · en directo: {} · vista previa: {}", e.program_scene(), e.current_scene()), format!("{:.0} fps", st.fps)]
        } else {
            vec![format!("Escena: {}", e.current_scene()), format!("{:.0} fps", st.fps)]
        };
        parts.splice(0..0, alerts);
        if let Some(cpu) = self.cpu.borrow_mut().sample() {
            self.last_cpu.set(Some(cpu));
            parts.push(format!("CPU {cpu:.1} %"));
        }
        if let Some(t) = &self.conn_test {
            parts.push(format!("PRUEBA DE CONEXIÓN (no sale en directo) · {} s", crate::conntest::LIVE_SECS.saturating_sub(t.live_secs)));
            if st.video_kbps > 0 {
                parts.push(format!("vídeo {} kbps", st.video_kbps));
            }
        } else if let Some(since) = e.stream_since() {
            let s = since.elapsed().as_secs();
            parts.push(format!("EN DIRECTO {:02}:{:02}:{:02}{}", s / 3600, s / 60 % 60, s % 60, if e.is_streaming_vertical() { " + 9:16" } else { "" }));
            let delay = e.config().stream_delay_secs;
            if let Some(left) = e.stream_delay_remaining() {
                let l = left.as_secs() + 1;
                parts.push(format!("con retardo de {}:{:02}: empieza a verse en {}:{:02}", delay / 60, delay % 60, l / 60, l % 60));
            } else if delay > 0 {
                parts.push(format!("retardo {}:{:02}", delay / 60, delay % 60));
            }
            for d in &statuses {
                if d.failure.lock().is_some() {
                    continue; // ya sale arriba como CAÍDO
                }
                let state = match &*d.state.lock() {
                    DestState::Live => "en directo".to_string(),
                    DestState::Connecting => "conectando…".to_string(),
                    DestState::Reconnecting { attempt, .. } => format!("reconectando ({attempt})"),
                    DestState::Stopped => "parado".to_string(),
                };
                let dropped = d.dropped_frames.load(Ordering::Relaxed);
                parts.push(format!("{}: {state}{}", d.name, if dropped > 0 { format!(", {dropped} perdidos") } else { String::new() }));
            }
            if st.video_kbps > 0 && st.video_kbps < st.video_target_kbps {
                parts.push(format!("conexión lenta: vídeo a {} de {} kbps", st.video_kbps, st.video_target_kbps));
            } else if st.video_kbps > 0 {
                parts.push(format!("vídeo {} kbps", st.video_kbps));
            }
        }
        if e.is_replay_active() {
            parts.push("REPETICIÓN lista".into());
        }
        // El resultado del informe se queda 2 minutos tras parar (y se va al volver a emitir).
        if let Some((at, note)) = &self.report_note
            && at.elapsed() < std::time::Duration::from_secs(120)
            && e.stream_since().is_none()
        {
            parts.push(note.clone());
        }
        if let Some(d) = e.record_duration().filter(|_| recording_failure.is_none()) {
            let s = d.as_secs();
            let what = if e.is_recording_paused() { "GRABACIÓN EN PAUSA" } else { "GRABANDO" };
            parts.push(format!("{what} {:02}:{:02}{}", s / 60, s % 60, if e.is_recording_vertical() { " + 9:16" } else { "" }));
        }
        if let Some(sel) = self.preview.as_ref().and_then(|p| p.selected) {
            let cfg = e.config();
            if let Some(it) = cfg.scene(&cfg.current_scene).and_then(|s| s.items.get(sel))
                && let Some(err) = e.source_error(&it.source)
            {
                parts.push(format!("«{}» no se ve: {err}", it.source));
            }
        }
        for e in &self.hotkey_errors {
            parts.push(e.clone());
        }
        if st.encoder_dropped > 0 {
            parts.push(format!("{} frames perdidos en el codificador", st.encoder_dropped));
        }
        match &*self.update.lock() {
            UpdateState::Working(m) => parts.push(format!("Actualizando: {m}")),
            UpdateState::Ready(tag, _) if e.is_streaming() || e.is_recording() => parts.push(format!("{tag} lista: se instalará al terminar la emisión y la grabación")),
            UpdateState::Failed(m) => parts.push(format!("No se pudo actualizar: {m}")),
            _ => {}
        }
        set_text(item(self.hwnd, ID_STATUS), &parts.join(theme::STATUS_SEP));
        self.update_buttons();
    }

    /// Texto, color e icono de Emitir y Grabar según el estado del motor.
    pub(super) fn update_buttons(&self) {
        self.update_transition_buttons();
        let e = &self.engine;
        let (stream, record) = (item(self.hwnd, ID_STREAM), item(self.hwnd, ID_RECORD));
        let live = e.is_streaming();
        set_text(stream, if live { "Terminar emisión" } else { "Iniciar emisión" });
        theme::set_style(stream, if live { Style::Danger } else { Style::Primary });
        theme::set_icon(stream, Some(if live { theme::ICON_STOP } else { theme::ICON_STREAM }));
        if let Some(job) = &self.record_job {
            set_text(record, if job.starting { "Preparando grabación…" } else { "Guardando grabación…" });
            unsafe {
                let _ = EnableWindow(record, false);
            }
            return;
        }
        unsafe {
            let _ = EnableWindow(record, true);
        }
        let rec = e.is_recording();
        set_text(record, if rec { "Parar grabación" } else { "Grabar" });
        theme::set_style(record, if rec { Style::Danger } else { Style::Record });
        theme::set_icon(record, Some(if rec { theme::ICON_STOP } else { theme::ICON_RECORD }));
    }

    /// Grabar o parar en un hilo aparte; el botón queda desactivado hasta que termina.
    pub(super) fn toggle_record(&mut self, from_hotkey: bool) -> Result<()> {
        if self.record_job.is_some() {
            return Ok(()); // ya hay uno en marcha: no se pulsa dos veces
        }
        let engine = self.engine.clone();
        let starting = !engine.is_recording();
        let thread = std::thread::Builder::new().name("grabar".into()).spawn(move || if starting { engine.start_recording().map(Some) } else { Ok(engine.stop_recording()) })?;
        self.record_job = Some(RecordJob { starting, from_hotkey, thread });
        let record = item(self.hwnd, ID_RECORD);
        set_text(record, if starting { "Preparando grabación…" } else { "Guardando grabación…" });
        unsafe {
            let _ = EnableWindow(record, false);
        }
        Ok(())
    }

    /// Recoge el resultado del hilo de grabar o parar.
    pub(super) fn finish_record_job(&mut self) {
        let Some(job) = self.record_job.take() else { return };
        let result = job.thread.join().unwrap_or_else(|_| Err(anyhow::anyhow!("el hilo de grabación falló")));
        match result {
            Ok(Some(p)) if !job.starting => self.flash(&format!("Grabación guardada en {p}")),
            Ok(_) => {}
            Err(e) if job.from_hotkey => self.flash(&format!("Grabar: {e:#}")),
            Err(e) => message_box(self.hwnd, &format!("{e:#}")),
        }
    }

    pub(super) fn open_keys(&mut self) {
        if let Some(h) = self.keys_hwnd {
            unsafe {
                let _ = SetForegroundWindow(h);
            }
            return;
        }
        let cfg = self.engine.config();
        let rows = cfg.destinations.len() as i32;
        // Todo se coloca en coordenadas del área cliente; la ventana se agranda después para
        // incluir el borde y la barra de título (antes se cortaban el texto y el botón).
        let (pad, gap, field) = (self.px(16), self.px(8), self.px(26));
        let (cw, label_w) = (self.px(660), self.px(170));
        let intro_h = self.px(40);
        let row_h = 2 * field + gap + self.px(14);
        let ch = pad + intro_h + gap + rows * row_h + self.px(32) + pad;
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU;
        let mut outer = RECT { left: 0, top: 0, right: cw, bottom: ch };
        unsafe {
            let _ = AdjustWindowRectEx(&mut outer, style, false, WS_EX_DLGMODALFRAME);
        }
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_DLGMODALFRAME,
                w!("StreamingoKeys"),
                &tw("Claves y destinos"),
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
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, self as *mut App as isize);
            let secrets = Secrets::load().unwrap_or_default();
            let mk = |class: PCWSTR, text: &str, style: WINDOW_STYLE, id: i32, x: i32, y: i32, w: i32, h: i32| {
                let c = child(hwnd, class, text, style, id);
                let _ = MoveWindow(c, x, y, w, h, true);
                c
            };
            mk(
                w!("STATIC"),
                "Las claves se guardan cifradas con tu usuario de Windows y nunca se muestran. Deja un campo de clave vacío para no cambiarla. «9:16»: ese destino recibe la emisión vertical.",
                WINDOW_STYLE(0),
                0,
                pad,
                pad,
                cw - 2 * pad,
                intro_h,
            );
            let fx = pad + label_w + gap;
            let fw = cw - fx - pad;
            for (i, d) in cfg.destinations.iter().enumerate() {
                let i = i as i32;
                let y = pad + intro_h + gap + i * row_h;
                let on = theme::button(hwnd, &d.name, ID_KEY_ON + i, Style::Toggle, None);
                let _ = MoveWindow(on, pad, y, label_w, field, true);
                theme::set_on(on, d.enabled);
                // A la derecha: si recibe la emisión vertical, y quitar el destino.
                let side = self.px(84);
                theme::dark_edit(mk(w!("EDIT"), &d.url, WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32), ID_KEY_URL + i, fx, y, fw - side - gap, field));
                let vert = theme::button(hwnd, "9:16", ID_KEY_VERT + i, Style::Toggle, None);
                let _ = MoveWindow(vert, cw - pad - side, y, side, field, true);
                theme::set_on(vert, d.vertical);
                let del = theme::button(hwnd, "Quitar", ID_KEY_DEL + i, Style::Neutral, None);
                let _ = MoveWindow(del, cw - pad - side, y + field + gap, side, field, true);
                let ky = y + field + gap;
                let hint = match secrets.has(&d.name) {
                    true if secrets.stream_key(&d.name, &d.url).is_ok() => "Clave guardada ✓",
                    true => "De otro servidor",
                    false => "Sin clave",
                };
                mk(w!("STATIC"), hint, WINDOW_STYLE(0x200) /* SS_CENTERIMAGE */, 0, pad + self.px(46), ky, label_w - self.px(46), field);
                let key = mk(w!("EDIT"), "", WS_BORDER | WINDOW_STYLE((ES_PASSWORD | ES_AUTOHSCROLL) as u32), ID_KEY_EDIT + i, fx, ky, fw - side - gap, field);
                theme::dark_edit(key);
                let cue: Vec<u16> =
                    crate::i18n::t(if secrets.has(&d.name) { "escribe otra clave para cambiarla" } else { "pega aquí la clave de emisión" }).encode_utf16().chain([0]).collect();
                SendMessageW(key, EM_SETCUEBANNER, Some(WPARAM(1)), Some(LPARAM(cue.as_ptr() as isize)));
            }
            let by = ch - pad - self.px(32);
            let add = theme::button(hwnd, "Añadir destino…", ID_KEY_ADD, Style::Neutral, None);
            let _ = MoveWindow(add, pad, by, self.px(170), self.px(32), true);
            let test = theme::button(hwnd, "Probar conexión", ID_KEY_TEST, Style::Neutral, None);
            let _ = MoveWindow(test, pad + self.px(170) + gap, by, self.px(160), self.px(32), true);
            let save = theme::button(hwnd, "Guardar", ID_KEY_SAVE, Style::Primary, None);
            let _ = MoveWindow(save, cw - pad - self.px(232), by, self.px(112), self.px(32), true);
            let cancel = theme::button(hwnd, "Cancelar", ID_KEY_CANCEL, Style::Neutral, None);
            let _ = MoveWindow(cancel, cw - pad - self.px(112), by, self.px(112), self.px(32), true);
            theme::dark_window(hwnd);
            let _ = EnumChildWindows(Some(hwnd), Some(set_font_proc), LPARAM(self.font.0 as isize));
            self.keys_hwnd = Some(hwnd);
            self.keys_shown = shown_destinations(&cfg);
        }
    }

    pub(super) fn open_settings(&mut self) {
        if let Some(h) = self.settings_hwnd {
            unsafe {
                let _ = SetForegroundWindow(h);
            }
            return;
        }
        let form = crate::settings::Form::of(&self.engine.config());
        let (pad, gap, field) = (self.px(16), self.px(8), self.px(26));
        let (cw, label_w) = (self.px(600), self.px(230));
        let fx = pad + label_w + gap;
        let fw = cw - fx - pad;
        // Filas: (título de sección | etiqueta + campo | interruptor).
        enum Row<'a> {
            Section(&'a str),
            Field(&'a str, i32, &'a str, &'a str),
            Toggle(&'a str, i32, bool),
            Folder(&'a str),
            /// Un botón que abre un menú de opciones (los códecs).
            Choice(&'a str, i32, String),
        }
        let language = crate::i18n::CHOICES.iter().find(|(code, _)| code.map(str::to_owned) == self.engine.config().language).map_or(crate::i18n::CHOICES[0].1, |c| c.1);
        let rows = [
            Row::Section("GENERAL"),
            Row::Choice("Idioma", ID_SET_LANG, language.to_owned()),
            Row::Choice("Mando externo (obs-websocket)", ID_SET_REMOTE, remote_label(self.engine.config().obs_websocket).to_owned()),
            Row::Section("VÍDEO"),
            Row::Field("Resolución del lienzo", ID_SET_RES, &form.resolution, "1920x1080, 1280x720…"),
            Row::Field("Fotogramas por segundo", ID_SET_FPS, &form.fps, "30 o 60"),
            Row::Field("Bitrate de vídeo (kbps)", ID_SET_VKBPS, &form.video_kbps, "Twitch admite hasta 6000"),
            Row::Choice("Códec de la emisión", ID_SET_CODEC, form.codec.label().to_owned()),
            Row::Toggle("Bajar el bitrate si la conexión no da abasto", ID_SET_ADAPTIVE, form.adaptive),
            Row::Field("Retardo de la emisión (s)", ID_SET_DELAY, &form.stream_delay, "0 = sin retardo; contra el stream sniping"),
            Row::Field("Transición entre escenas (ms)", ID_SET_FADE, &form.transition_ms, "0 = corte seco"),
            Row::Section("EMISIÓN VERTICAL (9:16)"),
            Row::Field("Resolución vertical", ID_SET_VRES, &form.vertical_resolution, "1080x1920"),
            Row::Field("Bitrate vertical (kbps)", ID_SET_VKBPS2, &form.vertical_kbps, "se suma a la subida"),
            Row::Section("AUDIO"),
            Row::Field("Bitrate de audio (kbps)", ID_SET_AKBPS, &form.audio_kbps, "160 está bien"),
            Row::Section("GRABACIÓN"),
            Row::Folder(&form.folder),
            Row::Choice("Códec de la grabación", ID_SET_REC_CODEC, crate::settings::record_codec_label(form.record_codec)),
            Row::Field("Bitrate de la grabación (kbps)", ID_SET_REC_KBPS, &form.record_kbps, "vacío = igual que la emisión"),
            Row::Field("Repetición instantánea (s)", ID_SET_REPLAY, &form.replay_secs, "segundos que guarda"),
            Row::Toggle("Activar la repetición al empezar a emitir", ID_SET_REPLAY_AUTO, form.replay_with_stream),
            Row::Toggle("Grabar también la vertical (9:16), en otro archivo", ID_SET_REC_VERT, form.record_vertical),
            Row::Toggle("Grabar sin lo marcado «solo en directo» (la música)", ID_SET_REC_NOLIVE, form.record_without_live_only),
            Row::Toggle("Grabar además cada audio en su pista (para editar)", ID_SET_TRACKS, form.separate_tracks),
        ];
        let section_h = self.px(30);
        let row_h = |r: &Row| match r {
            Row::Section(_) => section_h,
            _ => field + gap,
        };
        let me = self as *mut App as isize;
        let note_h = self.px(36);
        let ch = pad + rows.iter().map(row_h).sum::<i32>() + note_h + gap + self.px(32) + pad;
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU;
        let mut outer = RECT { left: 0, top: 0, right: cw, bottom: ch };
        unsafe {
            let _ = AdjustWindowRectEx(&mut outer, style, false, WS_EX_DLGMODALFRAME);
            let hwnd = CreateWindowExW(
                WS_EX_DLGMODALFRAME,
                w!("StreamingoSettings"),
                w!("Ajustes"),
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
            let edit = |id: i32, text: &str, cue: &str, x: i32, y: i32, w: i32| {
                let e = place(child(hwnd, w!("EDIT"), text, WS_BORDER | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32), id), x, y, w, field);
                theme::dark_edit(e);
                let cue: Vec<u16> = crate::i18n::t(cue).encode_utf16().chain([0]).collect();
                SendMessageW(e, EM_SETCUEBANNER, Some(WPARAM(1)), Some(LPARAM(cue.as_ptr() as isize)));
            };
            // SS_CENTERIMAGE: texto centrado en vertical con el campo de al lado.
            let label = |text: &str, y: i32| place(child(hwnd, w!("STATIC"), text, WINDOW_STYLE(0x200), 0), pad, y, label_w, field);
            let mut y = pad;
            for row in &rows {
                match row {
                    Row::Section(t) => {
                        place(child(hwnd, w!("STATIC"), t, WINDOW_STYLE(0x200), 0), pad, y + self.px(4), cw - 2 * pad, self.px(22));
                    }
                    Row::Field(l, id, v, cue) => {
                        label(l, y);
                        edit(*id, v, cue, fx, y, fw);
                    }
                    Row::Toggle(l, id, on) => {
                        let t = place(theme::button(hwnd, l, *id, Style::Toggle, None), pad, y, cw - 2 * pad, field);
                        theme::set_on(t, *on);
                    }
                    Row::Choice(l, id, v) => {
                        label(l, y);
                        place(theme::button(hwnd, v, *id, Style::Neutral, None), fx, y, fw, field);
                    }
                    Row::Folder(v) => {
                        label("Carpeta de las grabaciones", y);
                        let bw = self.px(96);
                        edit(ID_SET_FOLDER, v, "", fx, y, fw - bw - gap);
                        place(theme::button(hwnd, "Elegir…", ID_SET_BROWSE, Style::Neutral, None), cw - pad - bw, y, bw, field);
                    }
                }
                y += row_h(row);
            }
            place(
                child(
                    hwnd,
                    w!("STATIC"),
                    "Los cambios de vídeo y audio cuentan desde la próxima emisión o grabación. La resolución necesita reiniciar Streamingo.",
                    WINDOW_STYLE(0),
                    0,
                ),
                pad,
                y,
                cw - 2 * pad,
                note_h,
            );
            let by = ch - pad - self.px(32);
            place(theme::button(hwnd, "Abrir config.json", ID_SET_JSON, Style::Neutral, Some(theme::ICON_EDIT)), pad, by, self.px(170), self.px(32));
            place(theme::button(hwnd, "Guardar", ID_SET_SAVE, Style::Primary, None), cw - pad - self.px(232), by, self.px(112), self.px(32));
            place(theme::button(hwnd, "Cancelar", ID_SET_CANCEL, Style::Neutral, None), cw - pad - self.px(112), by, self.px(112), self.px(32));
            theme::dark_window(hwnd);
            let _ = EnumChildWindows(Some(hwnd), Some(set_font_proc), LPARAM(self.font.0 as isize));
            self.settings_hwnd = Some(hwnd);
        }
    }

    /// Menú de idiomas bajo su botón de Ajustes.
    fn pick_language(&self, dlg: HWND) {
        let button = item(dlg, ID_SET_LANG);
        let mut r = RECT::default();
        unsafe {
            let _ = GetWindowRect(button, &mut r);
        }
        let current = get_text(button);
        let menu = unsafe { CreatePopupMenu() }.unwrap_or_default();
        for (i, (_, label)) in crate::i18n::CHOICES.iter().enumerate() {
            menu_add(menu, 1 + i as u32, label, true);
            if *label == current {
                unsafe {
                    let _ = CheckMenuItem(menu, 1 + i as u32, MF_CHECKED.0);
                }
            }
        }
        let cmd = popup(dlg, menu, (r.left, r.bottom));
        if let Some((_, label)) = crate::i18n::CHOICES.get((cmd as usize).wrapping_sub(1)) {
            set_text(button, label);
        }
    }

    /// Menú del mando externo: encenderlo o apagarlo (cuenta al guardar) y su contraseña.
    fn pick_remote(&mut self, dlg: HWND) {
        const ON: u32 = 1;
        const OFF: u32 = 2;
        const SHOW: u32 = 3;
        const COPY: u32 = 4;
        const RENEW: u32 = 5;
        let button = item(dlg, ID_SET_REMOTE);
        let mut r = RECT::default();
        unsafe {
            let _ = GetWindowRect(button, &mut r);
        }
        let access = match self.remote.access() {
            Ok(a) => a,
            Err(e) => return message_box(dlg, &format!("{e:#}")),
        };
        let own = matches!(access.from, PasswordFrom::Own | PasswordFrom::Temporary);
        let on = get_text(button) == crate::i18n::t(remote_label(true));
        let menu = unsafe { CreatePopupMenu() }.unwrap_or_default();
        menu_add(menu, ON, remote_label(true), true);
        menu_add(menu, OFF, remote_label(false), true);
        unsafe {
            let _ = CheckMenuItem(menu, if on { ON } else { OFF }, MF_CHECKED.0);
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        }
        menu_add(menu, SHOW, "Ver la contraseña…", true);
        menu_add(menu, COPY, "Copiar la contraseña", true);
        menu_add(menu, RENEW, if own { "Crear otra contraseña…" } else { "La contraseña es la de OBS: se cambia en OBS" }, own);
        match popup(dlg, menu, (r.left, r.bottom)) as u32 {
            c @ (ON | OFF) => {
                set_text(button, remote_label(c == ON));
                unsafe {
                    let _ = InvalidateRect(Some(button), None, false);
                }
            }
            SHOW => {
                let from = match access.from {
                    PasswordFrom::Obs => "Es la misma que tiene OBS: los mandos que la leen de OBS ya la saben.",
                    PasswordFrom::ObsAuthOff => {
                        "Es la que tiene OBS, pero OBS tiene la autenticación desactivada y hay mandos que entonces no la mandan. Actívala en OBS: Herramientas → Ajustes del servidor WebSocket."
                    }
                    PasswordFrom::Own => "La ha creado Streamingo y está guardada cifrada. Escríbela en tu mando.",
                    PasswordFrom::Temporary => "No se ha podido guardar: cambiará la próxima vez que abras Streamingo.",
                };
                message_box(dlg, &format!("Dirección: 127.0.0.1\nPuerto: {}\nContraseña: {}\n\n{}", access.port, access.password, from));
            }
            COPY => copy_text(dlg, &access.password),
            RENEW => {
                let sure = "¿Crear otra contraseña? Los mandos que usen la de ahora dejarán de conectar hasta que les pongas la nueva.";
                if unsafe { MessageBoxW(Some(dlg), &tw(sure), w!("Streamingo"), MB_YESNO | MB_ICONQUESTION) } != IDYES {
                    return;
                }
                let renewed = crate::obsws::access(true).and_then(|a| {
                    copy_text(dlg, &a.password);
                    if self.remote.is_on() { self.remote.start(&a) } else { Ok(()) }
                });
                match renewed {
                    Ok(()) => message_box(dlg, "Contraseña nueva creada y copiada: pégala en tu mando."),
                    Err(e) => message_box(dlg, &format!("{e:#}")),
                }
            }
            _ => {}
        }
    }

    /// Enciende o apaga el mando externo según la configuración.
    fn apply_remote(&mut self) {
        if !self.engine.config().obs_websocket {
            return self.remote.stop();
        }
        if self.remote.is_on() {
            return;
        }
        if let Err(e) = crate::obsws::access(false).and_then(|a| self.remote.start(&a)) {
            message_box(self.hwnd, &format!("El mando externo no se ha podido encender: {e:#}"));
        }
    }

    /// Avisa en la barra de estado si un mando no pudo entrar (como mucho cada medio minuto: los
    /// mandos vuelven a probar solos).
    pub(super) fn watch_remote(&mut self) {
        if self.remote.take_rejected() && self.remote_warned.is_none_or(|t| t.elapsed() > std::time::Duration::from_secs(30)) {
            self.remote_warned = Some(Instant::now());
            self.flash("Un mando externo no ha podido entrar: contraseña incorrecta (está en Ajustes → Mando externo)");
        }
    }

    /// Menú de códecs bajo su botón de Ajustes: solo los que la gráfica sabe codificar.
    fn pick_codec(&self, dlg: HWND, id: i32) {
        let button = item(dlg, id);
        let mut r = RECT::default();
        unsafe {
            let _ = GetWindowRect(button, &mut r);
        }
        let current = get_text(button);
        let mut options: Vec<String> = Vec::new();
        if id == ID_SET_REC_CODEC {
            options.push(crate::settings::record_codec_label(None));
        }
        options.extend(self.engine.available_codecs().into_iter().map(|c| c.label().to_owned()));
        let menu = unsafe { CreatePopupMenu() }.unwrap_or_default();
        for (i, o) in options.iter().enumerate() {
            menu_add(menu, 1 + i as u32, o, true);
            if *o == current {
                unsafe {
                    let _ = CheckMenuItem(menu, 1 + i as u32, MF_CHECKED.0);
                }
            }
        }
        if id == ID_SET_CODEC {
            menu_sep(menu);
            menu_add(menu, 0, "Twitch y Kick solo aceptan H.264; HEVC y AV1, YouTube", false);
        }
        let missing: Vec<&str> = crate::config::VideoCodec::ALL.iter().filter(|c| !self.engine.available_codecs().contains(c)).map(|c| c.label()).collect();
        if !missing.is_empty() {
            menu_add(menu, 0, &format!("Tu gráfica no codifica {}", missing.join(" ni ")), false);
        }
        let cmd = popup(dlg, menu, (r.left, r.bottom));
        if let Some(o) = options.get((cmd as usize).wrapping_sub(1)) {
            set_text(button, o);
            unsafe {
                let _ = InvalidateRect(Some(button), None, false);
            }
        }
    }

    fn save_settings(&mut self, dlg: HWND) {
        let text = |id: i32| get_text(item(dlg, id));
        let form = crate::settings::Form {
            resolution: text(ID_SET_RES),
            fps: text(ID_SET_FPS),
            video_kbps: text(ID_SET_VKBPS),
            adaptive: theme::is_on(item(dlg, ID_SET_ADAPTIVE)),
            transition_ms: text(ID_SET_FADE),
            audio_kbps: text(ID_SET_AKBPS),
            vertical_resolution: text(ID_SET_VRES),
            vertical_kbps: text(ID_SET_VKBPS2),
            folder: text(ID_SET_FOLDER),
            replay_secs: text(ID_SET_REPLAY),
            replay_with_stream: theme::is_on(item(dlg, ID_SET_REPLAY_AUTO)),
            record_vertical: theme::is_on(item(dlg, ID_SET_REC_VERT)),
            record_without_live_only: theme::is_on(item(dlg, ID_SET_REC_NOLIVE)),
            stream_delay: text(ID_SET_DELAY),
            separate_tracks: theme::is_on(item(dlg, ID_SET_TRACKS)),
            codec: crate::settings::codec_from_label(&text(ID_SET_CODEC)).unwrap_or_default(),
            record_codec: crate::settings::codec_from_label(&text(ID_SET_REC_CODEC)),
            record_kbps: text(ID_SET_REC_KBPS),
        };
        let mut cfg = self.engine.config().clone();
        let mut restart = match form.apply(&mut cfg) {
            Ok(r) => r,
            Err(e) => return message_box(dlg, &format!("{e:#}")),
        };
        let language = text(ID_SET_LANG);
        let language = crate::i18n::CHOICES.iter().find(|(_, label)| *label == language).and_then(|(code, _)| code.map(str::to_owned));
        if language != cfg.language {
            cfg.language = language;
            restart = true;
        }
        cfg.obs_websocket = text(ID_SET_REMOTE) == crate::i18n::t(remote_label(true));
        if let Err(e) = self.engine.update_config(|c| *c = cfg) {
            return message_box(dlg, &format!("{e:#}"));
        }
        self.apply_remote();
        unsafe {
            let _ = DestroyWindow(dlg);
        }
        if restart {
            if self.engine.is_streaming() || self.engine.is_recording() {
                message_box(self.hwnd, "Los cambios se aplicarán la próxima vez que abras Streamingo.");
            } else if unsafe { MessageBoxW(Some(self.hwnd), &tw("Los cambios necesitan reiniciar Streamingo. ¿Reiniciar ahora?"), w!("Streamingo"), MB_YESNO | MB_ICONQUESTION) }
                == IDYES
                && let Ok(exe) = std::env::current_exe()
            {
                self.relaunch = Some(exe);
                unsafe {
                    let _ = DestroyWindow(self.hwnd);
                }
            }
        }
    }

    /// «Probar conexión»: emite unos segundos a Twitch en modo prueba (no sale en directo).
    fn start_conn_test(&mut self, dlg: HWND) {
        if self.engine.is_streaming() {
            return message_box(dlg, "Para antes la emisión: la prueba usa la misma conexión.");
        }
        if let Err(e) = self.store_keys(dlg) {
            return message_box(dlg, &format!("{e:#}"));
        }
        if twitch_with_key(&self.engine.config()).is_none() {
            return message_box(dlg, "La prueba usa el modo de prueba de Twitch, que emite sin salir en directo. Pon antes la clave de Twitch.");
        }
        unsafe {
            let _ = DestroyWindow(dlg);
        }
        self.begin_conn_test();
    }

    /// Empieza la prueba con el primer destino de Twitch que tenga clave.
    pub(super) fn begin_conn_test(&mut self) {
        let cfg = self.engine.config();
        let Some((d, key)) = twitch_with_key(&cfg) else { return };
        let dest = crate::output::Destination { name: d.name, url: d.url, key: crate::conntest::test_key(&key), video_fourcc: None };
        match self.engine.start_test(dest) {
            Ok(()) => {
                self.conn_test = Some(crate::conntest::ConnTest::new(cfg.video.kbps));
                self.conn_tick = Instant::now();
            }
            Err(e) => message_box(self.hwnd, &format!("No se pudo empezar la prueba: {e:#}")),
        }
    }

    /// Una vez por segundo durante la prueba de conexión; al acabar, para y da el veredicto.
    pub(super) fn tick_conn_test(&mut self) {
        if self.conn_test.is_none() || self.conn_tick.elapsed() < std::time::Duration::from_secs(1) {
            return;
        }
        self.conn_tick = Instant::now();
        let Some(since) = self.engine.stream_since() else {
            self.conn_test = None; // se paró a mano
            return;
        };
        let statuses = self.engine.stream_statuses();
        let live = statuses.iter().any(|d| matches!(*d.state.lock(), DestState::Live));
        let kbps = self.engine.stats().video_kbps;
        let bytes = statuses.iter().map(|d| d.bytes_sent.load(Ordering::Relaxed)).sum();
        let Some(t) = self.conn_test.as_mut() else { return };
        t.sample(live, kbps, bytes);
        if !t.finished() && !(t.live_secs == 0 && since.elapsed() > crate::conntest::CONNECT_TIMEOUT) {
            return;
        }
        let dropped = statuses.iter().map(|d| d.dropped_frames.load(Ordering::Relaxed)).sum();
        let reconnects = statuses.iter().map(|d| d.reconnects.load(Ordering::Relaxed)).sum();
        let failure = statuses.iter().find_map(|d| d.failure.lock().clone());
        let Some(t) = self.conn_test.take() else { return };
        self.engine.stop_stream();
        let (text, suggested) = t.verdict(dropped, reconnects, failure.as_deref(), self.engine.config().audio.kbps);
        log::info!("prueba de conexión: {text}");
        match suggested {
            Some(k) => {
                let q = format!("{text}\n\n¿Poner el bitrate de vídeo a {k} kbps? (Se cambia en Ajustes cuando quieras.)");
                if unsafe { MessageBoxW(Some(self.hwnd), &tw(&q), &tw("Prueba de conexión"), MB_YESNO | MB_ICONQUESTION) } == IDYES
                    && let Err(e) = self.engine.update_config(|c| c.video.kbps = k)
                {
                    message_box(self.hwnd, &format!("{e:#}"));
                }
            }
            None => message_box(self.hwnd, &text),
        }
    }

    fn save_keys(&mut self, dlg: HWND) {
        match self.store_keys(dlg) {
            Ok(()) => unsafe {
                let _ = DestroyWindow(dlg);
            },
            Err(e) => message_box(dlg, &format!("{e:#}")),
        }
    }

    /// Añadir o quitar un destino: se guarda lo escrito, se cambia la lista y se vuelve a
    /// abrir la ventana con los destinos nuevos.
    fn edit_destinations(&mut self, dlg: HWND, remove: Option<usize>) {
        if let Err(e) = self.store_keys(dlg) {
            return message_box(dlg, &format!("{e:#}"));
        }
        let result: Result<bool> = (|| {
            match remove {
                Some(i) => {
                    let Some(name) = self.engine.config().destinations.get(i).map(|d| d.name.clone()) else { return Ok(false) };
                    let q = format!("¿Quitar el destino «{name}» y su clave guardada?");
                    if unsafe { MessageBoxW(Some(dlg), &tw(&q), w!("Streamingo"), MB_YESNO | MB_ICONQUESTION) } != IDYES {
                        return Ok(false);
                    }
                    self.engine.update_config(|c| {
                        c.destinations.remove(i);
                    })?;
                    let mut secrets = Secrets::load().unwrap_or_default();
                    secrets.remove(&name);
                    secrets.save()?;
                }
                None => {
                    let Some(name) = prompt(dlg, self.font, self.scale, "Nuevo destino", "Nombre del destino (TikTok, YouTube…):", "") else { return Ok(false) };
                    let name = name.trim().to_owned();
                    if name.is_empty() {
                        return Ok(false);
                    }
                    if self.engine.config().destinations.iter().any(|d| d.name.eq_ignore_ascii_case(&name)) {
                        anyhow::bail!("ya hay un destino «{name}»");
                    }
                    let Some(url) = prompt(dlg, self.font, self.scale, "Nuevo destino", &format!("Dirección RTMP de {name} (rtmp:// o rtmps://, sin la clave):"), "rtmps://")
                    else {
                        return Ok(false);
                    };
                    crate::rtmp::parse_url(url.trim())?;
                    let url = crate::rtmp::secure_url(&url);
                    // TikTok y los Shorts son verticales: se marca ya.
                    let low = name.to_lowercase();
                    let vertical = low.contains("tiktok") || low.contains("short") || low.contains("vertical");
                    self.engine.update_config(|c| c.destinations.push(crate::config::DestinationConfig { name: name.clone(), url: url.clone(), enabled: true, vertical }))?;
                    if let Some(w) = crate::rtmp::plain_warning(&name, &url) {
                        message_box(dlg, &w);
                    }
                }
            }
            Ok(true)
        })();
        match result {
            Ok(true) => unsafe {
                let _ = DestroyWindow(dlg);
                self.keys_hwnd = None;
                self.open_keys();
            },
            Ok(false) => {}
            Err(e) => message_box(dlg, &format!("{e:#}")),
        }
    }

    /// Guarda lo escrito en la ventana de claves (sin cerrarla).
    fn store_keys(&mut self, dlg: HWND) -> Result<()> {
        let read = |id: i32| -> String {
            let h = item(dlg, id);
            let n = unsafe { GetWindowTextLengthW(h) } as usize;
            let mut buf = vec![0u16; n + 1];
            let got = unsafe { GetWindowTextW(h, &mut buf) } as usize;
            String::from_utf16_lossy(&buf[..got])
        };
        let mut warnings = Vec::new();
        let result: Result<()> = (|| {
            let mut secrets = Secrets::load().unwrap_or_default();
            let cfg = self.engine.config();
            if shown_destinations(&cfg) != self.keys_shown {
                anyhow::bail!("Los destinos han cambiado desde que abriste esta ventana. Ciérrala y vuelve a abrirla.");
            }
            let mut dests = cfg.destinations.clone();
            for (i, d) in dests.iter_mut().enumerate() {
                let i = i as i32;
                d.enabled = theme::is_on(item(dlg, ID_KEY_ON + i));
                d.vertical = theme::is_on(item(dlg, ID_KEY_VERT + i));
                let url = read(ID_KEY_URL + i);
                crate::rtmp::parse_url(&url)?;
                let url = crate::rtmp::secure_url(&url);
                let changed = url != d.url;
                d.url = url;
                let key = read(ID_KEY_EDIT + i);
                if !key.trim().is_empty() {
                    if crate::rtmp::twitch_key_elsewhere(&d.url, &key) {
                        let q = format!(
                            "Esa clave parece de Twitch, pero «{}» emite a {}, que no es de Twitch. Quien lleve ese servidor podría emitir en tu canal. ¿Guardarla igualmente?",
                            d.name,
                            crate::rtmp::host_of(&d.url).unwrap_or_default()
                        );
                        if unsafe { MessageBoxW(Some(dlg), &tw(&q), w!("Streamingo"), MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) } != IDYES {
                            anyhow::bail!("No se ha guardado nada. Revisa la dirección de «{}».", d.name);
                        }
                    }
                    warnings.extend(crate::rtmp::twitch_key_warning(&d.name, &d.url, &key));
                    secrets.set_stream_key(&d.name, &d.url, &key)?;
                } else if changed && secrets.has(&d.name) && secrets.stream_key(&d.name, &d.url).is_err() {
                    warnings.push(format!("La clave de «{}» era para otro servidor: escríbela otra vez para emitir a esta dirección.", d.name));
                }
                if changed {
                    warnings.extend(crate::rtmp::plain_warning(&d.name, &d.url));
                }
            }
            secrets.save()?;
            self.engine.update_config(|c| c.destinations = dests)?;
            self.keys_shown = shown_destinations(&self.engine.config());
            Ok(())
        })();
        // Se guarda igual (Twitch podría cambiar el formato), pero se avisa.
        if result.is_ok() && !warnings.is_empty() {
            message_box(dlg, &warnings.join("\n\n"));
        }
        result
    }
}

/// Nombre y dirección de los destinos, en el orden de la ventana de claves.
fn shown_destinations(cfg: &Config) -> Vec<(String, String)> {
    cfg.destinations.iter().map(|d| (d.name.clone(), d.url.clone())).collect()
}

/// El primer destino de Twitch con clave guardada, y su clave.
pub(super) fn twitch_with_key(cfg: &Config) -> Option<(crate::config::DestinationConfig, String)> {
    let secrets = Secrets::load().unwrap_or_default();
    cfg.destinations.iter().filter(|d| crate::rtmp::is_twitch(&d.url)).find_map(|d| secrets.stream_key(&d.name, &d.url).ok().map(|k| (d.clone(), k.to_owned())))
}

pub(super) unsafe extern "system" fn settings_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut App;
        match msg {
            WM_COMMAND if !p.is_null() => {
                match loword(wparam.0) as i32 {
                    ID_SET_SAVE => (*p).save_settings(hwnd),
                    ID_SET_CANCEL => {
                        let _ = DestroyWindow(hwnd);
                    }
                    ID_SET_LANG => (*p).pick_language(hwnd),
                    ID_SET_REMOTE => (*p).pick_remote(hwnd),
                    ID_SET_CODEC | ID_SET_REC_CODEC => {
                        let id = (wparam.0 & 0xFFFF) as i32;
                        (*p).pick_codec(hwnd, id);
                    }
                    ID_SET_BROWSE => {
                        let folder = item(hwnd, ID_SET_FOLDER);
                        if let Some(path) = pick_folder(hwnd, &get_text(folder)) {
                            let _ = SetWindowTextW(folder, &HSTRING::from(path));
                        }
                    }
                    ID_SET_JSON => {
                        let _ = (*p).engine.save_config();
                        let path = crate::config::config_dir().join("config.json");
                        ShellExecuteW(Some(hwnd), w!("open"), w!("notepad.exe"), &wide(&format!("\"{}\"", path.display())), PCWSTR::null(), SW_SHOWNORMAL);
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                if !p.is_null() {
                    (*p).settings_hwnd = None;
                }
                LRESULT(0)
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_DRAWITEM => dialog_colors(msg, wparam, lparam),
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

pub(super) unsafe extern "system" fn keys_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut App;
        match msg {
            WM_COMMAND if loword(wparam.0) as i32 == ID_KEY_SAVE && !p.is_null() => {
                (*p).save_keys(hwnd);
                LRESULT(0)
            }
            WM_COMMAND if loword(wparam.0) as i32 == ID_KEY_CANCEL => {
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_COMMAND if loword(wparam.0) as i32 == ID_KEY_TEST && !p.is_null() => {
                (*p).start_conn_test(hwnd);
                LRESULT(0)
            }
            WM_COMMAND if loword(wparam.0) as i32 == ID_KEY_ADD && !p.is_null() => {
                (*p).edit_destinations(hwnd, None);
                LRESULT(0)
            }
            WM_COMMAND if (ID_KEY_DEL..ID_KEY_DEL + 100).contains(&(loword(wparam.0) as i32)) && !p.is_null() => {
                (*p).edit_destinations(hwnd, Some(loword(wparam.0) as usize - ID_KEY_DEL as usize));
                LRESULT(0)
            }
            WM_DESTROY => {
                if !p.is_null() {
                    (*p).keys_hwnd = None;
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

    #[test]
    fn sin_fallos_no_hay_avisos() {
        assert!(alert_parts(None, &[], None, &[]).is_empty());
    }

    #[test]
    fn los_avisos_graves_van_primero_y_en_rojo() {
        let dests = [("Kick".to_string(), "fallo inesperado".to_string())];
        let mic = [("Micro".to_string(), "dispositivo desconectado".to_string())];
        let a = alert_parts(Some("DXGI_ERROR_DEVICE_REMOVED"), &dests, Some("disco lleno"), &mic);
        assert_eq!(a[0], "⚠ IMAGEN CONGELADA: recuperando la gráfica");
        assert!(a[1].contains("DXGI_ERROR_DEVICE_REMOVED"));
        assert_eq!(a[2], "⚠ Kick CAÍDO");
        assert_eq!(a[3], "Kick: fallo inesperado");
        assert_eq!(a[4], "⚠ GRABACIÓN PARADA");
        assert!(a[5].contains("disco lleno"));
        assert_eq!(a[6], "«Micro» sin señal, reintentando (dispositivo desconectado)");
        // Solo los graves llevan la marca de etiqueta roja.
        assert_eq!(a.iter().filter(|p| p.starts_with(theme::ALERT)).count(), 3);
        // Y ninguno lleva el separador de la barra dentro (lo partiría en dos).
        assert!(a.iter().all(|p| !p.contains(theme::STATUS_SEP)));
    }
}
