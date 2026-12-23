//! Ventana «Primeros pasos»: sale la primera vez que se abre Streamingo, antes de arrancar el
//! motor, para que el lienzo nazca ya con la resolución elegida (sin reiniciar). La lógica
//! de lo elegido está en `crate::wizard`.

use super::*;
use crate::wizard::{Choices, PLATFORMS, PRESETS, Target};
use anyhow::Context;

const ID_WZ_PLATFORM: i32 = 2000;
const ID_WZ_URL: i32 = 2001;
const ID_WZ_KEY: i32 = 2002;
const ID_WZ_KEYHELP: i32 = 2003;
const ID_WZ_MIC: i32 = 2004;
const ID_WZ_DESKTOP: i32 = 2005;
const ID_WZ_MONITOR: i32 = 2006;
const ID_WZ_PRESET: i32 = 2007;
const ID_WZ_START: i32 = 2008;
const ID_WZ_SKIP: i32 = 2009;
const ID_WZ_OBS: i32 = 2010;

/// Cómo se cerró el asistente.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Outcome {
    /// Configuración (y clave, si se puso) ya guardadas.
    Done,
    /// Traer las escenas de OBS, en cuanto esté abierta la ventana principal.
    ImportObs,
    /// Cerrado sin elegir: se usa la configuración de por defecto.
    Skip,
}

struct WizState {
    done: bool,
    outcome: Outcome,
    /// Ids de los micros en el orden del desplegable (tras «el predeterminado»).
    mics: Vec<String>,
    monitors: Vec<(u32, u32)>,
}

const CUSTOM_NAME: &str = "Mi servidor";

/// Enseña el asistente y espera a que se cierre. `obs`: la colección de OBS que se puede
/// traer, si hay OBS instalado.
pub(super) fn run(scale: f32, obs: Option<&str>) -> Outcome {
    let px = |v: i32| (v as f32 * scale).round() as i32;
    let monitors: Vec<(u32, u32)> = crate::capture::monitors().into_iter().map(monitor_size).collect();
    let mic_list = crate::audio::capture_devices();
    let state = Box::into_raw(Box::new(WizState { done: false, outcome: Outcome::Skip, mics: mic_list.iter().map(|(id, _)| id.clone()).collect(), monitors: monitors.clone() }));
    let (pad, gap, field) = (px(18), px(8), px(28));
    let (cw, label_w) = (px(640), px(170));
    let fx = pad + label_w + gap;
    let fw = cw - fx - pad;
    let intro_h = px(44);
    let obs_h = if obs.is_some() { px(36) + px(32) + gap } else { 0 };
    let section_h = px(30);
    let row = field + gap;
    let note_h = px(58);
    let ch = pad + intro_h + obs_h + 3 * section_h + 7 * row + px(22) + gap + note_h + gap + px(34) + pad;
    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU;
    unsafe {
        let mut outer = RECT { left: 0, top: 0, right: cw, bottom: ch };
        let _ = AdjustWindowRectEx(&mut outer, style, false, WS_EX_DLGMODALFRAME);
        let (ow, oh) = (outer.right - outer.left, outer.bottom - outer.top);
        let (sw, sh) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
        let Ok(dlg) = CreateWindowExW(
            WS_EX_DLGMODALFRAME | WS_EX_APPWINDOW,
            w!("StreamingoWizard"),
            &tw("Primeros pasos · Streamingo"),
            style | WS_VISIBLE,
            ((sw - ow) / 2).max(0),
            ((sh - oh) / 2).max(0),
            ow,
            oh,
            None,
            None,
            GetModuleHandleW(None).ok().map(|m| HINSTANCE(m.0)),
            None,
        ) else {
            drop(Box::from_raw(state));
            return Outcome::Skip;
        };
        SetWindowLongPtrW(dlg, GWLP_USERDATA, state as isize);
        let place = |c: HWND, x: i32, y: i32, w: i32, h: i32| {
            let _ = MoveWindow(c, x, y, w, h, true);
            c
        };
        let label = |text: &str, y: i32| place(child(dlg, w!("STATIC"), text, WINDOW_STYLE(0x200), 0), pad, y, label_w, field);
        let section = |text: &str, y: i32| place(child(dlg, w!("STATIC"), text, WINDOW_STYLE(0x200), 0), pad, y + px(4), cw - 2 * pad, px(22));
        let combo = |id: i32, items: &[String], sel: usize, y: i32| {
            let c = place(child(dlg, w!("COMBOBOX"), "", WS_TABSTOP | WS_VSCROLL | WINDOW_STYLE(CBS_DROPDOWNLIST as u32), id), fx, y, fw, px(240));
            theme::dark_edit(c);
            for it in items {
                SendMessageW(c, CB_ADDSTRING, None, Some(LPARAM(wide(&crate::i18n::t(it)).as_ptr() as isize)));
            }
            SendMessageW(c, CB_SETCURSEL, Some(WPARAM(sel)), None);
            c
        };
        let edit = |id: i32, text: &str, cue: &str, extra: u32, y: i32| {
            let e = place(child(dlg, w!("EDIT"), text, WS_BORDER | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32 | extra), id), fx, y, fw, field);
            theme::dark_edit(e);
            let cue: Vec<u16> = crate::i18n::t(cue).encode_utf16().chain([0]).collect();
            SendMessageW(e, EM_SETCUEBANNER, Some(WPARAM(1)), Some(LPARAM(cue.as_ptr() as isize)));
            e
        };

        let mut y = pad;
        place(
            child(
                dlg,
                w!("STATIC"),
                "Bienvenido a Streamingo. Elige dónde emites y qué se ve y se oye; con eso ya puedes salir en directo. Todo se puede cambiar después.",
                WINDOW_STYLE(0),
                0,
            ),
            pad,
            y,
            cw - 2 * pad,
            intro_h,
        );
        y += intro_h;
        if let Some(collection) = obs {
            place(
                child(
                    dlg,
                    w!("STATIC"),
                    &format!("Tienes OBS instalado (colección «{collection}»). Puedes traer tus escenas, fuentes, audio y destinos tal cual:"),
                    WINDOW_STYLE(0),
                    0,
                ),
                pad,
                y,
                cw - 2 * pad,
                px(36),
            );
            place(theme::button(dlg, "Traer mis escenas de OBS", ID_WZ_OBS, Style::Neutral, None), pad, y + px(36), px(240), px(32));
            y += obs_h;
        }

        section("DÓNDE EMITES", y);
        y += section_h;
        label("Plataforma", y);
        let mut platforms: Vec<String> = PLATFORMS.iter().map(|p| p.name.to_owned()).collect();
        platforms.push("Otro servidor (RTMP)…".into());
        combo(ID_WZ_PLATFORM, &platforms, 0, y);
        y += row;
        label("Servidor", y);
        edit(ID_WZ_URL, PLATFORMS[0].url, "rtmp://servidor/app", ES_READONLY as u32, y);
        y += row;
        label("Clave de emisión", y);
        edit(ID_WZ_KEY, "", "pega aquí tu clave (o ponla más tarde en Destinos)", ES_PASSWORD as u32, y);
        y += row;
        place(child(dlg, w!("STATIC"), &key_help(0), WINDOW_STYLE(0), ID_WZ_KEYHELP), fx, y, fw, px(22));
        y += px(22) + gap;

        section("SONIDO", y);
        y += section_h;
        label("Micro", y);
        let mut mics = vec!["El predeterminado de Windows".to_owned()];
        mics.extend(mic_list.iter().map(|(_, name)| name.clone()));
        mics.push("Sin micro".into());
        combo(ID_WZ_MIC, &mics, 0, y);
        y += row;
        let t = place(theme::button(dlg, "Capturar también el sonido del PC (juegos, música, avisos…)", ID_WZ_DESKTOP, Style::Toggle, None), pad, y, cw - 2 * pad, field);
        theme::set_on(t, true);
        y += row;

        section("IMAGEN", y);
        y += section_h;
        label("Pantalla", y);
        let screens: Vec<String> = monitors
            .iter()
            .enumerate()
            .map(|(i, (w, h))| if i == 0 { format!("Pantalla {} (principal) · {w}×{h}", i + 1) } else { format!("Pantalla {} · {w}×{h}", i + 1) })
            .collect();
        combo(ID_WZ_MONITOR, &screens, 0, y);
        y += row;
        label("Calidad", y);
        let presets: Vec<String> = PRESETS.iter().map(|p| p.label.to_owned()).collect();
        let recommended = crate::wizard::recommended_preset(monitors.first().copied().unwrap_or((1920, 1080)));
        combo(ID_WZ_PRESET, &presets, recommended, y);
        y += row;
        place(
            child(
                dlg,
                w!("STATIC"),
                "¿No sabes tu subida? Haz un test de velocidad y elige una calidad que pida menos de lo que te sale. Si un día la conexión no da abasto, Streamingo baja el bitrate solo mientras haga falta.",
                WINDOW_STYLE(0),
                0,
            ),
            pad,
            y,
            cw - 2 * pad,
            note_h,
        );

        let by = ch - pad - px(34);
        place(theme::button(dlg, "Saltar", ID_WZ_SKIP, Style::Neutral, None), pad, by, px(112), px(34));
        place(theme::button(dlg, "Empezar", ID_WZ_START, Style::Primary, None), cw - pad - px(140), by, px(140), px(34));
        theme::dark_window(dlg);
        let _ = EnumChildWindows(Some(dlg), Some(set_font_proc), LPARAM(theme::fonts().text.0 as isize));
        let _ = SetForegroundWindow(dlg);
        let _ = SetFocus(Some(item(dlg, ID_WZ_KEY)));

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
        if IsWindow(Some(dlg)).as_bool() {
            SetWindowLongPtrW(dlg, GWLP_USERDATA, 0);
            let _ = DestroyWindow(dlg);
        }
        Box::from_raw(state).outcome
    }
}

fn key_help(platform: usize) -> String {
    match PLATFORMS.get(platform) {
        Some(p) => format!("Dónde está: {}", p.key_help),
        None => "La dirección y la clave te las da quien lleva el servidor.".into(),
    }
}

fn selected(dlg: HWND, id: i32) -> usize {
    unsafe { SendMessageW(item(dlg, id), CB_GETCURSEL, None, None).0.max(0) as usize }
}

/// Cambió la plataforma: servidor fijo (solo lectura) o a escribir, y dónde sacar la clave.
fn platform_changed(dlg: HWND) {
    let i = selected(dlg, ID_WZ_PLATFORM);
    let url = item(dlg, ID_WZ_URL);
    unsafe {
        match PLATFORMS.get(i) {
            Some(p) => {
                let _ = SetWindowTextW(url, &wide(p.url));
                SendMessageW(url, EM_SETREADONLY, Some(WPARAM(1)), None);
            }
            None => {
                let _ = SetWindowTextW(url, &wide("rtmps://"));
                SendMessageW(url, EM_SETREADONLY, Some(WPARAM(0)), None);
                let _ = SetFocus(Some(url));
                SendMessageW(url, EM_SETSEL, Some(WPARAM(8)), Some(LPARAM(8)));
            }
        }
        let _ = SetWindowTextW(item(dlg, ID_WZ_KEYHELP), &wide(&key_help(i)));
    }
}

/// «Empezar»: comprueba lo elegido, guarda la configuración y la clave.
fn finish(dlg: HWND, st: &WizState) -> anyhow::Result<()> {
    let platform = selected(dlg, ID_WZ_PLATFORM);
    let target = if platform < PLATFORMS.len() { Target::Known(platform) } else { Target::Custom { name: CUSTOM_NAME.into(), url: get_text(item(dlg, ID_WZ_URL)) } };
    let mic = selected(dlg, ID_WZ_MIC);
    let monitor = selected(dlg, ID_WZ_MONITOR).min(st.monitors.len().saturating_sub(1));
    let choices = Choices {
        target,
        mic: if mic >= 1 { st.mics.get(mic - 1).cloned() } else { None },
        no_mic: mic == st.mics.len() + 1,
        desktop_audio: theme::is_on(item(dlg, ID_WZ_DESKTOP)),
        monitor,
        monitor_size: st.monitors.get(monitor).copied().unwrap_or((1920, 1080)),
        preset: selected(dlg, ID_WZ_PRESET),
    };
    let cfg = choices.build()?;
    let key = get_text(item(dlg, ID_WZ_KEY));
    if !key.trim().is_empty() {
        let mut secrets = Secrets::load().unwrap_or_default();
        let d = cfg.destinations.first().context("falta el destino")?;
        secrets.set_stream_key(&d.name, &d.url, &key)?;
        secrets.save()?;
    }
    cfg.save()?;
    log::info!(
        "primeros pasos: {} a {}x{} {} fps y {} kbps, {} entradas de audio, pantalla {}",
        choices.destination_name(),
        cfg.video.width,
        cfg.video.height,
        cfg.video.fps,
        cfg.video.kbps,
        cfg.audio.inputs.len(),
        monitor + 1
    );
    Ok(())
}

pub(super) unsafe extern "system" fn wizard_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WizState;
        match msg {
            WM_COMMAND if !p.is_null() => {
                let id = loword(wparam.0) as i32;
                let code = (wparam.0 >> 16) as u32;
                match id {
                    ID_WZ_PLATFORM if code == CBN_SELCHANGE => platform_changed(hwnd),
                    ID_WZ_START => match finish(hwnd, &*p) {
                        Ok(()) => {
                            (*p).outcome = Outcome::Done;
                            (*p).done = true;
                        }
                        Err(e) => message_box(hwnd, &format!("{e:#}")),
                    },
                    ID_WZ_OBS => {
                        (*p).outcome = Outcome::ImportObs;
                        (*p).done = true;
                    }
                    ID_WZ_SKIP => (*p).done = true,
                    _ => {}
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                if !p.is_null() {
                    (*p).done = true;
                }
                LRESULT(0)
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX | WM_DRAWITEM => dialog_colors(msg, wparam, lparam),
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}
