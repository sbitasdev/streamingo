//! Interfaz nativa Win32: vista previa (swapchain D3D11), escenas, fuentes, mezclador,
//! emitir, grabar y claves. Sin WebView ni frameworks: arranca al instante y apenas pesa.

use crate::compositor::{Compositor, Crop, DrawItem, Rect, texture_from_pixels};
use crate::config::{AudioKind, Config, SourceConfig, SourceKind};
use crate::editor;
use crate::engine::{Engine, Event};
use crate::output::DestState;
use crate::panels::{self, Area, Arrangement, Panel, Split};
use crate::secrets::Secrets;
use crate::theme::{self, Style};
use anyhow::Result;
use crossbeam_channel::Receiver;
use std::cell::{Cell, RefCell};
use std::sync::atomic::Ordering;
use std::time::Instant;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D11::{ID3D11RenderTargetView, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetKeyState, HOT_KEY_MODIFIERS, RegisterHotKey, ReleaseCapture, SetCapture, SetFocus, UnregisterHotKey, VIRTUAL_KEY, VK_CONTROL, VK_DOWN, VK_LEFT, VK_MENU,
    VK_RIGHT, VK_SHIFT, VK_UP,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, HSTRING, Interface, PCWSTR, w};

mod actualizacion;
mod alertas;
mod asistente;
mod atajos;
mod barra;
mod chat;
mod dialogos;
mod emision;
mod escenas;
mod estadisticas;
mod fuentes;
mod mezclador;
mod paneles;
mod transiciones;
mod vista_previa;
use actualizacion::UPDATE_EVERY;
use chat::chat_input_proc;
use dialogos::*;
use emision::{keys_proc, settings_proc};
use mezclador::{db_text, db_to_fader};
use paneles::{PanelDrag, UiLayout};
use vista_previa::{Preview, preview_proc, projector_proc};

const ID_SCENES: i32 = 100;
const ID_SOURCES: i32 = 101;
/// Lo que ocupan, a la derecha, los tres puntos de cada fuente (abren su menú).
const SOURCE_DOTS_W: i32 = 34;
const ID_STREAM: i32 = 102;
const ID_RECORD: i32 = 103;
const ID_KEYS: i32 = 104;
const ID_RELOAD: i32 = 106;
const ID_STATUS: i32 = 110;
const ID_CHAT: i32 = 111;
const ID_UPDATE: i32 = 112;
/// Caja para escribir en el chat, y la orden (Intro) de enviarlo.
const ID_CHAT_INPUT: i32 = 113;
const ID_CHAT_SEND: i32 = 114;
const ID_TRANS_KIND: i32 = 120;
const ID_TRANS_TIME: i32 = 121;
const ID_TRANS_STUDIO: i32 = 122;
const ID_TRANS_GO: i32 = 123;
const ID_AUDIO_LABEL: i32 = 200;
const ID_AUDIO_METER: i32 = 300;
const ID_AUDIO_MUTE: i32 = 400;
const ID_AUDIO_FADER: i32 = 900;
const ID_AUDIO_DB: i32 = 1000;
const AUDIO_PARTS: [i32; 5] = [ID_AUDIO_LABEL, ID_AUDIO_METER, ID_AUDIO_FADER, ID_AUDIO_DB, ID_AUDIO_MUTE];

const TIMER_FRAME: usize = 1;

fn contains(r: &RECT, x: i32, y: i32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

fn wide(s: &str) -> HSTRING {
    HSTRING::from(s)
}

fn hiword(v: usize) -> u16 {
    ((v >> 16) & 0xFFFF) as u16
}

fn loword(v: usize) -> u16 {
    (v & 0xFFFF) as u16
}

// ------------------------------------------------------------------ ventana principal

struct App {
    engine: Engine,
    /// Mando externo (obs-websocket).
    remote: crate::obsws::Remote,
    /// Cuándo se avisó de que un mando no pudo entrar.
    remote_warned: Option<Instant>,
    events: Receiver<Event>,
    hwnd: HWND,
    preview: Option<Preview>,
    /// Proyectores abiertos: el directo a pantalla completa en otro monitor o en una ventana.
    projectors: Vec<Preview>,
    font: HFONT,
    scale: f32,
    updating: bool,
    /// Escena cuyas fuentes enseña la lista (para no moverla al refrescar la misma).
    listed_scene: String,
    audio_rows: usize,
    last_status: Instant,
    keys_hwnd: Option<HWND>,
    /// Los destinos que enseña la ventana de claves (nombre y dirección), para no guardar lo
    /// escrito en otros si la lista cambia con ella abierta.
    keys_shown: Vec<(String, String)>,
    settings_hwnd: Option<HWND>,
    /// Ventana de las alertas, el borrador que se edita en ella y el tipo elegido.
    alerts_hwnd: Option<HWND>,
    alerts_draft: crate::alerts::AlertsConfig,
    alerts_kind: usize,
    /// Vista previa de la ventana de alertas: su página, dónde va, si está silenciada y cuándo
    /// enseñar la primera alerta.
    alerts_preview: Option<crate::web::EmbeddedView>,
    alerts_preview_rect: (i32, i32, i32, i32),
    alerts_preview_muted: bool,
    alerts_preview_pending: Option<Instant>,
    chat: Option<crate::chat::Chat>,
    /// Tras recortar con Alt, soltar Alt no debe abrir el menú de la ventana.
    swallow_alt: bool,
    /// Deshacer y rehacer del editor de escenas.
    history: RefCell<editor::History>,
    /// CSS editado en el Bloc de notas: (fuente, CSS) cuando se cierra.
    css_done: CssChannel,
    /// Página de chat en pantalla que reciben las fuentes web.
    overlay: Option<crate::overlay::Overlay>,
    /// Estado de la autoactualización (lo cambian hilos en segundo plano).
    update: std::sync::Arc<parking_lot::Mutex<UpdateState>>,
    last_update_check: Instant,
    /// Ejecutable nuevo que abrir al cerrar esta ventana.
    relaunch: Option<std::path::PathBuf>,
    /// Atajos registrados ahora mismo en Windows (para volver a registrarlos si cambian).
    registered_hotkeys: Vec<crate::hotkeys::Hotkey>,
    hotkey_errors: Vec<String>,
    /// Terminar el directo con un atajo pide pulsarlo dos veces en 3 s.
    stop_armed: Option<Instant>,
    /// Tamaño de los paneles y el hueco que se está arrastrando.
    ui: UiLayout,
    split_drag: Option<Split>,
    /// Panel que se está arrastrando por su título.
    panel_drag: Option<PanelDrag>,
    /// Botón de cabecera con el ratón encima (se pinta más claro).
    hot_button: Cell<Option<(Panel, panels::HeaderButton)>>,
    /// Ancho de la lista de chat con el que se calcularon los altos de sus líneas.
    chat_w: Cell<i32>,
    /// Línea de chat que se está añadiendo (para WM_MEASUREITEM).
    chat_pending: RefCell<String>,
    /// Entradas del mezclador que no caben en su panel.
    mixer_hidden: Cell<usize>,
    /// Tamaño del lienzo que se editaba en la última colocación (al pasar a una escena
    /// vertical la vista previa cambia de forma).
    edit_canvas: Cell<(u32, u32)>,
    cpu: RefCell<crate::report::CpuMeter>,
    /// Última medida del procesador (la toma la barra de estado; la usa también Estadísticas).
    last_cpu: Cell<Option<f32>>,
    /// Ventana de estadísticas, si está abierta.
    stats: Option<estadisticas::StatsWindow>,
    /// Si hay algún proyector de multiview abierto.
    multiview_on: bool,
    /// Entradas de audio que no capturan ahora mismo (para repintar sus nombres al cambiar).
    audio_failing: RefCell<Vec<String>>,
    /// Resultado del último informe de sesión, para la barra de estado (un rato tras parar).
    report_note: Option<(Instant, String)>,
    /// Prueba de conexión en marcha y cuándo se tomó su última muestra.
    conn_test: Option<crate::conntest::ConnTest>,
    conn_tick: Instant,
    /// Grabar o parar en marcha en otro hilo: encender el codificador o cerrar el MP4
    /// tarda, y la ventana no debe quedarse congelada mientras tanto.
    record_job: Option<RecordJob>,
    /// Iniciar sesión y escribir en el chat (en su hilo).
    chat_out: crate::chat_send::ChatSender,
    /// Barra de menús: qué está resaltado o abierto.
    bar: Cell<barra::BarState>,
    /// «Buscar actualizaciones» pedido a mano: decir el resultado cuando llegue.
    update_manual: bool,
}

struct RecordJob {
    starting: bool,
    /// Pulsado con un atajo: el resultado va a la barra de estado, no a un cuadro de diálogo.
    from_hotkey: bool,
    /// Ruta del archivo (al parar), o None.
    thread: std::thread::JoinHandle<Result<Option<String>>>,
}

/// (fuente, CSS) del Bloc de notas al hilo de la interfaz.
type CssChannel = (crossbeam_channel::Sender<(String, String)>, Receiver<(String, String)>);

#[derive(Clone, Debug, Default, PartialEq)]
enum UpdateState {
    #[default]
    Idle,
    Checking,
    Available(String),
    Working(String),
    Ready(String, std::path::PathBuf),
    Failed(String),
}

fn app<'a>(hwnd: HWND) -> Option<&'a mut App> {
    let p = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut App;
    if p.is_null() { None } else { Some(unsafe { &mut *p }) }
}

fn child(parent: HWND, class: PCWSTR, text: &str, style: WINDOW_STYLE, id: i32) -> HWND {
    // Los rótulos se traducen; lo que se escribe (EDIT, listas) es del usuario.
    let label = unsafe { class.to_string() }.is_ok_and(|c| c.eq_ignore_ascii_case("STATIC") || c.eq_ignore_ascii_case("BUTTON"));
    let text = if label { crate::i18n::t(text) } else { std::borrow::Cow::Borrowed(text) };
    unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            &wide(&text),
            // Sin WS_CLIPSIBLINGS, dos controles que se solapan un instante al recolocar los
            // paneles se pintan uno encima de otro.
            WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS | style,
            0,
            0,
            10,
            10,
            Some(parent),
            Some(HMENU(id as isize as *mut _)),
            GetModuleHandleW(None).ok().map(|h| HINSTANCE(h.0)),
            None,
        )
        .unwrap_or_default()
    }
}

fn item(parent: HWND, id: i32) -> HWND {
    unsafe { GetDlgItem(Some(parent), id).unwrap_or_default() }
}

fn set_text(hwnd: HWND, text: &str) {
    if get_text(hwnd) == text {
        return;
    }
    unsafe {
        let _ = SetWindowTextW(hwnd, &wide(text));
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

impl App {
    fn px(&self, v: i32) -> i32 {
        (v as f32 * self.scale) as i32
    }

    fn create_controls(&mut self) {
        let h = self.hwnd;
        // LBS_OWNERDRAWFIXED | LBS_HASSTRINGS: filas propias con la escena actual resaltada.
        let scenes = child(h, w!("LISTBOX"), "", WS_VSCROLL | WINDOW_STYLE((LBS_NOTIFY | LBS_NOINTEGRALHEIGHT | LBS_OWNERDRAWFIXED | LBS_HASSTRINGS) as u32), ID_SCENES);
        theme::dark_control(scenes);
        let lv = child(h, WC_LISTVIEWW, "", WINDOW_STYLE(LVS_REPORT | LVS_NOCOLUMNHEADER | LVS_SHOWSELALWAYS), ID_SOURCES);
        theme::dark_control(lv);
        unsafe {
            SendMessageW(lv, LVM_SETEXTENDEDLISTVIEWSTYLE, Some(WPARAM(0)), Some(LPARAM((LVS_EX_CHECKBOXES | LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER) as isize)));
            let mut col = LVCOLUMNW { mask: LVCF_WIDTH, cx: self.px(280), ..Default::default() };
            SendMessageW(lv, LVM_INSERTCOLUMNW, Some(WPARAM(0)), Some(LPARAM(&mut col as *mut _ as isize)));
            for msg in [LVM_SETBKCOLOR, LVM_SETTEXTBKCOLOR] {
                SendMessageW(lv, msg, None, Some(LPARAM(theme::PANEL.0 as isize)));
            }
            SendMessageW(lv, LVM_SETTEXTCOLOR, None, Some(LPARAM(theme::TEXT.0 as isize)));
            // Una lista de imágenes de 1 px de ancho solo para que las filas sean más altas.
            let il = ImageList_Create(1, self.px(30), ILC_COLOR32, 1, 0);
            SendMessageW(lv, LVM_SETIMAGELIST, Some(WPARAM(LVSIL_SMALL as usize)), Some(LPARAM(il.0 as isize)));
            // Las casillas de visibilidad, con los colores de la app (las de Windows son azules).
            let checks = theme::checkbox_images(self.px(16));
            SendMessageW(lv, LVM_SETIMAGELIST, Some(WPARAM(LVSIL_STATE as usize)), Some(LPARAM(checks.0)));
        }
        theme::button(h, "Iniciar emisión", ID_STREAM, Style::Primary, Some(theme::ICON_STREAM));
        theme::button(h, "Grabar", ID_RECORD, Style::Record, Some(theme::ICON_RECORD));
        theme::button(h, "Claves y destinos", ID_KEYS, Style::Neutral, Some(theme::ICON_KEY));
        theme::button(h, "Recargar", ID_RELOAD, Style::Neutral, Some(theme::ICON_RELOAD));
        self.create_transition_controls();
        // SS_OWNERDRAW (0x0D): la barra de estado la pintamos nosotros.
        child(h, w!("STATIC"), "", WINDOW_STYLE(0x0D), ID_STATUS);
        let up = theme::button(h, "Actualizar", ID_UPDATE, Style::Primary, Some(theme::ICON_DOWNLOAD));
        unsafe {
            let _ = ShowWindow(up, SW_HIDE);
        }
        // LBS_OWNERDRAWVARIABLE: cada mensaje ocupa las líneas que necesite.
        let chat = child(h, w!("LISTBOX"), "", WS_VSCROLL | WINDOW_STYLE((LBS_NOINTEGRALHEIGHT | LBS_NOSEL | LBS_OWNERDRAWVARIABLE | LBS_HASSTRINGS) as u32), ID_CHAT);
        theme::dark_control(chat);
        let input = child(h, w!("EDIT"), "", WS_BORDER | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32), ID_CHAT_INPUT);
        theme::dark_edit(input);
        unsafe {
            SendMessageW(input, EM_SETLIMITTEXT, Some(WPARAM(500)), None);
            let cue: Vec<u16> = crate::i18n::t("Escribe en el chat y pulsa Intro…").encode_utf16().chain([0]).collect();
            SendMessageW(input, EM_SETCUEBANNER, Some(WPARAM(1)), Some(LPARAM(cue.as_ptr() as isize)));
            let _ = windows::Win32::UI::Shell::SetWindowSubclass(input, Some(chat_input_proc), 1, 0);
        }
        self.rebuild_audio();
        self.apply_font();
    }

    fn apply_font(&self) {
        unsafe extern "system" fn set(h: HWND, font: LPARAM) -> BOOL {
            unsafe { SendMessageW(h, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1))) };
            true.into()
        }
        unsafe {
            let _ = EnumChildWindows(Some(self.hwnd), Some(set), LPARAM(self.font.0 as isize));
        }
    }

    fn client(&self) -> (i32, i32) {
        let mut r = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut r);
        }
        (r.right, r.bottom)
    }

    fn measure_item(&self, mis: &mut MEASUREITEMSTRUCT) {
        match mis.CtlID as i32 {
            ID_SCENES => mis.itemHeight = self.px(34) as u32,
            ID_CHAT => {
                let list = item(self.hwnd, ID_CHAT);
                let mut r = RECT::default();
                unsafe {
                    let _ = GetClientRect(list, &mut r);
                    let hdc = GetDC(Some(list));
                    mis.itemHeight = theme::chat_height(hdc, &self.chat_pending.borrow(), r.right - r.left);
                    ReleaseDC(Some(list), hdc);
                }
            }
            _ => {}
        }
    }

    fn draw_item(&self, dis: &DRAWITEMSTRUCT) {
        match dis.CtlType {
            ODT_BUTTON => theme::draw_button(dis, if dis.CtlID as i32 == ID_UPDATE { theme::STATUS_BG } else { theme::PANEL }),
            ODT_STATIC if (ID_AUDIO_LABEL..ID_AUDIO_LABEL + 100).contains(&(dis.CtlID as i32)) => {
                let i = dis.CtlID as usize - ID_AUDIO_LABEL as usize;
                let desktop_ok = self.engine.desktop_monitor_ok();
                let input = self.engine.config().audio.inputs.get(i).cloned();
                let monitor = input.as_ref().is_some_and(|a| a.monitor && (a.kind != crate::config::AudioKind::Desktop || desktop_ok));
                let live_only = input.as_ref().is_some_and(|a| a.live_only);
                let failing = input.is_some_and(|a| self.audio_failing.borrow().contains(&a.name));
                theme::draw_audio_label(dis, monitor, failing, live_only, self.ui.mixer_vertical);
            }
            ODT_STATIC => theme::draw_status(dis),
            ODT_LISTBOX if dis.itemID != u32::MAX => {
                if dis.CtlID as i32 == ID_SCENES {
                    let cfg = self.engine.config();
                    let rows = editor::scene_rows(&cfg);
                    let Some(row) = rows.get(dis.itemID as usize) else { return };
                    use editor::SceneRowKind as K;
                    // El atajo va en la cabecera (o en la escena suelta); las verticales llevan
                    // «9:16», y un punto la que sale ahora en vertical.
                    let hotkey = match row.kind {
                        K::Horizontal => None,
                        _ => self.hotkey_for(&crate::hotkeys::HotkeyAction::Scene { scene: row.scene.clone() }),
                    };
                    let live_vertical = cfg.vertical_program() == Some(row.scene.as_str());
                    let tag = match row.kind {
                        K::Single if cfg.is_vertical(&row.scene) => Some(if live_vertical { "● 9:16" } else { "9:16" }),
                        K::Vertical if live_vertical => Some("●"),
                        _ => None,
                    };
                    let right = match (tag, hotkey.as_deref()) {
                        (Some(t), Some(k)) => Some(format!("{t} · {k}")),
                        (Some(t), None) => Some(t.to_owned()),
                        (None, k) => k.map(str::to_owned),
                    };
                    let depth = match row.kind {
                        K::Horizontal => theme::SceneDepth::Child { last: false },
                        K::Vertical => theme::SceneDepth::Child { last: true },
                        K::Group => theme::SceneDepth::Group,
                        K::Single => theme::SceneDepth::Top,
                    };
                    theme::draw_scene(dis, row.label(), right.as_deref(), depth);
                } else {
                    let text = list_text(dis.hwndItem, dis.itemID as usize);
                    theme::draw_chat(dis, &text);
                }
            }
            _ => {}
        }
    }

    /// Cambia el botón resaltado y repinta solo si cambia. Al entrar en uno se pide aviso
    /// de cuándo sale el ratón de la ventana, para no dejarlo resaltado.
    fn set_hot_button(&self, hot: Option<(Panel, panels::HeaderButton)>) {
        if self.hot_button.get() == hot {
            return;
        }
        self.hot_button.set(hot);
        unsafe {
            if hot.is_some() {
                use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
                let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: self.hwnd, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut t);
            }
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn paint(&self) {
        let mut ps = PAINTSTRUCT::default();
        let hdc = unsafe { BeginPaint(self.hwnd, &mut ps) };
        let geo = self.geometry();
        let (w, h) = self.client();
        let cfg = self.engine.config();
        let chat_hint = match (&cfg.chat.twitch, &cfg.chat.kick) {
            (Some(_), Some(_)) => "Twitch + Kick",
            (Some(_), None) => "Twitch",
            (None, Some(_)) => "Kick",
            (None, None) => "pon tus canales en ⋯",
        };
        let dests: Vec<&str> = cfg.destinations.iter().filter(|d| d.enabled).map(|d| d.name.as_str()).collect();
        let dest_hint = if dests.is_empty() { "ningún destino activo".to_owned() } else { format!("a {}", dests.join(" · ")) };
        let hidden = self.mixer_hidden.get();
        let mixer_hint = if hidden > 0 { format!("{hidden} sin sitio: agranda el panel") } else { "clic en un nombre para ajustarlo".to_owned() };
        theme::buffered(hdc, RECT { left: 0, top: 0, right: w, bottom: h }, |dc, r| {
            theme::fill(dc, r, theme::BG);
            self.paint_bar(dc, w);
            theme::round(dc, self.preview_rect(&geo), 2, theme::PREVIEW_BG, Some(theme::BORDER));
            for (panel, r) in &geo.panels {
                let hint = match panel {
                    Panel::Scenes => "",
                    Panel::Sources => "arrastra · Alt recorta",
                    Panel::Chat => chat_hint,
                    Panel::Mixer => &mixer_hint,
                    Panel::Controls => &dest_hint,
                    Panel::Transitions => "",
                };
                let hot = self.hot_button.get();
                let buttons: Vec<(char, bool)> =
                    panel.buttons().iter().map(|b| (if *b == panels::HeaderButton::Add { theme::ICON_ADD } else { theme::ICON_MORE }, hot == Some((*panel, *b)))).collect();
                theme::card(dc, *r, panel.title(), hint, &buttons);
            }
            theme::fill(dc, RECT { top: geo.status.top - self.px(4), ..geo.status }, theme::STATUS_BG);
            theme::fill(dc, RECT { top: geo.status.top - self.px(4), bottom: geo.status.top - self.px(3), ..geo.status }, theme::BORDER);
            // Mientras se arrastra, el hueco se marca con el color de acento.
            if let Some(split) = self.split_drag
                && let Some((_, s)) = geo.splits.iter().find(|(k, _)| *k == split)
            {
                let t = self.px(2);
                let line = if split.vertical() {
                    RECT { left: (s.left + s.right) / 2 - t / 2, right: (s.left + s.right) / 2 + t / 2 + 1, ..*s }
                } else {
                    RECT { top: (s.top + s.bottom) / 2 - t / 2, bottom: (s.top + s.bottom) / 2 + t / 2 + 1, ..*s }
                };
                theme::round(dc, line, t, theme::ACCENT, None);
            }
            // Mientras se arrastra un panel: el panel, atenuado, y la raya de dónde caerá.
            if let Some(d) = self.panel_drag.as_ref().filter(|d| d.active) {
                if let Some(r) = geo.rect(d.panel) {
                    theme::round(dc, r, self.px(8), theme::BG, Some(theme::ACCENT));
                }
                if let Some((_, bar)) = d.target {
                    theme::round(dc, bar, self.px(2), theme::ACCENT, None);
                }
            }
        });
        unsafe {
            let _ = EndPaint(self.hwnd, &ps);
        }
    }

    fn refresh_lists(&mut self) {
        self.updating = true;
        let cfg = self.engine.config();
        let scenes = item(self.hwnd, ID_SCENES);
        let lv = item(self.hwnd, ID_SOURCES);
        unsafe {
            let top = SendMessageW(scenes, LB_GETTOPINDEX, None, None).0.max(0) as usize;
            SendMessageW(scenes, LB_RESETCONTENT, None, None);
            // En árbol: una escena con versión vertical sale con sus dos formatos debajo.
            let rows = editor::scene_rows(&cfg);
            for r in &rows {
                let t = wide(r.label());
                SendMessageW(scenes, LB_ADDSTRING, None, Some(LPARAM(t.as_ptr() as isize)));
            }
            SendMessageW(scenes, LB_SETTOPINDEX, Some(WPARAM(top)), None);
            if let Some(i) = editor::selected_row(&rows, &cfg.current_scene) {
                SendMessageW(scenes, LB_SETCURSEL, Some(WPARAM(i)), None);
            }
            // Las filas se reaprovechan: vaciar la lista la devolvería arriba del todo. Solo se
            // empieza desde arriba al cambiar de escena.
            let send = |msg: u32, w: usize, l: isize| SendMessageW(lv, msg, Some(WPARAM(w)), Some(LPARAM(l))).0;
            if self.listed_scene != cfg.current_scene {
                self.listed_scene = cfg.current_scene.clone();
                send(LVM_DELETEALLITEMS, 0, 0);
            }
            // Arriba en la lista = arriba en pantalla (el último que se dibuja).
            let items: Vec<_> = cfg.scene(&cfg.current_scene).map(|s| s.items.iter().rev().collect()).unwrap_or_default();
            let rows = send(LVM_GETITEMCOUNT, 0, 0).max(0) as usize;
            for row in (items.len()..rows).rev() {
                send(LVM_DELETEITEM, row, 0);
            }
            for (row, it) in items.iter().enumerate() {
                let t = wide(&it.source);
                let mut lvi = LVITEMW { mask: LVIF_TEXT, iItem: row as i32, pszText: windows::core::PWSTR(t.as_ptr() as *mut _), ..Default::default() };
                if row >= rows {
                    send(LVM_INSERTITEMW, 0, &mut lvi as *mut _ as isize);
                } else {
                    let mut buf = [0u16; 512];
                    let mut now = LVITEMW { pszText: windows::core::PWSTR(buf.as_mut_ptr()), cchTextMax: buf.len() as i32, ..Default::default() };
                    let n = send(LVM_GETITEMTEXTW, row, &mut now as *mut _ as isize).max(0) as usize;
                    if buf[..n] != t[..t.len() - 1] {
                        send(LVM_SETITEMTEXTW, row, &mut lvi as *mut _ as isize);
                    }
                }
                // La casilla, y sin seleccionar: lo hace `select_item` cuando toca.
                let state = LVITEMW {
                    stateMask: LIST_VIEW_ITEM_STATE_FLAGS(LVIS_STATEIMAGEMASK.0 | LVIS_SELECTED.0 | LVIS_FOCUSED.0),
                    state: LIST_VIEW_ITEM_STATE_FLAGS(((if it.visible { 2 } else { 1 }) << 12) as u32),
                    ..Default::default()
                };
                send(LVM_SETITEMSTATE, row, &state as *const _ as isize);
            }
        }
        self.fit_source_column();
        self.updating = false;
    }

    /// Las filas, a todo lo ancho de lo que deja la barra de desplazamiento.
    fn fit_source_column(&self) {
        let lv = item(self.hwnd, ID_SOURCES);
        unsafe {
            let mut r = RECT::default();
            let _ = GetClientRect(lv, &mut r);
            if SendMessageW(lv, LVM_GETCOLUMNWIDTH, Some(WPARAM(0)), None).0 as i32 != r.right {
                SendMessageW(lv, LVM_SETCOLUMNWIDTH, Some(WPARAM(0)), Some(LPARAM(r.right as isize)));
            }
        }
    }

    /// Pinta una fila de la lista de fuentes: casilla, nombre y tres puntos.
    fn draw_source_row(&self, cd: &NMLVCUSTOMDRAW) {
        let (lv, row) = (cd.nmcd.hdr.hwndFrom, cd.nmcd.dwItemSpec);
        let cfg = self.engine.config();
        let Some(it) = self.source_row_to_index(row).and_then(|i| cfg.scene(&cfg.current_scene)?.items.get(i)) else { return };
        let bounds = |part: u32| {
            let mut r = RECT { left: part as i32, ..Default::default() };
            unsafe { SendMessageW(lv, LVM_GETITEMRECT, Some(WPARAM(row)), Some(LPARAM(&mut r as *mut _ as isize))) };
            r
        };
        let (r, icon) = (bounds(LVIR_BOUNDS), bounds(LVIR_ICON));
        if r.bottom <= r.top {
            return;
        }
        let selected = unsafe { SendMessageW(lv, LVM_GETITEMSTATE, Some(WPARAM(row)), Some(LPARAM(LVIS_SELECTED.0 as isize))) }.0 != 0;
        let checks = HIMAGELIST(unsafe { SendMessageW(lv, LVM_GETIMAGELIST, Some(WPARAM(LVSIL_STATE as usize)), None) }.0);
        theme::draw_source(cd.nmcd.hdc, r, icon.left, self.px(SOURCE_DOTS_W), &it.source, (checks, it.visible), selected);
    }

    fn source_row_to_index(&self, row: usize) -> Option<usize> {
        let cfg = self.engine.config();
        let n = cfg.scene(&cfg.current_scene)?.items.len();
        (row < n).then(|| n - 1 - row)
    }

    fn on_command(&mut self, id: i32, code: u32) {
        let engine = self.engine.clone();
        let result: Result<()> = (|| {
            match id {
                ID_SCENES if code == LBN_SELCHANGE => {
                    let sel = unsafe { SendMessageW(item(self.hwnd, ID_SCENES), LB_GETCURSEL, None, None) }.0;
                    if let Some(r) = editor::scene_rows(&engine.config()).get(sel as usize) {
                        engine.set_scene(&r.scene)?;
                        if let Some(p) = &mut self.preview {
                            p.selected = None;
                        }
                        // La cabecera de una pareja no se queda marcada: pasa a «Horizontal».
                        if r.kind == editor::SceneRowKind::Group {
                            self.refresh_lists();
                        }
                    }
                }
                ID_TRANS_KIND | ID_TRANS_TIME | ID_TRANS_STUDIO | ID_TRANS_GO => self.on_transition_button(id)?,
                // Sin botón propio (se abre desde el chat o la fuente); también para las pruebas.
                alertas::ID_ALERTS_OPEN => self.open_alerts(),
                ID_STREAM => {
                    if engine.is_streaming() {
                        let ok = unsafe { MessageBoxW(Some(self.hwnd), &tw("¿Terminar la emisión en todos los destinos?"), w!("Streamingo"), MB_YESNO | MB_ICONQUESTION) };
                        if ok == IDYES {
                            engine.stop_stream();
                        }
                    } else {
                        engine.start_stream()?;
                    }
                }
                ID_RECORD => self.toggle_record(false)?,
                ID_CHAT_SEND => self.send_chat(),
                ID_KEYS => self.open_keys(),
                ID_UPDATE => self.start_update(),
                ID_RELOAD => {
                    let cfg = Config::load()?;
                    self.history.borrow_mut().record(editor::Layout::of(&engine.config()));
                    self.chat = crate::chat::start(&cfg.chat);
                    engine.update_config(|c| *c = cfg)?;
                    self.refresh_lists();
                    self.rebuild_audio();
                }
                _ if (ID_AUDIO_LABEL..ID_AUDIO_LABEL + 100).contains(&id) && code == 0 => {
                    // Clic normal en el nombre: el mismo menú, bajo el ratón.
                    let mut pt = POINT::default();
                    unsafe {
                        let _ = GetCursorPos(&mut pt);
                    }
                    self.audio_menu((id - ID_AUDIO_LABEL) as usize, (pt.x, pt.y), false);
                }
                _ if (ID_AUDIO_MUTE..ID_AUDIO_MUTE + 100).contains(&id) => {
                    let i = (id - ID_AUDIO_MUTE) as usize;
                    let checked = theme::is_on(item(self.hwnd, id));
                    if let Some(input) = engine.config().audio.inputs.get(i) {
                        engine.set_audio_muted(&input.name, checked)?;
                    }
                }
                _ => {}
            }
            Ok(())
        })();
        if let Err(e) = result {
            message_box(self.hwnd, &format!("{e:#}"));
        }
    }

    fn on_notify(&mut self, hdr: &NMHDR, lparam: LPARAM) -> LRESULT {
        if hdr.idFrom == ID_SOURCES as usize && hdr.code == NM_CUSTOMDRAW {
            let cd = unsafe { &*(lparam.0 as *const NMLVCUSTOMDRAW) };
            return LRESULT(match cd.nmcd.dwDrawStage {
                CDDS_PREPAINT => CDRF_NOTIFYITEMDRAW,
                CDDS_ITEMPREPAINT => {
                    self.draw_source_row(cd);
                    CDRF_SKIPDEFAULT
                }
                _ => CDRF_DODEFAULT,
            } as isize);
        }
        if !self.updating && hdr.idFrom == ID_SOURCES as usize {
            self.on_source_notify(hdr, lparam);
        }
        LRESULT(0)
    }

    fn on_source_notify(&mut self, hdr: &NMHDR, lparam: LPARAM) {
        if hdr.code == NM_CLICK {
            let nm = unsafe { &*(lparam.0 as *const NMITEMACTIVATE) };
            let mut r = RECT::default();
            unsafe {
                let _ = GetClientRect(hdr.hwndFrom, &mut r);
            }
            if nm.iItem >= 0 && nm.ptAction.x >= r.right - self.px(SOURCE_DOTS_W) {
                let mut pt = nm.ptAction;
                unsafe {
                    let _ = ClientToScreen(hdr.hwndFrom, &mut pt);
                }
                self.source_menu((pt.x, pt.y), false, false);
            }
            return;
        }
        if hdr.code == LVN_ITEMCHANGED {
            let nm = unsafe { &*(lparam.0 as *const NMLISTVIEW) };
            let row = nm.iItem as usize;
            let Some(index) = self.source_row_to_index(row) else { return };
            if nm.uChanged.0 & LVIF_STATE.0 != 0 && (nm.uNewState ^ nm.uOldState) & LVIS_STATEIMAGEMASK.0 != 0 {
                let visible = (nm.uNewState & LVIS_STATEIMAGEMASK.0) >> 12 == 2;
                let cfg = self.engine.config();
                if let Some(it) = cfg.scene(&cfg.current_scene).and_then(|s| s.items.get(index))
                    && it.visible != visible
                {
                    self.history.borrow_mut().record(editor::Layout::of(&cfg));
                    if let Err(e) = self.engine.set_item_visible(&cfg.current_scene, &it.source, visible) {
                        message_box(self.hwnd, &format!("{e:#}"));
                    }
                }
            }
            if nm.uNewState & LVIS_SELECTED.0 != 0
                && let Some(p) = &mut self.preview
            {
                p.selected = Some(index);
            }
        }
    }

    fn tick(&mut self) {
        let edit = self.engine.edit_canvas_size();
        if edit != self.edit_canvas.replace(edit) {
            self.layout();
        }
        if let Some(p) = &mut self.preview
            && let Err(e) = p.present(&self.engine)
        {
            log::warn!("vista previa: {e:#}");
        }
        self.watch_remote();
        // Los proyectores cerrados (Esc, clic derecho) ya no son ventanas.
        self.projectors.retain(|p| unsafe { IsWindow(Some(p.hwnd)) }.as_bool());
        // Las miniaturas del multiview solo se dibujan con uno abierto.
        let mv = self.projectors.iter().any(|p| p.multiview);
        if mv != self.multiview_on {
            self.multiview_on = mv;
            self.engine.set_multiview(mv);
        }
        for p in &mut self.projectors {
            if let Err(e) = p.present(&self.engine) {
                log::warn!("proyector: {e:#}");
            }
        }
        // Eventos de fuera (deck, obs-websocket): mantener las listas al día.
        let mut refresh = false;
        let mut buttons = false;
        while let Ok(ev) = self.events.try_recv() {
            match ev {
                Event::SceneChanged(_) | Event::PreviewSceneChanged(_) | Event::StudioMode(_) | Event::SourceVisibility { .. } => refresh = true,
                Event::InputMute { input, muted } => {
                    if let Some(i) = self.engine.config().audio.inputs.iter().position(|a| a.name == input) {
                        theme::set_on(item(self.hwnd, ID_AUDIO_MUTE + i as i32), muted);
                    }
                }
                // También desde obs-websocket: los botones cambian al momento, no en el
                // siguiente refresco de la barra de estado.
                Event::StreamStarted | Event::StreamStopped | Event::RecordStarted(_) | Event::RecordStopped(_) => buttons = true,
                Event::ReportSaved { path, problems } => {
                    let what = if problems == 0 { "sin problemas".to_owned() } else { format!("{problems} aviso(s)") };
                    let note = match path {
                        Some(p) => format!("Informe de la emisión: {what} (en {p})"),
                        None => format!("Informe de la emisión: {what} (en el registro)"),
                    };
                    self.report_note = Some((Instant::now(), note));
                }
                _ => {}
            }
        }
        if self.record_job.as_ref().is_some_and(|j| j.thread.is_finished()) {
            self.finish_record_job();
            buttons = true;
        }
        if buttons && self.record_job.is_none() {
            self.update_buttons();
        }
        if refresh && self.preview.as_ref().is_none_or(|p| p.drag.is_none()) {
            self.refresh_lists();
        }
        // Volumen cambiado desde fuera (deck, menú): los deslizadores lo reflejan.
        for (i, input) in self.engine.config().audio.inputs.iter().enumerate().take(self.audio_rows) {
            let fader = item(self.hwnd, ID_AUDIO_FADER + i as i32);
            if !theme::fader_dragging(fader) && db_to_fader(input.gain_db) != theme::fader_pos(fader) {
                theme::set_fader(fader, db_to_fader(input.gain_db), db_to_fader(0.0));
                set_text(item(self.hwnd, ID_AUDIO_DB + i as i32), &db_text(input.gain_db));
            }
        }
        for (i, (_, level)) in self.engine.audio_levels().iter().enumerate() {
            // Escala en dB: −60 dBFS = vacío, 0 dBFS = lleno.
            let db = if *level > 0.0 { 20.0 * level.log10() } else { -60.0 };
            let pos = ((db + 60.0) / 60.0 * 1000.0).clamp(0.0, 1000.0) as usize;
            theme::set_meter(item(self.hwnd, ID_AUDIO_METER + i as i32), pos);
        }
        self.sync_alerts();
        self.tick_alert_preview();
        self.pump_chat();
        while let Ok((name, css)) = self.css_done.1.try_recv() {
            let css = css.trim().to_owned();
            let result = self.edit(|c| {
                match c.sources.iter_mut().find(|s| s.name == name).map(|s| &mut s.kind) {
                    Some(SourceKind::Web { css: slot, .. }) => *slot = (!css.is_empty()).then_some(css),
                    _ => anyhow::bail!("la fuente «{name}» ya no existe"),
                }
                Ok(())
            });
            if let Err(e) = result {
                message_box(self.hwnd, &format!("{e:#}"));
            }
        }
        self.poll_update();
        self.poll_manual_update();
        self.sync_hotkeys();
        // Mientras se prepara la grabación el motor está ocupado arrancando el codificador:
        // la barra de estado espera para no bloquear la ventana.
        self.tick_conn_test();
        self.update_stats();
        if self.last_status.elapsed().as_millis() >= 500 && self.record_job.is_none() {
            self.last_status = Instant::now();
            self.update_status();
        }
    }
}

unsafe extern "system" fn set_font_proc(h: HWND, font: LPARAM) -> BOOL {
    unsafe { SendMessageW(h, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1))) };
    true.into()
}

unsafe extern "system" fn main_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_SIZE => {
                if let Some(a) = app(hwnd) {
                    a.layout();
                }
                LRESULT(0)
            }
            WM_GETMINMAXINFO => {
                let mm = &mut *(lparam.0 as *mut MINMAXINFO);
                let s = GetDpiForWindow(hwnd) as i32;
                mm.ptMinTrackSize = POINT { x: 980 * s / 96, y: 640 * s / 96 };
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                match app(hwnd) {
                    Some(a) => a.paint(),
                    None => return DefWindowProcW(hwnd, msg, wparam, lparam),
                }
                LRESULT(0)
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLORLISTBOX => {
                let hdc = HDC(wparam.0 as *mut _);
                SetTextColor(hdc, theme::TEXT);
                SetBkColor(hdc, theme::PANEL);
                LRESULT(theme::brush(theme::PANEL).0 as isize)
            }
            WM_CTLCOLOREDIT => {
                let hdc = HDC(wparam.0 as *mut _);
                SetTextColor(hdc, theme::TEXT);
                SetBkColor(hdc, theme::RAISED);
                LRESULT(theme::brush(theme::RAISED).0 as isize)
            }
            WM_DRAWITEM => {
                if let Some(a) = app(hwnd) {
                    a.draw_item(&*(lparam.0 as *const DRAWITEMSTRUCT));
                }
                LRESULT(1)
            }
            WM_MEASUREITEM => {
                if let Some(a) = app(hwnd) {
                    a.measure_item(&mut *(lparam.0 as *mut MEASUREITEMSTRUCT));
                }
                LRESULT(1)
            }
            WM_SETCURSOR if HWND(wparam.0 as *mut _) == hwnd && (lparam.0 & 0xFFFF) as u32 == HTCLIENT => {
                let mut pt = POINT::default();
                let _ = GetCursorPos(&mut pt);
                let _ = ScreenToClient(hwnd, &mut pt);
                let Some(a) = app(hwnd) else { return DefWindowProcW(hwnd, msg, wparam, lparam) };
                let cursor = match a.split_drag.or_else(|| a.split_at(pt.x, pt.y)) {
                    Some(s) => Some(if s.vertical() { IDC_SIZEWE } else { IDC_SIZENS }),
                    None if a.panel_drag.is_none() && a.header_button_at(pt.x, pt.y).is_some() => Some(IDC_HAND),
                    None if a.panel_drag.as_ref().is_some_and(|d| d.active) || a.header_at(pt.x, pt.y).is_some() => Some(IDC_SIZEALL),
                    None => None,
                };
                match cursor {
                    Some(c) => {
                        SetCursor(LoadCursorW(None, c).ok());
                        LRESULT(1)
                    }
                    None => DefWindowProcW(hwnd, msg, wparam, lparam),
                }
            }
            WM_LBUTTONDOWN => {
                let (x, y) = ((lparam.0 & 0xFFFF) as i16 as i32, ((lparam.0 >> 16) & 0xFFFF) as i16 as i32);
                if let Some(a) = app(hwnd) {
                    if let Some(i) = a.bar_at(x, y) {
                        a.open_bar_menu(i, false);
                    } else if let Some((panel, button, r)) = a.header_button_at(x, y) {
                        a.header_button(panel, button, r);
                    } else if let Some(s) = a.split_at(x, y) {
                        a.split_drag = Some(s);
                        SetCapture(hwnd);
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    } else if let Some(panel) = a.header_at(x, y) {
                        a.panel_drag = Some(PanelDrag { panel, from: (x, y), active: false, target: None });
                        SetCapture(hwnd);
                    }
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = ((lparam.0 & 0xFFFF) as i16 as i32, ((lparam.0 >> 16) & 0xFFFF) as i16 as i32);
                if let Some(a) = app(hwnd) {
                    if let Some(s) = a.split_drag {
                        a.drag_split(s, x, y);
                    } else if a.panel_drag.is_some() {
                        a.drag_panel(x, y);
                    }
                    a.set_hot_button(a.header_button_at(x, y).map(|(p, b, _)| (p, b)));
                    a.bar_hover(x, y);
                }
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                if let Some(a) = app(hwnd) {
                    a.set_hot_button(None);
                    a.bar_leave();
                }
                LRESULT(0)
            }
            WM_MENUSELECT => {
                barra::menu_select(wparam, lparam);
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_ACTIVATE => {
                if loword(wparam.0) as u32 == WA_INACTIVE
                    && let Some(a) = app(hwnd)
                {
                    a.bar_unfocus();
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_LBUTTONUP => {
                if let Some(a) = app(hwnd) {
                    if let Some(s) = a.split_drag.take() {
                        let _ = ReleaseCapture();
                        a.end_split_drag(s);
                    } else if let Some(d) = a.panel_drag.take() {
                        let _ = ReleaseCapture();
                        if let Some((drop, _)) = d.target.filter(|_| d.active) {
                            a.set_panels(|p| p.apply(d.panel, drop));
                        } else {
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    }
                }
                LRESULT(0)
            }
            WM_CAPTURECHANGED => {
                if let Some(a) = app(hwnd) {
                    if let Some(s) = a.split_drag.take() {
                        a.end_split_drag(s);
                    }
                    // Se ha perdido el ratón (Alt+Tab, un menú): se cancela sin mover nada.
                    if a.panel_drag.take().is_some() {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
                LRESULT(0)
            }
            WM_TIMER if wparam.0 == TIMER_FRAME => {
                if let Some(a) = app(hwnd) {
                    a.tick();
                }
                LRESULT(0)
            }
            WM_COMMAND => {
                if let Some(a) = app(hwnd) {
                    a.on_command(loword(wparam.0) as i32, hiword(wparam.0) as u32);
                }
                LRESULT(0)
            }
            WM_HSCROLL => {
                if let Some(a) = app(hwnd) {
                    a.on_fader(HWND(lparam.0 as *mut _), wparam.0);
                }
                LRESULT(0)
            }
            WM_SYSCOMMAND if (wparam.0 & 0xFFF0) == SC_KEYMENU as usize && lparam.0 == 0 && app(hwnd).is_some_and(|a| std::mem::take(&mut a.swallow_alt)) => LRESULT(0),
            WM_HOTKEY => {
                if let Some(a) = app(hwnd) {
                    // Un atajo con Alt no es «Alt solo»: al soltarlo no se va a la barra.
                    a.bar.set(barra::BarState { alt_alone: false, ..a.bar.get() });
                    a.on_hotkey(wparam.0);
                }
                LRESULT(0)
            }
            WM_CONTEXTMENU => {
                if let Some(a) = app(hwnd) {
                    let keyboard = lparam.0 as i32 == -1;
                    let at = if keyboard {
                        let mut r = RECT::default();
                        let _ = GetWindowRect(HWND(wparam.0 as *mut _), &mut r);
                        (r.left + 20, r.top + 20)
                    } else {
                        ((lparam.0 & 0xFFFF) as i16 as i32, ((lparam.0 >> 16) & 0xFFFF) as i16 as i32)
                    };
                    let from = HWND(wparam.0 as *mut _);
                    if from == item(hwnd, ID_SOURCES) {
                        a.source_menu(at, keyboard, false);
                    } else if from == item(hwnd, ID_SCENES) {
                        a.scene_menu(at, keyboard, false);
                    } else if from == item(hwnd, ID_STREAM) || from == item(hwnd, ID_RECORD) {
                        let action = if from == item(hwnd, ID_STREAM) { crate::hotkeys::HotkeyAction::ToggleStream } else { crate::hotkeys::HotkeyAction::ToggleRecord };
                        a.hotkey_menu(action, at);
                    } else if from == item(hwnd, ID_CHAT) {
                        a.chat_menu(at);
                    } else if a.preview.as_ref().is_some_and(|p| p.hwnd == from) {
                        a.preview_menu(at);
                    } else if let Some(i) = (0..a.audio_rows as i32).find(|i| from == item(hwnd, ID_AUDIO_LABEL + i)) {
                        a.audio_menu(i as usize, at, false);
                    } else if from == hwnd {
                        // Clic derecho en el título de un panel (o en el fondo): el menú de paneles.
                        let mut pt = POINT { x: at.0, y: at.1 };
                        let _ = ScreenToClient(hwnd, &mut pt);
                        let panel = if keyboard { None } else { a.header_at(pt.x, pt.y) };
                        a.panel_menu(panel, at);
                    }
                }
                LRESULT(0)
            }
            WM_NOTIFY => match app(hwnd) {
                Some(a) => a.on_notify(&*(lparam.0 as *const NMHDR), lparam),
                None => LRESULT(0),
            },
            WM_CLOSE => {
                if let Some(a) = app(hwnd) {
                    // Que termine de grabar o de parar antes de preguntar nada.
                    if let Some(job) = a.record_job.take() {
                        let _ = job.thread.join();
                    }
                    let question = match (a.engine.is_streaming(), a.engine.is_recording()) {
                        (true, true) => Some(&tw("Estás en directo y grabando. ¿Cerrar Streamingo y terminar las dos?")),
                        (true, false) => Some(&tw("Estás en directo. ¿Cerrar Streamingo y terminar la emisión?")),
                        (false, true) => Some(&tw("Estás grabando. ¿Cerrar Streamingo y terminar la grabación?")),
                        _ => None,
                    };
                    if let Some(q) = question
                        && MessageBoxW(Some(hwnd), q, w!("Streamingo"), MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) != IDYES
                    {
                        return LRESULT(0);
                    }
                    let mut wp = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
                    if GetWindowPlacement(hwnd, &mut wp).is_ok() {
                        let n = wp.rcNormalPosition;
                        a.ui.window = Some([n.left, n.top, n.right, n.bottom]);
                        a.ui.maximized = wp.showCmd == SW_SHOWMAXIMIZED.0 as u32;
                        a.ui.save();
                    }
                }
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

fn register(name: PCWSTR, proc_: WNDPROC, brush: HBRUSH) -> Result<()> {
    unsafe {
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: proc_,
            hInstance: GetModuleHandleW(None)?.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hbrBackground: brush,
            lpszClassName: name,
            // El icono incrustado en el ejecutable (recurso 1), en la barra de tareas y el título.
            hIcon: LoadIconW(GetModuleHandleW(None).ok().map(|m| HINSTANCE(m.0)), PCWSTR(1 as _)).unwrap_or_default(),
            hIconSm: LoadImageW(
                GetModuleHandleW(None).ok().map(|m| HINSTANCE(m.0)),
                PCWSTR(1 as _),
                IMAGE_ICON,
                GetSystemMetrics(SM_CXSMICON),
                GetSystemMetrics(SM_CYSMICON),
                IMAGE_FLAGS(0),
            )
            .map(|h| HICON(h.0))
            .unwrap_or_default(),
            ..Default::default()
        };
        if RegisterClassExW(&wc) == 0 {
            anyhow::bail!("RegisterClassExW falló");
        }
    }
    Ok(())
}

pub fn run() -> Result<()> {
    // El idioma, antes de enseñar nada (también el asistente del primer arranque).
    crate::i18n::init(Config::load().ok().and_then(|c| c.language).as_deref());
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let icc = INITCOMMONCONTROLSEX { dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32, dwICC: ICC_LISTVIEW_CLASSES | ICC_PROGRESS_CLASS | ICC_STANDARD_CLASSES };
        let _ = InitCommonControlsEx(&icc);
    }
    // Una sola instancia: si ya hay un Streamingo abierto, se trae al frente y este se cierra.
    // (Dos a la vez se pelearían por los puertos y podrían emitir dos veces.)
    let _instance = unsafe { windows::Win32::System::Threading::CreateMutexW(None, true, w!("Local\\Streamingo.Instancia")) };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        if let Ok(existing) = unsafe { FindWindowW(w!("StreamingoMain"), PCWSTR::null()) } {
            unsafe {
                let _ = ShowWindow(existing, SW_RESTORE);
                let _ = SetForegroundWindow(existing);
            }
        }
        return Ok(());
    }
    if let Err(e) = Config::backup_daily() {
        log::warn!("copia de la configuración: {e:#}");
    }
    let first_run = !crate::config::config_dir().join("config.json").exists();
    // «Primeros pasos» también se puede volver a abrir desde Ayuda.
    register(w!("StreamingoWizard"), Some(asistente::wizard_proc), theme::brush(theme::PANEL))?;
    // La primera vez, «Primeros pasos» antes de arrancar el motor: así el lienzo nace con la
    // resolución elegida.
    let (mut import_obs, mut wizard_done) = (false, false);
    if first_run {
        let scale = unsafe { GetDpiForSystem() } as f32 / 96.0;
        theme::init(scale);
        let obs = crate::obs_import::current();
        let outcome = asistente::run(scale, obs.as_ref().map(|(c, _)| c.as_str()));
        import_obs = outcome == asistente::Outcome::ImportObs;
        wizard_done = outcome == asistente::Outcome::Done;
    }
    let (config, recovered) = Config::load_or_recover()?;
    if let Err(e) = Secrets::migrate(&config) {
        log::warn!("claves guardadas: {e:#}");
    }
    crate::i18n::init(config.language.as_deref());
    let engine = Engine::start(config)?;
    let remote = crate::obsws::Remote::new(engine.clone());
    let (mut ws_error, mut ws_explain) = (None, None);
    if engine.config().obs_websocket {
        match crate::obsws::access(false).and_then(|a| remote.start(&a).map(|()| a)) {
            // La primera vez no hay nada que explicar: aún no hay mandos.
            Ok(a) => ws_explain = Some(a.from).filter(|from| crate::obsws::needs_explaining(*from) && !first_run),
            Err(e) => ws_error = Some(e),
        }
    }

    register(w!("StreamingoMain"), Some(main_proc), theme::brush(theme::BG))?;
    register(w!("StreamingoPreview"), Some(preview_proc), HBRUSH::default())?;
    register(w!("StreamingoProjector"), Some(projector_proc), HBRUSH::default())?;
    register(w!("StreamingoKeys"), Some(keys_proc), theme::brush(theme::PANEL))?;
    register(w!("StreamingoSettings"), Some(settings_proc), theme::brush(theme::PANEL))?;
    register(w!("StreamingoAlerts"), Some(alertas::alerts_proc), theme::brush(theme::PANEL))?;
    register(w!("StreamingoPrompt"), Some(prompt_proc), theme::brush(theme::PANEL))?;
    register(w!("StreamingoStats"), Some(estadisticas::stats_proc), theme::brush(theme::PANEL))?;
    theme::register_meter();
    theme::register_fader();
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("StreamingoMain"),
            &wide(concat!("Streamingo ", env!("CARGO_PKG_VERSION"))),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            1400,
            900,
            None,
            None,
            GetModuleHandleW(None).ok().map(|h| HINSTANCE(h.0)),
            None,
        )?
    };
    let scale = unsafe { GetDpiForWindow(hwnd) } as f32 / 96.0;
    unsafe {
        let _ = SetWindowPos(hwnd, None, 0, 0, (1400.0 * scale) as i32, (900.0 * scale) as i32, SWP_NOMOVE | SWP_NOZORDER);
    }
    theme::init(scale);
    theme::dark_window(hwnd);
    let font = theme::fonts().text;
    let events = engine.subscribe();
    let app_box = Box::new(App {
        engine: engine.clone(),
        remote,
        remote_warned: None,
        events,
        hwnd,
        preview: None,
        projectors: Vec::new(),
        font,
        scale,
        updating: false,
        listed_scene: String::new(),
        audio_rows: 0,
        last_status: Instant::now(),
        keys_hwnd: None,
        keys_shown: Vec::new(),
        settings_hwnd: None,
        alerts_hwnd: None,
        alerts_draft: crate::alerts::AlertsConfig::default(),
        alerts_kind: 0,
        alerts_preview: None,
        alerts_preview_rect: (0, 0, 0, 0),
        alerts_preview_muted: false,
        alerts_preview_pending: None,
        chat: crate::chat::start(&engine.config().chat),
        update: Default::default(),
        // Primera comprobación a los pocos segundos de abrir.
        last_update_check: Instant::now() - UPDATE_EVERY + std::time::Duration::from_secs(5),
        relaunch: None,
        registered_hotkeys: Vec::new(),
        hotkey_errors: Vec::new(),
        stop_armed: None,
        swallow_alt: false,
        history: RefCell::new(editor::History::default()),
        ui: UiLayout::load(),
        split_drag: None,
        panel_drag: None,
        hot_button: Cell::new(None),
        chat_w: Cell::new(0),
        chat_pending: RefCell::new(String::new()),
        mixer_hidden: Cell::new(0),
        edit_canvas: Cell::new((0, 0)),
        cpu: RefCell::new(crate::report::CpuMeter::default()),
        last_cpu: Cell::new(None),
        stats: None,
        multiview_on: false,
        audio_failing: RefCell::new(Vec::new()),
        report_note: None,
        conn_test: None,
        conn_tick: Instant::now(),
        record_job: None,
        chat_out: crate::chat_send::ChatSender::start(engine.config().chat.clone()),
        css_done: crossbeam_channel::unbounded(),
        bar: Cell::new(barra::BarState::default()),
        update_manual: false,
        overlay: match crate::overlay::Overlay::start(engine.config().chat.overlay_port) {
            Ok(o) => Some(o),
            Err(e) => {
                log::warn!("{e:#}");
                None
            }
        },
    });
    let app_ptr = Box::into_raw(app_box);
    unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, app_ptr as isize) };
    let a = unsafe { &mut *app_ptr };
    let preview_hwnd = child(hwnd, w!("StreamingoPreview"), "", WS_CLIPSIBLINGS, 50);
    a.preview = match Preview::new(&engine, preview_hwnd) {
        Ok(p) => Some(p),
        Err(e) => {
            message_box(hwnd, &format!("No se pudo crear la vista previa: {e:#}"));
            None
        }
    };
    a.create_controls();
    a.layout();
    a.refresh_lists();
    unsafe {
        // Donde se dejó la última vez, si esa pantalla sigue conectada.
        let mut show = SW_SHOW;
        if let Some([l, t, r, b]) = a.ui.window {
            let rect = RECT { left: l, top: t, right: r, bottom: b };
            if r - l > 200 && b - t > 200 && !MonitorFromRect(&rect, MONITOR_DEFAULTTONULL).is_invalid() {
                let _ = SetWindowPos(hwnd, None, l, t, r - l, b - t, SWP_NOZORDER | SWP_NOACTIVATE);
            }
            if a.ui.maximized {
                show = SW_SHOWMAXIMIZED;
            }
        }
        let _ = ShowWindow(hwnd, show);
        SetTimer(Some(hwnd), TIMER_FRAME, 16, None);
    }
    if let Some(msg) = recovered {
        message_box(hwnd, &msg);
    }
    if import_obs {
        a.import_obs(true);
    }
    if wizard_done
        && emision::twitch_with_key(&a.engine.config()).is_some()
        && unsafe {
            MessageBoxW(
                Some(hwnd),
                &tw(
                    "¿Probamos ahora tu conexión con Twitch? Son 15 segundos en modo prueba: no sales en directo ni lo ve nadie, y te dice si tu subida aguanta la calidad elegida.",
                ),
                &tw("Prueba de conexión"),
                MB_YESNO | MB_ICONQUESTION,
            )
        } == IDYES
    {
        a.begin_conn_test();
    }
    if let Some(e) = ws_error {
        message_box(
            hwnd,
            &format!("El control remoto (obs-websocket) no arrancó: {e:#}\n\nEl deck del móvil no podrá controlar Streamingo hasta que cierres OBS y reinicies Streamingo."),
        );
    }
    if let Some(from) = ws_explain {
        message_box(hwnd, emision::remote_explanation(from));
    }
    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if a.keys_hwnd.is_some_and(|k| IsDialogMessageW(k, &msg).as_bool())
                || a.settings_hwnd.is_some_and(|k| IsDialogMessageW(k, &msg).as_bool())
                || a.alerts_hwnd.is_some_and(|k| IsDialogMessageW(k, &msg).as_bool())
            {
                continue;
            }
            // Alt, F10 y Alt+letra abren la barra de menús.
            if GetAncestor(msg.hwnd, GA_ROOT) == hwnd && a.bar_key(&msg) {
                continue;
            }
            // Ctrl+Z deshace y Ctrl+Y (o Ctrl+Mayús+Z) rehace, en toda la ventana principal.
            if msg.message == WM_KEYDOWN && GetKeyState(VK_CONTROL.0 as i32) < 0 && GetAncestor(msg.hwnd, GA_ROOT) == hwnd {
                let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
                match msg.wParam.0 as u8 {
                    b'Z' => {
                        a.undo_redo(shift);
                        continue;
                    }
                    b'Y' => {
                        a.undo_redo(true);
                        continue;
                    }
                    _ => {}
                }
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
    }
    let relaunch = unsafe { Box::from_raw(app_ptr) }.relaunch.take();
    engine.shutdown();
    if let Some(exe) = relaunch {
        crate::update::relaunch(&exe)?;
    }
    Ok(())
}

// ------------------------------------------------------------------ editor de escenas

const MENU_STUDIO: u32 = 2220;
const MENU_STUDIO_GO: u32 = 2221;
const MAX_MENU_ITEMS: usize = 40;

impl App {
    /// Aplica un cambio del editor sobre una copia: si falla, la configuración no se toca.
    fn edit<T>(&self, f: impl FnOnce(&mut Config) -> Result<T>) -> Result<T> {
        let before = editor::Layout::of(&self.engine.config());
        let out = self.edit_inner(f);
        if out.is_ok() && editor::Layout::of(&self.engine.config()) != before {
            self.history.borrow_mut().record(before);
        }
        out
    }

    /// Ctrl+Z / Ctrl+Y: vuelve las escenas y fuentes a como estaban (o rehace el cambio).
    fn undo_redo(&mut self, redo: bool) {
        let current = editor::Layout::of(&self.engine.config());
        let target = {
            let mut h = self.history.borrow_mut();
            if redo { h.redo(current) } else { h.undo(current) }
        };
        let Some(layout) = target else { return };
        if let Some(p) = &mut self.preview {
            p.selected = None;
            p.drag = None;
        }
        if let Err(e) = self.engine.update_config(|c| layout.apply(c)) {
            message_box(self.hwnd, &format!("{e:#}"));
        }
        self.refresh_lists();
    }

    fn edit_inner<T>(&self, f: impl FnOnce(&mut Config) -> Result<T>) -> Result<T> {
        let mut out = None;
        self.engine.update_config(|c| {
            let mut copy = c.clone();
            match f(&mut copy) {
                Ok(v) => {
                    *c = copy;
                    out = Some(Ok(v));
                }
                Err(e) => out = Some(Err(e)),
            }
        })?;
        out.unwrap()
    }

    fn ask(&self, title: &str, label: &str, initial: &str) -> Option<String> {
        prompt(self.hwnd, self.font, self.scale, title, label, initial).map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
    }

    fn select_item(&mut self, index: Option<usize>) {
        if let Some(p) = &mut self.preview {
            p.selected = index;
        }
        self.refresh_lists();
        let Some(index) = index else { return };
        let cfg = self.engine.config();
        let n = cfg.scene(&cfg.current_scene).map_or(0, |s| s.items.len());
        if index < n {
            let row = n - 1 - index;
            let st = LVITEMW {
                stateMask: LIST_VIEW_ITEM_STATE_FLAGS(LVIS_SELECTED.0 | LVIS_FOCUSED.0),
                state: LIST_VIEW_ITEM_STATE_FLAGS(LVIS_SELECTED.0 | LVIS_FOCUSED.0),
                ..Default::default()
            };
            self.updating = true;
            unsafe {
                let lv = item(self.hwnd, ID_SOURCES);
                SendMessageW(lv, LVM_SETITEMSTATE, Some(WPARAM(row)), Some(LPARAM(&st as *const _ as isize)));
                // A la vista, pero sin mover la lista si ya se ve aunque sea un trozo.
                SendMessageW(lv, LVM_ENSUREVISIBLE, Some(WPARAM(row)), Some(LPARAM(1)));
            }
            self.updating = false;
        }
    }
}
