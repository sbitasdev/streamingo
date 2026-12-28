//! Mezclador: una fila por entrada de audio (nombre, vúmetro, deslizador, dB y silencio) y su menú.

use super::*;

/// Recorrido del deslizador de volumen: −60 dB (a la izquierda del todo, silencio) a +12 dB.
const FADER_MIN_DB: f32 = -60.0;
const FADER_MAX_DB: f32 = 12.0;
const MENU_AUDIO_DEFAULT_MIC: u32 = 3000;
const MENU_AUDIO_MIC: u32 = 3001;
const MENU_AUDIO_VOLUME: u32 = 3100;
const MENU_AUDIO_RENAME: u32 = 3101;
const MENU_AUDIO_REMOVE: u32 = 3102;
const MENU_AUDIO_ADD_MIC: u32 = 3103;
const MENU_AUDIO_ADD_DESKTOP: u32 = 3104;
const MENU_AUDIO_ADD_WEB: u32 = 3105;
const MENU_AUDIO_ADD_APP: u32 = 3200;
const MENU_AUDIO_DELAY: u32 = 3106;
const MENU_AUDIO_HOTKEY: u32 = 3107;
const MENU_AUDIO_GATE: u32 = 3108;
const MENU_AUDIO_GATE_TUNE: u32 = 3109;
const MENU_AUDIO_COMP: u32 = 3110;
const MENU_AUDIO_COMP_TUNE: u32 = 3111;
const MENU_AUDIO_MONITOR: u32 = 3112;
/// 3600: salida predeterminada; 3601…: una por salida de audio.
const MENU_AUDIO_MONITOR_OUT: u32 = 3600;
const MENU_AUDIO_DENOISE: u32 = 3113;
const MENU_AUDIO_LIVE_ONLY: u32 = 3114;
const MENU_AUDIO_EQ: u32 = 3115;
const MENU_AUDIO_EXPANDER: u32 = 3116;
const MENU_AUDIO_LIMITER: u32 = 3117;

/// dB ⇄ posición del deslizador (0‥1000). Abajo del todo es silencio total.
pub(super) fn db_to_fader(db: f32) -> u32 {
    if db <= FADER_MIN_DB {
        return 0;
    }
    ((db.min(FADER_MAX_DB) - FADER_MIN_DB) / (FADER_MAX_DB - FADER_MIN_DB) * 1000.0).round() as u32
}

fn fader_to_db(pos: u32) -> f32 {
    if pos == 0 {
        return -100.0;
    }
    // Pasos de 0,1 dB y un pequeño imán en 0 dB para poder dejarlo justo ahí.
    let db = FADER_MIN_DB + pos.min(1000) as f32 / 1000.0 * (FADER_MAX_DB - FADER_MIN_DB);
    if db.abs() < 0.6 { 0.0 } else { (db * 10.0).round() / 10.0 }
}

pub(super) fn db_text(db: f32) -> String {
    if db <= FADER_MIN_DB { "−∞ dB".to_owned() } else { format!("{db:+.1} dB").replace('-', "−") }
}

impl App {
    pub(super) fn rebuild_audio(&mut self) {
        for i in 0..self.audio_rows as i32 {
            for base in AUDIO_PARTS {
                unsafe {
                    let _ = DestroyWindow(item(self.hwnd, base + i));
                }
            }
        }
        let cfg = self.engine.config();
        for (i, input) in cfg.audio.inputs.iter().enumerate() {
            let i = i as i32;
            // SS_OWNERDRAW (nombre, ▾ y cascos) | SS_NOTIFY (para que lleguen los clics).
            child(self.hwnd, w!("STATIC"), &input.name, WINDOW_STYLE(0x0D | 0x100), ID_AUDIO_LABEL + i);
            child(self.hwnd, theme::METER_CLASS, "", WINDOW_STYLE(0), ID_AUDIO_METER + i);
            let fader = child(self.hwnd, theme::FADER_CLASS, "", WINDOW_STYLE(0), ID_AUDIO_FADER + i);
            theme::set_fader(fader, db_to_fader(input.gain_db), db_to_fader(0.0));
            // SS_RIGHT (o SS_CENTER en vertical) | SS_CENTERIMAGE.
            let align = if self.ui.mixer_vertical { 0x1 } else { 0x2 };
            child(self.hwnd, w!("STATIC"), &db_text(input.gain_db), WINDOW_STYLE(align | 0x200), ID_AUDIO_DB + i);
            let mute = theme::button(self.hwnd, "", ID_AUDIO_MUTE + i, Style::Mute, None);
            theme::set_on(mute, input.muted);
        }
        self.audio_rows = cfg.audio.inputs.len();
        self.apply_font();
        self.layout();
    }

    /// Movimiento del deslizador de volumen de una entrada.
    pub(super) fn on_fader(&mut self, fader: HWND, code: usize) {
        let i = unsafe { GetDlgCtrlID(fader) } - ID_AUDIO_FADER;
        let Some(name) = usize::try_from(i).ok().and_then(|i| self.engine.config().audio.inputs.get(i).map(|a| a.name.clone())) else { return };
        let db = if code == theme::FADER_RESET { 0.0 } else { fader_to_db(theme::fader_pos(fader)) };
        let save = code != theme::FADER_TRACK;
        if save {
            theme::set_fader(fader, db_to_fader(db), db_to_fader(0.0));
        }
        set_text(item(self.hwnd, ID_AUDIO_DB + i), &db_text(db));
        if let Err(e) = self.engine.set_audio_volume(&name, db, save) {
            log::warn!("volumen de «{name}»: {e:#}");
        }
    }

    /// Vuelve a pintar los nombres del mezclador (el icono de los cascos).
    pub(super) fn redraw_audio_labels(&self) {
        for i in 0..self.audio_rows as i32 {
            unsafe {
                let _ = InvalidateRect(Some(item(self.hwnd, ID_AUDIO_LABEL + i)), None, false);
            }
        }
    }

    /// Menú de una entrada del mezclador: dispositivo, volumen, nombre, añadir y quitar.
    /// `add_only`: solo el submenú de añadir entrada (el botón «+»), haya entradas o no.
    pub(super) fn audio_menu(&mut self, row: usize, at: (i32, i32), add_only: bool) {
        let cfg = self.engine.config();
        let input = match cfg.audio.inputs.get(row) {
            Some(i) => i.clone(),
            None if add_only => crate::config::AudioInputConfig {
                name: String::new(),
                kind: AudioKind::Desktop,
                gain_db: 0.0,
                muted: false,
                delay_ms: 0,
                filters: Default::default(),
                monitor: false,
                live_only: false,
            },
            None => return,
        };
        let mics = crate::audio::capture_devices();
        let outputs = crate::audio::render_devices();
        // Programas con ventana, para capturar solo su sonido.
        let own = std::process::id();
        let mut apps: Vec<String> = crate::capture::list_windows()
            .into_iter()
            .filter(|(h, exe, _)| {
                let mut pid = 0;
                unsafe { GetWindowThreadProcessId(*h, Some(&mut pid)) };
                pid != own && !exe.is_empty() && exe != "explorer.exe" && exe != "textinputhost.exe" && exe != "applicationframehost.exe"
            })
            .map(|(_, exe, _)| exe)
            .collect();
        apps.sort();
        apps.dedup();
        apps.truncate(MAX_MENU_ITEMS);
        let has_web = cfg.audio.inputs.iter().any(|i| i.kind == AudioKind::Web);
        let cmd = unsafe {
            let menu = CreatePopupMenu().unwrap_or_default();
            if let AudioKind::Mic { device } = &input.kind {
                let sub = CreatePopupMenu().unwrap_or_default();
                menu_add(sub, MENU_AUDIO_DEFAULT_MIC, "Predeterminado de Windows", true);
                if device.is_none() {
                    let _ = CheckMenuItem(sub, MENU_AUDIO_DEFAULT_MIC, MF_CHECKED.0);
                }
                menu_sep(sub);
                for (i, (id, name)) in mics.iter().enumerate().take(MAX_MENU_ITEMS) {
                    let cmd = MENU_AUDIO_MIC + i as u32;
                    menu_add(sub, cmd, name, true);
                    if device.as_deref().is_some_and(|d| d == id || name.to_lowercase().contains(&d.to_lowercase())) {
                        let _ = CheckMenuItem(sub, cmd, MF_CHECKED.0);
                    }
                }
                menu_sub(menu, sub, "Micrófono");
                menu_sep(menu);
            }
            menu_add(menu, MENU_AUDIO_VOLUME, &format!("Volumen… ({:+.1} dB)", input.gain_db), true);
            menu_add(menu, MENU_AUDIO_DELAY, &format!("Retardo… ({} ms)", input.delay_ms), true);
            let desktop = input.kind == crate::config::AudioKind::Desktop;
            let can_monitor = !desktop || self.engine.desktop_monitor_ok();
            let label = if can_monitor { "Escuchar por los cascos" } else { "Escuchar por los cascos (elige abajo otra salida que la predeterminada)" };
            menu_add(menu, MENU_AUDIO_MONITOR, label, can_monitor);
            if input.monitor && can_monitor {
                let _ = CheckMenuItem(menu, MENU_AUDIO_MONITOR, MF_CHECKED.0);
            }
            menu_add(menu, MENU_AUDIO_LIVE_ONLY, "Solo en directo (fuera del VOD de Twitch y de la grabación)", true);
            if input.live_only {
                let _ = CheckMenuItem(menu, MENU_AUDIO_LIVE_ONLY, MF_CHECKED.0);
            }
            // Por dónde se escucha (vale para todas las entradas).
            let out = CreatePopupMenu().unwrap_or_default();
            menu_add(out, MENU_AUDIO_MONITOR_OUT, "Salida predeterminada de Windows", true);
            let current = cfg.audio.monitor_device.as_deref();
            if current.is_none() {
                let _ = CheckMenuItem(out, MENU_AUDIO_MONITOR_OUT, MF_CHECKED.0);
            }
            if !outputs.is_empty() {
                menu_sep(out);
            }
            for (i, (id, dev)) in outputs.iter().enumerate().take(50) {
                let cmd = MENU_AUDIO_MONITOR_OUT + 1 + i as u32;
                menu_add(out, cmd, dev, true);
                if current == Some(id.as_str()) {
                    let _ = CheckMenuItem(out, cmd, MF_CHECKED.0);
                }
            }
            menu_sub(menu, out, "Escuchar por");
            let fx = CreatePopupMenu().unwrap_or_default();
            menu_add(fx, MENU_AUDIO_DENOISE, "Supresión de ruido (ventilador, teclado, zumbido)", true);
            if input.filters.denoise {
                let _ = CheckMenuItem(fx, MENU_AUDIO_DENOISE, MF_CHECKED.0);
            }
            menu_sep(fx);
            menu_add(fx, MENU_AUDIO_GATE, "Puerta de ruido (corta el fondo cuando no hablas)", true);
            if input.filters.gate.is_some() {
                let _ = CheckMenuItem(fx, MENU_AUDIO_GATE, MF_CHECKED.0);
            }
            menu_add(fx, MENU_AUDIO_GATE_TUNE, "Ajustar puerta…", input.filters.gate.is_some());
            menu_sep(fx);
            menu_add(fx, MENU_AUDIO_COMP, "Compresor (iguala gritos y susurros)", true);
            if input.filters.compressor.is_some() {
                let _ = CheckMenuItem(fx, MENU_AUDIO_COMP, MF_CHECKED.0);
            }
            menu_add(fx, MENU_AUDIO_COMP_TUNE, "Ajustar compresor…", input.filters.compressor.is_some());
            menu_sep(fx);
            let f = &input.filters;
            let eq = f.eq.map(|e| format!(" ({:+} / {:+} / {:+} dB)", e.low_db, e.mid_db, e.high_db)).unwrap_or_default();
            menu_add(fx, MENU_AUDIO_EQ, &format!("Ecualizador (graves, medios, agudos)…{eq}"), true);
            let ex = f.expander.map(|e| format!(" ({} dB, {}:1)", e.threshold_db, e.ratio)).unwrap_or_default();
            menu_add(fx, MENU_AUDIO_EXPANDER, &format!("Expansor (baja el fondo con suavidad)…{ex}"), true);
            let lim = f.limiter.map(|l| format!(" ({} dB)", l.ceiling_db)).unwrap_or_default();
            menu_add(fx, MENU_AUDIO_LIMITER, &format!("Limitador (que nunca sature)…{lim}"), true);
            for (id, on) in [(MENU_AUDIO_EQ, f.eq.is_some()), (MENU_AUDIO_EXPANDER, f.expander.is_some()), (MENU_AUDIO_LIMITER, f.limiter.is_some())] {
                if on {
                    let _ = CheckMenuItem(fx, id, MF_CHECKED.0);
                }
            }
            menu_sub(menu, fx, if input.filters.is_empty() { "Filtros" } else { "Filtros (activos)" });
            menu_add(menu, MENU_AUDIO_RENAME, "Renombrar…", true);
            let keys = self.hotkey_for(&crate::hotkeys::HotkeyAction::ToggleMute { input: input.name.clone() });
            menu_add(menu, MENU_AUDIO_HOTKEY, &format!("Atajo para silenciar…{}", keys.map(|k| format!(" ({k})")).unwrap_or_default()), true);
            menu_sep(menu);
            let add = CreatePopupMenu().unwrap_or_default();
            menu_add(add, MENU_AUDIO_ADD_MIC, "Micrófono", true);
            menu_add(add, MENU_AUDIO_ADD_DESKTOP, "Sonido del escritorio (todo)", true);
            menu_add(add, MENU_AUDIO_ADD_WEB, "Sonido de las fuentes web", !has_web);
            let app = CreatePopupMenu().unwrap_or_default();
            for (i, exe) in apps.iter().enumerate() {
                menu_add(app, MENU_AUDIO_ADD_APP + i as u32, exe, true);
            }
            if apps.is_empty() {
                menu_add(app, 0, "(no hay programas con ventana)", false);
            }
            menu_sub(add, app, "Solo un programa");
            if add_only {
                let _ = DestroyMenu(menu);
                popup(self.hwnd, add, at)
            } else {
                menu_sub(menu, add, "Añadir entrada");
                menu_add(menu, MENU_AUDIO_REMOVE, &format!("Quitar «{}»", input.name), true);
                popup(self.hwnd, menu, at)
            }
        };
        if cmd == 0 {
            return;
        }
        let name = input.name.clone();
        let result: Result<()> = (|| {
            let set_kind = |this: &Self, kind: AudioKind| {
                this.edit(|c| {
                    let i = c.audio.inputs.iter_mut().find(|i| i.name == name).ok_or_else(|| anyhow::anyhow!("la entrada ya no existe"))?;
                    i.kind = kind;
                    Ok(())
                })
            };
            let add = |this: &Self, base: &str, kind: AudioKind| {
                this.edit(|c| {
                    let n = editor::unique_name(c.audio.inputs.iter().map(|i| i.name.as_str()), base);
                    c.audio.inputs.push(crate::config::AudioInputConfig {
                        name: n,
                        kind,
                        gain_db: 0.0,
                        muted: false,
                        delay_ms: 0,
                        filters: Default::default(),
                        monitor: false,
                        live_only: false,
                    });
                    Ok(())
                })
            };
            match cmd {
                MENU_AUDIO_DEFAULT_MIC => set_kind(self, AudioKind::Mic { device: None })?,
                _ if (MENU_AUDIO_MIC..MENU_AUDIO_MIC + 99).contains(&cmd) => {
                    let (id, _) = &mics[(cmd - MENU_AUDIO_MIC) as usize];
                    set_kind(self, AudioKind::Mic { device: Some(id.clone()) })?;
                }
                MENU_AUDIO_VOLUME => {
                    let Some(v) = self.ask("Volumen", &format!("Volumen de «{name}» en dB (0 = sin cambio, −6 = la mitad, +6 = el doble):"), &format!("{:.1}", input.gain_db))
                    else {
                        return Ok(());
                    };
                    let db: f32 = v.replace(',', ".").replace('−', "-").trim_end_matches("dB").trim().parse().map_err(|_| anyhow::anyhow!("«{v}» no es un número"))?;
                    self.engine.set_audio_volume_db(&name, db)?;
                }
                MENU_AUDIO_DENOISE | MENU_AUDIO_GATE | MENU_AUDIO_GATE_TUNE | MENU_AUDIO_COMP | MENU_AUDIO_COMP_TUNE | MENU_AUDIO_EQ | MENU_AUDIO_EXPANDER | MENU_AUDIO_LIMITER => {
                    let mut f = input.filters;
                    match cmd {
                        MENU_AUDIO_EQ => {
                            let e = f.eq.unwrap_or_default();
                            let Some(v) = self.ask(
                                "Ecualizador",
                                "Graves, medios y agudos en dB, de −20 a +20 (0, 0, 0 lo quita). Para la voz suele ir bien −2, 1, 3:",
                                &format!("{}, {}, {}", e.low_db, e.mid_db, e.high_db),
                            ) else {
                                return Ok(());
                            };
                            let n = parse_numbers(&v, 3).ok_or_else(|| anyhow::anyhow!("escribe tres números, por ejemplo -2, 1, 3"))?;
                            let e = crate::audio_fx::Eq3 { low_db: n[0].clamp(-20.0, 20.0), mid_db: n[1].clamp(-20.0, 20.0), high_db: n[2].clamp(-20.0, 20.0) };
                            f.eq = (e != Default::default()).then_some(e);
                        }
                        MENU_AUDIO_EXPANDER => {
                            let e = f.expander.unwrap_or_default();
                            let Some(v) =
                                self.ask("Expansor", "Umbral en dB (−80 a 0) y proporción (2 = suave, 4 = fuerte). Vacío lo quita:", &format!("{}, {}", e.threshold_db, e.ratio))
                            else {
                                return Ok(());
                            };
                            f.expander = if v.trim().is_empty() {
                                None
                            } else {
                                let n = parse_numbers(&v, 2).ok_or_else(|| anyhow::anyhow!("escribe dos números, por ejemplo -40, 2"))?;
                                Some(crate::audio_fx::Expander { threshold_db: n[0].clamp(-80.0, 0.0), ratio: n[1].clamp(1.0, 10.0) })
                            };
                        }
                        MENU_AUDIO_LIMITER => {
                            let l = f.limiter.unwrap_or_default();
                            let Some(v) = self.ask("Limitador", "Techo en dB (−20 a 0; −1 es lo normal). Vacío lo quita:", &format!("{}", l.ceiling_db)) else {
                                return Ok(());
                            };
                            f.limiter = if v.trim().is_empty() {
                                None
                            } else {
                                let n = parse_numbers(&v, 1).ok_or_else(|| anyhow::anyhow!("escribe un número, por ejemplo -1"))?;
                                Some(crate::audio_fx::Limiter { ceiling_db: n[0].clamp(-20.0, 0.0) })
                            };
                        }
                        MENU_AUDIO_DENOISE => f.denoise = !f.denoise,
                        MENU_AUDIO_GATE => f.gate = if f.gate.is_some() { None } else { Some(Default::default()) },
                        MENU_AUDIO_COMP => f.compressor = if f.compressor.is_some() { None } else { Some(Default::default()) },
                        MENU_AUDIO_GATE_TUNE => {
                            let g = f.gate.unwrap_or_default();
                            let Some(v) = self.ask(
                                "Puerta de ruido",
                                "Umbral en dB (−60 a 0; más alto = corta más) y espera en ms antes de cerrar:",
                                &format!("{}, {}", g.threshold_db, g.hold_ms),
                            ) else {
                                return Ok(());
                            };
                            let n = parse_numbers(&v, 2).ok_or_else(|| anyhow::anyhow!("escribe dos números, por ejemplo -45, 200"))?;
                            f.gate = Some(crate::audio_fx::Gate { threshold_db: n[0].clamp(-90.0, 0.0), hold_ms: n[1].clamp(0.0, 2000.0) });
                        }
                        _ => {
                            let c = f.compressor.unwrap_or_default();
                            let Some(v) = self.ask(
                                "Compresor",
                                "Umbral en dB, proporción (4 = 4:1) y ganancia de compensación en dB:",
                                &format!("{}, {}, {}", c.threshold_db, c.ratio, c.makeup_db),
                            ) else {
                                return Ok(());
                            };
                            let n = parse_numbers(&v, 3).ok_or_else(|| anyhow::anyhow!("escribe tres números, por ejemplo -18, 4, 3"))?;
                            f.compressor =
                                Some(crate::audio_fx::Compressor { threshold_db: n[0].clamp(-60.0, 0.0), ratio: n[1].clamp(1.0, 20.0), makeup_db: n[2].clamp(-20.0, 20.0) });
                        }
                    }
                    self.edit(|c| {
                        let i = c.audio.inputs.iter_mut().find(|i| i.name == name).ok_or_else(|| anyhow::anyhow!("la entrada ya no existe"))?;
                        i.filters = f;
                        Ok(())
                    })?;
                }
                MENU_AUDIO_HOTKEY => self.ask_hotkey(crate::hotkeys::HotkeyAction::ToggleMute { input: name.clone() })?,
                MENU_AUDIO_DELAY => {
                    let label = format!("Retraso de «{name}» en milisegundos, para cuadrarlo con la imagen (0 a {}):", crate::audio::MAX_DELAY_MS);
                    let Some(v) = self.ask("Retardo", &label, &input.delay_ms.to_string()) else { return Ok(()) };
                    let ms: u32 = v.trim_end_matches("ms").trim().parse().map_err(|_| anyhow::anyhow!("«{v}» no es un número de milisegundos"))?;
                    if ms > crate::audio::MAX_DELAY_MS {
                        anyhow::bail!("como mucho {} ms", crate::audio::MAX_DELAY_MS);
                    }
                    self.engine.set_audio_delay_ms(&name, ms)?;
                }
                MENU_AUDIO_LIVE_ONLY => {
                    let on = !input.live_only;
                    self.engine.update_config(|c| {
                        for i in c.audio.inputs.iter_mut().filter(|i| i.name == name) {
                            i.live_only = on;
                        }
                    })?;
                    if on {
                        message_box(
                            self.hwnd,
                            &format!(
                                "«{name}» suena en el directo, pero no en el VOD de Twitch (va en su pista aparte, como en OBS) ni en la grabación (se puede cambiar en Ajustes). Así la música con derechos no silencia tus vídeos.\n\nEn Kick, YouTube y el resto no hay pista aparte: allí se oye también en el vídeo guardado. Si ya estás emitiendo, la pista del VOD empieza ahora."
                            ),
                        );
                    }
                    self.redraw_audio_labels();
                }
                MENU_AUDIO_MONITOR => {
                    let on = !input.monitor;
                    self.engine.update_config(|c| {
                        for i in c.audio.inputs.iter_mut().filter(|i| i.name == name) {
                            i.monitor = on;
                        }
                    })?;
                    if input.kind == AudioKind::Desktop && on {
                        message_box(
                            self.hwnd,
                            "Sonará por la salida elegida en «Escuchar por». Ojo: si en Windows pones esa misma salida como predeterminada, el escritorio se oirá a sí mismo (eco); quita entonces la escucha.",
                        );
                    }
                    self.redraw_audio_labels();
                }
                MENU_AUDIO_RENAME => {
                    let Some(new) = self.ask("Renombrar entrada", "Nombre nuevo:", &name) else { return Ok(()) };
                    self.edit(|c| {
                        if c.audio.inputs.iter().any(|i| i.name == new) && new != name {
                            anyhow::bail!("ya hay una entrada llamada «{new}»");
                        }
                        let i = c.audio.inputs.iter_mut().find(|i| i.name == name).ok_or_else(|| anyhow::anyhow!("la entrada ya no existe"))?;
                        i.name = new.clone();
                        for h in &mut c.hotkeys {
                            if let crate::hotkeys::HotkeyAction::ToggleMute { input } = &mut h.action
                                && *input == name
                            {
                                *input = new.clone();
                            }
                        }
                        Ok(())
                    })?;
                }
                MENU_AUDIO_REMOVE => {
                    let q = tw(&format!("¿Quitar la entrada de audio «{name}»?"));
                    if unsafe { MessageBoxW(Some(self.hwnd), &q, w!("Streamingo"), MB_YESNO | MB_ICONQUESTION) } != IDYES {
                        return Ok(());
                    }
                    self.edit(|c| {
                        c.audio.inputs.retain(|i| i.name != name);
                        Ok(())
                    })?;
                }
                MENU_AUDIO_ADD_MIC => add(self, "Micro", AudioKind::Mic { device: None })?,
                MENU_AUDIO_ADD_DESKTOP => add(self, "Escritorio", AudioKind::Desktop)?,
                MENU_AUDIO_ADD_WEB => add(self, "Fuentes web", AudioKind::Web)?,
                _ if (MENU_AUDIO_MONITOR_OUT..MENU_AUDIO_MONITOR_OUT + 51).contains(&cmd) => {
                    let device = (cmd > MENU_AUDIO_MONITOR_OUT).then(|| outputs.get((cmd - MENU_AUDIO_MONITOR_OUT - 1) as usize).map(|(id, _)| id.clone())).flatten();
                    self.engine.update_config(|c| c.audio.monitor_device = device.clone())?;
                    self.redraw_audio_labels();
                }
                _ if (MENU_AUDIO_ADD_APP..MENU_AUDIO_ADD_APP + 99).contains(&cmd) => {
                    let exe = apps[(cmd - MENU_AUDIO_ADD_APP) as usize].clone();
                    let base = exe.trim_end_matches(".exe").to_owned();
                    add(self, &base, AudioKind::App { exe })?;
                }
                _ => {}
            }
            Ok(())
        })();
        if let Err(e) = result {
            message_box(self.hwnd, &format!("{e:#}"));
        }
        self.rebuild_audio();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deslizador_de_volumen() {
        assert_eq!(fader_to_db(0), -100.0);
        assert_eq!(db_to_fader(-100.0), 0);
        assert_eq!(fader_to_db(1000), FADER_MAX_DB);
        // El 0 dB tiene imán y el viaje de ida y vuelta conserva el valor.
        assert_eq!(fader_to_db(db_to_fader(0.0) + 5), 0.0);
        for db in [-42.5, -12.0, -3.2, 4.0] {
            assert!((fader_to_db(db_to_fader(db)) - db).abs() < 0.1, "{db}");
        }
        assert_eq!(db_text(-3.25), "−3.2 dB");
        assert_eq!(db_text(-100.0), "−∞ dB");
    }
}
