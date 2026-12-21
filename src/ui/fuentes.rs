//! Panel de fuentes: su menú (añadir, ordenar, encajar, filtros, giro), textos, propiedades
//! y el CSS de las fuentes web.

use super::*;

const MENU_MONITOR: u32 = 1000;
const MENU_WINDOW: u32 = 1100;
const MENU_CAMERA: u32 = 1200;
const MENU_IMAGE: u32 = 1300;
const MENU_COLOR: u32 = 1301;
const MENU_WEB: u32 = 1302;
const MENU_EXISTING: u32 = 1400;
pub(super) const MENU_UP: u32 = 1500;
pub(super) const MENU_DOWN: u32 = 1501;
pub(super) const MENU_TOP: u32 = 1502;
pub(super) const MENU_BOTTOM: u32 = 1503;
pub(super) const MENU_FIT: u32 = 1504;
pub(super) const MENU_NATIVE: u32 = 1505;
pub(super) const MENU_RENAME: u32 = 1506;
pub(super) const MENU_PROPS: u32 = 1507;
pub(super) const MENU_REMOVE: u32 = 1508;
pub(super) const MENU_CROP: u32 = 1509;
const MENU_CSS: u32 = 1510;
const MENU_SHUTDOWN: u32 = 1511;
const MENU_CHAT_OVERLAY: u32 = 1303;
const MENU_ALERTS_OVERLAY: u32 = 1307;
const MENU_ALERTS: u32 = 1547;
const MENU_TEXT: u32 = 1304;
const MENU_MEDIA: u32 = 1305;
const MENU_MEDIA_LOOP: u32 = 1540;
const MENU_MEDIA_RESTART: u32 = 1541;
const MENU_SLIDES: u32 = 1306;
const MENU_NEST: u32 = 1600; // 1600–1699: una por escena
const MENU_SLIDES_FOLDER: u32 = 1542;
const MENU_SLIDES_TIME: u32 = 1543;
const MENU_SLIDES_LOOP: u32 = 1544;
const MENU_SLIDES_RANDOM: u32 = 1545;
const MENU_SLIDES_BOX: u32 = 1546;
const MEDIA_FILTER: &str = "Vídeo y audio\0*.mp4;*.mkv;*.mov;*.webm;*.avi;*.wmv;*.m4v;*.mp3;*.wav;*.m4a;*.aac;*.flac;*.ogg;*.wma\0Todos\0*.*\0\0";
const MENU_TEXT_FONT: u32 = 1512;
const MENU_TEXT_COLOR: u32 = 1513;
const MENU_TEXT_OUTLINE: u32 = 1514;
const MENU_TEXT_FILE: u32 = 1515;
const MENU_TEXT_BOX: u32 = 1516;
const MENU_TEXT_ALIGN: u32 = 1517; // 1517–1519
const MENU_FILTER_COLOR: u32 = 1520;
const MENU_FILTER_CHROMA: u32 = 1521;
const MENU_FILTER_CHROMA_COLOR: u32 = 1522;
const MENU_FILTER_CHROMA_TUNE: u32 = 1523;
const MENU_FILTER_RESET: u32 = 1524;
const MENU_FILTER_MASK: u32 = 1525;
const MENU_FILTER_MASK_LUMA: u32 = 1526;
const MENU_FILTER_MASK_OFF: u32 = 1527;
const MENU_FILTER_SCROLL: u32 = 1528;
const MENU_FILTER_BLUR: u32 = 1550;
const MENU_FILTER_SHARPEN: u32 = 1551;
const MENU_VIDEO_DELAY: u32 = 1560;
const MENU_ITEM_FADE: u32 = 1561;
const MENU_GROUP: u32 = 1562;
const MENU_UNGROUP: u32 = 1563;
const MENU_GROUP_EDIT: u32 = 1564;
const MENU_FILTER_LUT: u32 = 1552;
const MENU_FILTER_LUT_AMOUNT: u32 = 1553;
const MENU_FILTER_LUT_OFF: u32 = 1554;
pub(super) const MENU_ROT_RIGHT: u32 = 1530;
pub(super) const MENU_ROT_LEFT: u32 = 1531;
pub(super) const MENU_ROT_180: u32 = 1532;
pub(super) const MENU_ROT_ANY: u32 = 1533;
pub(super) const MENU_FLIP_H: u32 = 1534;
pub(super) const MENU_FLIP_V: u32 = 1535;
pub(super) const MENU_TURN_RESET: u32 = 1536;

/// Nombre corto para una fuente web a partir de su URL.
fn web_name(url: &str) -> String {
    let rest = url.split("://").nth(1).unwrap_or(url);
    let rest = rest.split(['?', '#']).next().unwrap_or(rest).trim_end_matches('/');
    let last = rest.rsplit('/').next().unwrap_or(rest);
    format!("Web {}", short(if last.is_empty() { rest } else { last }, 24))
}

/// Si la fuente tiene «Propiedades…» (o «Cambiar el texto…»).
pub(super) fn has_props(kind: Option<&SourceKind>) -> bool {
    matches!(
        kind,
        Some(SourceKind::Web { .. } | SourceKind::Window { .. } | SourceKind::Image { .. } | SourceKind::Color { .. } | SourceKind::Text { .. } | SourceKind::Media { .. })
    )
}

impl App {
    /// Menú contextual de la lista de fuentes. `at` en coordenadas de pantalla.
    /// `add_only`: solo el submenú de añadir (el botón «+»).
    pub(super) fn source_menu(&mut self, at: (i32, i32), keyboard: bool, add_only: bool) {
        self.source_menu_ex(at, keyboard, add_only, None);
    }

    /// Una orden del menú de fuentes sin enseñarlo (desde la barra de menús), sobre la fuente
    /// elegida en la lista.
    pub(super) fn source_command(&mut self, cmd: u32, at: (i32, i32)) {
        self.source_menu_ex(at, true, false, Some(cmd));
    }

    /// La fuente elegida en la lista de fuentes: su nombre y su tipo.
    pub(super) fn selected_source(&self) -> Option<(String, SourceKind)> {
        let r = unsafe { SendMessageW(item(self.hwnd, ID_SOURCES), LVM_GETNEXTITEM, Some(WPARAM(usize::MAX)), Some(LPARAM(LVNI_SELECTED as isize))) }.0;
        let index = (r >= 0).then(|| self.source_row_to_index(r as usize)).flatten()?;
        let cfg = self.engine.config();
        let name = cfg.scene(&cfg.current_scene)?.items.get(index)?.source.clone();
        let kind = cfg.sources.iter().find(|s| s.name == name)?.kind.clone();
        Some((name, kind))
    }

    fn source_menu_ex(&mut self, at: (i32, i32), keyboard: bool, add_only: bool, forced: Option<u32>) {
        let lv = item(self.hwnd, ID_SOURCES);
        let row = if keyboard {
            let r = unsafe { SendMessageW(lv, LVM_GETNEXTITEM, Some(WPARAM(usize::MAX)), Some(LPARAM(LVNI_SELECTED as isize))) }.0;
            (r >= 0).then_some(r as usize)
        } else {
            let mut pt = POINT { x: at.0, y: at.1 };
            unsafe {
                let _ = ScreenToClient(lv, &mut pt);
            }
            let mut hit = LVHITTESTINFO { pt, ..Default::default() };
            let r = unsafe { SendMessageW(lv, LVM_HITTEST, None, Some(LPARAM(&mut hit as *mut _ as isize))) }.0;
            (r >= 0).then_some(r as usize)
        };
        // Varias seleccionadas (Ctrl o Mayús + clic): se conservan si el clic cae en una de ellas.
        let mut selected_rows = Vec::new();
        let mut r = -1isize;
        loop {
            r = unsafe { SendMessageW(lv, LVM_GETNEXTITEM, Some(WPARAM(r as usize)), Some(LPARAM(LVNI_SELECTED as isize))) }.0;
            if r < 0 {
                break;
            }
            selected_rows.push(r as usize);
        }
        let index = row.and_then(|r| self.source_row_to_index(r));
        let multi = row.is_some_and(|r| selected_rows.len() > 1 && selected_rows.contains(&r));
        let group_indices: Vec<usize> = if multi { selected_rows.iter().filter_map(|&r| self.source_row_to_index(r)).collect() } else { Vec::new() };
        if index.is_some() && !multi {
            self.select_item(index);
        }
        let cfg = self.engine.config();
        let scene = cfg.current_scene.clone();
        let current = index.and_then(|i| cfg.scene(&scene)?.items.get(i).cloned());
        let kind = current.as_ref().and_then(|it| cfg.sources.iter().find(|s| s.name == it.source)).map(|s| s.kind.clone());
        if forced.is_some() && current.is_none() {
            return;
        }

        let own = std::process::id();
        // Desde la barra no hace falta la lista de ventanas, cámaras y pantallas (son para añadir).
        let listing = forced.is_none();
        let mut windows: Vec<(HWND, String, String)> = (if listing { crate::capture::list_windows() } else { Vec::new() })
            .into_iter()
            .filter(|(h, exe, _)| {
                let mut pid = 0;
                unsafe { GetWindowThreadProcessId(*h, Some(&mut pid)) };
                pid != own && exe != "explorer.exe" && exe != "textinputhost.exe" && exe != "applicationframehost.exe"
            })
            .collect();
        windows.truncate(MAX_MENU_ITEMS);
        let cameras = if listing { crate::sources::list_cameras() } else { Vec::new() };
        let monitors = if listing { crate::capture::monitors() } else { Vec::new() };
        let in_scene: Vec<String> = cfg.scene(&scene).map(|s| s.items.iter().map(|i| i.source.clone()).collect()).unwrap_or_default();
        let mut existing: Vec<String> = cfg.sources.iter().map(|s| s.name.clone()).filter(|n| !in_scene.contains(n)).collect();
        existing.truncate(MAX_MENU_ITEMS);

        let cmd = if let Some(c) = forced {
            c
        } else {
            unsafe {
                let menu = CreatePopupMenu().unwrap_or_default();
                let add = CreatePopupMenu().unwrap_or_default();
                let mon = CreatePopupMenu().unwrap_or_default();
                for (i, m) in monitors.iter().enumerate() {
                    let (w, h) = monitor_size(*m);
                    menu_add(mon, MENU_MONITOR + i as u32, &format!("Pantalla {} ({w}×{h}){}", i + 1, if i == 0 { " — principal" } else { "" }), true);
                }
                menu_sub(add, mon, "Pantalla");
                let win = CreatePopupMenu().unwrap_or_default();
                for (i, (_, exe, title)) in windows.iter().enumerate() {
                    menu_add(win, MENU_WINDOW + i as u32, &format!("[{exe}] {}", short(title, 50)), true);
                }
                if windows.is_empty() {
                    menu_add(win, 0, "(no hay ventanas visibles)", false);
                }
                menu_sub(add, win, "Ventana");
                let cam = CreatePopupMenu().unwrap_or_default();
                for (i, c) in cameras.iter().enumerate().take(MAX_MENU_ITEMS) {
                    menu_add(cam, MENU_CAMERA + i as u32, c, true);
                }
                if cameras.is_empty() {
                    menu_add(cam, 0, "(no hay cámaras)", false);
                }
                menu_sub(add, cam, "Cámara");
                menu_add(add, MENU_IMAGE, "Imagen…", true);
                menu_add(add, MENU_COLOR, "Color…", true);
                menu_add(add, MENU_TEXT, "Texto…", true);
                menu_add(add, MENU_MEDIA, "Vídeo o audio (archivo)…", true);
                menu_add(add, MENU_SLIDES, "Presentación de imágenes…", true);
                // Otra escena entera como fuente (sin bucles: ni esta ni las que ya la contienen).
                let nest = CreatePopupMenu().unwrap_or_default();
                let mut any = false;
                for (i, s) in cfg.scenes.iter().enumerate().take(MAX_MENU_ITEMS) {
                    let ok = s.name != scene && !cfg.nests(&s.name, &scene, 0);
                    if ok {
                        menu_add(nest, MENU_NEST + i as u32, &s.name, true);
                        any = true;
                    }
                }
                if !any {
                    menu_add(nest, 0, "(no hay otras escenas)", false);
                }
                menu_sub(add, nest, "Escena");
                menu_add(add, MENU_WEB, "Página web (overlay)…", true);
                menu_add(add, MENU_CHAT_OVERLAY, "Chat en pantalla (Twitch + Kick)", self.overlay.is_some());
                menu_add(add, MENU_ALERTS_OVERLAY, "Alertas en pantalla (Twitch + Kick)", self.overlay.is_some());
                if !existing.is_empty() {
                    menu_sep(add);
                    let ex = CreatePopupMenu().unwrap_or_default();
                    for (i, n) in existing.iter().enumerate() {
                        menu_add(ex, MENU_EXISTING + i as u32, n, true);
                    }
                    menu_sub(add, ex, "Fuente de otra escena");
                }
                if add_only {
                    let _ = DestroyMenu(menu);
                    popup(self.hwnd, add, at)
                } else {
                    menu_sub(menu, add, "Añadir");
                    let has = current.is_some();
                    menu_sep(menu);
                    let props = has_props(kind.as_ref());
                    let is_text = matches!(kind, Some(SourceKind::Text { .. }));
                    menu_add(menu, MENU_PROPS, if is_text { "Cambiar el texto…" } else { "Propiedades…" }, props);
                    if let Some(SourceKind::Slideshow { files, interval_ms, looping, random, .. }) = &kind {
                        let sm = CreatePopupMenu().unwrap_or_default();
                        let n = crate::slides::expand(files).len();
                        menu_add(sm, MENU_SLIDES_FOLDER, &format!("Carpeta de imágenes… ({n} imágenes)"), true);
                        menu_add(sm, MENU_SLIDES_TIME, &format!("Segundos por imagen… ({})", *interval_ms as f32 / 1000.0), true);
                        menu_add(sm, MENU_SLIDES_LOOP, "Repetir en bucle", true);
                        if *looping {
                            let _ = CheckMenuItem(sm, MENU_SLIDES_LOOP, MF_CHECKED.0);
                        }
                        menu_add(sm, MENU_SLIDES_RANDOM, "Orden aleatorio", true);
                        if *random {
                            let _ = CheckMenuItem(sm, MENU_SLIDES_RANDOM, MF_CHECKED.0);
                        }
                        menu_add(sm, MENU_SLIDES_BOX, "Tamaño de la caja…", true);
                        menu_sub(menu, sm, "Presentación");
                    }
                    if let Some(SourceKind::Media { looping, .. }) = &kind {
                        menu_add(menu, MENU_MEDIA_RESTART, "Reiniciar", true);
                        menu_add(menu, MENU_MEDIA_LOOP, "Repetir en bucle", true);
                        if *looping {
                            let _ = CheckMenuItem(menu, MENU_MEDIA_LOOP, MF_CHECKED.0);
                        }
                    }
                    if let Some(SourceKind::Text { file, style, .. }) = &kind {
                        let tm = CreatePopupMenu().unwrap_or_default();
                        menu_add(tm, MENU_TEXT_FONT, &format!("Letra… ({}, {} px)", style.font, style.size), true);
                        menu_add(tm, MENU_TEXT_COLOR, "Color…", true);
                        menu_add(tm, MENU_TEXT_OUTLINE, &format!("Contorno… ({} px)", style.outline), true);
                        menu_sep(tm);
                        for (i, (a, label)) in [
                            (crate::text::TextAlign::Left, "Alinear a la izquierda"),
                            (crate::text::TextAlign::Center, "Centrar"),
                            (crate::text::TextAlign::Right, "Alinear a la derecha"),
                        ]
                        .iter()
                        .enumerate()
                        {
                            menu_add(tm, MENU_TEXT_ALIGN + i as u32, label, true);
                            if style.align == *a {
                                let _ = CheckMenuItem(tm, MENU_TEXT_ALIGN + i as u32, MF_CHECKED.0);
                            }
                        }
                        menu_sep(tm);
                        menu_add(tm, MENU_TEXT_FILE, if file.is_some() { "Dejar de leer del archivo" } else { "Leer de un archivo…" }, true);
                        menu_add(tm, MENU_TEXT_BOX, "Tamaño de la caja…", true);
                        menu_sub(menu, tm, "Texto");
                    }
                    menu_add(menu, MENU_RENAME, "Renombrar…", has);
                    if let Some(SourceKind::Web { shutdown, url, .. }) = &kind {
                        if url.contains("/alertas") && url.contains("127.0.0.1") {
                            menu_add(menu, MENU_ALERTS, "Alertas…", true);
                        }
                        menu_add(menu, MENU_CSS, "CSS personalizado…", true);
                        menu_add(menu, MENU_SHUTDOWN, "Apagar cuando no se ve (ahorra memoria)", true);
                        if *shutdown {
                            let _ = CheckMenuItem(menu, MENU_SHUTDOWN, MF_CHECKED.0);
                        }
                    }
                    menu_sep(menu);
                    menu_add(menu, MENU_UP, "Subir", has);
                    menu_add(menu, MENU_DOWN, "Bajar", has);
                    menu_add(menu, MENU_TOP, "Arriba del todo", has);
                    menu_add(menu, MENU_BOTTOM, "Abajo del todo", has);
                    menu_sep(menu);
                    menu_add(menu, MENU_FIT, "Ajustar al lienzo", has);
                    menu_add(menu, MENU_NATIVE, "Tamaño original", has);
                    menu_add(menu, MENU_CROP, "Recortar…", has);
                    let turned = current.as_ref().is_some_and(|it| it.rotation != 0.0 || it.flip_h || it.flip_v);
                    let tm = CreatePopupMenu().unwrap_or_default();
                    menu_add(tm, MENU_ROT_RIGHT, "Girar 90° a la derecha", has);
                    menu_add(tm, MENU_ROT_LEFT, "Girar 90° a la izquierda", has);
                    menu_add(tm, MENU_ROT_180, "Girar 180°", has);
                    menu_add(tm, MENU_ROT_ANY, "Girar…", has);
                    menu_sep(tm);
                    menu_add(tm, MENU_FLIP_H, "Voltear horizontal (espejo)", has);
                    menu_add(tm, MENU_FLIP_V, "Voltear vertical", has);
                    if let Some(it) = &current {
                        if it.flip_h {
                            let _ = CheckMenuItem(tm, MENU_FLIP_H, MF_CHECKED.0);
                        }
                        if it.flip_v {
                            let _ = CheckMenuItem(tm, MENU_FLIP_V, MF_CHECKED.0);
                        }
                    }
                    menu_sep(tm);
                    menu_add(tm, MENU_TURN_RESET, "Quitar giro y volteo", turned);
                    menu_sub(menu, tm, "Girar y voltear");
                    let filters = current.as_ref().map(|it| it.filters.clone()).unwrap_or_default();
                    let fm = CreatePopupMenu().unwrap_or_default();
                    menu_add(fm, MENU_FILTER_COLOR, "Brillo, contraste, saturación y gamma…", has);
                    menu_add(fm, MENU_FILTER_CHROMA, "Croma (quitar el fondo de color)", has);
                    if filters.chroma.is_some() {
                        let _ = CheckMenuItem(fm, MENU_FILTER_CHROMA, MF_CHECKED.0);
                    }
                    menu_add(fm, MENU_FILTER_CHROMA_COLOR, "Color del croma…", filters.chroma.is_some());
                    menu_add(fm, MENU_FILTER_CHROMA_TUNE, "Ajustar croma…", filters.chroma.is_some());
                    menu_sep(fm);
                    menu_add(fm, MENU_FILTER_MASK, if filters.mask.is_some() { "Cambiar la máscara de imagen…" } else { "Máscara de imagen (cámara redonda, marcos)…" }, has);
                    menu_add(fm, MENU_FILTER_MASK_LUMA, "Máscara: usar el brillo en vez de la transparencia", filters.mask.is_some());
                    if filters.mask.as_ref().is_some_and(|m| m.luma) {
                        let _ = CheckMenuItem(fm, MENU_FILTER_MASK_LUMA, MF_CHECKED.0);
                    }
                    menu_add(fm, MENU_FILTER_MASK_OFF, "Quitar la máscara", filters.mask.is_some());
                    menu_sep(fm);
                    let scroll = filters.scroll.map(|s| format!(" ({}, {} px/s)", s.x, s.y)).unwrap_or_default();
                    menu_add(fm, MENU_FILTER_SCROLL, &format!("Desplazamiento (rótulo que corre)…{scroll}"), has);
                    menu_sep(fm);
                    let blur = if filters.blur > 0.0 { format!(" ({} px)", filters.blur) } else { String::new() };
                    menu_add(fm, MENU_FILTER_BLUR, &format!("Desenfoque…{blur}"), has);
                    let sharpen = if filters.sharpen > 0.0 { format!(" ({})", filters.sharpen) } else { String::new() };
                    menu_add(fm, MENU_FILTER_SHARPEN, &format!("Nitidez…{sharpen}"), has);
                    let lut_name = filters.lut.as_ref().and_then(|l| std::path::Path::new(&l.path).file_name()).map(|n| format!(" ({})", n.to_string_lossy())).unwrap_or_default();
                    menu_add(fm, MENU_FILTER_LUT, &format!("Tabla de color (LUT .cube o .png)…{lut_name}"), has);
                    menu_add(fm, MENU_FILTER_LUT_AMOUNT, "Intensidad de la LUT…", filters.lut.is_some());
                    menu_add(fm, MENU_FILTER_LUT_OFF, "Quitar la LUT", filters.lut.is_some());
                    menu_sep(fm);
                    menu_add(fm, MENU_FILTER_RESET, "Quitar filtros", !filters.is_neutral());
                    menu_sub(menu, fm, if filters.is_neutral() { "Filtros" } else { "Filtros (activos)" });
                    let delay = current.as_ref().and_then(|it| cfg.sources.iter().find(|s| s.name == it.source)).map_or(0, |s| s.delay_ms);
                    let delay_txt = if delay > 0 { format!(" ({delay} ms)") } else { String::new() };
                    menu_add(menu, MENU_VIDEO_DELAY, &format!("Retraso de la imagen…{delay_txt}"), has);
                    let fade = current.as_ref().map_or(0, |it| it.fade_ms);
                    let fade_txt = if fade > 0 { format!(" ({fade} ms)") } else { String::new() };
                    menu_add(menu, MENU_ITEM_FADE, &format!("Fundido al mostrar u ocultar…{fade_txt}"), has);
                    menu_sep(menu);
                    let is_group = current.as_ref().is_some_and(|it| editor::is_group_item(&cfg, it));
                    menu_add(
                        menu,
                        MENU_GROUP,
                        &if group_indices.len() > 1 { format!("Agrupar las {} seleccionadas", group_indices.len()) } else { "Agrupar (elige varias con Ctrl + clic)".to_owned() },
                        group_indices.len() > 1,
                    );
                    if is_group {
                        menu_add(menu, MENU_GROUP_EDIT, "Editar el grupo", true);
                        menu_add(menu, MENU_UNGROUP, "Desagrupar", true);
                    }
                    menu_sep(menu);
                    menu_add(menu, MENU_REMOVE, "Quitar de la escena", has);
                    popup(self.hwnd, menu, at)
                }
            }
        };
        if cmd == 0 {
            return;
        }
        let canvas = self.engine.edit_canvas_size();
        let result: Result<()> = (|| {
            let add_new = |this: &mut Self, src: SourceConfig, rect: (f32, f32, f32, f32)| -> Result<()> {
                this.edit(|c| editor::add_source(c, &scene, src, rect))?;
                let n = this.engine.config().scene(&scene).map_or(0, |s| s.items.len());
                this.select_item(n.checked_sub(1));
                Ok(())
            };
            match cmd {
                _ if (MENU_MONITOR..MENU_MONITOR + 100).contains(&cmd) => {
                    let i = (cmd - MENU_MONITOR) as usize;
                    let rect = editor::fit(canvas, monitor_size(monitors[i]));
                    add_new(self, SourceConfig { name: format!("Pantalla {}", i + 1), kind: SourceKind::Monitor { index: i }, delay_ms: 0 }, rect)?;
                }
                _ if (MENU_WINDOW..MENU_WINDOW + 100).contains(&cmd) => {
                    let (h, exe, title) = &windows[(cmd - MENU_WINDOW) as usize];
                    let mut r = RECT::default();
                    unsafe {
                        let _ = GetClientRect(*h, &mut r);
                    }
                    let rect = editor::fit(canvas, ((r.right - r.left) as u32, (r.bottom - r.top) as u32));
                    let matches = if exe.is_empty() { title.clone() } else { exe.clone() };
                    add_new(self, SourceConfig { name: short(title, 30), kind: SourceKind::Window { matches }, delay_ms: 0 }, rect)?;
                }
                _ if (MENU_CAMERA..MENU_CAMERA + 100).contains(&cmd) => {
                    let name = &cameras[(cmd - MENU_CAMERA) as usize];
                    // Pequeña, abajo a la derecha, como suele ir una webcam.
                    let (w, h) = (canvas.0 as f32 / 4.0, canvas.1 as f32 / 4.0);
                    let m = canvas.0 as f32 / 80.0;
                    let rect = ((canvas.0 as f32 - w - m).round(), (canvas.1 as f32 - h - m).round(), w.round(), h.round());
                    add_new(self, SourceConfig { name: "Cámara".into(), kind: SourceKind::Camera { device: Some(name.clone()) }, delay_ms: 0 }, rect)?;
                }
                MENU_IMAGE => {
                    let Some(path) = pick_image(self.hwnd) else { return Ok(()) };
                    let (w, h, _) = crate::sources::load_image(&path)?;
                    let rect = if w <= canvas.0 && h <= canvas.1 { (0.0, 0.0, w as f32, h as f32) } else { editor::fit(canvas, (w, h)) };
                    let stem = std::path::Path::new(&path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Imagen".into());
                    add_new(self, SourceConfig { name: stem, kind: SourceKind::Image { path }, delay_ms: 0 }, rect)?;
                }
                MENU_COLOR => {
                    let Some(bgra) = pick_color(self.hwnd, [0, 0, 0, 255]) else { return Ok(()) };
                    add_new(self, SourceConfig { name: "Color".into(), kind: SourceKind::Color { bgra }, delay_ms: 0 }, (0.0, 0.0, canvas.0 as f32, canvas.1 as f32))?;
                }
                MENU_TEXT => {
                    let Some(t) = self.ask("Texto", "Texto (escribe \\n para saltar de línea):", "Texto") else { return Ok(()) };
                    let text = crate::text::unescape(&t);
                    let style = crate::text::TextStyle::default();
                    let (w, h) = crate::sources::measure_text(&text, &style)?;
                    let rect = ((canvas.0 as f32 - w as f32) / 2.0, (canvas.1 as f32 - h as f32) / 2.0, w as f32, h as f32);
                    let name = short(text.lines().next().unwrap_or("Texto"), 24);
                    add_new(self, SourceConfig { name, kind: SourceKind::Text { text, file: None, style, width: w, height: h }, delay_ms: 0 }, rect)?;
                }
                MENU_MEDIA => {
                    let Some(path) = pick_file(self.hwnd, MEDIA_FILTER) else { return Ok(()) };
                    // Solo audio (mp3…): no se ve nada, pero tiene que estar en la escena para sonar.
                    let rect = match crate::sources::media_size(&path) {
                        Some((w, h)) if w <= canvas.0 && h <= canvas.1 => (((canvas.0 - w) / 2) as f32, ((canvas.1 - h) / 2) as f32, w as f32, h as f32),
                        Some(size) => editor::fit(canvas, size),
                        None => (0.0, 0.0, canvas.0 as f32, canvas.1 as f32),
                    };
                    let stem = std::path::Path::new(&path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Multimedia".into());
                    add_new(self, SourceConfig { name: stem, kind: SourceKind::Media { path, looping: true }, delay_ms: 0 }, rect)?;
                }
                MENU_MEDIA_RESTART => self.engine.restart_source(&current.clone().unwrap().source),
                _ if (MENU_NEST..MENU_NEST + 100).contains(&cmd) => {
                    let inner = cfg.scenes[(cmd - MENU_NEST) as usize].name.clone();
                    let kind = SourceKind::Scene { scene: inner.clone() };
                    add_new(self, SourceConfig { name: inner, kind, delay_ms: 0 }, (0.0, 0.0, canvas.0 as f32, canvas.1 as f32))?;
                }
                MENU_SLIDES => {
                    let Some(folder) = pick_slides_folder(self.hwnd) else { return Ok(()) };
                    let files = vec![folder];
                    let list = crate::slides::expand(&files);
                    let first = list.first().ok_or_else(|| anyhow::anyhow!("en esa carpeta no hay imágenes"))?;
                    let (w, h, _) = crate::sources::load_image(first)?;
                    // La caja: la primera imagen, encogida si no cabe en el lienzo.
                    let (bw, bh) = if w <= canvas.0 && h <= canvas.1 {
                        (w, h)
                    } else {
                        let r = editor::fit(canvas, (w, h));
                        (r.2 as u32, r.3 as u32)
                    };
                    let rect = (((canvas.0 - bw) / 2) as f32, ((canvas.1 - bh) / 2) as f32, bw as f32, bh as f32);
                    let kind = SourceKind::Slideshow { files, interval_ms: 8000, looping: true, random: false, width: bw, height: bh };
                    add_new(self, SourceConfig { name: "Presentación".into(), kind, delay_ms: 0 }, rect)?;
                }
                MENU_SLIDES_FOLDER | MENU_SLIDES_TIME | MENU_SLIDES_LOOP | MENU_SLIDES_RANDOM | MENU_SLIDES_BOX => {
                    let name = current.clone().unwrap().source;
                    let Some(SourceKind::Slideshow { mut files, mut interval_ms, mut looping, mut random, width, height }) = kind.clone() else { return Ok(()) };
                    let mut size = (width, height);
                    match cmd {
                        MENU_SLIDES_FOLDER => {
                            let Some(folder) = pick_slides_folder(self.hwnd) else { return Ok(()) };
                            files = vec![folder];
                        }
                        MENU_SLIDES_TIME => {
                            let Some(v) = self.ask("Presentación", "Segundos que se ve cada imagen:", &format!("{}", interval_ms as f32 / 1000.0)) else { return Ok(()) };
                            let secs: f32 = v.replace(',', ".").trim_end_matches('s').trim().parse().map_err(|_| anyhow::anyhow!("«{v}» no es un número de segundos"))?;
                            interval_ms = (secs * 1000.0).clamp(100.0, 3_600_000.0) as u32;
                        }
                        MENU_SLIDES_LOOP => looping = !looping,
                        MENU_SLIDES_RANDOM => random = !random,
                        _ => {
                            let Some(s) = self.ask("Presentación", "Tamaño de la caja (ancho×alto); cada imagen se encaja dentro sin deformarse:", &format!("{width}x{height}"))
                            else {
                                return Ok(());
                            };
                            size = parse_size(&s).ok_or_else(|| anyhow::anyhow!("tamaño no válido: «{s}» (ejemplo: 1920x1080)"))?;
                        }
                    }
                    let new = SourceKind::Slideshow { files, interval_ms, looping, random, width: size.0, height: size.1 };
                    self.edit(|c| editor::replace_source_kind(c, &name, new, (width, height), size))?;
                }
                MENU_MEDIA_LOOP => {
                    let name = current.clone().unwrap().source;
                    self.edit(|c| {
                        if let Some(SourceKind::Media { looping, .. }) = c.sources.iter_mut().find(|s| s.name == name).map(|s| &mut s.kind) {
                            *looping = !*looping;
                        }
                        Ok(())
                    })?;
                }
                MENU_TEXT_FONT | MENU_TEXT_COLOR | MENU_TEXT_OUTLINE | MENU_TEXT_FILE | MENU_TEXT_BOX | MENU_TEXT_ALIGN..=1519 => {
                    self.text_menu(&current.clone().unwrap().source, cmd)?;
                }
                MENU_WEB => {
                    let Some(url) = self.ask("Página web", "Dirección de la página (overlay, alertas, chat…):", "http://localhost:8787/") else { return Ok(()) };
                    let kind = SourceKind::Web { url: url.clone(), width: canvas.0, height: canvas.1, css: None, shutdown: false };
                    add_new(self, SourceConfig { name: web_name(&url), kind, delay_ms: 0 }, (0.0, 0.0, canvas.0 as f32, canvas.1 as f32))?;
                }
                MENU_ALERTS_OVERLAY => self.add_alerts_source()?,
                MENU_ALERTS => self.open_alerts(),
                MENU_CHAT_OVERLAY => {
                    let url = format!("{}?max=12&fade=60", self.overlay.as_ref().unwrap().url());
                    // Columna a la derecha, como suele ir el chat; mensajes de abajo arriba.
                    let (cw, ch) = (canvas.0 as f32, canvas.1 as f32);
                    let (w, h) = ((cw * 0.22).round(), (ch * 0.6).round());
                    let rect = ((cw - w - cw * 0.01).round(), ((ch - h) / 2.0).round(), w, h);
                    let kind = SourceKind::Web { url, width: w as u32, height: h as u32, css: None, shutdown: false };
                    add_new(self, SourceConfig { name: "Chat en pantalla".into(), kind, delay_ms: 0 }, rect)?;
                    if self.chat.is_none() {
                        message_box(
                            self.hwnd,
                            "Añadido. Para que salgan mensajes, pon tus canales en la configuración: \"chat\": { \"twitch\": \"tu_canal\", \"kick\": \"tu_canal\" } y pulsa Recargar.",
                        );
                    }
                }
                _ if (MENU_EXISTING..MENU_EXISTING + 100).contains(&cmd) => {
                    let name = existing[(cmd - MENU_EXISTING) as usize].clone();
                    // Mismo sitio que en la escena donde ya estaba.
                    let rect = cfg.scenes.iter().flat_map(|s| &s.items).find(|i| i.source == name).map_or((0.0, 0.0, canvas.0 as f32, canvas.1 as f32), |i| (i.x, i.y, i.w, i.h));
                    self.edit(|c| editor::add_existing(c, &scene, &name, rect))?;
                    let n = self.engine.config().scene(&scene).map_or(0, |s| s.items.len());
                    self.select_item(n.checked_sub(1));
                }
                MENU_UP | MENU_DOWN | MENU_TOP | MENU_BOTTOM => {
                    let i = index.unwrap();
                    let delta = match cmd {
                        MENU_UP => 1,
                        MENU_DOWN => -1,
                        MENU_TOP => isize::MAX / 2,
                        _ => -(isize::MAX / 2),
                    };
                    let to = self.edit(|c| editor::move_item(c, &scene, i, delta))?;
                    self.select_item(Some(to));
                }
                MENU_FIT | MENU_NATIVE => {
                    let i = index.unwrap();
                    let it = current.clone().unwrap();
                    let size = self.engine.source_size(&it.source).unwrap_or((it.w.max(1.0) as u32, it.h.max(1.0) as u32));
                    let rect = if cmd == MENU_FIT { editor::fit(canvas, size) } else { (it.x, it.y, size.0 as f32, size.1 as f32) };
                    self.edit(|c| {
                        let it = c.scene_mut(&scene).and_then(|s| s.items.get_mut(i)).ok_or_else(|| anyhow::anyhow!("el elemento ya no existe"))?;
                        (it.x, it.y, it.w, it.h) = rect;
                        Ok(())
                    })?;
                }
                MENU_CROP => {
                    let i = index.unwrap();
                    let it = current.clone().unwrap();
                    let [l, t, r, b] = it.crop;
                    let Some(text) = self.ask("Recortar", "Píxeles de la fuente a recortar: izquierda, arriba, derecha, abajo", &format!("{l}, {t}, {r}, {b}")) else {
                        return Ok(());
                    };
                    let crop = editor::parse_crop(&text).ok_or_else(|| anyhow::anyhow!("escribe cuatro números separados por comas, por ejemplo 0, 40, 0, 0"))?;
                    let size = self.engine.source_size(&it.source);
                    let rect = editor::recrop_rect((it.x, it.y, it.w, it.h), it.crop, crop, size);
                    self.edit(|c| {
                        let it = c.scene_mut(&scene).and_then(|s| s.items.get_mut(i)).ok_or_else(|| anyhow::anyhow!("el elemento ya no existe"))?;
                        it.crop = crop;
                        (it.x, it.y, it.w, it.h) = rect;
                        Ok(())
                    })?;
                }
                MENU_RENAME => {
                    let old = current.clone().unwrap().source;
                    let Some(new) = self.ask("Renombrar fuente", "Nombre nuevo (cambia en todas las escenas):", &old) else { return Ok(()) };
                    self.edit(|c| editor::rename_source(c, &old, &new))?;
                    self.select_item(index);
                }
                MENU_FILTER_COLOR
                | MENU_FILTER_CHROMA
                | MENU_FILTER_CHROMA_COLOR
                | MENU_FILTER_CHROMA_TUNE
                | MENU_FILTER_RESET
                | MENU_FILTER_MASK
                | MENU_FILTER_MASK_LUMA
                | MENU_FILTER_MASK_OFF
                | MENU_FILTER_SCROLL
                | MENU_FILTER_BLUR
                | MENU_FILTER_SHARPEN
                | MENU_FILTER_LUT
                | MENU_FILTER_LUT_AMOUNT
                | MENU_FILTER_LUT_OFF => {
                    let i = index.unwrap();
                    let mut f = current.clone().unwrap().filters;
                    match cmd {
                        MENU_FILTER_COLOR => {
                            let now = format!("{}, {}, {}, {}", f.brightness, f.contrast, f.saturation, f.gamma);
                            let label = "Brillo (−1 a 1, 0 = igual), contraste (1 = igual), saturación (1 = igual, 0 = gris), gamma (1 = igual, más = sombras más claras):";
                            let Some(v) = self.ask("Color", label, &now) else { return Ok(()) };
                            let n = parse_numbers(&v, 4).ok_or_else(|| anyhow::anyhow!("escribe cuatro números separados por comas, por ejemplo 0.1, 1.1, 1.2, 1"))?;
                            (f.brightness, f.contrast, f.saturation, f.gamma) = (n[0], n[1], n[2], n[3]);
                        }
                        MENU_FILTER_CHROMA => f.chroma = if f.chroma.is_some() { None } else { Some(Default::default()) },
                        MENU_FILTER_CHROMA_COLOR => {
                            let k = f.chroma.unwrap_or_default();
                            let [r, g, b] = k.color;
                            let Some([b2, g2, r2, _]) = pick_color(self.hwnd, [b, g, r, 255]) else { return Ok(()) };
                            f.chroma = Some(crate::compositor::ChromaKey { color: [r2, g2, b2], ..k });
                        }
                        MENU_FILTER_CHROMA_TUNE => {
                            let k = f.chroma.unwrap_or_default();
                            let label = "Similitud (0–1: más = quita más color) y suavidad del borde (0–1):";
                            let Some(v) = self.ask("Croma", label, &format!("{}, {}", k.similarity, k.smoothness)) else { return Ok(()) };
                            let n = parse_numbers(&v, 2).ok_or_else(|| anyhow::anyhow!("escribe dos números, por ejemplo 0.4, 0.08"))?;
                            f.chroma = Some(crate::compositor::ChromaKey { similarity: n[0], smoothness: n[1], ..k });
                        }
                        MENU_FILTER_MASK => {
                            let Some(path) = pick_image(self.hwnd) else { return Ok(()) };
                            crate::sources::load_image(&path)?;
                            let luma = f.mask.as_ref().is_some_and(|m| m.luma);
                            f.mask = Some(crate::compositor::Mask { path, luma });
                        }
                        MENU_FILTER_MASK_LUMA => {
                            if let Some(m) = &mut f.mask {
                                m.luma = !m.luma;
                            }
                        }
                        MENU_FILTER_MASK_OFF => f.mask = None,
                        MENU_FILTER_SCROLL => {
                            let s = f.scroll.unwrap_or_default();
                            let label = "Velocidad en píxeles por segundo, horizontal y vertical (positivo = hacia la izquierda / arriba; 0, 0 = quieto):";
                            let Some(v) = self.ask("Desplazamiento", label, &format!("{}, {}", s.x, s.y)) else { return Ok(()) };
                            let n = parse_numbers(&v, 2).ok_or_else(|| anyhow::anyhow!("escribe dos números, por ejemplo 100, 0"))?;
                            f.scroll = (n[0] != 0.0 || n[1] != 0.0).then_some(crate::compositor::Scroll { x: n[0].clamp(-5000.0, 5000.0), y: n[1].clamp(-5000.0, 5000.0) });
                        }
                        MENU_FILTER_BLUR => {
                            let label = "Radio del desenfoque en píxeles de la fuente (0 = sin desenfoque; 2–5 suave, 20 o más para un fondo difuminado; hasta 100):";
                            let Some(v) = self.ask("Desenfoque", label, &format!("{}", f.blur)) else { return Ok(()) };
                            f.blur = parse_numbers(&v, 1).ok_or_else(|| anyhow::anyhow!("escribe un número, por ejemplo 8"))?[0].clamp(0.0, 100.0);
                        }
                        MENU_FILTER_SHARPEN => {
                            let label = "Nitidez de 0 a 1 (0 = nada; 0,08 es lo que pone OBS; 0,3 ya se nota mucho):";
                            let now = if f.sharpen > 0.0 { f.sharpen } else { 0.08 };
                            let Some(v) = self.ask("Nitidez", label, &format!("{now}")) else { return Ok(()) };
                            f.sharpen = parse_numbers(&v, 1).ok_or_else(|| anyhow::anyhow!("escribe un número, por ejemplo 0.1"))?[0].clamp(0.0, 1.0);
                        }
                        MENU_FILTER_LUT => {
                            let Some(path) = pick_file(self.hwnd, "Tablas de color\0*.cube;*.png\0Todos\0*.*\0\0") else { return Ok(()) };
                            crate::lut::load(&path)?; // que avise ya si no vale
                            let amount = f.lut.as_ref().map_or(1.0, |l| l.amount);
                            f.lut = Some(crate::compositor::Lut { path, amount });
                        }
                        MENU_FILTER_LUT_AMOUNT => {
                            let Some(l) = f.lut.as_mut() else { return Ok(()) };
                            let label = "Intensidad de la tabla de color, de 0 a 1 (1 = entera; 0,5 = a medias con la imagen original):";
                            let Some(v) = self.ask("Tabla de color", label, &format!("{}", l.amount)) else { return Ok(()) };
                            l.amount = parse_numbers(&v, 1).ok_or_else(|| anyhow::anyhow!("escribe un número, por ejemplo 0.7"))?[0].clamp(0.0, 1.0);
                        }
                        MENU_FILTER_LUT_OFF => f.lut = None,
                        _ => f = Default::default(),
                    }
                    self.edit(|c| {
                        let it = c.scene_mut(&scene).and_then(|s| s.items.get_mut(i)).ok_or_else(|| anyhow::anyhow!("el elemento ya no existe"))?;
                        it.filters = f;
                        Ok(())
                    })?;
                }
                MENU_ROT_RIGHT | MENU_ROT_LEFT | MENU_ROT_180 | MENU_ROT_ANY | MENU_FLIP_H | MENU_FLIP_V | MENU_TURN_RESET => {
                    let i = index.unwrap();
                    let it = current.clone().unwrap();
                    let rotation = match cmd {
                        MENU_ROT_RIGHT => Some(it.rotation + 90.0),
                        MENU_ROT_LEFT => Some(it.rotation - 90.0),
                        MENU_ROT_180 => Some(it.rotation + 180.0),
                        MENU_ROT_ANY => {
                            let Some(v) = self.ask("Girar", "Grados en el sentido de las agujas del reloj (por ejemplo 15 o -10):", &format!("{}", it.rotation)) else {
                                return Ok(());
                            };
                            let deg: f32 = v.trim().trim_end_matches('°').trim().replace(',', ".").parse().map_err(|_| anyhow::anyhow!("«{v}» no es un número de grados"))?;
                            Some(deg)
                        }
                        _ => None,
                    };
                    self.edit(|c| {
                        let it = c.scene_mut(&scene).and_then(|s| s.items.get_mut(i)).ok_or_else(|| anyhow::anyhow!("el elemento ya no existe"))?;
                        match cmd {
                            MENU_FLIP_H => it.flip_h = !it.flip_h,
                            MENU_FLIP_V => it.flip_v = !it.flip_v,
                            MENU_TURN_RESET => (it.rotation, it.flip_h, it.flip_v) = (0.0, false, false),
                            _ => it.rotation = rotation.unwrap_or(0.0).rem_euclid(360.0),
                        }
                        Ok(())
                    })?;
                }
                MENU_CSS => self.edit_css(&current.clone().unwrap().source)?,
                MENU_GROUP => {
                    let Some(name) = self.ask("Agrupar", "Nombre del grupo:", "Grupo") else { return Ok(()) };
                    let indices = group_indices.clone();
                    self.edit(|c| editor::group_items(c, &scene, &indices, name.trim()).map(|_| ()))?;
                }
                MENU_UNGROUP => {
                    let i = index.unwrap();
                    self.edit(|c| editor::ungroup(c, &scene, i))?;
                }
                MENU_GROUP_EDIT => {
                    let source = current.clone().unwrap().source;
                    let group = match self.engine.config().sources.iter().find(|s| s.name == source).map(|s| s.kind.clone()) {
                        Some(SourceKind::Scene { scene }) => scene,
                        _ => return Ok(()),
                    };
                    self.engine.set_scene(&group)?;
                    self.flash(&format!("Editando el grupo «{group}»: pulsa una escena para volver"));
                }
                MENU_ITEM_FADE => {
                    let i = index.unwrap();
                    let it = current.clone().unwrap();
                    let label = format!("Fundido de «{}» al mostrarla u ocultarla, en milisegundos (0 = de golpe; 300–600 queda suave):", it.source);
                    let Some(v) = self.ask("Fundido", &label, &it.fade_ms.to_string()) else { return Ok(()) };
                    let ms: u32 = v.trim().trim_end_matches("ms").trim().parse().map_err(|_| anyhow::anyhow!("«{v}» no es un número de milisegundos"))?;
                    let ms = ms.min(5000);
                    self.edit(|c| {
                        if let Some(item) = c.scenes.iter_mut().find(|s| s.name == scene).and_then(|s| s.items.get_mut(i)) {
                            item.fade_ms = ms;
                        }
                        Ok(())
                    })?;
                }
                MENU_VIDEO_DELAY => {
                    let name = current.clone().unwrap().source;
                    let now = self.engine.config().sources.iter().find(|s| s.name == name).map_or(0, |s| s.delay_ms);
                    let label = format!(
                        "Retraso de la imagen de «{name}», en milisegundos (0 = sin retraso, máximo {}). Sirve para cuadrar una cámara que llega antes que el juego o que tu voz:",
                        crate::sources::MAX_VIDEO_DELAY_MS
                    );
                    let Some(v) = self.ask("Retraso de la imagen", &label, &now.to_string()) else { return Ok(()) };
                    let ms: u32 = v.trim().trim_end_matches("ms").trim().parse().map_err(|_| anyhow::anyhow!("«{v}» no es un número de milisegundos"))?;
                    if ms > crate::sources::MAX_VIDEO_DELAY_MS {
                        anyhow::bail!("como mucho {} ms", crate::sources::MAX_VIDEO_DELAY_MS);
                    }
                    self.edit(|c| {
                        if let Some(s) = c.sources.iter_mut().find(|s| s.name == name) {
                            s.delay_ms = ms;
                        }
                        Ok(())
                    })?;
                }
                MENU_SHUTDOWN => {
                    let name = current.clone().unwrap().source;
                    self.edit(|c| {
                        if let Some(SourceKind::Web { shutdown, .. }) = c.sources.iter_mut().find(|s| s.name == name).map(|s| &mut s.kind) {
                            *shutdown = !*shutdown;
                        }
                        Ok(())
                    })?;
                }
                MENU_PROPS => self.source_props(&current.clone().unwrap().source, kind.clone().unwrap())?,
                MENU_REMOVE => {
                    let i = index.unwrap();
                    self.edit(|c| editor::remove_item(c, &scene, i))?;
                    self.select_item(None);
                }
                _ => {}
            }
            Ok(())
        })();
        if let Err(e) = result {
            message_box(self.hwnd, &format!("{e:#}"));
        }
    }

    /// Guarda una fuente de texto. Sin `boxed` (tamaño de caja elegido a mano), la caja se
    /// ajusta al texto escrito; con archivo, se mantiene. Los elementos que la usan
    /// crecen o encogen con ella para que la letra no se deforme.
    fn set_text(&mut self, name: &str, old: (u32, u32), text: String, file: Option<String>, style: crate::text::TextStyle, boxed: Option<(u32, u32)>) -> Result<()> {
        let new = match (boxed, &file) {
            (Some(b), _) => b,
            (None, None) => crate::sources::measure_text(&text, &style)?,
            (None, Some(f)) => {
                // La primera vez, del tamaño de lo que haya ahora en el archivo (y algo de aire).
                let content = crate::sources::text_content("", Some(f))?;
                let (w, h) = crate::sources::measure_text(&content, &style)?;
                (w.max(style.size * 8), h)
            }
        };
        let (width, height) = new;
        self.edit(|c| editor::replace_source_kind(c, name, SourceKind::Text { text, file, style, width, height }, old, new))
    }

    fn text_menu(&mut self, name: &str, cmd: u32) -> Result<()> {
        let cfg = self.engine.config();
        let Some(SourceKind::Text { text, file, mut style, width, height }) = cfg.sources.iter().find(|s| s.name == name).map(|s| s.kind.clone()) else { return Ok(()) };
        let old = (width, height);
        // Con archivo, la caja no cambia sola al cambiar la letra: el texto ya lo hace.
        let keep = file.as_ref().map(|_| old);
        match cmd {
            MENU_TEXT_FONT => {
                let Some(s) = pick_font(self.hwnd, &style) else { return Ok(()) };
                style = s;
            }
            MENU_TEXT_COLOR => {
                let Some(c) = pick_color(self.hwnd, style.color) else { return Ok(()) };
                style.color = [c[0], c[1], c[2], style.color[3]];
            }
            MENU_TEXT_OUTLINE => {
                let Some(v) = self.ask("Contorno", "Grosor del contorno en píxeles (0 = sin contorno):", &style.outline.to_string()) else { return Ok(()) };
                let px: u32 = v.trim_end_matches("px").trim().parse().map_err(|_| anyhow::anyhow!("«{v}» no es un número de píxeles"))?;
                style.outline = px.min(crate::text::MAX_OUTLINE);
                if px > 0 {
                    let Some(c) = pick_color(self.hwnd, style.outline_color) else { return Ok(()) };
                    style.outline_color = c;
                }
            }
            MENU_TEXT_FILE => {
                return match file {
                    Some(_) => self.set_text(name, old, text, None, style, None),
                    None => {
                        let Some(path) = pick_file(self.hwnd, "Texto\0*.txt\0Todos\0*.*\0\0") else { return Ok(()) };
                        self.set_text(name, old, text, Some(path), style, None)
                    }
                };
            }
            MENU_TEXT_BOX => {
                let Some(s) = self.ask("Caja del texto", "Tamaño de la caja (ancho×alto). Lo que no quepa a lo ancho pasa a la línea siguiente:", &format!("{width}x{height}"))
                else {
                    return Ok(());
                };
                let size = parse_size(&s).ok_or_else(|| anyhow::anyhow!("tamaño no válido: «{s}» (ejemplo: 800x120)"))?;
                return self.set_text(name, old, text, file, style, Some(size));
            }
            _ => {
                style.align = [crate::text::TextAlign::Left, crate::text::TextAlign::Center, crate::text::TextAlign::Right][(cmd - MENU_TEXT_ALIGN).min(2) as usize];
                return self.set_text(name, old, text, file, style, Some(old));
            }
        }
        self.set_text(name, old, text, file, style, keep)
    }

    fn source_props(&mut self, name: &str, kind: SourceKind) -> Result<()> {
        let new_kind = match kind {
            SourceKind::Web { url, width, height, css, shutdown } => {
                let Some(url) = self.ask("Página web", "Dirección de la página:", &url) else { return Ok(()) };
                let size = self.ask("Página web", "Tamaño de la página (ancho×alto):", &format!("{width}x{height}"));
                let (width, height) = match size {
                    Some(s) => parse_size(&s).ok_or_else(|| anyhow::anyhow!("tamaño no válido: «{s}» (ejemplo: 1920x1080)"))?,
                    None => (width, height),
                };
                SourceKind::Web { url, width, height, css, shutdown }
            }
            SourceKind::Window { matches } => {
                let Some(m) = self.ask("Ventana", "Texto del ejecutable o del título de la ventana (ej. league of legends.exe):", &matches) else { return Ok(()) };
                SourceKind::Window { matches: m }
            }
            SourceKind::Image { .. } => {
                let Some(path) = pick_image(self.hwnd) else { return Ok(()) };
                crate::sources::load_image(&path)?;
                SourceKind::Image { path }
            }
            SourceKind::Color { bgra } => {
                let Some(bgra) = pick_color(self.hwnd, bgra) else { return Ok(()) };
                SourceKind::Color { bgra }
            }
            SourceKind::Media { looping, .. } => {
                let Some(path) = pick_file(self.hwnd, MEDIA_FILTER) else { return Ok(()) };
                SourceKind::Media { path, looping }
            }
            SourceKind::Text { file: Some(_), .. } => return self.text_menu(name, MENU_TEXT_FILE),
            SourceKind::Text { text, file: None, style, width, height } => {
                let Some(t) = self.ask("Texto", "Texto (escribe \\n para saltar de línea):", &crate::text::escape(&text)) else { return Ok(()) };
                return self.set_text(name, (width, height), crate::text::unescape(&t), None, style, None);
            }
            other => other,
        };
        self.edit(|c| {
            let s = c.sources.iter_mut().find(|s| s.name == name).ok_or_else(|| anyhow::anyhow!("la fuente ya no existe"))?;
            s.kind = new_kind;
            Ok(())
        })
    }
}

// ------------------------------------------------------------------ CSS de fuentes web

impl App {
    /// Abre el CSS de la fuente en el Bloc de notas; cada vez que se guarda, se aplica
    /// (la página se recarga con el estilo nuevo). Se vigila durante dos horas.
    fn edit_css(&mut self, name: &str) -> Result<()> {
        let cfg = self.engine.config();
        let Some(SourceKind::Web { css, .. }) = cfg.sources.iter().find(|s| s.name == name).map(|s| &s.kind) else { return Ok(()) };
        let dir = std::env::temp_dir().join("Streamingo");
        std::fs::create_dir_all(&dir)?;
        let safe: String = name.chars().map(|c| if c.is_alphanumeric() { c } else { '_' }).collect();
        let path = dir.join(format!("{safe}.css"));
        std::fs::write(&path, format!("{}{}", css_header(name), css.clone().unwrap_or_default()))?;
        unsafe { ShellExecuteW(Some(self.hwnd), w!("open"), w!("notepad.exe"), &wide(&format!("\"{}\"", path.display())), PCWSTR::null(), SW_SHOWNORMAL) };
        let tx = self.css_done.0.clone();
        let name = name.to_owned();
        std::thread::Builder::new().name("editor css".into()).spawn(move || {
            let modified = |p: &std::path::Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
            let mut last = modified(&path);
            let until = Instant::now() + std::time::Duration::from_secs(2 * 3600);
            while Instant::now() < until {
                std::thread::sleep(std::time::Duration::from_millis(500));
                let now = modified(&path);
                if now.is_none() {
                    return;
                }
                if now != last {
                    last = now;
                    if let Ok(text) = std::fs::read_to_string(&path)
                        && tx.send((name.clone(), strip_css_header(&text))).is_err()
                    {
                        return;
                    }
                }
            }
        })?;
        Ok(())
    }
}

fn css_header(name: &str) -> String {
    format!("/* CSS de «{name}» en Streamingo. Guarda (Ctrl+S) para aplicarlo. */\r\n")
}

/// Quita la línea de aviso (y la marca BOM que pueda poner el editor).
fn strip_css_header(text: &str) -> String {
    let text = text.trim_start_matches('\u{feff}');
    match text.split_once('\n') {
        Some((first, rest)) if first.starts_with("/* CSS de «") => rest.to_owned(),
        _ => text.to_owned(),
    }
}
