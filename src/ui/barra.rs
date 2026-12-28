//! Barra de menús de arriba (Archivo, Edición, Ver, Herramientas y Ayuda), donde se busca la
//! configuración en cualquier programa de Windows.
//!
//! La barra la dibujamos nosotros con los colores de la app (la de Windows sale clara) y cada
//! menú es uno de los emergentes de siempre (`menu_add`, `menu_sub`…), que ya salen oscuros.
//! Para que se comporte como una barra de verdad (pasar de un menú a otro con el ratón o con
//! las flechas), mientras uno está abierto un gancho `WH_MSGFILTER` mira el ratón y el teclado
//! del bucle del menú. Alt, F10 y Alt+letra la abren con el teclado.
//!
//! Casi todas las órdenes son las de los menús contextuales (con los mismos números), así que
//! hacen exactamente lo mismo desde los dos sitios.

use super::escenas::{MENU_AUTO_ADD, MENU_AUTO_FALLBACK, MENU_AUTO_ON, MENU_AUTO_RULE, MENU_COL_COPY, MENU_COL_FOLDER, MENU_COL_NEW, MENU_COL_PICK, MENU_SCENE_IMPORT};
use super::fuentes::*;
use super::paneles::{MENU_PANEL_RESET, MENU_PANEL_SIDE};
use super::vista_previa::{MENU_ABOUT, MENU_MULTIVIEW, MENU_PROJECTOR_CLOSE, MENU_PROJECTOR_WINDOW, MENU_SCREENSHOT, MENU_STATS};
use super::*;
use crate::hotkeys::HotkeyAction;
use anyhow::Context;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_F10, VK_RETURN, VK_SPACE};

/// Alto de la barra (px lógicos).
pub(super) const BAR_H: i32 = 30;

/// Dónde se cuentan los problemas.
const ISSUES_URL: &str = "https://github.com/sbitasdev/streamingo/issues";

/// Los menús de la barra, con la letra de Alt tras «&».
pub(super) const MENUS: [&str; 5] = ["&Archivo", "&Edición", "&Ver", "&Herramientas", "Ay&uda"];

// Órdenes propias de la barra (las demás son las de los menús contextuales).
const BAR_PROFILE_NEW: u32 = 6000;
const BAR_PROFILE_COPY: u32 = 6001;
const BAR_PROFILE_IMPORT: u32 = 6002;
const BAR_PROFILE_EXPORT: u32 = 6003;
const BAR_PROFILE_FOLDER: u32 = 6004;
const BAR_RECORDINGS: u32 = 6010;
const BAR_LOGS: u32 = 6011;
const BAR_EXIT: u32 = 6019;
const BAR_UNDO: u32 = 6020;
const BAR_REDO: u32 = 6021;
const BAR_SOURCE_MORE: u32 = 6022;
const BAR_SETTINGS: u32 = 6040;
const BAR_KEYS: u32 = 6041;
const BAR_ALERTS: u32 = 6042;
const BAR_WIZARD: u32 = 6070;
const BAR_UPDATES: u32 = 6071;
const BAR_ISSUE: u32 = 6072;
const BAR_PROFILE_PICK: u32 = 6100; // 6100–6199
const BAR_PANEL: u32 = 6200; // 6200–6209: uno por panel
const BAR_HOTKEY: u32 = 6300; // 6300–6309
const BAR_LANG: u32 = 6400; // 6400–6409

/// Atajos globales que no van ligados a una escena ni a una entrada de audio.
const HOTKEYS: [(&str, HotkeyAction); 6] = [
    ("Emitir o terminar el directo…", HotkeyAction::ToggleStream),
    ("Grabar o parar…", HotkeyAction::ToggleRecord),
    ("Pausar o reanudar la grabación…", HotkeyAction::ToggleRecordPause),
    ("Guardar la repetición…", HotkeyAction::SaveReplay),
    ("Pasar a directo (modo estudio)…", HotkeyAction::Transition),
    ("Captura del lienzo (PNG)…", HotkeyAction::Screenshot),
];

/// La letra que va tras «&» (en minúscula), la que abre el menú con Alt.
pub(super) fn mnemonic(label: &str) -> Option<char> {
    let mut it = label.chars();
    while let Some(c) = it.next() {
        if c == '&' {
            return it.next().filter(|c| *c != '&').map(|c| c.to_lowercase().next().unwrap_or(c));
        }
    }
    None
}

/// El menú cuya letra es `c` (en el idioma de la interfaz).
fn menu_for_letter(c: char) -> Option<usize> {
    let c = c.to_lowercase().next()?;
    MENUS.iter().position(|m| mnemonic(&crate::i18n::t(m)) == Some(c))
}

/// Estado de la barra (lo pinta `paint`, que solo tiene `&self`).
#[derive(Clone, Copy, Default, Debug)]
pub(super) struct BarState {
    /// Con el ratón encima.
    pub hot: Option<usize>,
    /// Desplegado ahora.
    pub open: Option<usize>,
    /// Elegido con el teclado (Alt o F10) sin desplegar.
    pub focus: Option<usize>,
    /// Subrayar las letras de Alt (al usar el teclado).
    pub cues: bool,
    /// Alt pulsado sin otra tecla ni clic entre medias: al soltarlo se va a la barra.
    pub alt_alone: bool,
}

/// Lo que mira el gancho mientras un menú de la barra está abierto.
#[derive(Clone, Copy)]
struct Track {
    /// Sitios de los menús de la barra, en coordenadas de pantalla.
    items: [RECT; 5],
    cur: usize,
    /// Menú que abrir después de cerrar este (y si con el teclado).
    next: Option<(usize, bool)>,
    root: isize,
    /// Submenú donde está la selección ahora, y si lo elegido abre otro submenú.
    active: isize,
    selected_popup: bool,
    /// Esc en el menú principal: se vuelve a la barra, no a la ventana.
    escaped: bool,
}

thread_local! {
    static TRACK: Cell<Option<Track>> = const { Cell::new(None) };
}

/// WM_MENUSELECT de la ventana principal: en qué submenú está la selección.
pub(super) fn menu_select(wparam: WPARAM, lparam: LPARAM) {
    if let Some(mut t) = TRACK.get() {
        let flags = hiword(wparam.0) as u32;
        if flags != 0xFFFF {
            t.active = lparam.0;
            t.selected_popup = flags & MF_POPUP.0 != 0;
            TRACK.set(Some(t));
        }
    }
}

unsafe extern "system" fn menu_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if code == MSGF_MENU as i32
            && let Some(mut t) = TRACK.get()
        {
            let msg = &*(lparam.0 as *const MSG);
            let n = t.items.len();
            let mut jump = None;
            match msg.message {
                WM_MOUSEMOVE => {
                    let p = msg.pt;
                    if let Some(j) = t.items.iter().position(|r| contains(r, p.x, p.y)).filter(|j| *j != t.cur) {
                        jump = Some((j, false));
                    }
                }
                // Clic en el mismo menú de la barra: se cierra sin hacer nada.
                WM_LBUTTONDOWN if contains(&t.items[t.cur], msg.pt.x, msg.pt.y) => {
                    let _ = EndMenu();
                    return LRESULT(1);
                }
                WM_KEYDOWN => match VIRTUAL_KEY(msg.wParam.0 as u16) {
                    VK_LEFT if t.active == t.root || t.active == 0 => jump = Some(((t.cur + n - 1) % n, true)),
                    VK_RIGHT if !t.selected_popup => jump = Some(((t.cur + 1) % n, true)),
                    VK_ESCAPE if t.active == t.root || t.active == 0 => {
                        t.escaped = true;
                        TRACK.set(Some(t));
                    }
                    _ => {}
                },
                _ => {}
            }
            if let Some(j) = jump {
                t.next = Some(j);
                TRACK.set(Some(t));
                let _ = EndMenu();
                return LRESULT(1);
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }
}

impl App {
    /// Sitio de cada menú de la barra, en coordenadas de la ventana.
    pub(super) fn bar_items(&self) -> Vec<RECT> {
        let h = self.px(BAR_H);
        let mut x = self.px(6);
        let mut out = Vec::with_capacity(MENUS.len());
        unsafe {
            let hdc = GetDC(Some(self.hwnd));
            let old = SelectObject(hdc, theme::fonts().text.into());
            for m in MENUS {
                let mut buf: Vec<u16> = crate::i18n::t(m).encode_utf16().collect();
                let mut r = RECT::default();
                DrawTextW(hdc, &mut buf, &mut r, DT_CALCRECT | DT_SINGLELINE);
                let w = r.right - r.left + self.px(22);
                out.push(RECT { left: x, top: 0, right: x + w, bottom: h - 1 });
                x += w;
            }
            SelectObject(hdc, old);
            ReleaseDC(Some(self.hwnd), hdc);
        }
        out
    }

    pub(super) fn bar_at(&self, x: i32, y: i32) -> Option<usize> {
        if y >= self.px(BAR_H) {
            return None;
        }
        self.bar_items().iter().position(|r| contains(r, x, y))
    }

    pub(super) fn paint_bar(&self, dc: HDC, w: i32) {
        let h = self.px(BAR_H);
        theme::fill(dc, RECT { left: 0, top: 0, right: w, bottom: h }, theme::STATUS_BG);
        theme::fill(dc, RECT { left: 0, top: h - 1, right: w, bottom: h }, theme::BORDER);
        let st = self.bar.get();
        let items = self.bar_items();
        for (i, r) in items.iter().enumerate() {
            let open = st.open == Some(i);
            let lit = st.hot == Some(i) || st.focus == Some(i);
            let pill = RECT { left: r.left + self.px(2), top: r.top + self.px(3), right: r.right - self.px(2), bottom: r.bottom - self.px(3) };
            if open {
                theme::round(dc, pill, self.px(6), theme::ACCENT_DIM, None);
                // Una raya rosa bajo el menú abierto, como el resto de cosas activas de la app.
                let bar = RECT { left: pill.left + self.px(8), top: pill.bottom - self.px(2), right: pill.right - self.px(8), bottom: pill.bottom };
                theme::round(dc, bar, self.px(2), theme::ACCENT, None);
            } else if lit {
                theme::round(dc, pill, self.px(6), theme::RAISED_HOT, None);
            }
            let mut buf: Vec<u16> = crate::i18n::t(MENUS[i]).encode_utf16().collect();
            let mut tr = *r;
            let hide = if st.cues { DRAW_TEXT_FORMAT(0) } else { DT_HIDEPREFIX };
            unsafe {
                let old = SelectObject(dc, theme::fonts().text.into());
                SetTextColor(
                    dc,
                    if open {
                        theme::WHITE
                    } else if lit {
                        theme::TEXT
                    } else {
                        theme::TITLE
                    },
                );
                SetBkMode(dc, TRANSPARENT);
                DrawTextW(dc, &mut buf, &mut tr, DT_CENTER | DT_VCENTER | DT_SINGLELINE | hide);
                SelectObject(dc, old);
            }
        }
        // A la derecha, discreto: con qué perfil y qué colección se está trabajando.
        let cfg = self.engine.config();
        let note = crate::i18n::t(&format!("Perfil: {} · Colección: {}", cfg.profile, cfg.collection)).into_owned();
        let left = items.last().map_or(0, |r| r.right) + self.px(24);
        let r = RECT { left, top: 0, right: w - self.px(12), bottom: h - 1 };
        if r.right - r.left > self.px(80) {
            theme::text(dc, &note, r, theme::fonts().small, theme::MUTED, DT_RIGHT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        }
    }

    fn redraw_bar(&self) {
        let (w, _) = self.client();
        let r = RECT { left: 0, top: 0, right: w, bottom: self.px(BAR_H) };
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), Some(&r), false);
            let _ = UpdateWindow(self.hwnd);
        }
    }

    fn set_bar(&self, f: impl FnOnce(&mut BarState)) {
        let before = self.bar.get();
        let mut st = before;
        f(&mut st);
        self.bar.set(st);
        if (st.hot, st.open, st.focus, st.cues) != (before.hot, before.open, before.focus, before.cues) {
            self.redraw_bar();
        }
    }

    /// El ratón se mueve por la ventana: resaltar el menú de la barra que hay debajo.
    pub(super) fn bar_hover(&self, x: i32, y: i32) {
        let hot = self.bar_at(x, y);
        if hot.is_some() && self.bar.get().hot.is_none() {
            use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
            let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: self.hwnd, dwHoverTime: 0 };
            unsafe {
                let _ = TrackMouseEvent(&mut t);
            }
        }
        self.set_bar(|b| b.hot = hot);
    }

    pub(super) fn bar_leave(&self) {
        self.set_bar(|b| b.hot = None);
    }

    /// Sale del modo teclado de la barra (Esc, un clic, la ventana pierde el foco…).
    pub(super) fn bar_unfocus(&self) {
        self.set_bar(|b| {
            b.focus = None;
            b.cues = false;
            b.alt_alone = false;
        });
    }

    /// Las teclas de la ventana principal antes de repartirlas: Alt, F10, Alt+letra y, con la
    /// barra elegida, las flechas. Devuelve si se las ha quedado.
    pub(super) fn bar_key(&mut self, msg: &MSG) -> bool {
        let vk = VIRTUAL_KEY(msg.wParam.0 as u16);
        let focus = self.bar.get().focus;
        match msg.message {
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                if vk == VK_MENU {
                    if focus.is_some() {
                        // Alt otra vez: se deja la barra (y soltarlo no la vuelve a abrir).
                        self.bar_unfocus();
                        self.swallow_alt = true;
                        return true;
                    }
                    // Mantenerlo pulsado repite el mensaje: solo cuenta la primera vez.
                    if msg.lParam.0 & (1 << 30) == 0 {
                        self.set_bar(|b| b.alt_alone = true);
                    }
                    return false;
                }
                self.set_bar(|b| b.alt_alone = false);
                let mods = unsafe { GetKeyState(VK_CONTROL.0 as i32) < 0 || GetKeyState(VK_SHIFT.0 as i32) < 0 };
                if vk == VK_F10 && !mods && focus.is_none() {
                    self.set_bar(|b| {
                        b.focus = Some(0);
                        b.cues = true;
                    });
                    return true;
                }
                let Some(i) = focus else { return false };
                let n = MENUS.len();
                match vk {
                    VK_LEFT => self.set_bar(|b| b.focus = Some((i + n - 1) % n)),
                    VK_RIGHT => self.set_bar(|b| b.focus = Some((i + 1) % n)),
                    VK_DOWN | VK_UP | VK_RETURN | VK_SPACE => self.open_bar_menu(i, true),
                    VK_ESCAPE | VK_F10 => self.bar_unfocus(),
                    _ => {
                        let letter = char::from_u32(vk.0 as u32).filter(|c| c.is_ascii_alphanumeric());
                        // Una letra que no es de ningún menú no hace nada (se queda en la barra).
                        if let Some(j) = letter.and_then(menu_for_letter) {
                            self.open_bar_menu(j, true);
                        }
                    }
                }
                true
            }
            WM_SYSKEYUP if vk == VK_MENU => {
                let alone = self.bar.get().alt_alone;
                self.set_bar(|b| b.alt_alone = false);
                // Tras recortar con Alt en la vista previa, soltar Alt no abre nada.
                if std::mem::take(&mut self.swallow_alt) {
                    return true;
                }
                if alone && focus.is_none() {
                    self.set_bar(|b| {
                        b.focus = Some(0);
                        b.cues = true;
                    });
                }
                // Siempre: sin menú de Windows, dejarlo pasar entraría en un modo de menú invisible.
                true
            }
            WM_SYSCHAR => {
                let Some(c) = char::from_u32(msg.wParam.0 as u32) else { return false };
                // Alt+Espacio: el menú de la ventana, como siempre.
                if c == ' ' {
                    return false;
                }
                match menu_for_letter(c) {
                    Some(j) => {
                        self.open_bar_menu(j, true);
                        true
                    }
                    None => false,
                }
            }
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_NCLBUTTONDOWN => {
                self.set_bar(|b| b.alt_alone = false);
                if focus.is_some() {
                    self.bar_unfocus();
                }
                false
            }
            _ => false,
        }
    }

    /// Despliega el menú `i` de la barra; con el ratón o las flechas se pasa a los de al lado.
    pub(super) fn open_bar_menu(&mut self, mut i: usize, mut keyboard: bool) {
        loop {
            let items: Vec<RECT> = self.bar_items();
            let mut screen = [RECT::default(); 5];
            for (s, r) in screen.iter_mut().zip(&items) {
                let mut a = POINT { x: r.left, y: r.top };
                let mut b = POINT { x: r.right, y: r.bottom };
                unsafe {
                    let _ = ClientToScreen(self.hwnd, &mut a);
                    let _ = ClientToScreen(self.hwnd, &mut b);
                }
                *s = RECT { left: a.x, top: a.y, right: b.x, bottom: b.y };
            }
            self.set_bar(|b| {
                b.open = Some(i);
                b.focus = None;
                b.hot = None;
                b.cues = keyboard;
            });
            let menu = self.build_bar_menu(i);
            let at = (screen[i].left, screen[i].bottom);
            TRACK.set(Some(Track { items: screen, cur: i, next: None, root: menu.0 as isize, active: 0, selected_popup: false, escaped: false }));
            let cmd = unsafe {
                let hook = SetWindowsHookExW(WH_MSGFILTER, Some(menu_hook), None, GetCurrentThreadId()).ok();
                // Con el teclado se entra con el primer elemento ya elegido, como en Windows.
                if keyboard {
                    let _ = PostMessageW(Some(self.hwnd), WM_KEYDOWN, WPARAM(VK_DOWN.0 as usize), LPARAM(0));
                }
                let params = TPMPARAMS { cbSize: std::mem::size_of::<TPMPARAMS>() as u32, rcExclude: screen[i] };
                let cmd = TrackPopupMenuEx(menu, (TPM_RETURNCMD | TPM_LEFTBUTTON | TPM_VERTICAL | TPM_LEFTALIGN | TPM_TOPALIGN).0, at.0, at.1, self.hwnd, Some(&params));
                if let Some(h) = hook {
                    let _ = UnhookWindowsHookEx(h);
                }
                let _ = DestroyMenu(menu);
                cmd.0 as u32
            };
            let t = TRACK.take();
            self.set_bar(|b| b.open = None);
            if cmd != 0 {
                self.bar_unfocus();
                self.on_bar_cmd(cmd, at);
                return;
            }
            match t {
                Some(Track { next: Some((j, kb)), .. }) => {
                    i = j;
                    keyboard = kb;
                }
                // Esc: de vuelta a la barra, con ese menú elegido.
                Some(Track { escaped: true, .. }) if keyboard => {
                    self.set_bar(|b| {
                        b.focus = Some(i);
                        b.cues = true;
                    });
                    return;
                }
                _ => {
                    self.bar_unfocus();
                    return;
                }
            }
        }
    }

    fn build_bar_menu(&self, i: usize) -> HMENU {
        let menu = unsafe { CreatePopupMenu() }.unwrap_or_default();
        match i {
            0 => self.file_menu(menu),
            1 => self.edit_menu(menu),
            2 => self.view_menu(menu),
            3 => self.tools_menu(menu),
            _ => help_menu(menu),
        }
        menu
    }

    fn file_menu(&self, menu: HMENU) {
        let cfg = self.engine.config();
        unsafe {
            let pm = CreatePopupMenu().unwrap_or_default();
            for (i, n) in crate::profiles::list_in(&crate::profiles::dir(), &cfg.profile).iter().enumerate().take(100) {
                menu_add(pm, BAR_PROFILE_PICK + i as u32, n, true);
                if *n == cfg.profile {
                    let _ = CheckMenuItem(pm, BAR_PROFILE_PICK + i as u32, MF_CHECKED.0);
                }
            }
            menu_sep(pm);
            menu_add(pm, BAR_PROFILE_NEW, "Nuevo perfil…", true);
            menu_add(pm, BAR_PROFILE_COPY, "Guardar una copia como…", true);
            menu_sep(pm);
            menu_add(pm, BAR_PROFILE_IMPORT, "Importar un perfil…", true);
            menu_add(pm, BAR_PROFILE_EXPORT, "Exportar este perfil (sin claves)…", true);
            menu_add(pm, BAR_PROFILE_FOLDER, "Abrir la carpeta de perfiles", true);
            menu_sub(menu, pm, &format!("Perfil: {}", cfg.profile));
        }
        let (cm, title) = self.collections_menu();
        menu_sub(menu, cm, &title);
        menu_add(menu, MENU_SCENE_IMPORT, "Importar de OBS…", crate::obs_import::current().is_some());
        menu_sep(menu);
        menu_add(menu, BAR_RECORDINGS, "Abrir la carpeta de grabaciones", true);
        menu_add(menu, BAR_LOGS, "Abrir la carpeta de informes y registro", true);
        menu_sep(menu);
        menu_add(menu, BAR_EXIT, &format!("{}\tAlt+F4", crate::i18n::t("Salir")), true);
    }

    fn edit_menu(&self, menu: HMENU) {
        let (undo, redo) = {
            let h = self.history.borrow();
            (h.can_undo(), h.can_redo())
        };
        menu_add(menu, BAR_UNDO, &format!("{}\tCtrl+Z", crate::i18n::t("Deshacer")), undo);
        menu_add(menu, BAR_REDO, &format!("{}\tCtrl+Y", crate::i18n::t("Rehacer")), redo);
        menu_sep(menu);
        let source = self.selected_source();
        let has = source.is_some();
        match &source {
            Some((name, _)) => menu_add(menu, 0, &format!("Fuente elegida: «{}»", short(name, 30)), false),
            None => menu_add(menu, 0, "Elige una fuente para editarla", false),
        }
        let kind = source.as_ref().map(|(_, k)| k);
        let is_text = matches!(kind, Some(SourceKind::Text { .. }));
        menu_add(menu, MENU_PROPS, if is_text { "Cambiar el texto…" } else { "Propiedades…" }, has_props(kind));
        menu_add(menu, MENU_RENAME, "Renombrar…", has);
        menu_sep(menu);
        menu_add(menu, MENU_FIT, "Ajustar al lienzo", has);
        menu_add(menu, MENU_NATIVE, "Tamaño original", has);
        menu_add(menu, MENU_CROP, "Recortar…", has);
        unsafe {
            let tm = CreatePopupMenu().unwrap_or_default();
            menu_add(tm, MENU_ROT_RIGHT, "Girar 90° a la derecha", has);
            menu_add(tm, MENU_ROT_LEFT, "Girar 90° a la izquierda", has);
            menu_add(tm, MENU_ROT_180, "Girar 180°", has);
            menu_add(tm, MENU_ROT_ANY, "Girar…", has);
            menu_sep(tm);
            menu_add(tm, MENU_FLIP_H, "Voltear horizontal (espejo)", has);
            menu_add(tm, MENU_FLIP_V, "Voltear vertical", has);
            menu_sep(tm);
            menu_add(tm, MENU_TURN_RESET, "Quitar giro y volteo", has);
            menu_sub(menu, tm, "Girar y voltear");
            gray_last(menu, has);
            let om = CreatePopupMenu().unwrap_or_default();
            menu_add(om, MENU_UP, "Subir", has);
            menu_add(om, MENU_DOWN, "Bajar", has);
            menu_add(om, MENU_TOP, "Arriba del todo", has);
            menu_add(om, MENU_BOTTOM, "Abajo del todo", has);
            menu_sub(menu, om, "Orden");
            gray_last(menu, has);
        }
        menu_add(menu, BAR_SOURCE_MORE, "Más opciones de la fuente (filtros…)", has);
        menu_sep(menu);
        menu_add(menu, MENU_REMOVE, "Quitar de la escena", has);
    }

    fn view_menu(&self, menu: HMENU) {
        let arr = &self.ui.panels;
        for (i, p) in panels::ALL.iter().enumerate() {
            menu_add(menu, BAR_PANEL + i as u32, p.name(), true);
            if arr.is_shown(*p) {
                unsafe {
                    let _ = CheckMenuItem(menu, BAR_PANEL + i as u32, MF_CHECKED.0);
                }
            }
        }
        menu_sep(menu);
        menu_add(menu, MENU_PANEL_SIDE, if arr.column_left { "Columna a la derecha" } else { "Columna a la izquierda" }, !arr.column.is_empty());
        self.add_mixer_item(menu);
        menu_add(menu, MENU_PANEL_RESET, "Restablecer paneles", true);
        menu_sep(menu);
        let studio = self.engine.studio_mode();
        menu_add(menu, MENU_STUDIO, "Modo estudio (editar sin que salga)", true);
        if studio {
            unsafe {
                let _ = CheckMenuItem(menu, MENU_STUDIO, MF_CHECKED.0);
            }
        }
        menu_add(menu, MENU_STUDIO_GO, "Pasar a directo", studio);
        menu_sep(menu);
        menu_add(menu, MENU_MULTIVIEW, "Multiview (todas las escenas)", true);
        menu_add(menu, MENU_PROJECTOR_WINDOW, "Proyector en ventana", true);
        menu_sub(menu, self.projector_screens_menu(), "Proyector a pantalla completa");
        menu_add(menu, MENU_PROJECTOR_CLOSE, "Cerrar los proyectores", !self.projectors.is_empty());
        menu_sep(menu);
        menu_add(menu, MENU_STATS, "Estadísticas…", true);
        let shot = self.hotkey_for(&HotkeyAction::Screenshot).map(|k| format!("\t{k}")).unwrap_or_default();
        menu_add(menu, MENU_SCREENSHOT, &format!("{}{shot}", crate::i18n::t("Guardar captura (PNG)")), true);
    }

    fn tools_menu(&self, menu: HMENU) {
        menu_add(menu, BAR_SETTINGS, "Ajustes…", true);
        menu_add(menu, BAR_KEYS, "Claves y destinos…", true);
        menu_add(menu, BAR_ALERTS, "Alertas en pantalla…", true);
        menu_sep(menu);
        unsafe {
            let hm = CreatePopupMenu().unwrap_or_default();
            for (i, (label, action)) in HOTKEYS.iter().enumerate() {
                let keys = self.hotkey_for(action).map(|k| format!("\t{k}")).unwrap_or_default();
                menu_add(hm, BAR_HOTKEY + i as u32, &format!("{}{keys}", crate::i18n::t(label)), true);
            }
            menu_sep(hm);
            menu_add(hm, 0, "Los de cada escena: clic derecho en la escena", false);
            menu_add(hm, 0, "Los de silenciar: clic en el nombre en el mezclador", false);
            menu_sub(menu, hm, "Atajos de teclado");
        }
        let (am, title) = self.auto_scenes_menu(self.selected_scene().as_deref());
        menu_sub(menu, am, &title);
        unsafe {
            let lm = CreatePopupMenu().unwrap_or_default();
            let current = self.engine.config().language.clone();
            for (i, (code, label)) in crate::i18n::CHOICES.iter().enumerate() {
                menu_add(lm, BAR_LANG + i as u32, label, true);
                if code.map(str::to_owned) == current {
                    let _ = CheckMenuItem(lm, BAR_LANG + i as u32, MF_CHECKED.0);
                }
            }
            menu_sub(menu, lm, "Idioma");
        }
    }

    fn on_bar_cmd(&mut self, cmd: u32, at: (i32, i32)) {
        const SOURCE_CMDS: [u32; 17] = [
            MENU_PROPS,
            MENU_RENAME,
            MENU_FIT,
            MENU_NATIVE,
            MENU_CROP,
            MENU_ROT_RIGHT,
            MENU_ROT_LEFT,
            MENU_ROT_180,
            MENU_ROT_ANY,
            MENU_FLIP_H,
            MENU_FLIP_V,
            MENU_TURN_RESET,
            MENU_UP,
            MENU_DOWN,
            MENU_TOP,
            MENU_BOTTOM,
            MENU_REMOVE,
        ];
        let scene_cmd = [MENU_SCENE_IMPORT, MENU_COL_NEW, MENU_COL_COPY, MENU_COL_FOLDER, MENU_AUTO_ON, MENU_AUTO_ADD, MENU_AUTO_FALLBACK].contains(&cmd)
            || (MENU_COL_PICK..MENU_COL_PICK + 100).contains(&cmd)
            || (MENU_AUTO_RULE..MENU_AUTO_RULE + 80).contains(&cmd);
        if SOURCE_CMDS.contains(&cmd) {
            return self.source_command(cmd, at);
        }
        if scene_cmd {
            return self.scene_command(cmd, at);
        }
        if self.on_panel_cmd(cmd, None) || self.on_preview_cmd(cmd) {
            return;
        }
        let result: Result<()> = (|| {
            match cmd {
                BAR_PROFILE_NEW | BAR_PROFILE_COPY => {
                    let cfg = self.engine.config();
                    let copy = cmd == BAR_PROFILE_COPY;
                    let (label, initial) = if copy {
                        ("Nombre de la copia (el perfil actual se queda como está):", format!("{} (copia)", cfg.profile))
                    } else {
                        ("Nombre del perfil nuevo (empieza con los ajustes de fábrica; tus escenas no cambian):", "Nuevo".to_owned())
                    };
                    let Some(name) = self.ask("Perfil", label, &initial) else { return Ok(()) };
                    let name = crate::profiles::check_name(&name)?;
                    let dir = crate::profiles::dir();
                    if crate::profiles::list_in(&dir, &cfg.profile).iter().any(|n| n.eq_ignore_ascii_case(&name)) {
                        anyhow::bail!("ya hay un perfil «{name}»");
                    }
                    let profile = if copy { crate::profiles::Profile::of(&cfg) } else { crate::profiles::Profile::default() };
                    crate::profiles::save_in(&dir, &name, &profile)?;
                    self.switch_profile(&name)?;
                }
                c if (BAR_PROFILE_PICK..BAR_PROFILE_PICK + 100).contains(&c) => {
                    let cfg = self.engine.config();
                    let names = crate::profiles::list_in(&crate::profiles::dir(), &cfg.profile);
                    if let Some(name) = names.get((c - BAR_PROFILE_PICK) as usize).filter(|n| **n != cfg.profile) {
                        self.switch_profile(name)?;
                    }
                }
                BAR_PROFILE_EXPORT => {
                    let cfg = self.engine.config();
                    let Some(path) = pick_save_file(self.hwnd, "Perfil de Streamingo\0*.json\0\0", &format!("{}.json", cfg.profile)) else { return Ok(()) };
                    std::fs::write(&path, crate::profiles::export_text(&cfg.profile, &cfg)?).with_context(|| format!("no se pudo escribir {path}"))?;
                    self.flash(&format!("Perfil exportado, sin claves ni sesiones: {path}"));
                }
                BAR_PROFILE_IMPORT => self.import_profile()?,
                BAR_PROFILE_FOLDER => open_folder(self.hwnd, &crate::profiles::dir())?,
                BAR_RECORDINGS => {
                    let folder = self.engine.config().recording.folder.clone();
                    open_folder(self.hwnd, std::path::Path::new(&folder))?;
                }
                BAR_LOGS => {
                    let base = std::env::var_os("LOCALAPPDATA").ok_or_else(|| anyhow::anyhow!("no se encuentra %LOCALAPPDATA%"))?;
                    open_folder(self.hwnd, &std::path::Path::new(&base).join("Streamingo"))?;
                }
                BAR_EXIT => unsafe {
                    let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                },
                BAR_UNDO | BAR_REDO => self.undo_redo(cmd == BAR_REDO),
                BAR_SOURCE_MORE => self.source_menu(at, true, false),
                BAR_SETTINGS => self.open_settings(),
                BAR_KEYS => self.open_keys(),
                BAR_ALERTS => self.open_alerts(),
                c if (BAR_PANEL..BAR_PANEL + panels::ALL.len() as u32).contains(&c) => {
                    let p = panels::ALL[(c - BAR_PANEL) as usize];
                    let shown = self.ui.panels.is_shown(p);
                    self.set_panels(|a| if shown { a.hide(p) } else { a.show(p) });
                }
                c if (BAR_HOTKEY..BAR_HOTKEY + HOTKEYS.len() as u32).contains(&c) => self.ask_hotkey(HOTKEYS[(c - BAR_HOTKEY) as usize].1.clone())?,
                c if (BAR_LANG..BAR_LANG + crate::i18n::CHOICES.len() as u32).contains(&c) => {
                    let code = crate::i18n::CHOICES[(c - BAR_LANG) as usize].0.map(str::to_owned);
                    if code != self.engine.config().language {
                        self.engine.update_config(|c| c.language = code)?;
                        self.offer_restart();
                    }
                }
                BAR_WIZARD => self.rerun_wizard()?,
                BAR_UPDATES => self.check_updates_now(),
                BAR_ISSUE => open_url(self.hwnd, ISSUES_URL),
                _ => {}
            }
            Ok(())
        })();
        if let Err(e) = result {
            message_box(self.hwnd, &format!("{e:#}"));
        }
        self.redraw_bar();
    }

    /// Cambia al perfil `name` (guarda antes el actual). Escenas y fuentes no cambian.
    fn switch_profile(&mut self, name: &str) -> Result<()> {
        if self.engine.is_streaming() || self.engine.is_recording() {
            anyhow::bail!("termina antes la emisión y la grabación para cambiar de perfil");
        }
        let cfg = self.engine.config();
        let next = crate::profiles::switch_in(&crate::profiles::dir(), &cfg, name)?;
        let restart = (next.video.width, next.video.height) != (cfg.video.width, cfg.video.height);
        let chat_changed = next.chat != cfg.chat;
        self.engine.update_config(|c| *c = next.clone())?;
        // La ventana de claves enseña los destinos del perfil de antes.
        if let Some(h) = self.keys_hwnd {
            unsafe {
                let _ = DestroyWindow(h);
            }
        }
        if chat_changed {
            self.chat = crate::chat::start(&next.chat);
            self.chat_out = crate::chat_send::ChatSender::start(next.chat.clone());
        }
        self.update_buttons();
        self.flash(&format!("Perfil «{name}»"));
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
        if restart {
            self.offer_restart();
        }
        Ok(())
    }

    /// «Importar un perfil…»: lo guarda con un nombre libre y cambia a él.
    fn import_profile(&mut self) -> Result<()> {
        let Some(path) = pick_file(self.hwnd, "Perfil de Streamingo\0*.json\0Todos\0*.*\0\0") else { return Ok(()) };
        let text = std::fs::read_to_string(&path).with_context(|| format!("no se pudo leer {path}"))?;
        let (name, profile) = crate::profiles::import_text(&text)?;
        let dir = crate::profiles::dir();
        let cfg = self.engine.config();
        let keys = crate::secrets::Secrets::load()?;
        let hotkeys = crate::profiles::shown_hotkeys(&profile.hotkeys).filter(|(h, _)| *h != cfg.hotkeys);
        let mut profile = profile.sanitized_for(&cfg, |n| keys.has(n));
        let taken = crate::profiles::list_in(&dir, &cfg.profile);
        let Some(name) = self.ask("Importar un perfil", "Nombre del perfil importado:", &crate::profiles::free_name(&name, &taken)) else { return Ok(()) };
        let name = crate::profiles::check_name(&name)?;
        if taken.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
            anyhow::bail!("ya hay un perfil «{name}»");
        }
        if let Some((hotkeys, list)) = hotkeys {
            let q = format!("El perfil trae estos atajos de teclado, que funcionan en todo Windows:\n\n{list}\n\n¿Usarlos? Si dices que no, sigues con los tuyos.");
            if unsafe { MessageBoxW(Some(self.hwnd), &tw(&q), w!("Streamingo"), MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2) } == IDYES {
                profile.hotkeys = hotkeys;
            }
        }
        crate::profiles::save_in(&dir, &name, &profile)?;
        if self.engine.is_streaming() || self.engine.is_recording() {
            message_box(self.hwnd, &format!("Perfil «{name}» importado. Cámbiate a él desde Archivo → Perfil cuando termines la emisión y la grabación."));
            return Ok(());
        }
        self.switch_profile(&name)?;
        let missing: Vec<String> = {
            let secrets = crate::secrets::Secrets::load().unwrap_or_default();
            self.engine
                .config()
                .destinations
                .iter()
                .filter(|d| d.enabled && secrets.stream_key(&d.name, &d.url).is_err())
                // Con el servidor a la vista: ahí es adonde irá la clave.
                .map(|d| format!("{} ({})", d.name, crate::rtmp::host_of(&d.url).unwrap_or_default()))
                .collect()
        };
        if !missing.is_empty() {
            message_box(self.hwnd, &format!("Perfil «{name}» importado. Los perfiles nunca llevan claves: pon la de {} en Herramientas → Claves y destinos.", missing.join(", ")));
        }
        Ok(())
    }

    /// Pregunta si reiniciar ya para aplicar un cambio (nunca en directo ni grabando).
    fn offer_restart(&mut self) {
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

    /// Ayuda → «Primeros pasos…»: el asistente del primer día. Lo que elijas entra como un
    /// perfil y una colección nuevos; los de ahora se guardan y se puede volver a ellos.
    fn rerun_wizard(&mut self) -> Result<()> {
        if self.engine.is_streaming() || self.engine.is_recording() {
            anyhow::bail!("termina antes la emisión y la grabación");
        }
        let q = tw(
            "«Primeros pasos» prepara un montaje nuevo: dónde emites, la pantalla, el micro y la calidad. Entra como un perfil y una colección de escenas nuevos; los de ahora se guardan y puedes volver a ellos en Archivo. ¿Seguir?",
        );
        if unsafe { MessageBoxW(Some(self.hwnd), &q, w!("Streamingo"), MB_YESNO | MB_ICONQUESTION) } != IDYES {
            return Ok(());
        }
        let old = self.engine.config();
        crate::collections::save_in(&crate::collections::dir(), &old.collection, &crate::collections::Collection::of(&old))?;
        crate::profiles::save_in(&crate::profiles::dir(), &old.profile, &crate::profiles::Profile::of(&old))?;
        let path = crate::config::config_dir().join("config.json");
        if path.exists() {
            std::fs::copy(&path, path.with_extension("json.antes-de-primeros-pasos")).context("no se pudo copiar config.json")?;
        }
        let obs = crate::obs_import::current();
        unsafe {
            let _ = EnableWindow(self.hwnd, false);
        }
        let outcome = asistente::run(self.scale, obs.as_ref().map(|(c, _)| c.as_str()));
        unsafe {
            let _ = EnableWindow(self.hwnd, true);
            let _ = SetForegroundWindow(self.hwnd);
        }
        match outcome {
            asistente::Outcome::Skip => Ok(()),
            asistente::Outcome::ImportObs => {
                self.import_obs(false);
                Ok(())
            }
            asistente::Outcome::Done => {
                let mut cfg = Config::load()?;
                let collections = crate::collections::list_in(&crate::collections::dir());
                cfg.collection = crate::profiles::free_name("Primeros pasos", &collections);
                cfg.profile = crate::profiles::free_name("Primeros pasos", &crate::profiles::list_in(&crate::profiles::dir(), &old.profile));
                cfg.language = old.language.clone();
                cfg.obs_websocket = old.obs_websocket;
                let restart = (cfg.video.width, cfg.video.height) != (old.video.width, old.video.height);
                self.history.borrow_mut().record(editor::Layout::of(&old));
                self.engine.update_config(|c| *c = cfg.clone())?;
                if let Some(p) = &mut self.preview {
                    p.selected = None;
                }
                self.chat = crate::chat::start(&cfg.chat);
                self.chat_out = crate::chat_send::ChatSender::start(cfg.chat.clone());
                self.refresh_lists();
                self.rebuild_audio();
                self.update_buttons();
                self.flash(&format!("Perfil y colección «{}»", cfg.profile));
                if restart {
                    self.offer_restart();
                }
                Ok(())
            }
        }
    }

    /// Ayuda → «Buscar actualizaciones»: ahora, y diciendo lo que haya salido.
    fn check_updates_now(&mut self) {
        if crate::update::channel().is_none() {
            return message_box(self.hwnd, "Esta copia de Streamingo no sabe de dónde actualizarse (ni repositorio git ni STREAMINGO_UPDATE_URL).");
        }
        let state = self.update.lock().clone();
        match state {
            UpdateState::Available(_) => return self.start_update(),
            UpdateState::Working(_) | UpdateState::Ready(..) => return message_box(self.hwnd, "Ya se está actualizando."),
            UpdateState::Checking => {}
            UpdateState::Idle | UpdateState::Failed(_) => {
                *self.update.lock() = UpdateState::Checking;
                self.last_update_check = Instant::now();
                let state = self.update.clone();
                let _ = std::thread::Builder::new().name("buscar actualización".into()).spawn(move || {
                    let next = match crate::update::check() {
                        Ok(Some(tag)) => UpdateState::Available(tag),
                        Ok(None) => UpdateState::Idle,
                        Err(e) => UpdateState::Failed(format!("{e:#}").lines().next().unwrap_or("error").to_owned()),
                    };
                    *state.lock() = next;
                });
            }
        }
        self.update_manual = true;
        self.flash("Buscando actualizaciones…");
    }

    /// En cada tick: el resultado de «Buscar actualizaciones», cuando llega.
    pub(super) fn poll_manual_update(&mut self) {
        if !self.update_manual {
            return;
        }
        let state = self.update.lock().clone();
        match state {
            UpdateState::Checking => {}
            UpdateState::Available(_) => {
                self.update_manual = false;
                self.start_update();
            }
            UpdateState::Failed(e) => {
                self.update_manual = false;
                *self.update.lock() = UpdateState::Idle;
                message_box(self.hwnd, &format!("No se pudo buscar actualizaciones: {e}"));
            }
            _ => {
                self.update_manual = false;
                message_box(self.hwnd, &format!("Ya tienes la versión más nueva ({}).", crate::update::CURRENT));
            }
        }
    }
}

fn help_menu(menu: HMENU) {
    menu_add(menu, BAR_WIZARD, "Primeros pasos…", true);
    menu_add(menu, BAR_UPDATES, "Buscar actualizaciones", true);
    menu_add(menu, BAR_ISSUE, "Informar de un problema…", true);
    menu_sep(menu);
    menu_add(menu, MENU_ABOUT, "Acerca de Streamingo…", true);
}

/// Atenúa el último elemento añadido a `menu` (un submenú cuyas órdenes no valen ahora).
fn gray_last(menu: HMENU, enabled: bool) {
    if enabled {
        return;
    }
    unsafe {
        let n = GetMenuItemCount(Some(menu));
        if n > 0 {
            let _ = EnableMenuItem(menu, (n - 1) as u32, MF_BYPOSITION | MF_GRAYED);
        }
    }
}

fn open_folder(owner: HWND, dir: &std::path::Path) -> Result<()> {
    std::fs::create_dir_all(dir).with_context(|| format!("no se pudo crear {}", dir.display()))?;
    unsafe { ShellExecuteW(Some(owner), w!("open"), &wide(&dir.display().to_string()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
    Ok(())
}

fn open_url(owner: HWND, url: &str) {
    unsafe { ShellExecuteW(Some(owner), w!("open"), &wide(url), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letras_de_alt() {
        assert_eq!(mnemonic("&Archivo"), Some('a'));
        assert_eq!(mnemonic("Ay&uda"), Some('u'));
        assert_eq!(mnemonic("Sin letra"), None);
        assert_eq!(mnemonic("Tom && Jerry"), None);
        // Cada menú con su letra, sin repetir, en los dos idiomas.
        for english in [false, true] {
            crate::i18n::set_english_for_tests(english);
            let letters: Vec<char> = MENUS.iter().map(|m| mnemonic(&crate::i18n::t(m)).unwrap()).collect();
            let mut unique = letters.clone();
            unique.sort();
            unique.dedup();
            assert_eq!(unique.len(), MENUS.len(), "{letters:?}");
            for (i, c) in letters.iter().enumerate() {
                assert_eq!(menu_for_letter(c.to_ascii_uppercase()), Some(i));
            }
        }
        crate::i18n::set_english_for_tests(false);
        assert_eq!(menu_for_letter('h'), Some(3));
    }

    #[test]
    fn ordenes_sin_choques() {
        // Las propias de la barra no pisan las de los menús contextuales que reutiliza.
        let own = [
            BAR_PROFILE_NEW,
            BAR_PROFILE_COPY,
            BAR_PROFILE_IMPORT,
            BAR_PROFILE_EXPORT,
            BAR_PROFILE_FOLDER,
            BAR_RECORDINGS,
            BAR_LOGS,
            BAR_EXIT,
            BAR_UNDO,
            BAR_REDO,
            BAR_SOURCE_MORE,
            BAR_SETTINGS,
            BAR_KEYS,
            BAR_ALERTS,
            BAR_WIZARD,
            BAR_UPDATES,
            BAR_ISSUE,
        ];
        for c in own {
            assert!((6000..BAR_PROFILE_PICK).contains(&c), "{c}");
        }
        const {
            assert!(MENU_ABOUT < 6000 && MENU_PANEL_RESET < 6000 && MENU_AUTO_RULE + 80 < 6000 && MENU_COL_PICK + 100 < 6000);
            assert!(HOTKEYS.len() <= 10 && crate::i18n::CHOICES.len() <= 10 && panels::ALL.len() <= 10);
        }
    }
}
