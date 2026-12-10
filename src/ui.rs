//! Interfaz nativa Win32: vista previa (swapchain D3D11), escenas, fuentes, mezclador,
//! emitir, grabar y claves. Sin WebView ni frameworks: arranca al instante y apenas pesa.

use crate::compositor::{Compositor, Crop, DrawItem, Rect, texture_from_pixels};
use crate::config::Config;
use crate::engine::{Engine, Event};
use crate::output::DestState;
use crate::secrets::Secrets;
use anyhow::Result;
use crossbeam_channel::Receiver;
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
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, ReleaseCapture, SetCapture, VK_SHIFT};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, HSTRING, Interface, PCWSTR, w};

const ID_SCENES: i32 = 100;
const ID_SOURCES: i32 = 101;
const ID_STREAM: i32 = 102;
const ID_RECORD: i32 = 103;
const ID_KEYS: i32 = 104;
const ID_CONFIG: i32 = 105;
const ID_RELOAD: i32 = 106;
const ID_STATUS: i32 = 110;
const ID_CHAT: i32 = 111;
const CHAT_LINES: usize = 300;
const ID_AUDIO_LABEL: i32 = 200;
const ID_AUDIO_METER: i32 = 300;
const ID_AUDIO_MUTE: i32 = 400;
const ID_KEY_EDIT: i32 = 500;
const ID_KEY_URL: i32 = 600;
const ID_KEY_ON: i32 = 700;
const ID_KEY_SAVE: i32 = 800;

const TIMER_FRAME: usize = 1;
const SIDE: i32 = 330;
const BOTTOM: i32 = 190;

fn wide(s: &str) -> HSTRING {
    HSTRING::from(s)
}

fn hiword(v: usize) -> u16 {
    ((v >> 16) & 0xFFFF) as u16
}

fn loword(v: usize) -> u16 {
    (v & 0xFFFF) as u16
}

fn message_box(parent: HWND, text: &str) {
    unsafe { MessageBoxW(Some(parent), &wide(text), w!("NoOBS"), MB_OK | MB_ICONWARNING) };
}

// ------------------------------------------------------------------ vista previa

#[derive(Clone, Copy)]
enum DragMode {
    Move,
    Resize,
}

struct Drag {
    item: usize,
    mode: DragMode,
    start_mouse: (f32, f32),
    start_rect: Rect,
}

struct Preview {
    hwnd: HWND,
    swapchain: IDXGISwapChain1,
    rtv: Option<ID3D11RenderTargetView>,
    size: (u32, u32),
    comp: Compositor,
    outline: ID3D11Texture2D,
    selected: Option<usize>,
    drag: Option<Drag>,
}

impl Preview {
    fn new(engine: &Engine, hwnd: HWND) -> Result<Self> {
        let gpu = engine.gpu();
        let factory: IDXGIFactory2 = unsafe { gpu.device.cast::<IDXGIDevice>()?.GetAdapter()?.GetParent()? };
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: 0,
            Height: 0,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            ..Default::default()
        };
        let swapchain = unsafe { factory.CreateSwapChainForHwnd(&gpu.device, hwnd, &desc, None, None)? };
        let red: Vec<u8> = (0..16).flat_map(|_| [40u8, 60, 255, 255]).collect();
        Ok(Self {
            hwnd,
            swapchain,
            rtv: None,
            size: (0, 0),
            comp: Compositor::new(gpu, 2, 2)?,
            outline: texture_from_pixels(gpu, 4, 4, &red)?,
            selected: None,
            drag: None,
        })
    }

    fn client_size(&self) -> (u32, u32) {
        let mut r = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut r);
        }
        ((r.right - r.left).max(1) as u32, (r.bottom - r.top).max(1) as u32)
    }

    /// Rectángulo del lienzo dentro de la vista previa (con bandas si no es 16:9).
    fn canvas_rect(&self, canvas: (u32, u32)) -> Rect {
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        let s = (w / canvas.0 as f32).min(h / canvas.1 as f32);
        let (cw, ch) = (canvas.0 as f32 * s, canvas.1 as f32 * s);
        Rect { x: (w - cw) / 2.0, y: (h - ch) / 2.0, w: cw, h: ch }
    }

    fn to_canvas(&self, engine: &Engine, x: i32, y: i32) -> (f32, f32) {
        let canvas = engine.canvas_size();
        let r = self.canvas_rect(canvas);
        ((x as f32 - r.x) / r.w * canvas.0 as f32, (y as f32 - r.y) / r.h * canvas.1 as f32)
    }

    fn present(&mut self, engine: &Engine) -> Result<()> {
        let size = self.client_size();
        if size != self.size || self.rtv.is_none() {
            self.rtv = None;
            unsafe {
                self.swapchain.ResizeBuffers(0, size.0, size.1, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
                let back: ID3D11Texture2D = self.swapchain.GetBuffer(0)?;
                let mut rtv = None;
                engine.gpu().device.CreateRenderTargetView(&back, None, Some(&mut rtv))?;
                self.rtv = rtv;
            }
            self.size = size;
        }
        let canvas_size = engine.canvas_size();
        let r = self.canvas_rect(canvas_size);
        let mut items = vec![DrawItem { texture: engine.canvas(), rect: r, crop: Crop::default(), opacity: 1.0 }];
        // Contorno del elemento seleccionado y su tirador de tamaño (abajo a la derecha).
        if let Some(sel) = self.selected {
            let cfg = engine.config();
            if let Some(it) = cfg.scene(&cfg.current_scene).and_then(|s| s.items.get(sel)) {
                let sx = r.w / canvas_size.0 as f32;
                let (x, y, w, h) = (r.x + it.x * sx, r.y + it.y * sx, it.w * sx, it.h * sx);
                let t = 2.0;
                for rect in [
                    Rect { x, y, w, h: t },
                    Rect { x, y: y + h - t, w, h: t },
                    Rect { x, y, w: t, h },
                    Rect { x: x + w - t, y, w: t, h },
                    Rect { x: x + w - 6.0, y: y + h - 6.0, w: 12.0, h: 12.0 },
                ] {
                    items.push(DrawItem { texture: self.outline.clone(), rect, crop: Crop::default(), opacity: 1.0 });
                }
            }
        }
        let rtv = self.rtv.clone().unwrap();
        self.comp.render_to(&rtv, size.0, size.1, &items, [0.09, 0.09, 0.1, 1.0])?;
        unsafe {
            let _ = self.swapchain.Present(0, DXGI_PRESENT(0));
        }
        Ok(())
    }

    /// Elemento visible bajo el ratón (el de más arriba) y si se pulsó su tirador.
    fn hit(&self, engine: &Engine, cx: f32, cy: f32) -> Option<(usize, DragMode)> {
        let cfg = engine.config();
        let scene = cfg.scene(&cfg.current_scene)?;
        let handle = 14.0 * engine.canvas_size().0 as f32 / self.canvas_rect(engine.canvas_size()).w;
        if let Some(sel) = self.selected
            && let Some(it) = scene.items.get(sel)
            && (cx - (it.x + it.w)).abs() < handle
            && (cy - (it.y + it.h)).abs() < handle
        {
            return Some((sel, DragMode::Resize));
        }
        scene
            .items
            .iter()
            .enumerate()
            .rev()
            .find(|(_, it)| it.visible && cx >= it.x && cx <= it.x + it.w && cy >= it.y && cy <= it.y + it.h)
            .map(|(i, _)| (i, DragMode::Move))
    }
}

/// Imanes: bordes y centro del lienzo, a menos de `dist` píxeles.
fn snap(v: f32, size: f32, canvas: f32, dist: f32) -> f32 {
    for target in [0.0, canvas - size, (canvas - size) / 2.0] {
        if (v - target).abs() < dist {
            return target;
        }
    }
    v
}

// ------------------------------------------------------------------ ventana principal

struct App {
    engine: Engine,
    events: Receiver<Event>,
    hwnd: HWND,
    preview: Option<Preview>,
    font: HFONT,
    scale: f32,
    updating: bool,
    audio_rows: usize,
    last_status: Instant,
    keys_hwnd: Option<HWND>,
    chat: Option<crate::chat::Chat>,
}

fn app<'a>(hwnd: HWND) -> Option<&'a mut App> {
    let p = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut App;
    if p.is_null() { None } else { Some(unsafe { &mut *p }) }
}

fn child(parent: HWND, class: PCWSTR, text: &str, style: WINDOW_STYLE, id: i32) -> HWND {
    unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            &wide(text),
            WS_CHILD | WS_VISIBLE | style,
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
    unsafe {
        let _ = SetWindowTextW(hwnd, &wide(text));
    }
}

impl App {
    fn px(&self, v: i32) -> i32 {
        (v as f32 * self.scale) as i32
    }

    fn create_controls(&mut self) {
        let h = self.hwnd;
        child(h, w!("STATIC"), "Escenas", WINDOW_STYLE(0), 90);
        child(h, w!("LISTBOX"), "", WS_BORDER | WS_VSCROLL | WINDOW_STYLE(LBS_NOTIFY as u32), ID_SCENES);
        child(h, w!("STATIC"), "Fuentes (arrastra en la vista previa)", WINDOW_STYLE(0), 91);
        let lv = child(h, WC_LISTVIEWW, "", WS_BORDER | WINDOW_STYLE((LVS_REPORT | LVS_NOCOLUMNHEADER | LVS_SINGLESEL | LVS_SHOWSELALWAYS) as u32), ID_SOURCES);
        unsafe {
            SendMessageW(lv, LVM_SETEXTENDEDLISTVIEWSTYLE, Some(WPARAM(0)), Some(LPARAM((LVS_EX_CHECKBOXES | LVS_EX_FULLROWSELECT) as isize)));
            let mut col = LVCOLUMNW { mask: LVCF_WIDTH, cx: self.px(SIDE - 40), ..Default::default() };
            SendMessageW(lv, LVM_INSERTCOLUMNW, Some(WPARAM(0)), Some(LPARAM(&mut col as *mut _ as isize)));
        }
        child(h, w!("BUTTON"), "Iniciar emisión", WINDOW_STYLE(BS_PUSHBUTTON as u32), ID_STREAM);
        child(h, w!("BUTTON"), "Grabar", WINDOW_STYLE(BS_PUSHBUTTON as u32), ID_RECORD);
        child(h, w!("BUTTON"), "Claves y destinos…", WINDOW_STYLE(BS_PUSHBUTTON as u32), ID_KEYS);
        child(h, w!("BUTTON"), "Editar escenas (JSON)", WINDOW_STYLE(BS_PUSHBUTTON as u32), ID_CONFIG);
        child(h, w!("BUTTON"), "Recargar", WINDOW_STYLE(BS_PUSHBUTTON as u32), ID_RELOAD);
        child(h, w!("STATIC"), "", WINDOW_STYLE(0x0C), ID_STATUS);
        child(h, w!("STATIC"), "Chat", WINDOW_STYLE(0), 92);
        child(h, w!("LISTBOX"), "", WS_BORDER | WS_VSCROLL | WINDOW_STYLE((LBS_NOINTEGRALHEIGHT | LBS_NOSEL) as u32), ID_CHAT);
        self.rebuild_audio();
        self.apply_font();
    }

    fn rebuild_audio(&mut self) {
        for i in 0..self.audio_rows as i32 {
            for base in [ID_AUDIO_LABEL, ID_AUDIO_METER, ID_AUDIO_MUTE] {
                unsafe {
                    let _ = DestroyWindow(item(self.hwnd, base + i));
                }
            }
        }
        let cfg = self.engine.config();
        for (i, input) in cfg.audio.inputs.iter().enumerate() {
            let i = i as i32;
            child(self.hwnd, w!("STATIC"), &input.name, WINDOW_STYLE(0x0C), ID_AUDIO_LABEL + i);
            let meter = child(self.hwnd, PROGRESS_CLASSW, "", WINDOW_STYLE(PBS_SMOOTH), ID_AUDIO_METER + i);
            unsafe {
                SendMessageW(meter, PBM_SETRANGE32, Some(WPARAM(0)), Some(LPARAM(1000)));
            }
            let mute = child(self.hwnd, w!("BUTTON"), "Silenciar", WINDOW_STYLE(BS_AUTOCHECKBOX as u32), ID_AUDIO_MUTE + i);
            unsafe {
                SendMessageW(mute, BM_SETCHECK, Some(WPARAM(if input.muted { 1 } else { 0 })), None);
            }
        }
        self.audio_rows = cfg.audio.inputs.len();
        self.apply_font();
        self.layout();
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

    fn layout(&self) {
        let mut r = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut r);
        }
        let (w, h) = (r.right, r.bottom);
        let (side, bottom, pad) = (self.px(SIDE), self.px(BOTTOM), self.px(8));
        let row = self.px(24);
        let mv = |id: i32, x: i32, y: i32, cw: i32, ch: i32| unsafe {
            let _ = MoveWindow(item(self.hwnd, id), x, y, cw.max(1), ch.max(1), true);
        };
        if let Some(p) = &self.preview {
            unsafe {
                let _ = MoveWindow(p.hwnd, 0, 0, (w - side).max(1), (h - bottom).max(1), true);
            }
        }
        let sx = w - side + pad;
        let sw = side - 2 * pad;
        // Escenas y fuentes arriba; el chat se queda con el resto de la columna.
        let list_h = ((h - bottom - 4 * row - 5 * pad) / 4).max(row);
        mv(90, sx, pad, sw, row);
        mv(ID_SCENES, sx, pad + row, sw, list_h);
        mv(91, sx, 2 * pad + row + list_h, sw, row);
        mv(ID_SOURCES, sx, 2 * pad + 2 * row + list_h, sw, list_h);
        let cy = 3 * pad + 2 * row + 2 * list_h;
        mv(92, sx, cy, sw, row);
        mv(ID_CHAT, sx, cy + row, sw, h - bottom - cy - row - pad);
        // Abajo: mezclador a la izquierda, botones a la derecha, estado en la última línea.
        let by = h - bottom + pad;
        let mixer_w = w - side - 2 * pad;
        for i in 0..self.audio_rows as i32 {
            let y = by + i * (row + self.px(4));
            mv(ID_AUDIO_LABEL + i, pad, y, self.px(150), row);
            mv(ID_AUDIO_METER + i, pad + self.px(155), y + self.px(4), (mixer_w - self.px(260)).max(20), row - self.px(8));
            mv(ID_AUDIO_MUTE + i, pad + mixer_w - self.px(95), y, self.px(95), row);
        }
        let bh = self.px(32);
        mv(ID_STREAM, sx, by, sw, bh);
        mv(ID_RECORD, sx, by + bh + pad, sw / 2 - pad / 2, bh);
        mv(ID_KEYS, sx + sw / 2 + pad / 2, by + bh + pad, sw / 2 - pad / 2, bh);
        mv(ID_CONFIG, sx, by + 2 * (bh + pad), sw * 2 / 3 - pad / 2, bh);
        mv(ID_RELOAD, sx + sw * 2 / 3 + pad / 2, by + 2 * (bh + pad), sw / 3 - pad / 2, bh);
        mv(ID_STATUS, pad, h - row - pad / 2, w - 2 * pad, row);
    }

    fn refresh_lists(&mut self) {
        self.updating = true;
        let cfg = self.engine.config();
        let scenes = item(self.hwnd, ID_SCENES);
        let lv = item(self.hwnd, ID_SOURCES);
        unsafe {
            SendMessageW(scenes, LB_RESETCONTENT, None, None);
            for (i, s) in cfg.scenes.iter().enumerate() {
                let t = wide(&s.name);
                SendMessageW(scenes, LB_ADDSTRING, None, Some(LPARAM(t.as_ptr() as isize)));
                if s.name == cfg.current_scene {
                    SendMessageW(scenes, LB_SETCURSEL, Some(WPARAM(i)), None);
                }
            }
            SendMessageW(lv, LVM_DELETEALLITEMS, None, None);
            if let Some(scene) = cfg.scene(&cfg.current_scene) {
                // Arriba en la lista = arriba en pantalla (el último que se dibuja).
                for (row, it) in scene.items.iter().rev().enumerate() {
                    let t = wide(&it.source);
                    let mut lvi = LVITEMW { mask: LVIF_TEXT, iItem: row as i32, pszText: windows::core::PWSTR(t.as_ptr() as *mut _), ..Default::default() };
                    SendMessageW(lv, LVM_INSERTITEMW, None, Some(LPARAM(&mut lvi as *mut _ as isize)));
                    let state = LVITEMW { stateMask: LVIS_STATEIMAGEMASK, state: LIST_VIEW_ITEM_STATE_FLAGS(((if it.visible { 2 } else { 1 }) << 12) as u32), ..Default::default() };
                    SendMessageW(lv, LVM_SETITEMSTATE, Some(WPARAM(row)), Some(LPARAM(&state as *const _ as isize)));
                }
            }
        }
        self.updating = false;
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
                    if let Some(s) = engine.config().scenes.get(sel as usize) {
                        engine.set_scene(&s.name)?;
                        if let Some(p) = &mut self.preview {
                            p.selected = None;
                        }
                    }
                }
                ID_STREAM => {
                    if engine.is_streaming() {
                        let ok = unsafe { MessageBoxW(Some(self.hwnd), w!("¿Terminar la emisión en todos los destinos?"), w!("NoOBS"), MB_YESNO | MB_ICONQUESTION) };
                        if ok == IDYES {
                            engine.stop_stream();
                        }
                    } else {
                        engine.start_stream()?;
                    }
                }
                ID_RECORD => {
                    if engine.is_recording() {
                        if let Some(p) = engine.stop_recording() {
                            set_text(item(self.hwnd, ID_STATUS), &format!("Grabación guardada en {p}"));
                            self.last_status = Instant::now() + std::time::Duration::from_secs(4);
                        }
                    } else {
                        engine.start_recording()?;
                    }
                }
                ID_KEYS => self.open_keys(),
                ID_CONFIG => {
                    engine.save_config()?;
                    let path = crate::config::config_dir().join("config.json");
                    unsafe { ShellExecuteW(Some(self.hwnd), w!("open"), w!("notepad.exe"), &wide(&format!("\"{}\"", path.display())), PCWSTR::null(), SW_SHOWNORMAL) };
                }
                ID_RELOAD => {
                    let cfg = Config::load()?;
                    self.chat = crate::chat::start(&cfg.chat);
                    engine.update_config(|c| *c = cfg)?;
                    self.refresh_lists();
                    self.rebuild_audio();
                }
                _ if (ID_AUDIO_MUTE..ID_AUDIO_MUTE + 100).contains(&id) => {
                    let i = (id - ID_AUDIO_MUTE) as usize;
                    let checked = unsafe { SendMessageW(item(self.hwnd, id), BM_GETCHECK, None, None) }.0 == 1;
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

    fn on_notify(&mut self, hdr: &NMHDR, lparam: LPARAM) {
        if self.updating || hdr.idFrom != ID_SOURCES as usize {
            return;
        }
        if hdr.code == LVN_ITEMCHANGED {
            let nm = unsafe { &*(lparam.0 as *const NMLISTVIEW) };
            let row = nm.iItem as usize;
            let Some(index) = self.source_row_to_index(row) else { return };
            if nm.uChanged.0 & LVIF_STATE.0 != 0 && (nm.uNewState ^ nm.uOldState) & LVIS_STATEIMAGEMASK.0 != 0 {
                let visible = (nm.uNewState & LVIS_STATEIMAGEMASK.0) >> 12 == 2;
                let cfg = self.engine.config();
                if let Some(it) = cfg.scene(&cfg.current_scene).and_then(|s| s.items.get(index)) {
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
        if let Some(p) = &mut self.preview
            && let Err(e) = p.present(&self.engine)
        {
            log::warn!("vista previa: {e:#}");
        }
        // Eventos de fuera (deck, obs-websocket): mantener las listas al día.
        let mut refresh = false;
        while let Ok(ev) = self.events.try_recv() {
            match ev {
                Event::SceneChanged(_) | Event::SourceVisibility { .. } => refresh = true,
                Event::InputMute { input, muted } => {
                    if let Some(i) = self.engine.config().audio.inputs.iter().position(|a| a.name == input) {
                        unsafe { SendMessageW(item(self.hwnd, ID_AUDIO_MUTE + i as i32), BM_SETCHECK, Some(WPARAM(muted as usize)), None) };
                    }
                }
                _ => {}
            }
        }
        if refresh && self.preview.as_ref().is_none_or(|p| p.drag.is_none()) {
            self.refresh_lists();
        }
        for (i, (_, level)) in self.engine.audio_levels().iter().enumerate() {
            // Escala en dB: −60 dBFS = vacío, 0 dBFS = lleno.
            let db = if *level > 0.0 { 20.0 * level.log10() } else { -60.0 };
            let pos = ((db + 60.0) / 60.0 * 1000.0).clamp(0.0, 1000.0) as usize;
            unsafe { SendMessageW(item(self.hwnd, ID_AUDIO_METER + i as i32), PBM_SETPOS, Some(WPARAM(pos)), None) };
        }
        self.pump_chat();
        if self.last_status.elapsed().as_millis() >= 500 {
            self.last_status = Instant::now();
            self.update_status();
        }
    }

    fn pump_chat(&mut self) {
        let Some(chat) = &self.chat else { return };
        let list = item(self.hwnd, ID_CHAT);
        let mut added = false;
        while let Ok(ev) = chat.rx.try_recv() {
            use crate::chat::{ChatEvent, Platform};
            let tag = |p: Platform| if p == Platform::Twitch { "Twitch" } else { "Kick" };
            let line = match ev {
                ChatEvent::Message { platform, user, text, .. } => format!("[{}] {user}: {text}", tag(platform)),
                ChatEvent::Status { platform, text } => format!("— {} {text}", tag(platform)),
            };
            let t = wide(&line);
            unsafe {
                SendMessageW(list, LB_ADDSTRING, None, Some(LPARAM(t.as_ptr() as isize)));
                if SendMessageW(list, LB_GETCOUNT, None, None).0 as usize > CHAT_LINES {
                    SendMessageW(list, LB_DELETESTRING, Some(WPARAM(0)), None);
                }
            }
            added = true;
        }
        if added {
            unsafe {
                let n = SendMessageW(list, LB_GETCOUNT, None, None).0;
                SendMessageW(list, LB_SETTOPINDEX, Some(WPARAM((n - 1).max(0) as usize)), None);
            }
        }
    }

    fn update_status(&self) {
        let e = &self.engine;
        let st = e.stats();
        let mut parts = vec![format!("Escena: {}", e.current_scene()), format!("{:.0} fps", st.fps)];
        if let Some(since) = e.stream_since() {
            let s = since.elapsed().as_secs();
            parts.push(format!("EN DIRECTO {:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60));
            for d in e.stream_statuses() {
                let state = match &*d.state.lock() {
                    DestState::Live => "en directo".to_string(),
                    DestState::Connecting => "conectando…".to_string(),
                    DestState::Reconnecting { attempt, .. } => format!("reconectando ({attempt})"),
                    DestState::Stopped => "parado".to_string(),
                };
                let dropped = d.dropped_frames.load(Ordering::Relaxed);
                parts.push(format!("{}: {state}{}", d.name, if dropped > 0 { format!(", {dropped} perdidos") } else { String::new() }));
            }
        }
        if let Some((since, _)) = e.record_since() {
            let s = since.elapsed().as_secs();
            parts.push(format!("GRABANDO {:02}:{:02}", s / 60, s % 60));
        }
        if st.encoder_dropped > 0 {
            parts.push(format!("{} frames perdidos en el codificador", st.encoder_dropped));
        }
        set_text(item(self.hwnd, ID_STATUS), &parts.join("   ·   "));
        set_text(item(self.hwnd, ID_STREAM), if e.is_streaming() { "Terminar emisión" } else { "Iniciar emisión" });
        set_text(item(self.hwnd, ID_RECORD), if e.is_recording() { "Parar grabación" } else { "Grabar" });
    }

    fn open_keys(&mut self) {
        if let Some(h) = self.keys_hwnd {
            unsafe {
                let _ = SetForegroundWindow(h);
            }
            return;
        }
        let cfg = self.engine.config();
        let rows = cfg.destinations.len() as i32;
        let (w, h) = (self.px(640), self.px(110 + rows * 64));
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_DLGMODALFRAME,
                w!("NoOBSKeys"),
                w!("Claves y destinos"),
                WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                w,
                h,
                Some(self.hwnd),
                None,
                GetModuleHandleW(None).ok().map(|m| HINSTANCE(m.0)),
                None,
            )
            .unwrap_or_default();
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, self as *mut App as isize);
            let secrets = Secrets::load().unwrap_or_default();
            let mk = |class: PCWSTR, text: &str, style: WINDOW_STYLE, id: i32, x: i32, y: i32, cw: i32| {
                let c = child(hwnd, class, text, style, id);
                let _ = MoveWindow(c, x, y, cw, self.px(24), true);
                c
            };
            let pad = self.px(12);
            mk(w!("STATIC"), "La clave se guarda cifrada con tu usuario de Windows. Deja el campo vacío para no cambiarla.", WINDOW_STYLE(0), 0, pad, pad, w - 2 * pad);
            for (i, d) in cfg.destinations.iter().enumerate() {
                let i = i as i32;
                let y = pad + self.px(34) + i * self.px(64);
                let on = mk(w!("BUTTON"), &d.name, WINDOW_STYLE(BS_AUTOCHECKBOX as u32), ID_KEY_ON + i, pad, y, self.px(110));
                SendMessageW(on, BM_SETCHECK, Some(WPARAM(d.enabled as usize)), None);
                mk(w!("EDIT"), &d.url, WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32), ID_KEY_URL + i, pad + self.px(115), y, w - 2 * pad - self.px(130));
                let hint = if secrets.has(&d.name) { "clave guardada ✓ — escribe otra para cambiarla" } else { "sin clave: pégala aquí" };
                mk(w!("STATIC"), hint, WINDOW_STYLE(0), 0, pad, y + self.px(28), self.px(260));
                mk(w!("EDIT"), "", WS_BORDER | WINDOW_STYLE((ES_PASSWORD | ES_AUTOHSCROLL) as u32), ID_KEY_EDIT + i, pad + self.px(270), y + self.px(28), w - 2 * pad - self.px(285));
            }
            let save = mk(w!("BUTTON"), "Guardar", WINDOW_STYLE(BS_DEFPUSHBUTTON as u32), ID_KEY_SAVE, w - pad - self.px(130), h - self.px(80), self.px(110));
            let _ = MoveWindow(save, w - pad - self.px(130), h - self.px(80), self.px(110), self.px(30), true);
            let _ = EnumChildWindows(Some(hwnd), Some(set_font_proc), LPARAM(self.font.0 as isize));
            self.keys_hwnd = Some(hwnd);
        }
    }

    fn save_keys(&mut self, dlg: HWND) {
        let read = |id: i32| -> String {
            let h = item(dlg, id);
            let n = unsafe { GetWindowTextLengthW(h) } as usize;
            let mut buf = vec![0u16; n + 1];
            let got = unsafe { GetWindowTextW(h, &mut buf) } as usize;
            String::from_utf16_lossy(&buf[..got])
        };
        let result: Result<()> = (|| {
            let mut secrets = Secrets::load().unwrap_or_default();
            let cfg = self.engine.config();
            let mut dests = cfg.destinations.clone();
            for (i, d) in dests.iter_mut().enumerate() {
                let i = i as i32;
                d.enabled = unsafe { SendMessageW(item(dlg, ID_KEY_ON + i), BM_GETCHECK, None, None) }.0 == 1;
                let url = read(ID_KEY_URL + i);
                crate::rtmp::parse_url(&url)?;
                d.url = url.trim().to_owned();
                let key = read(ID_KEY_EDIT + i);
                if !key.trim().is_empty() {
                    secrets.set(&d.name, &key)?;
                }
            }
            secrets.save()?;
            self.engine.update_config(|c| c.destinations = dests)?;
            Ok(())
        })();
        match result {
            Ok(()) => unsafe {
                let _ = DestroyWindow(dlg);
            },
            Err(e) => message_box(dlg, &format!("{e:#}")),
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
                mm.ptMinTrackSize = POINT { x: 900, y: 600 };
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
            WM_NOTIFY => {
                if let Some(a) = app(hwnd) {
                    a.on_notify(&*(lparam.0 as *const NMHDR), lparam);
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                if let Some(a) = app(hwnd)
                    && a.engine.is_streaming()
                {
                    let ok = MessageBoxW(Some(hwnd), w!("Estás en directo. ¿Cerrar NoOBS y terminar la emisión?"), w!("NoOBS"), MB_YESNO | MB_ICONWARNING);
                    if ok != IDYES {
                        return LRESULT(0);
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

unsafe extern "system" fn preview_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        let parent = GetParent(hwnd).unwrap_or_default();
        let Some(a) = app(parent) else { return DefWindowProcW(hwnd, msg, wparam, lparam) };
        let (mx, my) = ((lparam.0 & 0xFFFF) as i16 as i32, ((lparam.0 >> 16) & 0xFFFF) as i16 as i32);
        match msg {
            WM_LBUTTONDOWN => {
                let engine = a.engine.clone();
                let Some(p) = &mut a.preview else { return LRESULT(0) };
                let (cx, cy) = p.to_canvas(&engine, mx, my);
                match p.hit(&engine, cx, cy) {
                    Some((i, mode)) => {
                        let cfg = engine.config();
                        let it = &cfg.scene(&cfg.current_scene).unwrap().items[i];
                        p.selected = Some(i);
                        p.drag = Some(Drag { item: i, mode, start_mouse: (cx, cy), start_rect: it.rect() });
                        SetCapture(hwnd);
                    }
                    None => p.selected = None,
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let engine = a.engine.clone();
                let Some(p) = &mut a.preview else { return LRESULT(0) };
                let Some(d) = &p.drag else { return LRESULT(0) };
                let (cx, cy) = p.to_canvas(&engine, mx, my);
                let (dx, dy) = (cx - d.start_mouse.0, cy - d.start_mouse.1);
                let (cw, ch) = engine.canvas_size();
                let (cw, ch) = (cw as f32, ch as f32);
                let r0 = d.start_rect;
                let free = GetKeyState(VK_SHIFT.0 as i32) < 0;
                let mut r = r0;
                match d.mode {
                    DragMode::Move => {
                        r.x = snap(r0.x + dx, r0.w, cw, 12.0);
                        r.y = snap(r0.y + dy, r0.h, ch, 12.0);
                    }
                    DragMode::Resize => {
                        r.w = (r0.w + dx).max(8.0);
                        r.h = if free { (r0.h + dy).max(8.0) } else { r.w * r0.h / r0.w.max(1.0) };
                    }
                }
                let i = d.item;
                let _ = engine.update_config_with(
                    |c| {
                        let scene = c.current_scene.clone();
                        if let Some(it) = c.scene_mut(&scene).and_then(|s| s.items.get_mut(i)) {
                            (it.x, it.y, it.w, it.h) = (r.x.round(), r.y.round(), r.w.round(), r.h.round());
                        }
                    },
                    false,
                );
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                if let Some(p) = &mut a.preview
                    && p.drag.take().is_some()
                {
                    let _ = ReleaseCapture();
                    if let Err(e) = a.engine.save_config() {
                        log::warn!("guardar: {e:#}");
                    }
                }
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

unsafe extern "system" fn keys_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut App;
        match msg {
            WM_COMMAND if loword(wparam.0) as i32 == ID_KEY_SAVE && !p.is_null() => {
                (*p).save_keys(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => {
                if !p.is_null() {
                    (*p).keys_hwnd = None;
                }
                LRESULT(0)
            }
            WM_CTLCOLORSTATIC => {
                SetBkMode(HDC(wparam.0 as *mut _), TRANSPARENT);
                LRESULT(GetSysColorBrush(COLOR_WINDOW).0 as isize)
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
            ..Default::default()
        };
        if RegisterClassExW(&wc) == 0 {
            anyhow::bail!("RegisterClassExW falló");
        }
    }
    Ok(())
}

pub fn run() -> Result<()> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let icc = INITCOMMONCONTROLSEX { dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32, dwICC: ICC_LISTVIEW_CLASSES | ICC_PROGRESS_CLASS | ICC_STANDARD_CLASSES };
        let _ = InitCommonControlsEx(&icc);
    }
    let config = Config::load()?;
    let engine = Engine::start(config)?;
    let ws_cfg = crate::obsws::obs_config();
    let ws_error = crate::obsws::start(engine.clone(), ws_cfg).err();

    register(w!("NoOBSMain"), Some(main_proc), unsafe { GetSysColorBrush(COLOR_BTNFACE) })?;
    register(w!("NoOBSPreview"), Some(preview_proc), HBRUSH::default())?;
    register(w!("NoOBSKeys"), Some(keys_proc), unsafe { GetSysColorBrush(COLOR_WINDOW) })?;
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("NoOBSMain"),
            &wide(concat!("NoOBS ", env!("CARGO_PKG_VERSION"))),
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
    let font = unsafe {
        CreateFontW(
            -(15.0 * scale) as i32,
            0,
            0,
            0,
            FW_NORMAL.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            0,
            w!("Segoe UI"),
        )
    };
    let events = engine.subscribe();
    let app_box = Box::new(App {
        engine: engine.clone(),
        events,
        hwnd,
        preview: None,
        font,
        scale,
        updating: false,
        audio_rows: 0,
        last_status: Instant::now(),
        keys_hwnd: None,
        chat: crate::chat::start(&engine.config().chat),
    });
    let app_ptr = Box::into_raw(app_box);
    unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, app_ptr as isize) };
    let a = unsafe { &mut *app_ptr };
    let preview_hwnd = child(hwnd, w!("NoOBSPreview"), "", WS_CLIPSIBLINGS, 50);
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
        let _ = ShowWindow(hwnd, SW_SHOW);
        SetTimer(Some(hwnd), TIMER_FRAME, 16, None);
    }
    if let Some(e) = ws_error {
        message_box(hwnd, &format!("El control remoto (obs-websocket) no arrancó: {e:#}\n\nEl deck del móvil no podrá controlar NoOBS hasta que cierres OBS y reinicies NoOBS."));
    }
    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if a.keys_hwnd.is_some_and(|k| IsDialogMessageW(k, &msg).as_bool()) {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        drop(Box::from_raw(app_ptr));
    }
    engine.shutdown();
    Ok(())
}
