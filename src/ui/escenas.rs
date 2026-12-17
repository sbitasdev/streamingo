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
const MENU_SCENE_VVERSION: u32 = 2010;
const MENU_PAIR_NONE: u32 = 2500;
const MENU_PAIR: u32 = 2501;
const MENU_TRANS_KIND: u32 = 2200;
const MENU_TRANS_DIR: u32 = 2210;
const MENU_STUDIO_HOTKEY: u32 = 2222;
const MENU_STINGER: u32 = 2223;
// Colecciones de escenas.
const MENU_COL_NEW: u32 = 2590;
const MENU_COL_COPY: u32 = 2591;
const MENU_COL_FOLDER: u32 = 2592;
const MENU_COL_PICK: u32 = 2600; // 2600–2699
// Escenas automáticas.
const MENU_AUTO_ON: u32 = 2300;
const MENU_AUTO_ADD: u32 = 2301;
const MENU_AUTO_FALLBACK: u32 = 2302;
const MENU_AUTO_RULE: u32 = 2310;
const MENU_AUTO_PICK: u32 = 2400;
const MENU_AUTO_TYPE: u32 = 2399;

impl App {
    /// Menú contextual de la lista de escenas. `add_only`: solo lo de crear (el botón «+»).
    pub(super) fn scene_menu(&mut self, at: (i32, i32), keyboard: bool, add_only: bool) {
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
            (r >> 16 == 0).then_some(r & 0xFFFF)
        };
        // Cada fila es una escena (la cabecera y «Horizontal» de una pareja, su horizontal).
        let target = idx.and_then(|i| editor::scene_rows(&cfg).get(i).map(|r| r.scene.clone()));
        let has = target.is_some();
        let cmd = 'menu: {
            let menu = unsafe { CreatePopupMenu() }.unwrap_or_default();
            menu_add(menu, MENU_SCENE_NEW, "Nueva escena…", true);
            menu_add(menu, MENU_SCENE_NEW_VERTICAL, "Nueva escena vertical (9:16)…", true);
            if add_only {
                break 'menu popup(self.hwnd, menu, at);
            }
            unsafe {
                // La misma escena en los dos formatos: una horizontal y su versión vertical van juntas.
                let target_scene = target.as_deref().and_then(|t| cfg.scene(t));
                let horizontals: Vec<&str> = cfg.scenes.iter().filter(|s| !s.vertical).map(|s| s.name.as_str()).collect();
                match target_scene {
                    Some(s) if !s.vertical => match cfg.paired_vertical(&s.name) {
                        Some(v) => menu_add(menu, MENU_SCENE_VVERSION, &format!("Versión vertical: «{v}»"), false),
                        None => menu_add(menu, MENU_SCENE_VVERSION, "Crear su versión vertical (9:16)", true),
                    },
                    Some(s) => {
                        let pm = CreatePopupMenu().unwrap_or_default();
                        menu_add(pm, MENU_PAIR_NONE, "Ninguna (se elige aparte)", true);
                        if s.pair.is_none() {
                            let _ = CheckMenuItem(pm, MENU_PAIR_NONE, MF_CHECKED.0);
                        }
                        menu_sep(pm);
                        for (i, h) in horizontals.iter().enumerate().take(200) {
                            menu_add(pm, MENU_PAIR + i as u32, h, true);
                            if s.pair.as_deref() == Some(*h) {
                                let _ = CheckMenuItem(pm, MENU_PAIR + i as u32, MF_CHECKED.0);
                            }
                        }
                        let title = match &s.pair {
                            Some(h) => format!("Sale en vertical con «{h}»"),
                            None => "Sale en vertical con…".to_owned(),
                        };
                        menu_sub(menu, pm, &title);
                    }
                    None => {}
                }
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
                let stinger_name =
                    cfg.video.stinger.as_ref().and_then(|s| std::path::Path::new(&s.path).file_name()).map(|n| format!(" ({})", n.to_string_lossy())).unwrap_or_default();
                menu_add(tm, MENU_STINGER, &format!("Vídeo del stinger y punto de corte…{stinger_name}"), true);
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
                let auto = &cfg.auto_scenes;
                let am = CreatePopupMenu().unwrap_or_default();
                menu_add(am, MENU_AUTO_ON, "Activadas", !auto.rules.is_empty());
                if auto.enabled {
                    let _ = CheckMenuItem(am, MENU_AUTO_ON, MF_CHECKED.0);
                }
                menu_sep(am);
                let t = target.as_deref().unwrap_or("esta escena");
                menu_add(am, MENU_AUTO_ADD, &format!("Poner «{t}» al abrir un programa…"), has);
                menu_add(am, MENU_AUTO_FALLBACK, &format!("Volver a «{t}» al cerrarlos"), has);
                if has && auto.fallback == target {
                    let _ = CheckMenuItem(am, MENU_AUTO_FALLBACK, MF_CHECKED.0);
                }
                if !auto.rules.is_empty() {
                    menu_sep(am);
                    for (i, r) in auto.rules.iter().enumerate().take(80) {
                        menu_add(am, MENU_AUTO_RULE + i as u32, &format!("Quitar: {} → «{}»", r.exe, r.scene), true);
                    }
                }
                let title = if auto.enabled { format!("Escenas automáticas ({})", auto.rules.len()) } else { "Escenas automáticas".to_owned() };
                menu_sub(menu, am, &title);
                menu_sep(menu);
                let cm = CreatePopupMenu().unwrap_or_default();
                let mut names = crate::collections::list_in(&crate::collections::dir());
                if !names.contains(&cfg.collection) {
                    names.push(cfg.collection.clone());
                    names.sort_by_key(|n| n.to_lowercase());
                }
                for (i, n) in names.iter().enumerate().take(100) {
                    menu_add(cm, MENU_COL_PICK + i as u32, n, true);
                    if *n == cfg.collection {
                        let _ = CheckMenuItem(cm, MENU_COL_PICK + i as u32, MF_CHECKED.0);
                    }
                }
                menu_sep(cm);
                menu_add(cm, MENU_COL_NEW, "Nueva colección vacía…", true);
                menu_add(cm, MENU_COL_COPY, "Guardar una copia como…", true);
                menu_add(cm, MENU_COL_FOLDER, "Abrir la carpeta de colecciones", true);
                menu_sub(menu, cm, &format!("Colección: {}", cfg.collection));
                menu_add(menu, MENU_SCENE_IMPORT, "Importar de OBS…", crate::obs_import::current().is_some());
                popup(self.hwnd, menu, at)
            }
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
                MENU_SCENE_VVERSION => {
                    let h = target.clone().unwrap();
                    self.edit(|c| editor::add_vertical_version(c, &h).map(|_| ()))?;
                    message_box(
                        self.hwnd,
                        &format!(
                            "Creada «{h} (9:16)», con «{h}» dentro: colócala a tu gusto como cualquier escena vertical. A partir de ahora, al poner «{h}» sale también esta en vertical (en los destinos marcados «9:16» y, si lo activas en Ajustes, en la grabación vertical)."
                        ),
                    );
                }
                MENU_PAIR_NONE => {
                    let v = target.clone().unwrap();
                    self.edit(|c| editor::set_pair(c, &v, None))?;
                }
                c if (MENU_PAIR..MENU_PAIR + 200).contains(&c) => {
                    let v = target.clone().unwrap();
                    let cfg = self.engine.config();
                    let horizontals: Vec<String> = cfg.scenes.iter().filter(|s| !s.vertical).map(|s| s.name.clone()).collect();
                    if let Some(h) = horizontals.get((c - MENU_PAIR) as usize) {
                        self.edit(|c| editor::set_pair(c, &v, Some(h)))?;
                    }
                }
                MENU_SCENE_RENAME => {
                    let old = target.clone().unwrap();
                    let Some(new) = self.ask("Renombrar escena", "Nombre nuevo:", &old) else { return Ok(()) };
                    self.edit(|c| editor::rename_scene(c, &old, &new))?;
                }
                MENU_SCENE_IMPORT => self.import_obs(false),
                MENU_AUTO_ON => self.edit(|c| {
                    c.auto_scenes.enabled = !c.auto_scenes.enabled;
                    Ok(())
                })?,
                MENU_AUTO_ADD => {
                    let scene = target.clone().unwrap();
                    let Some(exe) = self.pick_program(at) else { return Ok(()) };
                    self.edit(|c| {
                        let a = &mut c.auto_scenes;
                        a.rules.retain(|r| crate::autoscene::normalize(&r.exe) != crate::autoscene::normalize(&exe));
                        a.rules.push(crate::config::AutoSceneRule { exe: exe.clone(), scene: scene.clone() });
                        a.enabled = true;
                        Ok(())
                    })?;
                    self.flash(&format!("Escena automática: al abrir {exe} → «{scene}»"));
                }
                MENU_AUTO_FALLBACK => {
                    let scene = target.clone().unwrap();
                    self.edit(|c| {
                        let a = &mut c.auto_scenes;
                        a.fallback = if a.fallback.as_deref() == Some(scene.as_str()) { None } else { Some(scene.clone()) };
                        Ok(())
                    })?;
                }
                c if (MENU_AUTO_RULE..MENU_AUTO_RULE + 80).contains(&c) => {
                    let i = (c - MENU_AUTO_RULE) as usize;
                    self.edit(|c| {
                        if i < c.auto_scenes.rules.len() {
                            c.auto_scenes.rules.remove(i);
                        }
                        if c.auto_scenes.rules.is_empty() {
                            c.auto_scenes.enabled = false;
                        }
                        Ok(())
                    })?;
                }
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
                MENU_STINGER => self.ask_stinger()?,
                MENU_COL_FOLDER => {
                    let d = crate::collections::dir();
                    std::fs::create_dir_all(&d)?;
                    unsafe { ShellExecuteW(Some(self.hwnd), w!("open"), &wide(&d.display().to_string()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
                }
                MENU_COL_COPY => {
                    let Some(name) = self.ask("Colección", "Nombre de la copia (la actual se queda como está):", &format!("{} (copia)", cfg.collection)) else { return Ok(()) };
                    let name = crate::collections::check_name(&name)?;
                    let d = crate::collections::dir();
                    crate::collections::save_in(&d, &cfg.collection, &crate::collections::Collection::of(&cfg))?;
                    crate::collections::save_in(&d, &name, &crate::collections::Collection::of(&cfg))?;
                    self.switch_collection(&name)?;
                }
                MENU_COL_NEW => {
                    let Some(name) = self.ask("Colección", "Nombre de la colección nueva (empieza vacía):", "Nueva") else { return Ok(()) };
                    let name = crate::collections::check_name(&name)?;
                    let d = crate::collections::dir();
                    if crate::collections::list_in(&d).contains(&name) || name == cfg.collection {
                        anyhow::bail!("ya hay una colección «{name}»");
                    }
                    crate::collections::save_in(&d, &name, &crate::collections::Collection::empty())?;
                    self.switch_collection(&name)?;
                }
                c if (MENU_COL_PICK..MENU_COL_PICK + 100).contains(&c) => {
                    let mut names = crate::collections::list_in(&crate::collections::dir());
                    if !names.contains(&cfg.collection) {
                        names.push(cfg.collection.clone());
                        names.sort_by_key(|n| n.to_lowercase());
                    }
                    if let Some(name) = names.get((c - MENU_COL_PICK) as usize).filter(|n| **n != cfg.collection) {
                        self.switch_collection(name)?;
                    }
                }
                _ if (MENU_TRANS_KIND..MENU_TRANS_KIND + crate::transition::TransitionKind::ALL.len() as u32).contains(&cmd) => {
                    let kind = crate::transition::TransitionKind::ALL[(cmd - MENU_TRANS_KIND) as usize];
                    // Un stinger sin vídeo: se pide antes de elegirlo.
                    if kind == crate::transition::TransitionKind::Stinger && self.engine.config().video.stinger.is_none() {
                        self.ask_stinger()?;
                        if self.engine.config().video.stinger.is_none() {
                            return Ok(());
                        }
                    }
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
    /// Elegir un programa para una escena automática: los que tienen ventana abierta, o
    /// escribir el nombre (el juego no tiene por qué estar abierto al configurarlo).
    fn pick_program(&mut self, at: (i32, i32)) -> Option<String> {
        let mut programs: Vec<(String, String)> = Vec::new();
        for (_, exe, title) in crate::capture::list_windows() {
            if exe.is_empty() || exe.eq_ignore_ascii_case("noobs.exe") || programs.iter().any(|(e, _)| e.eq_ignore_ascii_case(&exe)) {
                continue;
            }
            programs.push((exe, title));
        }
        programs.sort_by_key(|(e, _)| e.to_lowercase());
        programs.truncate(60);
        let cmd = unsafe {
            let menu = CreatePopupMenu().unwrap_or_default();
            menu_add(menu, MENU_AUTO_TYPE, "Escribir el nombre del programa…", true);
            if !programs.is_empty() {
                menu_sep(menu);
            }
            for (i, (exe, title)) in programs.iter().enumerate() {
                menu_add(menu, MENU_AUTO_PICK + i as u32, &format!("{exe} — {}", short(title, 40)), true);
            }
            popup(self.hwnd, menu, at)
        };
        match cmd {
            MENU_AUTO_TYPE => {
                let name = self.ask("Escena automática", "Ejecutable del programa (por ejemplo «League of Legends.exe»):", "")?;
                let name = name.trim().to_owned();
                (!name.is_empty()).then_some(name)
            }
            c if c >= MENU_AUTO_PICK => programs.get((c - MENU_AUTO_PICK) as usize).map(|(e, _)| e.clone()),
            _ => None,
        }
    }

    /// Cambia a otra colección de escenas (guarda antes la actual).
    fn switch_collection(&mut self, name: &str) -> Result<()> {
        if self.engine.is_streaming() || self.engine.is_recording() {
            anyhow::bail!("termina antes la emisión y la grabación para cambiar de colección");
        }
        let cfg = self.engine.config();
        let next = crate::collections::switch_in(&crate::collections::dir(), &cfg, name)?;
        self.history.borrow_mut().record(editor::Layout::of(&cfg));
        self.engine.update_config(|c| *c = next.clone())?;
        if let Some(p) = &mut self.preview {
            p.selected = None;
        }
        self.refresh_lists();
        self.rebuild_audio();
        self.flash(&format!("Colección «{name}»"));
        Ok(())
    }

    /// Elegir el vídeo del stinger, su duración y cuándo cambia la escena.
    fn ask_stinger(&mut self) -> Result<()> {
        const VIDEO: &str = "Vídeo\0*.mp4;*.mov;*.webm;*.mkv;*.avi;*.wmv\0Todos\0*.*\0\0";
        let Some(path) = pick_file(self.hwnd, VIDEO) else { return Ok(()) };
        let cfg = self.engine.config();
        let now = cfg.video.stinger.as_ref().map_or(cfg.video.transition_ms.max(1000) / 2, |s| s.cut_ms);
        let total = if cfg.video.transition_ms >= 500 { cfg.video.transition_ms } else { 1500 };
        let Some(v) = self.ask(
            "Stinger",
            "Duración de la transición (lo que dura el vídeo) y punto de corte, en ms: cuándo cambia la escena por debajo, normalmente cuando el vídeo tapa toda la pantalla:",
            &format!("{total}, {now}"),
        ) else {
            return Ok(());
        };
        let n = parse_numbers(&v, 2).ok_or_else(|| anyhow::anyhow!("escribe dos números, por ejemplo 1500, 700"))?;
        let total = (n[0] as u32).clamp(300, 5000);
        let cut = (n[1] as u32).min(total);
        self.edit(|c| {
            c.video.stinger = Some(crate::config::Stinger { path: path.clone(), cut_ms: cut });
            c.video.transition = crate::transition::TransitionKind::Stinger;
            c.video.transition_ms = total;
            Ok(())
        })
    }

    pub(super) fn import_obs(&mut self, first_run: bool) {
        let Some((collection, profile)) = crate::obs_import::current() else { return };
        let owner = self.hwnd;
        let ask = |text: &str| unsafe { MessageBoxW(Some(owner), &HSTRING::from(text), w!("NoOBS"), MB_YESNO | MB_ICONQUESTION) } == IDYES;
        if self.engine.is_streaming() || self.engine.is_recording() {
            return message_box(self.hwnd, "Termina antes la emisión y la grabación.");
        }
        // La primera vez ya lo eligió en «Primeros pasos»: no se vuelve a preguntar.
        if !first_run
            && !ask(&format!(
                "¿Sustituir tus escenas, fuentes, audio y destinos por los de OBS (colección «{collection}»)? Antes se guarda una copia de lo actual en config.json.antes-de-importar."
            ))
        {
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
