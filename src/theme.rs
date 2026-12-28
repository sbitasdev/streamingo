//! Aspecto de la interfaz: tema oscuro, colores, fuentes y dibujo de los controles propios
//! (botones, interruptores, medidores de audio, tarjetas, barra de estado y chat).
//! Todo con GDI: sin frameworks y sin coste apreciable.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, ODS_DISABLED, ODS_FOCUS, ODS_NOFOCUSRECT, ODS_SELECTED, SetWindowTheme, WM_MOUSELEAVE};
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, HSTRING, PCSTR, PCWSTR, w};

// ------------------------------------------------------------------ colores

pub const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16)
}

fn channels(c: COLORREF) -> (f32, f32, f32) {
    ((c.0 & 0xFF) as f32, ((c.0 >> 8) & 0xFF) as f32, ((c.0 >> 16) & 0xFF) as f32)
}

/// Mezcla `a` con `b`: t = 0 → a, t = 1 → b.
pub fn mix(a: COLORREF, b: COLORREF, t: f32) -> COLORREF {
    let (a, b) = (channels(a), channels(b));
    let m = |x: f32, y: f32| (x + (y - x) * t).round().clamp(0.0, 255.0) as u8;
    rgb(m(a.0, b.0), m(a.1, b.1), m(a.2, b.2))
}

// Colores del logo: azul marino (#131F38) de fondo y rosa flamenco (#F8387F) de acento.
pub const BG: COLORREF = rgb(0x0d, 0x12, 0x20);
pub const STATUS_BG: COLORREF = rgb(0x09, 0x0d, 0x18);
pub const PANEL: COLORREF = rgb(0x14, 0x1b, 0x2d);
pub const RAISED: COLORREF = rgb(0x1f, 0x28, 0x40);
pub const RAISED_HOT: COLORREF = rgb(0x2a, 0x35, 0x52);
pub const BORDER: COLORREF = rgb(0x26, 0x30, 0x4a);
pub const TEXT: COLORREF = rgb(0xea, 0xed, 0xf5);
pub const TITLE: COLORREF = rgb(0xb6, 0xbe, 0xd2);
pub const MUTED: COLORREF = rgb(0x86, 0x90, 0xa8);
pub const ACCENT: COLORREF = rgb(0xf8, 0x38, 0x7f);
pub const ACCENT_HOT: COLORREF = rgb(0xff, 0x5c, 0x97);
pub const ACCENT_DIM: COLORREF = rgb(0x47, 0x1d, 0x3d);
// Rojo puro para el directo, que no se confunda con el rosa del acento.
pub const LIVE: COLORREF = rgb(0xe2, 0x2b, 0x2b);
pub const LIVE_HOT: COLORREF = rgb(0xf0, 0x48, 0x48);
pub const REC: COLORREF = rgb(0xf0, 0x8c, 0x1f);
pub const WARN: COLORREF = rgb(0xf5, 0xc5, 0x42);
pub const OK: COLORREF = rgb(0x3d, 0xd6, 0x8c);
pub const TWITCH: COLORREF = rgb(0x91, 0x46, 0xff);
pub const KICK: COLORREF = rgb(0x53, 0xfc, 0x18);
pub const WHITE: COLORREF = rgb(0xff, 0xff, 0xff);
/// Fondo de la vista previa alrededor del lienzo (RGBA lineal para el compositor).
pub const PREVIEW_BG: COLORREF = rgb(0x08, 0x0b, 0x14);
pub const PREVIEW_CLEAR: [f32; 4] = [0x08 as f32 / 255.0, 0x0b as f32 / 255.0, 0x14 as f32 / 255.0, 1.0];

/// Alto de la cabecera de cada tarjeta (px lógicos).
pub const HEADER: i32 = 32;

// ------------------------------------------------------------------ iconos (Segoe Fluent Icons / MDL2)

pub const ICON_STREAM: char = '\u{E93E}';
pub const ICON_STOP: char = '\u{E71A}';
pub const ICON_RECORD: char = '\u{E7C8}';
pub const ICON_KEY: char = '\u{E8D7}';
pub const ICON_EDIT: char = '\u{E70F}';
pub const ICON_RELOAD: char = '\u{E72C}';
pub const ICON_DOWNLOAD: char = '\u{E896}';
pub const ICON_VOLUME: char = '\u{E767}';
pub const ICON_MUTED: char = '\u{E74F}';
pub const ICON_HEADPHONES: char = '\u{E7F6}';
pub const ICON_ADD: char = '\u{E710}';
pub const ICON_MORE: char = '\u{E712}';
pub const ICON_TRANSITION: char = '\u{E8AB}';
pub const ICON_TIMER: char = '\u{E916}';
pub const ICON_GO: char = '\u{E768}';

// ------------------------------------------------------------------ estado (hilo de la interfaz)

#[derive(Clone, Copy, Default)]
pub struct Fonts {
    pub text: HFONT,
    pub bold: HFONT,
    pub small: HFONT,
    pub head: HFONT,
    pub icon: HFONT,
}

thread_local! {
    static FONTS: Cell<Fonts> = Cell::new(Fonts::default());
    static SCALE: Cell<f32> = const { Cell::new(1.0) };
    static BRUSHES: RefCell<HashMap<u32, usize>> = RefCell::new(HashMap::new());
}

/// Crea las fuentes para esta escala de pantalla y activa los menús oscuros.
pub fn init(scale: f32) {
    SCALE.set(scale);
    let fonts_dir = std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| "C:\\Windows".into()).join("Fonts");
    // Windows 11 trae Segoe UI Variable y Segoe Fluent Icons; Windows 10, Segoe UI y MDL2.
    let face = if fonts_dir.join("SegUIVar.ttf").exists() { w!("Segoe UI Variable Text") } else { w!("Segoe UI") };
    let icons = if fonts_dir.join("SegoeIcons.ttf").exists() { w!("Segoe Fluent Icons") } else { w!("Segoe MDL2 Assets") };
    let mk = |size: f32, weight: i32, face: PCWSTR| unsafe {
        CreateFontW(-(size * scale).round() as i32, 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, face)
    };
    FONTS.set(Fonts { text: mk(14.5, 400, face), bold: mk(14.5, 600, face), small: mk(12.5, 400, face), head: mk(11.5, 700, face), icon: mk(15.0, 400, icons) });
    allow_dark_menus();
}

pub fn fonts() -> Fonts {
    FONTS.get()
}

pub fn px(v: i32) -> i32 {
    (v as f32 * SCALE.get()).round() as i32
}

/// Pincel sólido de ese color (se crean una vez y se reutilizan).
pub fn brush(c: COLORREF) -> HBRUSH {
    BRUSHES.with_borrow_mut(|m| HBRUSH(*m.entry(c.0).or_insert_with(|| unsafe { CreateSolidBrush(c) }.0 as usize) as *mut _))
}

/// Menús contextuales oscuros. `SetPreferredAppMode` (ordinal 135 de uxtheme) no está
/// documentada, pero es la que usan el Explorador y el Bloc de notas; si falta, los
/// menús simplemente salen claros.
fn allow_dark_menus() {
    unsafe {
        let Ok(ux) = LoadLibraryW(w!("uxtheme.dll")) else { return };
        if let Some(f) = GetProcAddress(ux, PCSTR(135usize as *const u8)) {
            let set: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(f);
            set(2);
        }
        if let Some(f) = GetProcAddress(ux, PCSTR(136usize as *const u8)) {
            let flush: unsafe extern "system" fn() = std::mem::transmute(f);
            flush();
        }
    }
}

/// Barra de título oscura (Windows 11 también le pone nuestro color).
pub fn dark_window(hwnd: HWND) {
    unsafe {
        let on = BOOL(1);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &on as *const _ as *const _, 4);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_CAPTION_COLOR, &BG as *const _ as *const _, 4);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, &BORDER as *const _ as *const _, 4);
    }
}

/// Barras de desplazamiento y selección oscuras en listas.
pub fn dark_control(hwnd: HWND) {
    unsafe {
        let _ = SetWindowTheme(hwnd, w!("DarkMode_Explorer"), PCWSTR::null());
    }
}

/// Cuadros de texto oscuros.
pub fn dark_edit(hwnd: HWND) {
    unsafe {
        let _ = SetWindowTheme(hwnd, w!("DarkMode_CFD"), PCWSTR::null());
    }
}

// ------------------------------------------------------------------ dibujo básico

pub fn fill(hdc: HDC, r: RECT, c: COLORREF) {
    unsafe {
        FillRect(hdc, &r, brush(c));
    }
}

/// Rectángulo redondeado relleno, con borde opcional.
pub fn round(hdc: HDC, r: RECT, radius: i32, fill: COLORREF, border: Option<COLORREF>) {
    unsafe {
        let pen: HGDIOBJ = match border {
            Some(b) => CreatePen(PS_SOLID, 1, b).into(),
            None => GetStockObject(NULL_PEN),
        };
        let old_pen = SelectObject(hdc, pen);
        let old_brush = SelectObject(hdc, brush(fill).into());
        // Sin lápiz, RoundRect deja fuera la última fila y columna.
        let d = if border.is_some() { 0 } else { 1 };
        let _ = RoundRect(hdc, r.left, r.top, r.right + d, r.bottom + d, radius * 2, radius * 2);
        SelectObject(hdc, old_pen);
        SelectObject(hdc, old_brush);
        if border.is_some() {
            let _ = DeleteObject(pen);
        }
    }
}

pub fn text(hdc: HDC, s: &str, mut r: RECT, font: HFONT, color: COLORREF, flags: DRAW_TEXT_FORMAT) {
    if s.is_empty() {
        return;
    }
    unsafe {
        let old = SelectObject(hdc, font.into());
        SetTextColor(hdc, color);
        SetBkMode(hdc, TRANSPARENT);
        let mut buf: Vec<u16> = s.encode_utf16().collect();
        DrawTextW(hdc, &mut buf, &mut r, flags | DT_NOPREFIX);
        SelectObject(hdc, old);
    }
}

/// Ancho del texto con la fuente que ya tenga seleccionada `hdc`.
fn extent(hdc: HDC, s: &str) -> i32 {
    let buf: Vec<u16> = s.encode_utf16().collect();
    let mut size = SIZE::default();
    unsafe {
        let _ = GetTextExtentPoint32W(hdc, &buf, &mut size);
    }
    size.cx
}

pub fn text_width(hdc: HDC, s: &str, font: HFONT) -> i32 {
    unsafe {
        let old = SelectObject(hdc, font.into());
        let w = extent(hdc, s);
        SelectObject(hdc, old);
        w
    }
}

fn line_height(hdc: HDC, font: HFONT) -> i32 {
    unsafe {
        let old = SelectObject(hdc, font.into());
        let mut tm = TEXTMETRICW::default();
        let _ = GetTextMetricsW(hdc, &mut tm);
        SelectObject(hdc, old);
        tm.tmHeight
    }
}

fn window_text(h: HWND) -> String {
    let n = unsafe { GetWindowTextLengthW(h) } as usize;
    let mut buf = vec![0u16; n + 1];
    let got = unsafe { GetWindowTextW(h, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..got])
}

/// Pinta con doble búfer (sin parpadeo) en el rectángulo `r` de `hdc`.
pub fn buffered(hdc: HDC, r: RECT, paint: impl FnOnce(HDC, RECT)) {
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    if w <= 0 || h <= 0 {
        return;
    }
    unsafe {
        let mem = CreateCompatibleDC(Some(hdc));
        let bmp = CreateCompatibleBitmap(hdc, w, h);
        let old = SelectObject(mem, bmp.into());
        paint(mem, RECT { left: 0, top: 0, right: w, bottom: h });
        let _ = BitBlt(hdc, r.left, r.top, w, h, Some(mem), 0, 0, SRCCOPY);
        SelectObject(mem, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
    }
}

/// Tarjeta con título en versalitas y una pista a la derecha.
/// Sitio de los `n` botones de la cabecera de un panel, de izquierda a derecha.
pub fn header_buttons(r: RECT, n: usize) -> Vec<RECT> {
    let (size, gap) = (px(24), px(4));
    let top = r.top + (px(HEADER) - size) / 2;
    let first = r.right - px(8) - n as i32 * size - (n as i32 - 1).max(0) * gap;
    (0..n as i32).map(|i| RECT { left: first + i * (size + gap), top, right: first + i * (size + gap) + size, bottom: top + size }).collect()
}

/// Un panel con su título, una pista en gris y sus botones (icono y si tiene el ratón encima).
pub fn card(hdc: HDC, r: RECT, title: &str, hint: &str, buttons: &[(char, bool)]) {
    let (title, hint) = (&*crate::i18n::t(title), &*crate::i18n::t(hint));
    round(hdc, r, px(8), PANEL, Some(BORDER));
    let f = fonts();
    let rects = header_buttons(r, buttons.len());
    for ((icon, hot), b) in buttons.iter().zip(&rects) {
        round(hdc, *b, px(5), if *hot { RAISED_HOT } else { RAISED }, None);
        text(hdc, &icon.to_string(), *b, f.icon, if *hot { WHITE } else { TEXT }, DT_SINGLELINE | DT_VCENTER | DT_CENTER);
    }
    let right = rects.first().map_or(r.right - px(12), |b| b.left - px(10));
    let head = RECT { left: r.left + px(14), top: r.top, right, bottom: r.top + px(HEADER) };
    let spacing = px(1).max(1);
    unsafe { SetTextCharacterExtra(hdc, spacing) };
    text(hdc, title, head, f.head, TITLE, DT_SINGLELINE | DT_VCENTER | DT_LEFT);
    let tw = text_width(hdc, title, f.head) + spacing * title.chars().count() as i32;
    unsafe { SetTextCharacterExtra(hdc, 0) };
    let hint_r = RECT { left: head.left + tw + px(14), ..head };
    if hint_r.right > hint_r.left {
        text(hdc, hint, hint_r, f.small, MUTED, DT_SINGLELINE | DT_VCENTER | DT_RIGHT | DT_END_ELLIPSIS);
    }
}

// ------------------------------------------------------------------ botones propios

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Style {
    Neutral = 1,
    Primary,
    Danger,
    /// Neutro con el icono en rojo (Grabar).
    Record,
    /// Interruptor con texto (activar destinos).
    Toggle,
    /// Silenciar una entrada del mezclador.
    Mute,
}

impl Style {
    fn from(v: isize) -> Self {
        match v {
            2 => Self::Primary,
            3 => Self::Danger,
            4 => Self::Record,
            5 => Self::Toggle,
            6 => Self::Mute,
            _ => Self::Neutral,
        }
    }
}

const P_STYLE: PCWSTR = w!("streamingo.style");
const P_ICON: PCWSTR = w!("streamingo.icon");
const P_ON: PCWSTR = w!("streamingo.on");
const P_HOT: PCWSTR = w!("streamingo.hot");

fn prop(h: HWND, name: PCWSTR) -> isize {
    unsafe { GetPropW(h, name).0 as isize }
}

fn set_prop(h: HWND, name: PCWSTR, v: isize) -> bool {
    if prop(h, name) == v {
        return false;
    }
    unsafe {
        let _ = SetPropW(h, name, Some(HANDLE(v as *mut _)));
        let _ = InvalidateRect(Some(h), None, false);
    }
    true
}

/// Botón dibujado por nosotros (con hover, icono y estilo).
pub fn button(parent: HWND, text: &str, id: i32, style: Style, icon: Option<char>) -> HWND {
    let h = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("BUTTON"),
            &HSTRING::from(text),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
            0,
            0,
            10,
            10,
            Some(parent),
            Some(HMENU(id as isize as *mut _)),
            GetModuleHandleW(None).ok().map(|m| HINSTANCE(m.0)),
            None,
        )
    }
    .unwrap_or_default();
    set_style(h, style);
    set_icon(h, icon);
    unsafe {
        let _ = SetWindowSubclass(h, Some(button_proc), 1, 0);
    }
    h
}

pub fn set_style(h: HWND, style: Style) {
    set_prop(h, P_STYLE, style as isize);
}

pub fn set_icon(h: HWND, icon: Option<char>) {
    set_prop(h, P_ICON, icon.map_or(0, |c| c as isize));
}

/// Estado de un interruptor (Toggle) o de silencio (Mute).
pub fn set_on(h: HWND, on: bool) {
    set_prop(h, P_ON, on as isize);
}

pub fn is_on(h: HWND) -> bool {
    prop(h, P_ON) != 0
}

unsafe extern "system" fn button_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, _data: usize) -> LRESULT {
    unsafe {
        match msg {
            WM_MOUSEMOVE if prop(h, P_HOT) == 0 => {
                set_prop(h, P_HOT, 1);
                let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut t);
            }
            WM_MOUSELEAVE => {
                set_prop(h, P_HOT, 0);
            }
            // Los botones propios convierten el segundo clic rápido en doble clic: que cuente como clic.
            WM_LBUTTONDBLCLK => return DefSubclassProc(h, WM_LBUTTONDOWN, wp, lp),
            WM_LBUTTONUP => {
                // Como una casilla automática: cambia antes de avisar al padre.
                let style = Style::from(prop(h, P_STYLE));
                let pushed = SendMessageW(h, BM_GETSTATE, None, None).0 & 4 != 0;
                if pushed && matches!(style, Style::Toggle | Style::Mute) {
                    set_on(h, !is_on(h));
                }
            }
            WM_NCDESTROY => {
                for p in [P_STYLE, P_ICON, P_ON, P_HOT] {
                    let _ = RemovePropW(h, p);
                }
                let _ = RemoveWindowSubclass(h, Some(button_proc), 1);
            }
            _ => {}
        }
        DefSubclassProc(h, msg, wp, lp)
    }
}

/// WM_DRAWITEM de un botón creado con [`button`]. `bg` es el color de lo que hay detrás.
pub fn draw_button(dis: &DRAWITEMSTRUCT, bg: COLORREF) {
    let h = dis.hwndItem;
    let style = Style::from(prop(h, P_STYLE));
    let hot = prop(h, P_HOT) != 0;
    let pressed = dis.itemState.0 & ODS_SELECTED.0 != 0;
    let disabled = dis.itemState.0 & ODS_DISABLED.0 != 0;
    let on = is_on(h);
    let icon = char::from_u32(prop(h, P_ICON) as u32).filter(|c| *c != '\0');
    // El texto del botón se guarda en español (hay quien lo lee para saber qué es) y se
    // traduce al dibujarlo.
    let label = crate::i18n::t(&window_text(h)).into_owned();
    let f = fonts();
    buffered(dis.hDC, dis.rcItem, |hdc, r| {
        fill(hdc, r, bg);
        if style == Style::Toggle {
            let th = px(18);
            let track = RECT { left: r.left + px(2), top: (r.top + r.bottom - th) / 2, right: r.left + px(2) + px(34), bottom: (r.top + r.bottom + th) / 2 };
            let track_color = if on {
                if hot { ACCENT_HOT } else { ACCENT }
            } else if hot {
                RAISED_HOT
            } else {
                RAISED
            };
            round(hdc, track, th / 2, track_color, if on { None } else { Some(BORDER) });
            let k = th - px(6);
            let kx = if on { track.right - px(3) - k } else { track.left + px(3) };
            round(hdc, RECT { left: kx, top: track.top + px(3), right: kx + k, bottom: track.top + px(3) + k }, k / 2, if on { WHITE } else { MUTED }, None);
            let tr = RECT { left: track.right + px(10), ..r };
            text(hdc, &label, tr, f.text, if disabled { MUTED } else { TEXT }, DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_END_ELLIPSIS);
            return;
        }
        let (mut face, mut fg, mut icon_fg, font) = match style {
            Style::Primary => (if hot { ACCENT_HOT } else { ACCENT }, WHITE, WHITE, f.bold),
            Style::Danger => (if hot { LIVE_HOT } else { LIVE }, WHITE, WHITE, f.bold),
            Style::Record => (if hot { RAISED_HOT } else { RAISED }, TEXT, LIVE, f.text),
            Style::Mute if on => (mix(PANEL, LIVE, if hot { 0.32 } else { 0.22 }), mix(TEXT, LIVE, 0.4), LIVE, f.text),
            Style::Mute => (if hot { RAISED_HOT } else { RAISED }, TEXT, OK, f.text),
            _ => (if hot { RAISED_HOT } else { RAISED }, TEXT, TITLE, f.text),
        };
        if pressed {
            face = mix(face, BG, 0.25);
        }
        if disabled {
            (face, fg, icon_fg) = (RAISED, MUTED, MUTED);
        }
        round(hdc, r, px(6), face, None);
        let (icon, label) = match style {
            Style::Mute => (Some(if on { ICON_MUTED } else { ICON_VOLUME }), crate::i18n::t(if on { "Silenciado" } else { "Sonando" }).into_owned()),
            _ => (icon, label),
        };
        // En el mezclador vertical solo cabe el icono.
        let fits = || {
            let widest = ["Silenciado", "Sonando"].map(|t| text_width(hdc, &crate::i18n::t(t), font)).into_iter().max().unwrap_or(0);
            r.right - r.left >= widest + text_width(hdc, &ICON_MUTED.to_string(), f.icon) + px(16)
        };
        let label = if style == Style::Mute && !fits() { String::new() } else { label };
        let gap = if label.is_empty() { 0 } else { px(8) };
        let icon_s = icon.map(|c| c.to_string()).unwrap_or_default();
        let iw = if icon.is_some() { text_width(hdc, &icon_s, f.icon) + gap } else { 0 };
        let lw = text_width(hdc, &label, font).min(r.right - r.left - iw - px(16));
        let x = r.left + ((r.right - r.left) - iw - lw).max(0) / 2;
        if icon.is_some() {
            // Los glifos de iconos quedan un pelo altos respecto al texto.
            let ir = RECT { left: x, top: r.top + px(1), right: x + iw, bottom: r.bottom + px(1) };
            text(hdc, &icon_s, ir, f.icon, icon_fg, DT_SINGLELINE | DT_VCENTER | DT_LEFT);
        }
        let lr = RECT { left: x + iw, top: r.top, right: x + iw + lw + px(2), bottom: r.bottom };
        text(hdc, &label, lr, font, fg, DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_END_ELLIPSIS);
        if dis.itemState.0 & ODS_FOCUS.0 != 0 && dis.itemState.0 & ODS_NOFOCUSRECT.0 == 0 {
            round(hdc, r, px(6), face, Some(ACCENT_HOT));
            text(hdc, &icon_s, RECT { left: x, top: r.top + px(1), right: x + iw, bottom: r.bottom + px(1) }, f.icon, icon_fg, DT_SINGLELINE | DT_VCENTER | DT_LEFT);
            text(hdc, &label, lr, font, fg, DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_END_ELLIPSIS);
        }
    });
}

// ------------------------------------------------------------------ medidor de audio

pub const METER_CLASS: PCWSTR = w!("StreamingoMeter");

pub fn register_meter() {
    unsafe {
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(meter_proc),
            hInstance: GetModuleHandleW(None).map(|h| h.into()).unwrap_or_default(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: METER_CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
    }
}

/// Nivel 0‥1000 (−60‥0 dBFS). Guarda también el pico, que cae poco a poco.
pub fn set_meter(h: HWND, pos: usize) {
    unsafe {
        let old = GetWindowLongPtrW(h, GWLP_USERDATA) as usize;
        let peak = (old >> 16).saturating_sub(5).max(pos);
        let new = pos.min(1000) | peak.min(1000) << 16;
        if new != old {
            SetWindowLongPtrW(h, GWLP_USERDATA, new as isize);
            let _ = InvalidateRect(Some(h), None, false);
        }
    }
}

/// Los medidores y deslizadores se ponen en vertical solos si son más altos que anchos.
fn is_tall(r: RECT) -> bool {
    r.bottom - r.top > r.right - r.left
}

fn meter_zone(frac: f32) -> COLORREF {
    let db = -60.0 + 60.0 * frac;
    if db < -18.0 {
        OK
    } else if db < -6.0 {
        WARN
    } else {
        LIVE
    }
}

unsafe extern "system" fn meter_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(h, &mut ps);
                let mut cr = RECT::default();
                let _ = GetClientRect(h, &mut cr);
                let v = GetWindowLongPtrW(h, GWLP_USERDATA) as usize;
                let (level, peak) = (v & 0xFFFF, v >> 16);
                buffered(hdc, cr, |hdc, r| {
                    fill(hdc, r, PANEL);
                    let (seg, gap) = (px(3).max(2), px(1).max(1));
                    // Más alto que ancho: en vertical, de abajo arriba.
                    let tall = is_tall(r);
                    let len = if tall { r.bottom - r.top } else { r.right - r.left };
                    let n = ((len + gap) / (seg + gap)).max(1);
                    let peak_i = if peak > 0 { ((peak as i32 * n + 999) / 1000 - 1).clamp(0, n - 1) } else { -1 };
                    for i in 0..n {
                        let frac = (i + 1) as f32 / n as f32;
                        let zone = meter_zone(frac);
                        let lit = frac * 1000.0 <= level as f32 + 0.5 || i == peak_i;
                        let at = i * (seg + gap);
                        let block = if tall { RECT { top: r.bottom - at - seg, bottom: r.bottom - at, ..r } } else { RECT { left: r.left + at, right: r.left + at + seg, ..r } };
                        fill(hdc, block, if lit { zone } else { mix(zone, PANEL, 0.84) });
                    }
                });
                let _ = EndPaint(h, &ps);
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            _ => DefWindowProcW(h, msg, wp, lp),
        }
    }
}

// ------------------------------------------------------------------ deslizador de volumen

pub const FADER_CLASS: PCWSTR = w!("StreamingoFader");

/// Avisos al padre (WM_HSCROLL con lParam = el deslizador): moviéndose y al soltar.
pub const FADER_TRACK: usize = 5;
pub const FADER_END: usize = 8;
/// Doble clic: el padre lo vuelve a su valor por defecto.
pub const FADER_RESET: usize = 100;

const FADER_DRAG: isize = 1 << 30;

pub fn register_fader() {
    unsafe {
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(fader_proc),
            hInstance: GetModuleHandleW(None).map(|h| h.into()).unwrap_or_default(),
            hCursor: LoadCursorW(None, IDC_HAND).unwrap_or_default(),
            lpszClassName: FADER_CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
    }
}

/// Posición 0‥1000 y una marca (0‥1000, por ejemplo 0 dB) dibujada sobre la pista.
pub fn set_fader(h: HWND, pos: u32, mark: u32) {
    unsafe {
        let old = GetWindowLongPtrW(h, GWLP_USERDATA);
        let new = (old & FADER_DRAG) | pos.min(1000) as isize | (mark.min(1000) as isize) << 12;
        if new != old {
            SetWindowLongPtrW(h, GWLP_USERDATA, new);
            let _ = InvalidateRect(Some(h), None, false);
        }
    }
}

pub fn fader_pos(h: HWND) -> u32 {
    unsafe { (GetWindowLongPtrW(h, GWLP_USERDATA) & 0xFFF) as u32 }
}

pub fn fader_dragging(h: HWND) -> bool {
    unsafe { GetWindowLongPtrW(h, GWLP_USERDATA) & FADER_DRAG != 0 }
}

/// El mando y los dos extremos del recorrido (mínimo y máximo): de izquierda a derecha o, en
/// vertical, de abajo arriba.
fn fader_metrics(r: RECT) -> (i32, i32, i32) {
    let tall = is_tall(r);
    let knob = if tall { r.right - r.left } else { r.bottom - r.top }.min(px(14)).max(6);
    if tall {
        let low = r.bottom - knob / 2;
        (knob, low, (r.top + knob / 2).min(low - 1))
    } else {
        let low = r.left + knob / 2;
        (knob, low, (r.right - knob / 2).max(low + 1))
    }
}

fn fader_value(r: RECT, x: i32, y: i32) -> u32 {
    let (_, low, high) = fader_metrics(r);
    let at = if is_tall(r) { y } else { x };
    (((at - low) as f32 / (high - low) as f32).clamp(0.0, 1.0) * 1000.0).round() as u32
}

fn fader_from_mouse(h: HWND, lp: LPARAM) -> u32 {
    let mut cr = RECT::default();
    unsafe {
        let _ = GetClientRect(h, &mut cr);
    }
    fader_value(cr, (lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32)
}

fn fader_notify(h: HWND, code: usize) {
    unsafe {
        if let Ok(parent) = GetParent(h) {
            SendMessageW(parent, WM_HSCROLL, Some(WPARAM(code)), Some(LPARAM(h.0 as isize)));
        }
    }
}

unsafe extern "system" fn fader_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let state = GetWindowLongPtrW(h, GWLP_USERDATA);
        let mark = ((state >> 12) & 0xFFF) as u32;
        match msg {
            WM_LBUTTONDOWN => {
                SetCapture(h);
                SetWindowLongPtrW(h, GWLP_USERDATA, state | FADER_DRAG);
                set_fader(h, fader_from_mouse(h, lp), mark);
                fader_notify(h, FADER_TRACK);
                LRESULT(0)
            }
            WM_MOUSEMOVE if state & FADER_DRAG != 0 => {
                set_fader(h, fader_from_mouse(h, lp), mark);
                fader_notify(h, FADER_TRACK);
                LRESULT(0)
            }
            WM_LBUTTONUP | WM_CAPTURECHANGED if state & FADER_DRAG != 0 => {
                SetWindowLongPtrW(h, GWLP_USERDATA, state & !FADER_DRAG);
                if msg == WM_LBUTTONUP {
                    let _ = ReleaseCapture();
                }
                fader_notify(h, FADER_END);
                LRESULT(0)
            }
            WM_LBUTTONDBLCLK => {
                fader_notify(h, FADER_RESET);
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                // Una muesca de la rueda = 1/72 del recorrido (1 dB en el mezclador).
                let delta = ((wp.0 >> 16) & 0xFFFF) as i16 as i32;
                let step = (1000.0 / 72.0 * delta as f32 / 120.0).round() as i32;
                let pos = (fader_pos(h) as i32 + step).clamp(0, 1000) as u32;
                set_fader(h, pos, mark);
                fader_notify(h, FADER_END);
                LRESULT(0)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(h, &mut ps);
                let mut cr = RECT::default();
                let _ = GetClientRect(h, &mut cr);
                let pos = (state & 0xFFF) as i32;
                let drag = state & FADER_DRAG != 0;
                buffered(hdc, cr, |dc, r| {
                    fill(dc, r, PANEL);
                    let tall = is_tall(r);
                    let (k, low, high) = fader_metrics(r);
                    let mid = if tall { (r.left + r.right) / 2 } else { (r.top + r.bottom) / 2 };
                    let t = px(2).max(2);
                    let at = low + (high - low) * pos / 1000;
                    // Un trozo de la pista entre dos puntos del recorrido, con medio grosor `t`.
                    let strip = |a: i32, b: i32, t: i32| {
                        if tall {
                            RECT { left: mid - t, top: a.min(b), right: mid + t, bottom: a.max(b) }
                        } else {
                            RECT { left: a.min(b), top: mid - t, right: a.max(b), bottom: mid + t }
                        }
                    };
                    round(dc, strip(low, high, t), t, RAISED, None);
                    if at != low {
                        round(dc, strip(low, at, t), t, if drag { ACCENT_HOT } else { ACCENT }, None);
                    }
                    if mark > 0 {
                        let m = low + (high - low) * mark as i32 / 1000;
                        fill(dc, strip(m, m + 1, t + px(3)), MUTED);
                    }
                    let (kx, ky) = if tall { (mid, at) } else { (at, mid) };
                    let knob = RECT { left: kx - k / 2, top: ky - k / 2, right: kx - k / 2 + k, bottom: ky - k / 2 + k };
                    round(dc, knob, k / 2, WHITE, Some(if drag { ACCENT_HOT } else { ACCENT }));
                });
                let _ = EndPaint(h, &ps);
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            _ => DefWindowProcW(h, msg, wp, lp),
        }
    }
}

// ------------------------------------------------------------------ nombre de entrada de audio

/// Nombre de una entrada del mezclador (STATIC con SS_OWNERDRAW): el nombre, la flechita del
/// menú y, si se está escuchando por los cascos, su icono.
/// `failing`: la entrada no captura ahora mismo (micro desconectado…): el nombre sale en
/// amarillo con «sin señal». `center`: centrado, para el mezclador vertical.
pub fn draw_audio_label(dis: &DRAWITEMSTRUCT, monitor: bool, failing: bool, live_only: bool, center: bool) {
    let name = window_text(dis.hwndItem);
    let name = match (failing, live_only) {
        (true, _) => format!("{name} · {}", crate::i18n::t("sin señal")),
        (false, true) => format!("{name} · {}", crate::i18n::t("solo directo")),
        _ => name,
    };
    let f = fonts();
    buffered(dis.hDC, dis.rcItem, |dc, r| {
        fill(dc, r, PANEL);
        let extra = px(16) + if monitor { px(22) } else { 0 };
        let name_w = text_width(dc, &name, f.text).min(r.right - r.left - extra);
        let mut x = r.left + if center { ((r.right - r.left - extra - name_w) / 2).max(0) } else { 0 };
        text(dc, &name, RECT { left: x, right: x + name_w, ..r }, f.text, if failing { WARN } else { TEXT }, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        x += name_w + px(6);
        text(dc, "▾", RECT { left: x, right: x + px(12), ..r }, f.small, MUTED, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        if monitor {
            x += px(14);
            text(dc, &ICON_HEADPHONES.to_string(), RECT { left: x, right: x + px(20), ..r }, f.icon, ACCENT_HOT, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        }
    });
}

// ------------------------------------------------------------------ barra de estado

/// Separador entre las partes del texto de estado.
pub const STATUS_SEP: &str = "   ·   ";
/// Las partes de la barra que empiezan así son avisos graves: salen como etiqueta roja.
pub const ALERT: &str = "⚠ ";

/// WM_DRAWITEM de la barra de estado (un STATIC con SS_OWNERDRAW): las partes importantes
/// (en directo, grabando, repetición) salen como etiquetas de color.
pub fn draw_status(dis: &DRAWITEMSTRUCT) {
    let label = window_text(dis.hwndItem);
    let f = fonts();
    buffered(dis.hDC, dis.rcItem, |hdc, r| {
        fill(hdc, r, STATUS_BG);
        let mut x = r.left;
        for (i, part) in label.split(STATUS_SEP).filter(|p| !p.is_empty()).enumerate() {
            if x >= r.right {
                break;
            }
            if i > 0 {
                round(hdc, RECT { left: x + px(6), top: (r.top + r.bottom) / 2 - px(2), right: x + px(10), bottom: (r.top + r.bottom) / 2 + px(2) }, px(2), BORDER, None);
                x += px(16);
            }
            let pill = if part.starts_with(ALERT) || part.starts_with("EN DIRECTO") {
                Some(LIVE)
            } else if part.starts_with("GRABANDO") {
                Some(REC)
            } else if part.starts_with("REPETICIÓN") {
                Some(ACCENT)
            } else {
                None
            };
            // Se decide el color con el texto en español y se dibuja traducido.
            let part = &*crate::i18n::t(part);
            match pill {
                Some(color) => {
                    let w = text_width(hdc, part, f.bold) + px(22);
                    let ph = px(20);
                    let pr = RECT { left: x, top: (r.top + r.bottom - ph) / 2, right: x + w, bottom: (r.top + r.bottom + ph) / 2 };
                    round(hdc, pr, ph / 2, color, None);
                    text(hdc, part, pr, f.bold, WHITE, DT_SINGLELINE | DT_VCENTER | DT_CENTER);
                    x += w;
                }
                None => {
                    let low = part.to_lowercase();
                    let warn = ["perdid", "lenta", "no se ve", "no se pudo", "ya usa", "reconectando", "no existe", "error", "caído", "sin señal", "aviso(s)"]
                        .iter()
                        .any(|k| low.contains(k));
                    let w = text_width(hdc, part, f.text);
                    let tr = RECT { left: x, top: r.top, right: r.right, bottom: r.bottom };
                    text(hdc, part, tr, f.text, if warn { WARN } else { MUTED }, DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_END_ELLIPSIS);
                    x += w;
                }
            }
        }
    });
}

// ------------------------------------------------------------------ lista de escenas

/// Fila de la lista de escenas: la actual resaltada con el color de acento.
/// Dónde va una fila en el árbol de escenas.
#[derive(Clone, Copy, PartialEq)]
pub enum SceneDepth {
    /// Escena suelta.
    Top,
    /// Cabecera de una escena con sus dos formatos.
    Group,
    /// Uno de los formatos, debajo de la cabecera (`last`: el último, que cierra la rama).
    Child { last: bool },
}

pub fn draw_scene(dis: &DRAWITEMSTRUCT, name: &str, hotkey: Option<&str>, depth: SceneDepth) {
    // La cabecera de un grupo no se marca nunca: pulsarla lleva a su formato horizontal.
    let selected = dis.itemState.0 & ODS_SELECTED.0 != 0 && depth != SceneDepth::Group;
    let f = fonts();
    buffered(dis.hDC, dis.rcItem, |hdc, r| {
        fill(hdc, r, PANEL);
        let indent = if let SceneDepth::Child { last } = depth {
            // Rama del árbol: «├» o «└» delante del formato.
            let glyph = RECT { left: r.left + px(16), right: r.left + px(34), ..r };
            text(hdc, if last { "└" } else { "├" }, glyph, f.text, MUTED, DT_SINGLELINE | DT_VCENTER | DT_LEFT);
            px(26)
        } else {
            0
        };
        let r = RECT { left: r.left + indent, ..r };
        let inner = RECT { left: r.left + px(2), top: r.top + px(2), right: r.right - px(2), bottom: r.bottom - px(2) };
        if selected {
            round(hdc, inner, px(6), ACCENT_DIM, None);
            round(hdc, RECT { left: inner.left, top: inner.top + px(6), right: inner.left + px(3), bottom: inner.bottom - px(6) }, px(1), ACCENT, None);
        }
        let mut tr = RECT { left: inner.left + px(12), right: inner.right - px(10), ..inner };
        if let Some(k) = hotkey {
            let kw = text_width(hdc, k, f.small);
            text(hdc, k, tr, f.small, MUTED, DT_SINGLELINE | DT_VCENTER | DT_RIGHT);
            tr.right -= kw + px(10);
        }
        let font = if selected || depth == SceneDepth::Group { f.bold } else { f.text };
        let color = match (selected, depth) {
            (true, _) => WHITE,
            (false, SceneDepth::Child { .. }) => MUTED,
            _ => TEXT,
        };
        text(hdc, name, tr, font, color, DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_END_ELLIPSIS);
    });
}

/// Fila de la lista de fuentes: la casilla (centrada hasta `label_x`), el nombre y, en los
/// últimos `dots_w` píxeles, los tres puntos que abren su menú.
pub fn draw_source(hdc: HDC, r: RECT, label_x: i32, dots_w: i32, name: &str, (checks, visible): (windows::Win32::UI::Controls::HIMAGELIST, bool), selected: bool) {
    use windows::Win32::UI::Controls::{ILD_TRANSPARENT, ImageList_Draw, ImageList_GetIconSize};
    let f = fonts();
    buffered(hdc, r, |hdc, r| {
        fill(hdc, r, PANEL);
        if selected {
            round(hdc, RECT { left: r.left + px(1), top: r.top + px(1), right: r.right - px(1), bottom: r.bottom - px(1) }, px(6), ACCENT_DIM, None);
        }
        let (mut w, mut h) = (0, 0);
        unsafe {
            let _ = ImageList_GetIconSize(checks, Some(&mut w), Some(&mut h));
            let _ = ImageList_Draw(checks, visible as i32, hdc, r.left + (label_x - w).max(0) / 2, (r.top + r.bottom - h) / 2, ILD_TRANSPARENT);
        }
        let dots = RECT { left: r.right - dots_w, ..r };
        let color = if selected { WHITE } else { TEXT };
        let name_r = RECT { left: r.left + label_x + px(5), right: dots.left - px(4), ..r };
        text(hdc, name, name_r, f.text, if visible { color } else { MUTED }, DT_SINGLELINE | DT_VCENTER | DT_LEFT | DT_END_ELLIPSIS);
        text(hdc, &ICON_MORE.to_string(), dots, f.icon, if selected { WHITE } else { MUTED }, DT_SINGLELINE | DT_VCENTER | DT_CENTER);
    });
}

// ------------------------------------------------------------------ chat

/// Línea de chat guardada en la lista: tipo (T = Twitch, K = Kick, S = aviso), color,
/// usuario y texto, separados por U+001F.
pub fn chat_encode(kind: char, color: Option<&str>, user: &str, text: &str) -> String {
    format!("{kind}\u{1f}{}\u{1f}{user}\u{1f}{text}", color.unwrap_or(""))
}

fn chat_decode(s: &str) -> (char, &str, &str, &str) {
    let mut it = s.splitn(4, '\u{1f}');
    let kind = it.next().and_then(|k| k.chars().next()).unwrap_or('S');
    (kind, it.next().unwrap_or(""), it.next().unwrap_or(""), it.next().unwrap_or(s))
}

/// Color legible del nombre: el que eligió en Twitch (aclarado si es muy oscuro) o uno fijo por nombre.
fn user_color(color: &str, user: &str) -> COLORREF {
    let hex = color.trim_start_matches('#');
    if hex.len() == 6
        && let Ok(v) = u32::from_str_radix(hex, 16)
    {
        let c = rgb((v >> 16) as u8, (v >> 8) as u8, v as u8);
        let (r, g, b) = channels(c);
        let luma = (0.299 * r + 0.587 * g + 0.114 * b) / 255.0;
        return if luma < 0.45 { mix(c, WHITE, 0.45) } else { c };
    }
    const PALETTE: [COLORREF; 6] = [rgb(0xff, 0x7a, 0x85), rgb(0x7a, 0xc8, 0xff), rgb(0xff, 0xc8, 0x57), rgb(0x8b, 0xe9, 0x9b), rgb(0xc9, 0x9b, 0xff), rgb(0xff, 0x9b, 0xd6)];
    let h = user.bytes().fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32));
    PALETTE[h as usize % PALETTE.len()]
}

/// Parte `text` en líneas de `width` px; la primera empieza `indent` px más a la derecha.
/// Usa la fuente seleccionada en `hdc`. Las palabras más largas que la línea (enlaces) se cortan.
fn wrap(hdc: HDC, text: &str, indent: i32, width: i32) -> Vec<String> {
    let width = width.max(px(40));
    let mut lines = Vec::new();
    let mut line = String::new();
    let mut avail = width - indent;
    for word in text.split(' ') {
        let candidate = if line.is_empty() { word.to_owned() } else { format!("{line} {word}") };
        if extent(hdc, &candidate) <= avail {
            line = candidate;
            continue;
        }
        if !line.is_empty() || (lines.is_empty() && avail < width) {
            lines.push(std::mem::take(&mut line));
            avail = width;
            if extent(hdc, word) <= avail {
                line = word.to_owned();
                continue;
            }
        }
        for ch in word.chars() {
            line.push(ch);
            if extent(hdc, &line) > avail && line.chars().count() > 1 {
                line.pop();
                lines.push(std::mem::take(&mut line));
                avail = width;
                line.push(ch);
            }
        }
    }
    if !line.is_empty() || lines.is_empty() {
        lines.push(line);
    }
    lines
}

struct ChatLayout {
    lines: Vec<String>,
    name_w: i32,
    line_h: i32,
    message: bool,
}

const CHAT_X: i32 = 14;
const CHAT_PAD_Y: i32 = 4;

fn chat_layout(hdc: HDC, entry: &str, width: i32) -> ChatLayout {
    let f = fonts();
    let (kind, _, user, body) = chat_decode(entry);
    let avail = width - px(CHAT_X) - px(8);
    let message = kind != 'S';
    let font = if message { f.text } else { f.small };
    let name_w = if message { text_width(hdc, user, f.bold) + px(7) } else { 0 };
    let lines = unsafe {
        let old = SelectObject(hdc, font.into());
        let l = wrap(hdc, body, name_w, avail);
        SelectObject(hdc, old);
        l
    };
    ChatLayout { lines, name_w, line_h: line_height(hdc, font) + px(1), message }
}

/// Alto de una línea de chat para una lista de `width` px (máximo 255, límite de las listas).
pub fn chat_height(hdc: HDC, entry: &str, width: i32) -> u32 {
    let l = chat_layout(hdc, entry, width);
    (l.lines.len() as i32 * l.line_h + 2 * px(CHAT_PAD_Y)).clamp(1, 255) as u32
}

pub fn draw_chat(dis: &DRAWITEMSTRUCT, entry: &str) {
    let f = fonts();
    let (kind, color, user, _) = chat_decode(entry);
    buffered(dis.hDC, dis.rcItem, |hdc, r| {
        fill(hdc, r, PANEL);
        let l = chat_layout(hdc, entry, r.right - r.left);
        let top = r.top + px(CHAT_PAD_Y);
        let x0 = r.left + px(CHAT_X);
        if l.message {
            let bar = if kind == 'K' { KICK } else { TWITCH };
            round(hdc, RECT { left: r.left + px(4), top: top + px(2), right: r.left + px(7), bottom: r.bottom - px(CHAT_PAD_Y) - px(2) }, px(1), bar, None);
            let nr = RECT { left: x0, top, right: r.right, bottom: top + l.line_h };
            text(hdc, user, nr, f.bold, user_color(color, user), DT_SINGLELINE | DT_LEFT | DT_TOP);
        }
        let font = if l.message { f.text } else { f.small };
        for (i, line) in l.lines.iter().enumerate() {
            let y = top + i as i32 * l.line_h;
            let x = if i == 0 { x0 + l.name_w } else { x0 };
            text(hdc, line, RECT { left: x, top: y, right: r.right, bottom: y + l.line_h }, font, if l.message { TEXT } else { MUTED }, DT_SINGLELINE | DT_LEFT | DT_TOP);
        }
    });
}

/// Píxeles BGRA premultiplicados de una casilla de `s`×`s`: borde gris si está vacía, rosa
/// con ✓ blanca si está marcada. Con 4×4 muestras por píxel para que los bordes sean suaves.
fn checkbox_pixels(s: usize, checked: bool) -> Vec<u8> {
    let f = s as f32;
    let (inset, radius, ring) = (f * 0.08, f * 0.24, (f * 0.1).max(1.2));
    // Distancia con signo al cuadrado redondeado (negativa dentro).
    let rounded = |x: f32, y: f32| {
        let h = f / 2.0 - inset - radius;
        let (qx, qy) = ((x - f / 2.0).abs() - h, (y - f / 2.0).abs() - h);
        qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - radius
    };
    let segment = |x: f32, y: f32, (ax, ay): (f32, f32), (bx, by): (f32, f32)| {
        let (dx, dy) = (bx - ax, by - ay);
        let t = (((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
        (x - ax - t * dx).hypot(y - ay - t * dy)
    };
    let (a, b, c) = ((f * 0.27, f * 0.52), (f * 0.43, f * 0.68), (f * 0.74, f * 0.34));
    let (on, off, white) = (channels(ACCENT), channels(MUTED), (255.0, 255.0, 255.0));
    let mut out = vec![0u8; s * s * 4];
    for py in 0..s {
        for px_ in 0..s {
            let (mut acc, mut alpha) = ([0.0f32; 3], 0.0f32);
            for sy in 0..4 {
                for sx in 0..4 {
                    let (x, y) = (px_ as f32 + (sx as f32 + 0.5) / 4.0, py as f32 + (sy as f32 + 0.5) / 4.0);
                    let d = rounded(x, y);
                    let color = if checked {
                        if d > 0.0 {
                            continue;
                        }
                        let tick = segment(x, y, a, b).min(segment(x, y, b, c)) <= f * 0.075;
                        if tick { white } else { on }
                    } else if d <= 0.0 && d > -ring {
                        off
                    } else {
                        continue;
                    };
                    acc[0] += color.0;
                    acc[1] += color.1;
                    acc[2] += color.2;
                    alpha += 1.0;
                }
            }
            let i = (py * s + px_) * 4;
            // BGRA premultiplicado: el color medio por la cobertura.
            let k = 1.0 / 16.0;
            out[i] = (acc[2] * k).round() as u8;
            out[i + 1] = (acc[1] * k).round() as u8;
            out[i + 2] = (acc[0] * k).round() as u8;
            out[i + 3] = (alpha * k * 255.0).round() as u8;
        }
    }
    out
}

/// Lista de imágenes de estado para las casillas de un ListView (`LVSIL_STATE`): la 1 vacía
/// y la 2 marcada, con los colores de la app en vez del azul de Windows.
pub fn checkbox_images(size: i32) -> windows::Win32::UI::Controls::HIMAGELIST {
    use windows::Win32::UI::Controls::{ILC_COLOR32, ImageList_Add, ImageList_Create};
    let s = size.max(8) as usize;
    unsafe {
        let il = ImageList_Create(s as i32, s as i32, ILC_COLOR32, 2, 0);
        for checked in [false, true] {
            let pixels = checkbox_pixels(s, checked);
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: s as i32,
                    biHeight: -(s as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            if let Ok(bmp) = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0) {
                std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits as *mut u8, pixels.len());
                ImageList_Add(il, bmp, None);
                let _ = DeleteObject(bmp.into());
            }
        }
        il
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fader_both_ways() {
        let flat = RECT { left: 0, top: 0, right: 214, bottom: 14 };
        assert_eq!([fader_value(flat, 0, 7), fader_value(flat, 107, 7), fader_value(flat, 300, 7)], [0, 500, 1000]);
        // En vertical el máximo está arriba.
        let tall = RECT { left: 0, top: 0, right: 14, bottom: 214 };
        assert_eq!([fader_value(tall, 7, 300), fader_value(tall, 7, 107), fader_value(tall, 7, -5)], [0, 500, 1000]);
    }

    #[test]
    fn mezcla_de_colores() {
        assert_eq!(mix(rgb(0, 0, 0), rgb(200, 100, 50), 0.5), rgb(100, 50, 25));
        assert_eq!(mix(ACCENT, BG, 0.0), ACCENT);
    }

    #[test]
    fn linea_de_chat_ida_y_vuelta() {
        let e = chat_encode('T', Some("#FF0000"), "pepe", "hola: qué tal");
        assert_eq!(chat_decode(&e), ('T', "#FF0000", "pepe", "hola: qué tal"));
        let s = chat_encode('S', None, "", "Twitch conectado");
        assert_eq!(chat_decode(&s), ('S', "", "", "Twitch conectado"));
    }

    #[test]
    fn nombres_oscuros_se_aclaran() {
        let dark = user_color("#000080", "x");
        let (r, g, b) = channels(dark);
        assert!(r > 100.0 && g > 100.0 && b > 150.0);
        assert_eq!(user_color("#FFD700", "x"), rgb(0xff, 0xd7, 0x00));
        assert_eq!(user_color("", "ana"), user_color("", "ana"));
    }

    #[test]
    fn zonas_del_medidor() {
        assert_eq!(meter_zone(0.5), OK);
        assert_eq!(meter_zone(0.8), WARN);
        assert_eq!(meter_zone(1.0), LIVE);
    }
}
