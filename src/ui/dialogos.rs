//! Diálogos y menús de Win32 que usan todos los paneles: preguntar un texto, elegir archivo,
//! carpeta, letra o color, menús emergentes y avisos.

use super::*;

/// Texto ya traducido, para pasarlo a Windows.
pub(super) fn tw(text: &str) -> HSTRING {
    HSTRING::from(&*crate::i18n::t(text))
}

pub(super) fn message_box(parent: HWND, text: &str) {
    unsafe { MessageBoxW(Some(parent), &wide(&crate::i18n::t(text)), w!("Streamingo"), MB_OK | MB_ICONWARNING) };
}

/// Texto de la fila `i` de un LISTBOX.
pub(super) fn list_text(list: HWND, i: usize) -> String {
    let n = unsafe { SendMessageW(list, LB_GETTEXTLEN, Some(WPARAM(i)), None) }.0;
    if n <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; n as usize + 1];
    let got = unsafe { SendMessageW(list, LB_GETTEXT, Some(WPARAM(i)), Some(LPARAM(buf.as_mut_ptr() as isize))) }.0.max(0) as usize;
    String::from_utf16_lossy(&buf[..got.min(n as usize)])
}

pub(super) fn get_text(h: HWND) -> String {
    let n = unsafe { GetWindowTextLengthW(h) } as usize;
    let mut buf = vec![0u16; n + 1];
    let got = unsafe { GetWindowTextW(h, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..got])
}

pub(super) fn short(s: &str, n: usize) -> String {
    if s.chars().count() <= n { s.to_owned() } else { format!("{}…", s.chars().take(n).collect::<String>()) }
}

pub(super) fn menu_add(menu: HMENU, id: u32, text: &str, enabled: bool) {
    let flags = if enabled { MF_STRING } else { MF_STRING | MF_GRAYED };
    unsafe {
        let _ = AppendMenuW(menu, flags, id as usize, &wide(&crate::i18n::t(text)));
    }
}

pub(super) fn menu_sub(menu: HMENU, sub: HMENU, text: &str) {
    unsafe {
        let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, &wide(&crate::i18n::t(text)));
    }
}

pub(super) fn menu_sep(menu: HMENU) {
    unsafe {
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    }
}

pub(super) fn popup(owner: HWND, menu: HMENU, at: (i32, i32)) -> u32 {
    unsafe {
        let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, at.0, at.1, None, owner, None);
        let _ = DestroyMenu(menu);
        cmd.0 as u32
    }
}

/// Estado del diálogo de texto modal.
struct PromptState {
    result: Option<String>,
    done: bool,
}

const ID_PROMPT_EDIT: i32 = 10;

/// Pide una línea de texto. Bloquea la ventana principal hasta aceptar o cancelar.
pub(super) fn prompt(owner: HWND, font: HFONT, scale: f32, title: &str, label: &str, initial: &str) -> Option<String> {
    prompt_ex(owner, font, scale, title, label, initial, false)
}

/// Como `prompt`; con `password`, lo escrito se ve con puntos. El texto puede tener varias
/// líneas (`\n`): el diálogo crece para que quepan.
pub(super) fn prompt_ex(owner: HWND, font: HFONT, scale: f32, title: &str, label: &str, initial: &str, password: bool) -> Option<String> {
    let px = |v: i32| (v as f32 * scale) as i32;
    let extra = (label.lines().count().max(1) as i32 - 1) * 20;
    // La ventana del diálogo escribe en este estado a través de su puntero, así que solo
    // se toca por ese mismo puntero (leerlo como variable local sería indefinido).
    let state = Box::into_raw(Box::new(PromptState { result: None, done: false }));
    unsafe {
        let mut r = RECT::default();
        let _ = GetWindowRect(owner, &mut r);
        let (w, h) = (px(if extra > 0 { 640 } else { 560 }), px(170 + extra));
        let dlg = CreateWindowExW(
            WS_EX_DLGMODALFRAME,
            w!("StreamingoPrompt"),
            &wide(title),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
            r.left + ((r.right - r.left) - w) / 2,
            r.top + ((r.bottom - r.top) - h) / 2,
            w,
            h,
            Some(owner),
            None,
            GetModuleHandleW(None).ok().map(|m| HINSTANCE(m.0)),
            None,
        );
        let Ok(dlg) = dlg else {
            drop(Box::from_raw(state));
            return None;
        };
        SetWindowLongPtrW(dlg, GWLP_USERDATA, state as isize);
        let pad = px(12);
        let place = |c: HWND, x: i32, y: i32, cw: i32, ch: i32| {
            let _ = MoveWindow(c, x, y, cw, ch, true);
        };
        let mut cr = RECT::default();
        let _ = GetClientRect(dlg, &mut cr);
        let cw = cr.right - 2 * pad;
        place(child(dlg, w!("STATIC"), label, WINDOW_STYLE(0), 0), pad, pad, cw, px(22 + extra));
        let style = if password { ES_AUTOHSCROLL | ES_PASSWORD } else { ES_AUTOHSCROLL };
        let edit = child(dlg, w!("EDIT"), initial, WS_BORDER | WS_TABSTOP | WINDOW_STYLE(style as u32), ID_PROMPT_EDIT);
        theme::dark_edit(edit);
        place(edit, pad, pad + px(26 + extra), cw, px(26));
        let by = cr.bottom - pad - px(32);
        place(theme::button(dlg, "Aceptar", IDOK.0, Style::Primary, None), cr.right - pad - px(224), by, px(106), px(32));
        place(theme::button(dlg, "Cancelar", IDCANCEL.0, Style::Neutral, None), cr.right - pad - px(106), by, px(106), px(32));
        theme::dark_window(dlg);
        let _ = EnumChildWindows(Some(dlg), Some(set_font_proc), LPARAM(font.0 as isize));
        let _ = SetFocus(Some(edit));
        SendMessageW(edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
        let _ = EnableWindow(owner, false);
        let mut msg = MSG::default();
        while !std::ptr::read_volatile(&(*state).done) {
            if !GetMessageW(&mut msg, None, 0, 0).as_bool() {
                PostQuitMessage(msg.wParam.0 as i32);
                break;
            }
            if !IsDialogMessageW(dlg, &msg).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        let _ = EnableWindow(owner, true);
        let _ = SetForegroundWindow(owner);
        if IsWindow(Some(dlg)).as_bool() {
            SetWindowLongPtrW(dlg, GWLP_USERDATA, 0);
            let _ = DestroyWindow(dlg);
        }
        Box::from_raw(state).result
    }
}

pub(super) unsafe extern "system" fn prompt_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut PromptState;
        match msg {
            WM_COMMAND if !p.is_null() && (loword(wparam.0) as i32 == IDOK.0 || loword(wparam.0) as i32 == IDCANCEL.0) => {
                if loword(wparam.0) as i32 == IDOK.0 {
                    (*p).result = Some(get_text(item(hwnd, ID_PROMPT_EDIT)));
                }
                (*p).done = true;
                LRESULT(0)
            }
            WM_CLOSE => {
                if !p.is_null() {
                    (*p).done = true;
                }
                LRESULT(0)
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_DRAWITEM => dialog_colors(msg, wparam, lparam),
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

/// Colores oscuros de los diálogos (claves, preguntas): textos, cuadros de texto y botones propios.
pub(super) fn dialog_colors(msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_DRAWITEM => {
                theme::draw_button(&*(lparam.0 as *const DRAWITEMSTRUCT), theme::PANEL);
                LRESULT(1)
            }
            WM_CTLCOLOREDIT => {
                let hdc = HDC(wparam.0 as *mut _);
                SetTextColor(hdc, theme::TEXT);
                SetBkColor(hdc, theme::RAISED);
                LRESULT(theme::brush(theme::RAISED).0 as isize)
            }
            _ => {
                let hdc = HDC(wparam.0 as *mut _);
                SetTextColor(hdc, theme::TEXT);
                SetBkColor(hdc, theme::PANEL);
                LRESULT(theme::brush(theme::PANEL).0 as isize)
            }
        }
    }
}

/// Elegir carpeta con el diálogo de Windows. `None` si se cancela.
pub(super) fn pick_folder(owner: HWND, start: &str) -> Option<String> {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
    use windows::Win32::UI::Shell::{FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH};
    unsafe {
        let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let _ = dlg.SetOptions(FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM);
        if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(start), None) {
            let _ = dlg.SetFolder(&item);
        }
        dlg.Show(Some(owner)).ok()?;
        let path = dlg.GetResult().ok()?.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let out = path.to_string().ok();
        CoTaskMemFree(Some(path.0 as *const _));
        out
    }
}

/// Carpeta de una presentación: se elige una imagen y se usan todas las de su carpeta.
pub(super) fn pick_slides_folder(owner: HWND) -> Option<String> {
    let image = pick_image(owner)?;
    std::path::Path::new(&image).parent().map(|p| p.to_string_lossy().into_owned())
}

pub(super) fn pick_image(owner: HWND) -> Option<String> {
    pick_file(owner, "Imágenes\0*.png;*.jpg;*.jpeg;*.bmp;*.gif;*.webp\0Todos\0*.*\0\0")
}

/// Elegir letra, tamaño, negrita y cursiva con el diálogo de Windows. El tamaño se trata
/// como en OBS: el número que se elige es el alto en píxeles.
pub(super) fn pick_font(owner: HWND, style: &crate::text::TextStyle) -> Option<crate::text::TextStyle> {
    use windows::Win32::Graphics::Gdi::{FW_BOLD, FW_NORMAL, LOGFONTW};
    use windows::Win32::UI::Controls::Dialogs::*;
    let dpi = unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(owner) }.max(96) as i32;
    let mut lf = LOGFONTW {
        lfHeight: -(style.size as i32 * dpi / 72),
        lfWeight: if style.bold { FW_BOLD.0 as i32 } else { FW_NORMAL.0 as i32 },
        lfItalic: style.italic as u8,
        ..Default::default()
    };
    for (d, s) in lf.lfFaceName.iter_mut().zip(style.font.encode_utf16().take(31)) {
        *d = s;
    }
    let mut cf = CHOOSEFONTW {
        lStructSize: std::mem::size_of::<CHOOSEFONTW>() as u32,
        hwndOwner: owner,
        lpLogFont: &mut lf,
        Flags: CF_INITTOLOGFONTSTRUCT | CF_SCREENFONTS | CF_NOVERTFONTS | CF_LIMITSIZE,
        nSizeMin: 4,
        nSizeMax: 500,
        ..Default::default()
    };
    if !unsafe { ChooseFontW(&mut cf) }.as_bool() {
        return None;
    }
    let n = lf.lfFaceName.iter().position(|&c| c == 0).unwrap_or(lf.lfFaceName.len());
    Some(crate::text::TextStyle {
        font: String::from_utf16_lossy(&lf.lfFaceName[..n]),
        size: (cf.iPointSize / 10).max(4) as u32,
        bold: lf.lfWeight >= FW_BOLD.0 as i32,
        italic: lf.lfItalic != 0,
        ..style.clone()
    })
}

/// Diálogo de abrir archivo; `filter` en el formato de Windows (pares separados por \0).
pub(super) fn pick_file(owner: HWND, filter: &str) -> Option<String> {
    use windows::Win32::UI::Controls::Dialogs::*;
    let mut file = vec![0u16; 1024];
    let filter: Vec<u16> = filter.encode_utf16().collect();
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: windows::core::PWSTR(file.as_mut_ptr()),
        nMaxFile: file.len() as u32,
        Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    if !unsafe { GetOpenFileNameW(&mut ofn) }.as_bool() {
        return None;
    }
    let n = file.iter().position(|&c| c == 0).unwrap_or(0);
    Some(String::from_utf16_lossy(&file[..n]))
}

/// Diálogo de guardar archivo, con `name` propuesto; pregunta antes de sobrescribir.
pub(super) fn pick_save_file(owner: HWND, filter: &str, name: &str) -> Option<String> {
    use windows::Win32::UI::Controls::Dialogs::*;
    let mut file = vec![0u16; 1024];
    // Sin caracteres que Windows no admite en un nombre de archivo.
    let clean: String = name.chars().map(|c| if r#"\/:*?"<>|"#.contains(c) || c.is_control() { '_' } else { c }).collect();
    for (d, s) in file.iter_mut().zip(clean.encode_utf16().take(1000)) {
        *d = s;
    }
    let filter: Vec<u16> = filter.encode_utf16().collect();
    let ext: Vec<u16> = "json\0".encode_utf16().collect();
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: windows::core::PWSTR(file.as_mut_ptr()),
        nMaxFile: file.len() as u32,
        lpstrDefExt: PCWSTR(ext.as_ptr()),
        Flags: OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    if !unsafe { GetSaveFileNameW(&mut ofn) }.as_bool() {
        return None;
    }
    let n = file.iter().position(|&c| c == 0).unwrap_or(0);
    Some(String::from_utf16_lossy(&file[..n]))
}

pub(super) fn pick_color(owner: HWND, initial: [u8; 4]) -> Option<[u8; 4]> {
    use windows::Win32::UI::Controls::Dialogs::*;
    let mut custom = [COLORREF(0x00FF_FFFF); 16];
    let [b, g, r, _] = initial;
    let mut cc = CHOOSECOLORW {
        lStructSize: std::mem::size_of::<CHOOSECOLORW>() as u32,
        hwndOwner: owner,
        rgbResult: COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16),
        lpCustColors: custom.as_mut_ptr(),
        Flags: CC_RGBINIT | CC_FULLOPEN,
        ..Default::default()
    };
    if !unsafe { ChooseColorW(&mut cc) }.as_bool() {
        return None;
    }
    let c = cc.rgbResult.0;
    Some([(c >> 16) as u8, (c >> 8) as u8, c as u8, 255])
}

pub(super) fn monitor_size(m: HMONITOR) -> (u32, u32) {
    let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe {
        let _ = GetMonitorInfoW(m, &mut mi);
    }
    let r = mi.rcMonitor;
    ((r.right - r.left).max(1) as u32, (r.bottom - r.top).max(1) as u32)
}

/// `n` números separados por comas (admite coma decimal si se separan con «;» o espacios).
pub(super) fn parse_numbers(s: &str, n: usize) -> Option<Vec<f32>> {
    let sep: &[char] = if s.contains(';') { &[';'] } else { &[','] };
    let v: Vec<f32> = s.split(sep).map(|p| p.trim().replace(',', ".").replace('−', "-").parse().ok()).collect::<Option<_>>()?;
    (v.len() == n && v.iter().all(|x| x.is_finite())).then_some(v)
}

pub(super) fn parse_size(s: &str) -> Option<(u32, u32)> {
    let (w, h) = s.trim().split_once(['x', 'X', '×'])?;
    let (w, h) = (w.trim().parse().ok()?, h.trim().parse().ok()?);
    (w >= 16 && h >= 16 && w <= 7680 && h <= 4320).then_some((w, h))
}
