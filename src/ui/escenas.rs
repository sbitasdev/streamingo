//! Panel de escenas: su menú (crear, ordenar, transiciones, modo estudio) e importar de OBS.

use super::*;

const MENU_SCENE_NEW: u32 = 2000;
const MENU_SCENE_DUP: u32 = 2001;
const MENU_SCENE_RENAME: u32 = 2002;
const MENU_SCENE_UP: u32 = 2003;
const MENU_SCENE_DOWN: u32 = 2004;
const MENU_SCENE_DELETE: u32 = 2005;
const MENU_SCENE_HOTKEY: u32 = 2006;
const MENU_SCENE_FADE: u32 = 2007;
const MENU_SCENE_IMPORT: u32 = 2008;
const MENU_SCENE_NEW_VERTICAL: u32 = 2009;
const MENU_TRANS_KIND: u32 = 2200;
const MENU_TRANS_DIR: u32 = 2210;
const MENU_STUDIO_HOTKEY: u32 = 2222;

impl App {
    /// Menú contextual de la lista de escenas.
    pub(super) fn scene_menu(&mut self, at: (i32, i32), keyboard: bool) {
        let lb = item(self.hwnd, ID_SCENES);
        let cfg = self.engine.config();
        let idx = if keyboard {
            let r = unsafe { SendMessageW(lb, LB_GETCURSEL, None, None) }.0;
            (r >= 0).then_some(r as usize)
        } else {
            let mut pt = POINT { x: at.0, y: at.1 };
            unsafe {
                let _ = ScreenToClient(lb, &mut pt);
            }
            let r = unsafe { SendMessageW(lb, LB_ITEMFROMPOINT, None, Some(LPARAM(((pt.y as u16 as isize) << 16) | pt.x as u16 as isize))) }.0 as usize;
            // Palabra alta = 1 si el punto cae fuera de los elementos.
            (r >> 16 == 0 && (r & 0xFFFF) < cfg.scenes.len()).then_some(r & 0xFFFF)
        };
        let target = idx.and_then(|i| cfg.scenes.get(i)).map(|s| s.name.clone());
        let has = target.is_some();
        let cmd = unsafe {
            let menu = CreatePopupMenu().unwrap_or_default();
            menu_add(menu, MENU_SCENE_NEW, "Nueva escena…", true);
            menu_add(menu, MENU_SCENE_NEW_VERTICAL, "Nueva escena vertical (9:16)…", true);
            menu_add(menu, MENU_SCENE_DUP, "Duplicar…", has);
            menu_add(menu, MENU_SCENE_RENAME, "Renombrar…", has);
            let keys = target.as_ref().and_then(|t| self.hotkey_for(&crate::hotkeys::HotkeyAction::Scene { scene: t.clone() }));
            menu_add(menu, MENU_SCENE_HOTKEY, &format!("Atajo de teclado…{}", keys.map(|k| format!(" ({k})")).unwrap_or_default()), has);
            menu_sep(menu);
            menu_add(menu, MENU_SCENE_UP, "Subir", has);
            menu_add(menu, MENU_SCENE_DOWN, "Bajar", has);
            menu_sep(menu);
            menu_add(menu, MENU_SCENE_DELETE, "Borrar", has && cfg.scenes.len() > 1);
            menu_sep(menu);
            let (tk, td) = (cfg.video.transition, cfg.video.transition_dir);
            let tm = CreatePopupMenu().unwrap_or_default();
            for (i, k) in crate::transition::TransitionKind::ALL.iter().enumerate() {
                menu_add(tm, MENU_TRANS_KIND + i as u32, k.label(), true);
                if *k == tk {
                    let _ = CheckMenuItem(tm, MENU_TRANS_KIND + i as u32, MF_CHECKED.0);
                }
            }
            menu_sep(tm);
            for (i, d) in crate::transition::Direction::ALL.iter().enumerate() {
                menu_add(tm, MENU_TRANS_DIR + i as u32, d.label(), tk.has_direction());
                if *d == td && tk.has_direction() {
                    let _ = CheckMenuItem(tm, MENU_TRANS_DIR + i as u32, MF_CHECKED.0);
                }
            }
            menu_sep(tm);
            menu_add(tm, MENU_SCENE_FADE, &format!("Duración… ({} ms)", cfg.video.transition_ms), tk.animated());
            let title = if tk.animated() { format!("Transición: {} ({} ms)", tk.label(), cfg.video.transition_ms) } else { format!("Transición: {}", tk.label()) };
            menu_sub(menu, tm, &title);
            menu_sep(menu);
            let studio = self.engine.studio_mode();
            menu_add(menu, MENU_STUDIO, "Modo estudio (editar sin que salga)", true);
            if studio {
                let _ = CheckMenuItem(menu, MENU_STUDIO, MF_CHECKED.0);
            }
            let go_keys = self.hotkey_for(&crate::hotkeys::HotkeyAction::Transition);
            menu_add(menu, MENU_STUDIO_GO, &format!("Pasar a directo{}", go_keys.as_ref().map(|k| format!(" ({k})")).unwrap_or_default()), studio);
            menu_add(menu, MENU_STUDIO_HOTKEY, "Atajo para pasar a directo…", true);
            menu_sep(menu);
            menu_add(menu, MENU_SCENE_IMPORT, "Importar de OBS…", crate::obs_import::current().is_some());
            popup(self.hwnd, menu, at)
        };
        let before = cfg.current_scene.clone();
        let result: Result<()> = (|| {
            match cmd {
                MENU_SCENE_NEW | MENU_SCENE_DUP => {
                    let copy = if cmd == MENU_SCENE_DUP { target.clone() } else { None };
                    let initial = copy.as_deref().map_or("Escena".to_owned(), |c| format!("{c} (copia)"));
                    let Some(name) = self.ask("Escena", "Nombre de la escena:", &initial) else { return Ok(()) };
                    self.edit(|c| {
                        let n = editor::add_scene(c, &name, copy.as_deref())?;
                        c.current_scene = n;
                        Ok(())
                    })?;
                }
                MENU_SCENE_NEW_VERTICAL => {
                    let Some(name) = self.ask("Escena vertical", "Nombre de la escena vertical (para TikTok, Shorts…):", "Vertical") else { return Ok(()) };
                    let from = self.engine.program_scene();
                    self.edit(|c| {
                        let n = editor::add_vertical_scene(c, &name, Some(&from))?;
                        c.current_scene = n.clone();
                        c.vertical.scene = Some(n);
                        Ok(())
                    })?;
                    message_box(
                        self.hwnd,
                        "Escena vertical creada con tu escena horizontal dentro. Coloca y añade fuentes como en cualquier otra. Para emitirla, en «Claves y destinos» marca «9:16» en los destinos que deban recibirla (TikTok…).",
                    );
                }
                MENU_SCENE_RENAME => {
                    let old = target.clone().unwrap();
                    let Some(new) = self.ask("Renombrar escena", "Nombre nuevo:", &old) else { return Ok(()) };
                    self.edit(|c| editor::rename_scene(c, &old, &new))?;
                }
                MENU_SCENE_IMPORT => self.import_obs(false),
                MENU_SCENE_FADE => {
                    let Some(v) = self.ask(
                        "Transición",
                        "Duración de la transición al cambiar de escena, en milisegundos (0 = corte seco, máximo 5000):",
                        &cfg.video.transition_ms.to_string(),
                    ) else {
                        return Ok(());
                    };
                    let ms: u32 = v.trim_end_matches("ms").trim().parse().map_err(|_| anyhow::anyhow!("«{v}» no es un número de milisegundos"))?;
                    self.edit(|c| {
                        c.video.transition_ms = ms.min(5000);
                        Ok(())
                    })?;
                }
                MENU_STUDIO => self.engine.set_studio_mode(!self.engine.studio_mode())?,
                MENU_STUDIO_GO => self.engine.studio_transition()?,
                MENU_STUDIO_HOTKEY => self.ask_hotkey(crate::hotkeys::HotkeyAction::Transition)?,
                _ if (MENU_TRANS_KIND..MENU_TRANS_KIND + 4).contains(&cmd) => {
                    let kind = crate::transition::TransitionKind::ALL[(cmd - MENU_TRANS_KIND) as usize];
                    self.edit(|c| {
                        c.video.transition = kind;
                        // Volver de «corte» con duración 0 no haría nada: se pone la de OBS.
                        if kind.animated() && c.video.transition_ms == 0 {
                            c.video.transition_ms = 300;
                        }
                        Ok(())
                    })?;
                }
                _ if (MENU_TRANS_DIR..MENU_TRANS_DIR + 4).contains(&cmd) => {
                    let dir = crate::transition::Direction::ALL[(cmd - MENU_TRANS_DIR) as usize];
                    self.edit(|c| {
                        c.video.transition_dir = dir;
                        Ok(())
                    })?;
                }
                MENU_SCENE_HOTKEY => self.ask_hotkey(crate::hotkeys::HotkeyAction::Scene { scene: target.clone().unwrap() })?,
                MENU_SCENE_UP | MENU_SCENE_DOWN => {
                    let name = target.clone().unwrap();
                    self.edit(|c| editor::move_scene(c, &name, if cmd == MENU_SCENE_UP { -1 } else { 1 }))?;
                }
                MENU_SCENE_DELETE => {
                    let name = target.clone().unwrap();
                    let q = wide(&format!("¿Borrar la escena «{name}»? Las fuentes que solo usa ella también se borran."));
                    if unsafe { MessageBoxW(Some(self.hwnd), &q, w!("NoOBS"), MB_YESNO | MB_ICONQUESTION) } != IDYES {
                        return Ok(());
                    }
                    self.edit(|c| editor::delete_scene(c, &name))?;
                }
                _ => return Ok(()),
            }
            Ok(())
        })();
        if let Err(e) = result {
            message_box(self.hwnd, &format!("{e:#}"));
        }
        let now = self.engine.current_scene();
        if now != before {
            // Avisar al deck / obs-websocket de que la escena activa es otra.
            let _ = self.engine.set_scene(&now);
            if let Some(p) = &mut self.preview {
                p.selected = None;
            }
        }
        self.refresh_lists();
    }

    /// Trae el montaje de OBS (escenas, fuentes, audio, destinos y vídeo), preguntando antes.
    /// `first_run`: es la primera vez que se abre NoOBS (aún no hay nada que perder).
    pub(super) fn import_obs(&mut self, first_run: bool) {
        let Some((collection, profile)) = crate::obs_import::current() else { return };
        let owner = self.hwnd;
        let ask = |text: &str| unsafe { MessageBoxW(Some(owner), &HSTRING::from(text), w!("NoOBS"), MB_YESNO | MB_ICONQUESTION) } == IDYES;
        let intro = if first_run {
            format!("Tienes OBS con la colección de escenas «{collection}». ¿Traer a NoOBS tus escenas, fuentes, audio y destinos?")
        } else {
            format!(
                "¿Sustituir tus escenas, fuentes, audio y destinos por los de OBS (colección «{collection}»)? Antes se guarda una copia de lo actual en config.json.antes-de-importar."
            )
        };
        if self.engine.is_streaming() || self.engine.is_recording() {
            return message_box(self.hwnd, "Termina antes la emisión y la grabación.");
        }
        if !ask(&intro) {
            return;
        }
        let imported = match crate::obs_import::import(&collection, &profile) {
            Ok(i) => i,
            Err(e) => return message_box(self.hwnd, &format!("No se pudo importar de OBS: {e:#}")),
        };
        let path = crate::config::config_dir().join("config.json");
        if path.exists() {
            let _ = std::fs::copy(&path, path.with_extension("json.antes-de-importar"));
        }
        let old = self.engine.config().clone();
        let mut cfg = imported.config.clone();
        // Lo que no viene de OBS se conserva: canales del chat, grabación y los atajos
        // que no choquen con los de las escenas de OBS.
        cfg.chat = old.chat.clone();
        cfg.hotkeys = crate::obs_import::merge_hotkeys(&old.hotkeys, &cfg);
        cfg.recording = old.recording.clone();
        self.history.borrow_mut().record(editor::Layout::of(&old));
        if let Err(e) = self.engine.update_config(|c| *c = cfg.clone()) {
            return message_box(self.hwnd, &format!("{e:#}"));
        }
        self.refresh_lists();
        self.rebuild_audio();
        let mut done = format!(
            "Importado: {} escenas, {} fuentes, {} entradas de audio y {} atajos.",
            cfg.scenes.len(),
            cfg.sources.len(),
            cfg.audio.inputs.len(),
            imported.config.hotkeys.len()
        );
        for w in &imported.warnings {
            done.push_str(&format!("\n• {w}"));
        }
        message_box(self.hwnd, &done);
        if !imported.keys.is_empty()
            && ask(&format!("OBS tiene {} clave(s) de emisión. ¿Copiarlas a NoOBS? Se guardan cifradas con tu usuario de Windows y nunca se muestran.", imported.keys.len()))
            && let Err(e) = crate::obs_import::save_keys(&imported)
        {
            message_box(self.hwnd, &format!("No se pudieron guardar las claves: {e:#}"));
        }
        if (cfg.video.width, cfg.video.height) != (old.video.width, old.video.height)
            && ask("El lienzo de OBS tiene otra resolución. ¿Reiniciar NoOBS para usarla?")
            && let Ok(exe) = std::env::current_exe()
        {
            self.relaunch = Some(exe);
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}
