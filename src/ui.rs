//! Interfaz nativa Win32: vista previa (swapchain D3D11), escenas, fuentes, mezclador,
//! emitir, grabar y claves. Sin WebView ni frameworks: arranca al instante y apenas pesa.

use crate::compositor::{Compositor, Crop, DrawItem, Rect, texture_from_pixels};
use crate::config::{AudioKind, Config, SourceConfig, SourceKind};
use crate::editor;
use crate::engine::{Engine, Event};
use crate::output::DestState;
use crate::panels::{self, Arrangement, Panel, Split};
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

const ID_SCENES: i32 = 100;
const ID_SOURCES: i32 = 101;
const ID_STREAM: i32 = 102;
const ID_RECORD: i32 = 103;
const ID_KEYS: i32 = 104;
const ID_CONFIG: i32 = 105;
const ID_RELOAD: i32 = 106;
const ID_STATUS: i32 = 110;
const ID_CHAT: i32 = 111;
const ID_UPDATE: i32 = 112;
/// Caja para escribir en el chat, y la orden (Intro) de enviarlo.
const ID_CHAT_INPUT: i32 = 113;
const ID_CHAT_SEND: i32 = 114;
const CHAT_LINES: usize = 300;
const ID_AUDIO_LABEL: i32 = 200;
const ID_AUDIO_METER: i32 = 300;
const ID_AUDIO_MUTE: i32 = 400;
const ID_AUDIO_FADER: i32 = 900;
const ID_AUDIO_DB: i32 = 1000;
/// Recorrido del deslizador de volumen: −60 dB (a la izquierda del todo, silencio) a +12 dB.
const FADER_MIN_DB: f32 = -60.0;
const FADER_MAX_DB: f32 = 12.0;
const AUDIO_PARTS: [i32; 5] = [ID_AUDIO_LABEL, ID_AUDIO_METER, ID_AUDIO_FADER, ID_AUDIO_DB, ID_AUDIO_MUTE];
const ID_KEY_EDIT: i32 = 500;
const ID_KEY_URL: i32 = 600;
const ID_KEY_ON: i32 = 700;
const ID_KEY_SAVE: i32 = 800;
const ID_KEY_CANCEL: i32 = 801;
const ID_KEY_ADD: i32 = 802;
const ID_KEY_VERT: i32 = 1200;
const ID_KEY_DEL: i32 = 1300;
// Ventana de Ajustes.
const ID_SET_RES: i32 = 1100;
const ID_SET_FPS: i32 = 1101;
const ID_SET_VKBPS: i32 = 1102;
const ID_SET_ADAPTIVE: i32 = 1103;
const ID_SET_FADE: i32 = 1104;
const ID_SET_AKBPS: i32 = 1105;
const ID_SET_FOLDER: i32 = 1106;
const ID_SET_BROWSE: i32 = 1107;
const ID_SET_REPLAY: i32 = 1108;
const ID_SET_REPLAY_AUTO: i32 = 1109;
const ID_SET_JSON: i32 = 1110;
const ID_SET_SAVE: i32 = 1111;
const ID_SET_CANCEL: i32 = 1112;
const ID_SET_VRES: i32 = 1113;
const ID_SET_VKBPS2: i32 = 1114;

const TIMER_FRAME: usize = 1;
/// Alto de la barra de estado (px lógicos).
const STATUS_H: i32 = 30;

/// Qué panel va dónde y cuánto ocupa (el usuario lo cambia arrastrando títulos y huecos).
/// Se guarda en `interfaz.json` (px lógicos y fracciones; ver `panels.rs`).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct UiLayout {
    /// Ancho de la columna y alto de la franja de abajo.
    side: i32,
    bottom: i32,
    panels: Arrangement,
    /// De antes de poder mover paneles (cortes de la columna derecha); solo se leen.
    #[serde(skip_serializing)]
    scenes: Option<f32>,
    #[serde(skip_serializing)]
    sources: Option<f32>,
    /// Posición y tamaño de la ventana (izquierda, arriba, derecha, abajo) y si estaba maximizada.
    window: Option<[i32; 4]>,
    maximized: bool,
}

impl Default for UiLayout {
    fn default() -> Self {
        Self { side: 340, bottom: 210, panels: Arrangement::default(), scenes: None, sources: None, window: None, maximized: false }
    }
}

impl UiLayout {
    fn path() -> std::path::PathBuf {
        crate::config::config_dir().join("interfaz.json")
    }

    fn load() -> Self {
        Self::from_json(&std::fs::read(Self::path()).unwrap_or_default())
    }

    fn from_json(bytes: &[u8]) -> Self {
        let mut ui: Self = serde_json::from_slice(bytes).unwrap_or_default();
        // Un interfaz.json de antes: los tamaños de la columna pasan al reparto nuevo.
        if let (Some(a), Some(b)) = (ui.scenes.take(), ui.sources.take())
            && ui.panels == Arrangement::default()
        {
            ui.panels.column_cuts = vec![a, b];
        }
        ui.panels.normalize();
        ui
    }

    fn save(&self) {
        if let Ok(json) = serde_json::to_vec_pretty(self)
            && let Err(e) = std::fs::write(Self::path(), json)
        {
            log::warn!("guardar interfaz.json: {e}");
        }
    }
}

/// Los botones del panel de emisión.
const CONTROL_IDS: [i32; 5] = [ID_STREAM, ID_RECORD, ID_KEYS, ID_CONFIG, ID_RELOAD];

/// Pone el corte `i` en `v` sin dejar que se cruce con sus vecinos.
fn set_cut(cuts: &mut [f32], i: usize, v: f32) {
    let lo = if i == 0 { 0.03 } else { cuts[i - 1] + 0.03 };
    let hi = cuts.get(i + 1).map_or(0.97, |n| n - 0.03);
    if let Some(c) = cuts.get_mut(i) {
        *c = v.clamp(lo, hi.max(lo));
    }
}

fn inset(r: RECT, l: i32, t: i32, rr: i32, b: i32) -> RECT {
    RECT { left: r.left + l, top: r.top + t, right: r.right - rr, bottom: r.bottom - b }
}

/// Recorta `area` a la proporción del lienzo (más 1 px de borde por lado) y la centra, para que la
/// vista previa no deje bandas vacías dentro de su marco.
fn fit_aspect(area: RECT, canvas: (u32, u32)) -> RECT {
    let (aw, ah) = ((area.right - area.left - 2).max(1) as f32, (area.bottom - area.top - 2).max(1) as f32);
    let s = (aw / canvas.0.max(1) as f32).min(ah / canvas.1.max(1) as f32);
    let (w, h) = ((canvas.0 as f32 * s).round() as i32 + 2, (canvas.1 as f32 * s).round() as i32 + 2);
    let (x, y) = (area.left + (area.right - area.left - w) / 2, area.top + (area.bottom - area.top - h) / 2);
    RECT { left: x, top: y, right: x + w, bottom: y + h }
}

/// dB ⇄ posición del deslizador (0‥1000). Abajo del todo es silencio total.
fn db_to_fader(db: f32) -> u32 {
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

fn db_text(db: f32) -> String {
    if db <= FADER_MIN_DB { "−∞ dB".to_owned() } else { format!("{db:+.1} dB").replace('-', "−") }
}

/// Nombre de canal a partir de lo que escribe el usuario: «sbitas», «@Sbitas» o la dirección
/// entera (twitch.tv/sbitas, https://kick.com/sbitas). Vacío = quitar el canal.
fn channel_name(input: &str) -> std::result::Result<Option<String>, String> {
    let t = input.trim().trim_end_matches('/');
    let t = t.rsplit('/').next().unwrap_or(t).trim_start_matches('@').to_lowercase();
    if t.is_empty() {
        return Ok(None);
    }
    if t.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        Ok(Some(t))
    } else {
        Err(format!("«{}» no parece un nombre de canal: usa solo letras, números, - y _.", input.trim()))
    }
}

/// Uso de procesador de NoOBS (en % del equipo entero, como el Administrador de tareas),
/// medido como mucho una vez por segundo para que el número no baile.
#[derive(Default)]
struct CpuMeter {
    last: Option<(std::time::Instant, u64)>,
    value: Option<f32>,
}

impl CpuMeter {
    fn sample(&mut self) -> Option<f32> {
        use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
        let now = std::time::Instant::now();
        if self.last.is_some_and(|(t, _)| now.duration_since(t).as_millis() < 1000) {
            return self.value;
        }
        let (mut a, mut b, mut kernel, mut user) = Default::default();
        unsafe { GetProcessTimes(GetCurrentProcess(), &mut a, &mut b, &mut kernel, &mut user) }.ok()?;
        let ticks = |f: FILETIME| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64;
        let busy = ticks(kernel) + ticks(user);
        if let Some((t, prev)) = self.last {
            let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as f32;
            let wall = now.duration_since(t).as_secs_f32() * 10_000_000.0;
            self.value = Some((busy.saturating_sub(prev) as f32 / wall / cores * 100.0).clamp(0.0, 100.0));
        }
        self.last = Some((now, busy));
        self.value
    }
}

/// Una alerta contada en el panel de chat.
fn alert_text(event: &str, user: &str, meta: &serde_json::Value) -> String {
    let n = |k: &str| meta[k].as_u64().unwrap_or(0);
    match event {
        "new_follower" => format!("{user} te sigue"),
        "new_subscriber" => format!("{user} se ha suscrito"),
        "resub" => format!("{user} sigue suscrito ({} meses)", n("cumulativeMonths")),
        "subscription_gift" => format!("{user} regala {} sub(s)", n("total").max(1)),
        "cheer" => format!("{user}: {} bits", n("bits")),
        "gift" => format!("{user}: {} Kicks", n("amount")),
        "raid" => format!("raid de {user} con {} espectadores", n("viewers")),
        other => format!("{user}: {other}"),
    }
}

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

fn message_box(parent: HWND, text: &str) {
    unsafe { MessageBoxW(Some(parent), &wide(text), w!("NoOBS"), MB_OK | MB_ICONWARNING) };
}

// ------------------------------------------------------------------ vista previa

#[derive(Clone, Copy)]
enum DragMode {
    Move,
    Resize,
    /// Alt + arrastrar: recorta los bordes agarrados.
    Crop(editor::CropEdges),
}

struct Drag {
    item: usize,
    /// Dónde se pulsó (en píxeles de la vista previa) y si ya se ha movido de verdad: un
    /// clic sin arrastrar no debe mover la fuente ni un píxel.
    start_px: (i32, i32),
    moved: bool,
    before: editor::Layout,
    mode: DragMode,
    start_mouse: (f32, f32),
    start_rect: Rect,
    start_crop: [u32; 4],
    /// Tamaño de la fuente (para recortar en sus píxeles).
    source_size: Option<(u32, u32)>,
}

/// Hueco entre la vista previa y el programa en modo estudio.
const STUDIO_GAP: f32 = 12.0;

/// El lienzo encajado en `area`, centrado (con bandas si no tiene su forma).
fn fit_rect(area: Rect, canvas: (u32, u32)) -> Rect {
    let s = (area.w / canvas.0 as f32).min(area.h / canvas.1 as f32);
    let (cw, ch) = (canvas.0 as f32 * s, canvas.1 as f32 * s);
    Rect { x: area.x + (area.w - cw) / 2.0, y: area.y + (area.h - ch) / 2.0, w: cw, h: ch }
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
    /// Fondo alrededor del lienzo (en los proyectores, negro).
    clear: [f32; 4],
    /// Proyector: siempre el programa, sin partir en modo estudio.
    projector: bool,
    /// Modo estudio en el último dibujo: a la izquierda la vista previa (la que se edita) y a
    /// la derecha el programa.
    studio: bool,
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
            clear: theme::PREVIEW_CLEAR,
            projector: false,
            studio: false,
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
        let area = if self.studio { Rect { x: 0.0, y: 0.0, w: (w - STUDIO_GAP) / 2.0, h } } else { Rect { x: 0.0, y: 0.0, w, h } };
        fit_rect(area, canvas)
    }

    /// Modo estudio: dónde va el programa (a la derecha).
    fn program_rect(&self, canvas: (u32, u32)) -> Rect {
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        let half = (w - STUDIO_GAP) / 2.0;
        fit_rect(Rect { x: half + STUDIO_GAP, y: 0.0, w: half, h }, canvas)
    }

    fn to_canvas(&self, engine: &Engine, x: i32, y: i32) -> (f32, f32) {
        let canvas = engine.edit_canvas_size();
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
        // Escena vertical en edición: se ve (y se edita) el lienzo vertical, solo.
        let vertical = if self.projector || !engine.editing_vertical() { None } else { engine.vertical_canvas() };
        let canvas_size = vertical.as_ref().map_or_else(|| engine.canvas_size(), |(_, s)| *s);
        let preview = if self.projector || vertical.is_some() { None } else { engine.studio_mode().then(|| engine.preview_canvas()).flatten() };
        self.studio = preview.is_some();
        let r = self.canvas_rect(canvas_size);
        let full = |texture, rect| DrawItem { texture, rect, crop: Crop::default(), opacity: 1.0, filters: Default::default(), xform: Default::default(), mask: None, lut: None };
        let mut items = match preview {
            // Modo estudio: lo que se edita a la izquierda; el directo a la derecha, con un
            // marco rojo para no confundirlos.
            Some(p) => {
                let pr = self.program_rect(canvas_size);
                let t = 3.0;
                let mut v = vec![full(p, r), full(engine.canvas(), pr)];
                for edge in [
                    Rect { x: pr.x - t, y: pr.y - t, w: pr.w + 2.0 * t, h: t },
                    Rect { x: pr.x - t, y: pr.y + pr.h, w: pr.w + 2.0 * t, h: t },
                    Rect { x: pr.x - t, y: pr.y, w: t, h: pr.h },
                    Rect { x: pr.x + pr.w, y: pr.y, w: t, h: pr.h },
                ] {
                    v.push(full(self.outline.clone(), edge));
                }
                v
            }
            None => vec![full(vertical.map_or_else(|| engine.canvas(), |(t, _)| t), r)],
        };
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
                    // El contorno gira con el elemento, alrededor de su centro.
                    let xform = crate::compositor::Xform { rotation: it.rotation, pivot: Some((x + w / 2.0, y + h / 2.0)), ..Default::default() };
                    items.push(DrawItem { texture: self.outline.clone(), rect, crop: Crop::default(), opacity: 1.0, filters: Default::default(), xform, mask: None, lut: None });
                }
            }
        }
        let rtv = self.rtv.clone().unwrap();
        self.comp.render_to(&rtv, size.0, size.1, &items, self.clear)?;
        unsafe {
            let _ = self.swapchain.Present(0, DXGI_PRESENT(0));
        }
        Ok(())
    }

    /// Elemento visible bajo el ratón (el de más arriba) y si se pulsó su tirador.
    fn hit(&self, engine: &Engine, cx: f32, cy: f32) -> Option<(usize, DragMode)> {
        let cfg = engine.config();
        let scene = cfg.scene(&cfg.current_scene)?;
        let handle = 14.0 * engine.edit_canvas_size().0 as f32 / self.canvas_rect(engine.edit_canvas_size()).w;
        if let Some(sel) = self.selected
            && let Some(it) = scene.items.get(sel)
            && (cx - (it.x + it.w)).abs() < handle
            && (cy - (it.y + it.h)).abs() < handle
        {
            return Some((sel, DragMode::Resize));
        }
        scene.items.iter().enumerate().rev().find(|(_, it)| it.visible && cx >= it.x && cx <= it.x + it.w && cy >= it.y && cy <= it.y + it.h).map(|(i, _)| (i, DragMode::Move))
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
    /// Proyectores abiertos: el directo a pantalla completa en otro monitor o en una ventana.
    projectors: Vec<Preview>,
    font: HFONT,
    scale: f32,
    updating: bool,
    audio_rows: usize,
    last_status: Instant,
    keys_hwnd: Option<HWND>,
    settings_hwnd: Option<HWND>,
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
    /// Ancho de la lista de chat con el que se calcularon los altos de sus líneas.
    chat_w: Cell<i32>,
    /// Línea de chat que se está añadiendo (para WM_MEASUREITEM).
    chat_pending: RefCell<String>,
    /// Entradas del mezclador que no caben en su panel.
    mixer_hidden: Cell<usize>,
    /// Tamaño del lienzo que se editaba en la última colocación (al pasar a una escena
    /// vertical la vista previa cambia de forma).
    edit_canvas: Cell<(u32, u32)>,
    cpu: RefCell<CpuMeter>,
    /// Grabar o parar en marcha en otro hilo: encender el codificador o cerrar el MP4
    /// tarda, y la ventana no debe quedarse congelada mientras tanto.
    record_job: Option<RecordJob>,
    /// Iniciar sesión y escribir en el chat (en su hilo).
    chat_out: crate::chat_send::ChatSender,
}

struct PanelDrag {
    panel: Panel,
    from: (i32, i32),
    /// Se ha movido lo bastante para que cuente como arrastrar (y no como clic).
    active: bool,
    target: Option<(panels::Drop, RECT)>,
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

const UPDATE_EVERY: std::time::Duration = std::time::Duration::from_secs(6 * 3600);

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
        let lv = child(h, WC_LISTVIEWW, "", WINDOW_STYLE(LVS_REPORT | LVS_NOCOLUMNHEADER | LVS_SINGLESEL | LVS_SHOWSELALWAYS), ID_SOURCES);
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
        }
        theme::button(h, "Iniciar emisión", ID_STREAM, Style::Primary, Some(theme::ICON_STREAM));
        theme::button(h, "Grabar", ID_RECORD, Style::Record, Some(theme::ICON_RECORD));
        theme::button(h, "Claves y destinos", ID_KEYS, Style::Neutral, Some(theme::ICON_KEY));
        theme::button(h, "Ajustes", ID_CONFIG, Style::Neutral, Some(theme::ICON_SETTINGS));
        theme::button(h, "Recargar", ID_RELOAD, Style::Neutral, Some(theme::ICON_RELOAD));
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
            let cue: Vec<u16> = "Escribe en el chat y pulsa Intro…".encode_utf16().chain([0]).collect();
            SendMessageW(input, EM_SETCUEBANNER, Some(WPARAM(1)), Some(LPARAM(cue.as_ptr() as isize)));
            let _ = windows::Win32::UI::Shell::SetWindowSubclass(input, Some(chat_input_proc), 1, 0);
        }
        self.rebuild_audio();
        self.apply_font();
    }

    fn rebuild_audio(&mut self) {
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
            // SS_RIGHT | SS_CENTERIMAGE.
            child(self.hwnd, w!("STATIC"), &db_text(input.gain_db), WINDOW_STYLE(0x2 | 0x200), ID_AUDIO_DB + i);
            let mute = theme::button(self.hwnd, "", ID_AUDIO_MUTE + i, Style::Mute, None);
            theme::set_on(mute, input.muted);
        }
        self.audio_rows = cfg.audio.inputs.len();
        self.apply_font();
        self.layout();
    }

    /// Movimiento del deslizador de volumen de una entrada.
    fn on_fader(&mut self, fader: HWND, code: usize) {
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
    fn redraw_audio_labels(&self) {
        for i in 0..self.audio_rows as i32 {
            unsafe {
                let _ = InvalidateRect(Some(item(self.hwnd, ID_AUDIO_LABEL + i)), None, false);
            }
        }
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

    fn geometry(&self) -> panels::Geo {
        let (w, h) = self.client();
        let m = panels::Metrics {
            gap: self.px(8),
            status_h: self.px(STATUS_H),
            side: self.px(self.ui.side),
            bottom: self.px(self.ui.bottom),
            min_side: self.px(250),
            min_view_w: self.px(420),
            min_bottom: self.px(140),
            min_view_h: self.px(260),
            min_panel_h: self.px(90),
            min_panel_w: self.px(200),
        };
        panels::geometry(w, h, &self.ui.panels, &m)
    }

    /// La vista previa dentro de su sitio, con la proporción del lienzo.
    fn preview_rect(&self, geo: &panels::Geo) -> RECT {
        fit_aspect(geo.view, self.engine.edit_canvas_size())
    }

    fn split_at(&self, x: i32, y: i32) -> Option<Split> {
        self.geometry().splits.iter().find(|(_, r)| contains(r, x, y)).map(|(s, _)| *s)
    }

    /// Panel cuyo título está en (x, y): por ahí se arrastra y se abre su menú.
    fn header_at(&self, x: i32, y: i32) -> Option<Panel> {
        let head = self.px(theme::HEADER);
        self.geometry().panels.iter().find(|(_, r)| contains(&RECT { bottom: r.top + head, ..*r }, x, y)).map(|(p, _)| *p)
    }

    fn drag_split(&mut self, split: Split, x: i32, y: i32) {
        let geo = self.geometry();
        let (w, h) = self.client();
        let g = self.px(8);
        let logical = |v: i32| (v as f32 / self.scale).round() as i32;
        match split {
            Split::Side => self.ui.side = logical(if self.ui.panels.column_left { x } else { w - x }),
            Split::Bottom => self.ui.bottom = logical(h - self.px(STATUS_H) - y),
            Split::Column(i) => {
                let Some(col) = geo.column else { return };
                let mut cuts = panels::cuts_of(&geo, &self.ui.panels.column, col, false, g);
                set_cut(&mut cuts, i, (y - col.top) as f32 / (col.bottom - col.top).max(1) as f32);
                self.ui.panels.column_cuts = cuts;
            }
            Split::Row(i) => {
                let Some(st) = geo.strip else { return };
                let mut cuts = panels::cuts_of(&geo, &self.ui.panels.bottom, st, true, g);
                set_cut(&mut cuts, i, (x - st.left) as f32 / (st.right - st.left).max(1) as f32);
                self.ui.panels.bottom_cuts = cuts;
            }
        }
        self.layout();
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    /// Al soltar: lo que se guarda es lo que se ve (ya ajustado a los mínimos).
    fn end_split_drag(&mut self, split: Split) {
        let geo = self.geometry();
        let (w, h) = self.client();
        let logical = |v: i32| (v as f32 / self.scale).round() as i32;
        let g = self.px(8);
        if let Some(col) = geo.column {
            self.ui.side = logical(if self.ui.panels.column_left { col.right + g / 2 } else { w - col.left + g / 2 });
            self.ui.panels.column_cuts = panels::cuts_of(&geo, &self.ui.panels.column, col, false, g);
        }
        if let Some(st) = geo.strip {
            self.ui.bottom = logical(h - self.px(STATUS_H) - st.top + g / 2);
            // La franja sigue a la columna hasta que se mueve a mano uno de sus huecos.
            if matches!(split, Split::Row(_)) {
                self.ui.panels.bottom_cuts = panels::cuts_of(&geo, &self.ui.panels.bottom, st, true, g);
            }
        }
        self.ui.save();
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn drag_panel(&mut self, x: i32, y: i32) {
        let geo = self.geometry();
        let threshold = self.px(6);
        let arr = self.ui.panels.clone();
        let bar = self.px(2);
        let Some(d) = self.panel_drag.as_mut() else { return };
        if !d.active && (x - d.from.0).abs().max((y - d.from.1).abs()) < threshold {
            return;
        }
        d.active = true;
        d.target = panels::drop_at(&geo, &arr, x, y, bar);
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    /// Cambia el reparto de paneles, lo guarda y lo aplica.
    fn set_panels(&mut self, f: impl FnOnce(&mut Arrangement)) {
        f(&mut self.ui.panels);
        self.ui.panels.normalize();
        self.ui.save();
        self.layout();
        // Cada control cambia de sitio: se repinta todo, también los hijos.
        unsafe {
            let _ = RedrawWindow(Some(self.hwnd), None, None, RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN | RDW_UPDATENOW);
        }
    }

    fn layout(&self) {
        let geo = self.geometry();
        let (w, _) = self.client();
        // SWP_NOCOPYBITS: al mover un control, Windows copia sus píxeles del sitio viejo, y si
        // otro panel ya se había movido allí, el control enseña lo del otro (la lista de
        // fuentes dentro del chat). Así se repinta en su sitio nuevo.
        let mv = |id: i32, r: RECT| unsafe {
            let flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOCOPYBITS;
            let _ = SetWindowPos(item(self.hwnd, id), None, r.left, r.top, (r.right - r.left).max(1), (r.bottom - r.top).max(1), flags);
        };
        let show = |id: i32, on: bool| unsafe {
            let _ = ShowWindow(item(self.hwnd, id), if on { SW_SHOWNA } else { SW_HIDE });
        };
        if let Some(p) = &self.preview {
            let r = inset(self.preview_rect(&geo), 1, 1, 1, 1);
            unsafe {
                let _ = MoveWindow(p.hwnd, r.left, r.top, (r.right - r.left).max(1), (r.bottom - r.top).max(1), true);
            }
        }
        let body = |r: RECT| inset(r, self.px(6), self.px(theme::HEADER), self.px(6), self.px(6));
        // Los paneles ocultos se quedan donde estaban, sin verse.
        for (panel, ids) in [(Panel::Scenes, &[ID_SCENES][..]), (Panel::Sources, &[ID_SOURCES]), (Panel::Chat, &[ID_CHAT, ID_CHAT_INPUT]), (Panel::Controls, &CONTROL_IDS)] {
            let r = geo.rect(panel);
            for id in ids {
                show(*id, r.is_some());
            }
            if let Some(r) = r
                && panel != Panel::Controls
            {
                mv(ids[0], body(r));
            }
        }
        // El chat deja abajo la caja para escribir.
        if let Some(r) = geo.rect(Panel::Chat) {
            let b = body(r);
            let ih = self.px(28);
            mv(ID_CHAT, RECT { bottom: (b.bottom - ih - self.px(6)).max(b.top + 1), ..b });
            mv(ID_CHAT_INPUT, RECT { top: b.bottom - ih, ..b });
        }
        unsafe {
            SendMessageW(item(self.hwnd, ID_SOURCES), LVM_SETCOLUMNWIDTH, Some(WPARAM(0)), Some(LPARAM(-2)));
        }
        let mixer = geo.rect(Panel::Mixer);
        // Mezclador, como en OBS: nombre, medidor con el deslizador de volumen debajo, dB y
        // silencio. Si no caben todas las filas se reparten en columnas; si aun así no caben,
        // las que sobran se ocultan.
        let m = inset(body(mixer.unwrap_or_default()), self.px(6), 0, self.px(6), 0);
        // Estrecho (en la columna): cada entrada en dos líneas, el nombre arriba y el
        // medidor con el deslizador debajo, a todo lo ancho.
        let compact = m.right - m.left < self.px(430);
        let (row, gap, col_gap) = (self.px(if compact { 62 } else { 34 }), self.px(6), self.px(24));
        let n = self.audio_rows as i32;
        let fit_rows = ((m.bottom - m.top + self.px(4) + gap) / (row + gap)).max(1);
        let max_cols = ((m.right - m.left + col_gap) / (self.px(430) + col_gap)).max(1);
        let cols = ((n + fit_rows - 1) / fit_rows).clamp(1, max_cols);
        let per_col = ((n + cols - 1) / cols).max(1);
        let col_w = (m.right - m.left - (cols - 1) * col_gap) / cols;
        let mut hidden = 0;
        for i in 0..n {
            let (c, r) = (i / per_col, i % per_col);
            let fits = r < fit_rows && mixer.is_some();
            hidden += usize::from(!fits && mixer.is_some());
            for base in AUDIO_PARTS {
                unsafe {
                    let _ = ShowWindow(item(self.hwnd, base + i), if fits { SW_SHOWNA } else { SW_HIDE });
                }
            }
            let (x0, y) = (m.left + c * (col_w + col_gap), m.top + r * (row + gap));
            let x1 = x0 + col_w;
            let (mute_w, db_w) = (self.px(112), self.px(62));
            if compact {
                let line = self.px(30);
                let db_x = x1 - mute_w - db_w - self.px(4);
                mv(ID_AUDIO_LABEL + i, RECT { left: x0, top: y, right: db_x - self.px(4), bottom: y + line });
                mv(ID_AUDIO_DB + i, RECT { left: db_x, top: y, right: db_x + db_w, bottom: y + line });
                mv(ID_AUDIO_MUTE + i, RECT { left: x1 - mute_w, top: y + self.px(1), right: x1, bottom: y + line - self.px(1) });
                mv(ID_AUDIO_METER + i, RECT { left: x0, top: y + line + self.px(4), right: x1, bottom: y + line + self.px(12) });
                mv(ID_AUDIO_FADER + i, RECT { left: x0, top: y + line + self.px(14), right: x1, bottom: y + line + self.px(30) });
                continue;
            }
            let label_w = self.px(150).min(col_w / 3);
            mv(ID_AUDIO_LABEL + i, RECT { left: x0, top: y, right: x0 + label_w, bottom: y + row });
            let (mx0, mx1) = (x0 + label_w + self.px(8), x1 - mute_w - db_w - self.px(14));
            mv(ID_AUDIO_METER + i, RECT { left: mx0, top: y + self.px(5), right: mx1, bottom: y + self.px(13) });
            mv(ID_AUDIO_FADER + i, RECT { left: mx0, top: y + self.px(16), right: mx1, bottom: y + self.px(32) });
            mv(ID_AUDIO_DB + i, RECT { left: mx1 + self.px(4), top: y, right: mx1 + self.px(4) + db_w, bottom: y + row });
            mv(ID_AUDIO_MUTE + i, RECT { left: x1 - mute_w, top: y + self.px(1), right: x1, bottom: y + row - self.px(1) });
        }
        // Al mover filas de sitio pueden quedar restos de texto: se repinta el panel entero.
        if let Some(mixer) = mixer {
            unsafe {
                let _ = RedrawWindow(Some(self.hwnd), Some(&mixer), None, RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN);
            }
        }
        self.mixer_hidden.set(hidden);
        // Botones de emisión: tres filas que se encogen si el panel es bajo.
        let c = inset(body(geo.rect(Panel::Controls).unwrap_or_default()), self.px(4), 0, self.px(4), 0);
        let gap = self.px(8);
        let bh = ((c.bottom - c.top - 2 * gap) / 3).clamp(self.px(26), self.px(42));
        let cw = c.right - c.left;
        let row2 = c.top + bh + gap;
        let row3 = row2 + bh + gap;
        mv(ID_STREAM, RECT { bottom: c.top + bh, ..c });
        mv(ID_RECORD, RECT { left: c.left, top: row2, right: c.left + cw / 2 - gap / 2, bottom: row2 + bh });
        mv(ID_KEYS, RECT { left: c.left + cw / 2 + gap / 2, top: row2, right: c.right, bottom: row2 + bh });
        mv(ID_CONFIG, RECT { left: c.left, top: row3, right: c.left + cw * 3 / 5 - gap / 2, bottom: row3 + bh });
        mv(ID_RELOAD, RECT { left: c.left + cw * 3 / 5 + gap / 2, top: row3, right: c.right, bottom: row3 + bh });
        // Barra de estado, con el botón de actualizar a la derecha si hay versión nueva.
        let st = geo.status;
        let up_w = self.px(210);
        let up_visible = unsafe { IsWindowVisible(item(self.hwnd, ID_UPDATE)) }.as_bool();
        mv(ID_STATUS, RECT { left: self.px(12), top: st.top, right: w - self.px(12) - if up_visible { up_w + self.px(10) } else { 0 }, bottom: st.bottom });
        mv(ID_UPDATE, RECT { left: w - self.px(12) - up_w, top: st.top + self.px(3), right: w - self.px(12), bottom: st.bottom - self.px(3) });
        // Si cambia el ancho del chat, los mensajes ocupan otras líneas: se vuelven a medir.
        let chat = body(geo.rect(Panel::Chat).unwrap_or_default());
        let chat_w = chat.right - chat.left;
        if chat_w > 0 && chat_w != self.chat_w.get() {
            self.chat_w.set(chat_w);
            self.remeasure_chat();
        }
    }

    fn add_chat_line(&self, line: &str) {
        let list = item(self.hwnd, ID_CHAT);
        *self.chat_pending.borrow_mut() = line.to_owned();
        let t = wide(line);
        unsafe {
            SendMessageW(list, LB_ADDSTRING, None, Some(LPARAM(t.as_ptr() as isize)));
        }
    }

    fn remeasure_chat(&self) {
        let list = item(self.hwnd, ID_CHAT);
        let n = unsafe { SendMessageW(list, LB_GETCOUNT, None, None) }.0.max(0) as usize;
        let lines: Vec<String> = (0..n).map(|i| list_text(list, i)).collect();
        unsafe {
            SendMessageW(list, WM_SETREDRAW, Some(WPARAM(0)), None);
            SendMessageW(list, LB_RESETCONTENT, None, None);
        }
        for l in &lines {
            self.add_chat_line(l);
        }
        unsafe {
            SendMessageW(list, LB_SETTOPINDEX, Some(WPARAM(n.saturating_sub(1))), None);
            SendMessageW(list, WM_SETREDRAW, Some(WPARAM(1)), None);
            let _ = InvalidateRect(Some(list), None, true);
        }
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
                theme::draw_audio_label(dis, self.engine.config().audio.inputs.get(i).is_some_and(|a| a.monitor && (a.kind != crate::config::AudioKind::Desktop || desktop_ok)));
            }
            ODT_STATIC => theme::draw_status(dis),
            ODT_LISTBOX if dis.itemID != u32::MAX => {
                let text = list_text(dis.hwndItem, dis.itemID as usize);
                if dis.CtlID as i32 == ID_SCENES {
                    let hotkey = self.hotkey_for(&crate::hotkeys::HotkeyAction::Scene { scene: text.clone() });
                    // Las verticales llevan «9:16» (y un punto la que sale en vertical).
                    let cfg = self.engine.config();
                    let tag = cfg.is_vertical(&text).then(|| if cfg.vertical_program() == Some(text.as_str()) { "● 9:16" } else { "9:16" });
                    let right = match (tag, hotkey.as_deref()) {
                        (Some(t), Some(k)) => Some(format!("{t} · {k}")),
                        (Some(t), None) => Some(t.to_owned()),
                        (None, k) => k.map(str::to_owned),
                    };
                    theme::draw_scene(dis, &text, right.as_deref());
                } else {
                    theme::draw_chat(dis, &text);
                }
            }
            _ => {}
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
            (None, None) => "clic derecho para poner tus canales",
        };
        let dests: Vec<&str> = cfg.destinations.iter().filter(|d| d.enabled).map(|d| d.name.as_str()).collect();
        let dest_hint = if dests.is_empty() { "ningún destino activo".to_owned() } else { format!("a {}", dests.join(" · ")) };
        let hidden = self.mixer_hidden.get();
        let mixer_hint = if hidden > 0 { format!("{hidden} sin sitio: agranda el panel") } else { "clic en un nombre para ajustarlo".to_owned() };
        theme::buffered(hdc, RECT { left: 0, top: 0, right: w, bottom: h }, |dc, r| {
            theme::fill(dc, r, theme::BG);
            theme::round(dc, self.preview_rect(&geo), 2, theme::PREVIEW_BG, Some(theme::BORDER));
            for (panel, r) in &geo.panels {
                let hint = match panel {
                    Panel::Scenes => "clic derecho para editar",
                    Panel::Sources => "arrastra · Alt recorta · clic derecho",
                    Panel::Chat => chat_hint,
                    Panel::Mixer => &mixer_hint,
                    Panel::Controls => &dest_hint,
                };
                theme::card(dc, *r, panel.title(), hint);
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
                    let state =
                        LVITEMW { stateMask: LVIS_STATEIMAGEMASK, state: LIST_VIEW_ITEM_STATE_FLAGS(((if it.visible { 2 } else { 1 }) << 12) as u32), ..Default::default() };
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
                ID_RECORD => self.toggle_record(false)?,
                ID_CHAT_SEND => self.send_chat(),
                ID_KEYS => self.open_keys(),
                ID_UPDATE => self.start_update(),
                ID_CONFIG => self.open_settings(),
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
                    self.audio_menu((id - ID_AUDIO_LABEL) as usize, (pt.x, pt.y));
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
        // Los proyectores cerrados (Esc, clic derecho) ya no son ventanas.
        self.projectors.retain(|p| unsafe { IsWindow(Some(p.hwnd)) }.as_bool());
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
        self.sync_hotkeys();
        // Mientras se prepara la grabación el motor está ocupado arrancando el codificador:
        // la barra de estado espera para no bloquear la ventana.
        if self.last_status.elapsed().as_millis() >= 500 && self.record_job.is_none() {
            self.last_status = Instant::now();
            self.update_status();
        }
    }

    fn pump_chat(&mut self) {
        let list = item(self.hwnd, ID_CHAT);
        let mut added = false;
        // Lo que llega del chat va también al chat en pantalla; los avisos de escribir, no.
        let mut events: Vec<(crate::chat::ChatEvent, bool)> = Vec::new();
        if let Some(chat) = &self.chat {
            events.extend(chat.rx.try_iter().map(|e| (e, true)));
        }
        events.extend(self.chat_out.rx.try_iter().map(|e| (e, false)));
        for (ev, publish) in events {
            use crate::chat::{ChatEvent, Platform};
            // Las alertas (también los seguidores de Twitch, que llegan por la sesión) van siempre.
            if (publish || matches!(ev, ChatEvent::Alert { .. }))
                && let Some(o) = &self.overlay
            {
                o.publish(&ev);
            }
            let tag = |p: Platform| if p == Platform::Twitch { "Twitch" } else { "Kick" };
            let line = match ev {
                ChatEvent::Message { platform, user, color, text, .. } => theme::chat_encode(if platform == Platform::Twitch { 'T' } else { 'K' }, color.as_deref(), &user, &text),
                ChatEvent::Status { platform, text } => theme::chat_encode('S', None, "", &format!("{} {text}", tag(platform))),
                ChatEvent::Alert { platform, event, user, meta, .. } => theme::chat_encode('S', None, "", &format!("★ {} {}", tag(platform), alert_text(&event, &user, &meta))),
            };
            self.add_chat_line(&line);
            unsafe {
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
        let mut parts = if e.studio_mode() {
            vec![format!("MODO ESTUDIO · en directo: {} · vista previa: {}", e.program_scene(), e.current_scene()), format!("{:.0} fps", st.fps)]
        } else {
            vec![format!("Escena: {}", e.current_scene()), format!("{:.0} fps", st.fps)]
        };
        if let Some(cpu) = self.cpu.borrow_mut().sample() {
            parts.push(format!("CPU {cpu:.1} %"));
        }
        if let Some(since) = e.stream_since() {
            let s = since.elapsed().as_secs();
            parts.push(format!("EN DIRECTO {:02}:{:02}:{:02}{}", s / 3600, s / 60 % 60, s % 60, if e.is_streaming_vertical() { " + 9:16" } else { "" }));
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
            if st.video_kbps > 0 && st.video_kbps < st.video_target_kbps {
                parts.push(format!("conexión lenta: vídeo a {} de {} kbps", st.video_kbps, st.video_target_kbps));
            } else if st.video_kbps > 0 {
                parts.push(format!("vídeo {} kbps", st.video_kbps));
            }
        }
        if e.is_replay_active() {
            parts.push("REPETICIÓN lista".into());
        }
        if let Some(d) = e.record_duration() {
            let s = d.as_secs();
            let what = if e.is_recording_paused() { "GRABACIÓN EN PAUSA" } else { "GRABANDO" };
            parts.push(format!("{what} {:02}:{:02}", s / 60, s % 60));
        }
        if let Some(sel) = self.preview.as_ref().and_then(|p| p.selected) {
            let cfg = e.config();
            if let Some(it) = cfg.scene(&cfg.current_scene).and_then(|s| s.items.get(sel))
                && let Some(err) = e.source_error(&it.source)
            {
                parts.push(format!("«{}» no se ve: {err}", it.source));
            }
        }
        for e in &self.hotkey_errors {
            parts.push(e.clone());
        }
        if st.encoder_dropped > 0 {
            parts.push(format!("{} frames perdidos en el codificador", st.encoder_dropped));
        }
        match &*self.update.lock() {
            UpdateState::Working(m) => parts.push(format!("Actualizando: {m}")),
            UpdateState::Ready(tag, _) if e.is_streaming() || e.is_recording() => parts.push(format!("{tag} lista: se instalará al terminar la emisión y la grabación")),
            UpdateState::Failed(m) => parts.push(format!("No se pudo actualizar: {m}")),
            _ => {}
        }
        set_text(item(self.hwnd, ID_STATUS), &parts.join(theme::STATUS_SEP));
        self.update_buttons();
    }

    /// Texto, color e icono de Emitir y Grabar según el estado del motor.
    fn update_buttons(&self) {
        let e = &self.engine;
        let (stream, record) = (item(self.hwnd, ID_STREAM), item(self.hwnd, ID_RECORD));
        let live = e.is_streaming();
        set_text(stream, if live { "Terminar emisión" } else { "Iniciar emisión" });
        theme::set_style(stream, if live { Style::Danger } else { Style::Primary });
        theme::set_icon(stream, Some(if live { theme::ICON_STOP } else { theme::ICON_STREAM }));
        if let Some(job) = &self.record_job {
            set_text(record, if job.starting { "Preparando grabación…" } else { "Guardando grabación…" });
            unsafe {
                let _ = EnableWindow(record, false);
            }
            return;
        }
        unsafe {
            let _ = EnableWindow(record, true);
        }
        let rec = e.is_recording();
        set_text(record, if rec { "Parar grabación" } else { "Grabar" });
        theme::set_style(record, if rec { Style::Danger } else { Style::Record });
        theme::set_icon(record, Some(if rec { theme::ICON_STOP } else { theme::ICON_RECORD }));
    }

    /// Grabar o parar en un hilo aparte; el botón queda desactivado hasta que termina.
    fn toggle_record(&mut self, from_hotkey: bool) -> Result<()> {
        if self.record_job.is_some() {
            return Ok(()); // ya hay uno en marcha: no se pulsa dos veces
        }
        let engine = self.engine.clone();
        let starting = !engine.is_recording();
        let thread = std::thread::Builder::new().name("grabar".into()).spawn(move || if starting { engine.start_recording().map(Some) } else { Ok(engine.stop_recording()) })?;
        self.record_job = Some(RecordJob { starting, from_hotkey, thread });
        let record = item(self.hwnd, ID_RECORD);
        set_text(record, if starting { "Preparando grabación…" } else { "Guardando grabación…" });
        unsafe {
            let _ = EnableWindow(record, false);
        }
        Ok(())
    }

    /// Recoge el resultado del hilo de grabar o parar.
    fn finish_record_job(&mut self) {
        let Some(job) = self.record_job.take() else { return };
        let result = job.thread.join().unwrap_or_else(|_| Err(anyhow::anyhow!("el hilo de grabación falló")));
        match result {
            Ok(Some(p)) if !job.starting => self.flash(&format!("Grabación guardada en {p}")),
            Ok(_) => {}
            Err(e) if job.from_hotkey => self.flash(&format!("Grabar: {e:#}")),
            Err(e) => message_box(self.hwnd, &format!("{e:#}")),
        }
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
        // Todo se coloca en coordenadas del área cliente; la ventana se agranda después para
        // incluir el borde y la barra de título (antes se cortaban el texto y el botón).
        let (pad, gap, field) = (self.px(16), self.px(8), self.px(26));
        let (cw, label_w) = (self.px(660), self.px(170));
        let intro_h = self.px(40);
        let row_h = 2 * field + gap + self.px(14);
        let ch = pad + intro_h + gap + rows * row_h + self.px(32) + pad;
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU;
        let mut outer = RECT { left: 0, top: 0, right: cw, bottom: ch };
        unsafe {
            let _ = AdjustWindowRectEx(&mut outer, style, false, WS_EX_DLGMODALFRAME);
        }
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_DLGMODALFRAME,
                w!("NoOBSKeys"),
                w!("Claves y destinos"),
                style | WS_VISIBLE,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                outer.right - outer.left,
                outer.bottom - outer.top,
                Some(self.hwnd),
                None,
                GetModuleHandleW(None).ok().map(|m| HINSTANCE(m.0)),
                None,
            )
            .unwrap_or_default();
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, self as *mut App as isize);
            let secrets = Secrets::load().unwrap_or_default();
            let mk = |class: PCWSTR, text: &str, style: WINDOW_STYLE, id: i32, x: i32, y: i32, w: i32, h: i32| {
                let c = child(hwnd, class, text, style, id);
                let _ = MoveWindow(c, x, y, w, h, true);
                c
            };
            mk(
                w!("STATIC"),
                "Las claves se guardan cifradas con tu usuario de Windows y nunca se muestran. Deja un campo de clave vacío para no cambiarla. «9:16»: ese destino recibe la emisión vertical.",
                WINDOW_STYLE(0),
                0,
                pad,
                pad,
                cw - 2 * pad,
                intro_h,
            );
            let fx = pad + label_w + gap;
            let fw = cw - fx - pad;
            for (i, d) in cfg.destinations.iter().enumerate() {
                let i = i as i32;
                let y = pad + intro_h + gap + i * row_h;
                let on = theme::button(hwnd, &d.name, ID_KEY_ON + i, Style::Toggle, None);
                let _ = MoveWindow(on, pad, y, label_w, field, true);
                theme::set_on(on, d.enabled);
                // A la derecha: si recibe la emisión vertical, y quitar el destino.
                let side = self.px(84);
                theme::dark_edit(mk(w!("EDIT"), &d.url, WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32), ID_KEY_URL + i, fx, y, fw - side - gap, field));
                let vert = theme::button(hwnd, "9:16", ID_KEY_VERT + i, Style::Toggle, None);
                let _ = MoveWindow(vert, cw - pad - side, y, side, field, true);
                theme::set_on(vert, d.vertical);
                let del = theme::button(hwnd, "Quitar", ID_KEY_DEL + i, Style::Neutral, None);
                let _ = MoveWindow(del, cw - pad - side, y + field + gap, side, field, true);
                let ky = y + field + gap;
                let hint = if secrets.has(&d.name) { "Clave guardada ✓" } else { "Sin clave" };
                mk(w!("STATIC"), hint, WINDOW_STYLE(0x200) /* SS_CENTERIMAGE */, 0, pad + self.px(46), ky, label_w - self.px(46), field);
                let key = mk(w!("EDIT"), "", WS_BORDER | WINDOW_STYLE((ES_PASSWORD | ES_AUTOHSCROLL) as u32), ID_KEY_EDIT + i, fx, ky, fw - side - gap, field);
                theme::dark_edit(key);
                let cue: Vec<u16> = if secrets.has(&d.name) { "escribe otra clave para cambiarla" } else { "pega aquí la clave de emisión" }.encode_utf16().chain([0]).collect();
                SendMessageW(key, EM_SETCUEBANNER, Some(WPARAM(1)), Some(LPARAM(cue.as_ptr() as isize)));
            }
            let by = ch - pad - self.px(32);
            let add = theme::button(hwnd, "Añadir destino…", ID_KEY_ADD, Style::Neutral, None);
            let _ = MoveWindow(add, pad, by, self.px(170), self.px(32), true);
            let save = theme::button(hwnd, "Guardar", ID_KEY_SAVE, Style::Primary, None);
            let _ = MoveWindow(save, cw - pad - self.px(232), by, self.px(112), self.px(32), true);
            let cancel = theme::button(hwnd, "Cancelar", ID_KEY_CANCEL, Style::Neutral, None);
            let _ = MoveWindow(cancel, cw - pad - self.px(112), by, self.px(112), self.px(32), true);
            theme::dark_window(hwnd);
            let _ = EnumChildWindows(Some(hwnd), Some(set_font_proc), LPARAM(self.font.0 as isize));
            self.keys_hwnd = Some(hwnd);
        }
    }

    /// Trae el montaje de OBS (escenas, fuentes, audio, destinos y vídeo), preguntando antes.
    /// `first_run`: es la primera vez que se abre NoOBS (aún no hay nada que perder).
    fn import_obs(&mut self, first_run: bool) {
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

    fn open_settings(&mut self) {
        if let Some(h) = self.settings_hwnd {
            unsafe {
                let _ = SetForegroundWindow(h);
            }
            return;
        }
        let form = crate::settings::Form::of(&self.engine.config());
        let (pad, gap, field) = (self.px(16), self.px(8), self.px(26));
        let (cw, label_w) = (self.px(600), self.px(230));
        let fx = pad + label_w + gap;
        let fw = cw - fx - pad;
        // Filas: (título de sección | etiqueta + campo | interruptor).
        enum Row<'a> {
            Section(&'a str),
            Field(&'a str, i32, &'a str, &'a str),
            Toggle(&'a str, i32, bool),
            Folder(&'a str),
        }
        let rows = [
            Row::Section("VÍDEO"),
            Row::Field("Resolución del lienzo", ID_SET_RES, &form.resolution, "1920x1080, 1280x720…"),
            Row::Field("Fotogramas por segundo", ID_SET_FPS, &form.fps, "30 o 60"),
            Row::Field("Bitrate de vídeo (kbps)", ID_SET_VKBPS, &form.video_kbps, "Twitch admite hasta 6000"),
            Row::Toggle("Bajar el bitrate si la conexión no da abasto", ID_SET_ADAPTIVE, form.adaptive),
            Row::Field("Transición entre escenas (ms)", ID_SET_FADE, &form.transition_ms, "0 = corte seco"),
            Row::Section("EMISIÓN VERTICAL (9:16)"),
            Row::Field("Resolución vertical", ID_SET_VRES, &form.vertical_resolution, "1080x1920"),
            Row::Field("Bitrate vertical (kbps)", ID_SET_VKBPS2, &form.vertical_kbps, "se suma a la subida"),
            Row::Section("AUDIO"),
            Row::Field("Bitrate de audio (kbps)", ID_SET_AKBPS, &form.audio_kbps, "160 está bien"),
            Row::Section("GRABACIÓN"),
            Row::Folder(&form.folder),
            Row::Field("Repetición instantánea (s)", ID_SET_REPLAY, &form.replay_secs, "segundos que guarda"),
            Row::Toggle("Activar la repetición al empezar a emitir", ID_SET_REPLAY_AUTO, form.replay_with_stream),
        ];
        let section_h = self.px(30);
        let row_h = |r: &Row| match r {
            Row::Section(_) => section_h,
            _ => field + gap,
        };
        let me = self as *mut App as isize;
        let note_h = self.px(36);
        let ch = pad + rows.iter().map(row_h).sum::<i32>() + note_h + gap + self.px(32) + pad;
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU;
        let mut outer = RECT { left: 0, top: 0, right: cw, bottom: ch };
        unsafe {
            let _ = AdjustWindowRectEx(&mut outer, style, false, WS_EX_DLGMODALFRAME);
            let hwnd = CreateWindowExW(
                WS_EX_DLGMODALFRAME,
                w!("NoOBSSettings"),
                w!("Ajustes"),
                style | WS_VISIBLE,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                outer.right - outer.left,
                outer.bottom - outer.top,
                Some(self.hwnd),
                None,
                GetModuleHandleW(None).ok().map(|m| HINSTANCE(m.0)),
                None,
            )
            .unwrap_or_default();
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, me);
            let place = |c: HWND, x: i32, y: i32, w: i32, h: i32| {
                let _ = MoveWindow(c, x, y, w, h, true);
                c
            };
            let edit = |id: i32, text: &str, cue: &str, x: i32, y: i32, w: i32| {
                let e = place(child(hwnd, w!("EDIT"), text, WS_BORDER | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32), id), x, y, w, field);
                theme::dark_edit(e);
                let cue: Vec<u16> = cue.encode_utf16().chain([0]).collect();
                SendMessageW(e, EM_SETCUEBANNER, Some(WPARAM(1)), Some(LPARAM(cue.as_ptr() as isize)));
            };
            // SS_CENTERIMAGE: texto centrado en vertical con el campo de al lado.
            let label = |text: &str, y: i32| place(child(hwnd, w!("STATIC"), text, WINDOW_STYLE(0x200), 0), pad, y, label_w, field);
            let mut y = pad;
            for row in &rows {
                match row {
                    Row::Section(t) => {
                        place(child(hwnd, w!("STATIC"), t, WINDOW_STYLE(0x200), 0), pad, y + self.px(4), cw - 2 * pad, self.px(22));
                    }
                    Row::Field(l, id, v, cue) => {
                        label(l, y);
                        edit(*id, v, cue, fx, y, fw);
                    }
                    Row::Toggle(l, id, on) => {
                        let t = place(theme::button(hwnd, l, *id, Style::Toggle, None), pad, y, cw - 2 * pad, field);
                        theme::set_on(t, *on);
                    }
                    Row::Folder(v) => {
                        label("Carpeta de las grabaciones", y);
                        let bw = self.px(96);
                        edit(ID_SET_FOLDER, v, "", fx, y, fw - bw - gap);
                        place(theme::button(hwnd, "Elegir…", ID_SET_BROWSE, Style::Neutral, None), cw - pad - bw, y, bw, field);
                    }
                }
                y += row_h(row);
            }
            place(
                child(hwnd, w!("STATIC"), "Los cambios de vídeo y audio cuentan desde la próxima emisión o grabación. La resolución necesita reiniciar NoOBS.", WINDOW_STYLE(0), 0),
                pad,
                y,
                cw - 2 * pad,
                note_h,
            );
            let by = ch - pad - self.px(32);
            place(theme::button(hwnd, "Abrir config.json", ID_SET_JSON, Style::Neutral, Some(theme::ICON_EDIT)), pad, by, self.px(170), self.px(32));
            place(theme::button(hwnd, "Guardar", ID_SET_SAVE, Style::Primary, None), cw - pad - self.px(232), by, self.px(112), self.px(32));
            place(theme::button(hwnd, "Cancelar", ID_SET_CANCEL, Style::Neutral, None), cw - pad - self.px(112), by, self.px(112), self.px(32));
            theme::dark_window(hwnd);
            let _ = EnumChildWindows(Some(hwnd), Some(set_font_proc), LPARAM(self.font.0 as isize));
            self.settings_hwnd = Some(hwnd);
        }
    }

    fn save_settings(&mut self, dlg: HWND) {
        let text = |id: i32| get_text(item(dlg, id));
        let form = crate::settings::Form {
            resolution: text(ID_SET_RES),
            fps: text(ID_SET_FPS),
            video_kbps: text(ID_SET_VKBPS),
            adaptive: theme::is_on(item(dlg, ID_SET_ADAPTIVE)),
            transition_ms: text(ID_SET_FADE),
            audio_kbps: text(ID_SET_AKBPS),
            vertical_resolution: text(ID_SET_VRES),
            vertical_kbps: text(ID_SET_VKBPS2),
            folder: text(ID_SET_FOLDER),
            replay_secs: text(ID_SET_REPLAY),
            replay_with_stream: theme::is_on(item(dlg, ID_SET_REPLAY_AUTO)),
        };
        let mut cfg = self.engine.config().clone();
        let restart = match form.apply(&mut cfg) {
            Ok(r) => r,
            Err(e) => return message_box(dlg, &format!("{e:#}")),
        };
        if let Err(e) = self.engine.update_config(|c| *c = cfg) {
            return message_box(dlg, &format!("{e:#}"));
        }
        unsafe {
            let _ = DestroyWindow(dlg);
        }
        if restart {
            if self.engine.is_streaming() || self.engine.is_recording() {
                message_box(self.hwnd, "La resolución nueva se aplicará la próxima vez que abras NoOBS.");
            } else if unsafe { MessageBoxW(Some(self.hwnd), w!("La resolución nueva necesita reiniciar NoOBS. ¿Reiniciar ahora?"), w!("NoOBS"), MB_YESNO | MB_ICONQUESTION) }
                == IDYES
                && let Ok(exe) = std::env::current_exe()
            {
                self.relaunch = Some(exe);
                unsafe {
                    let _ = DestroyWindow(self.hwnd);
                }
            }
        }
    }

    fn save_keys(&mut self, dlg: HWND) {
        match self.store_keys(dlg) {
            Ok(()) => unsafe {
                let _ = DestroyWindow(dlg);
            },
            Err(e) => message_box(dlg, &format!("{e:#}")),
        }
    }

    /// Añadir o quitar un destino: se guarda lo escrito, se cambia la lista y se vuelve a
    /// abrir la ventana con los destinos nuevos.
    fn edit_destinations(&mut self, dlg: HWND, remove: Option<usize>) {
        if let Err(e) = self.store_keys(dlg) {
            return message_box(dlg, &format!("{e:#}"));
        }
        let result: Result<bool> = (|| {
            match remove {
                Some(i) => {
                    let Some(name) = self.engine.config().destinations.get(i).map(|d| d.name.clone()) else { return Ok(false) };
                    let q = format!("¿Quitar el destino «{name}» y su clave guardada?");
                    if unsafe { MessageBoxW(Some(dlg), &HSTRING::from(q), w!("NoOBS"), MB_YESNO | MB_ICONQUESTION) } != IDYES {
                        return Ok(false);
                    }
                    self.engine.update_config(|c| {
                        c.destinations.remove(i);
                    })?;
                    let mut secrets = Secrets::load().unwrap_or_default();
                    secrets.remove(&name);
                    secrets.save()?;
                }
                None => {
                    let Some(name) = prompt(dlg, self.font, self.scale, "Nuevo destino", "Nombre del destino (TikTok, YouTube…):", "") else { return Ok(false) };
                    let name = name.trim().to_owned();
                    if name.is_empty() {
                        return Ok(false);
                    }
                    if self.engine.config().destinations.iter().any(|d| d.name.eq_ignore_ascii_case(&name)) {
                        anyhow::bail!("ya hay un destino «{name}»");
                    }
                    let Some(url) = prompt(dlg, self.font, self.scale, "Nuevo destino", &format!("Dirección RTMP de {name} (rtmp:// o rtmps://, sin la clave):"), "rtmp://")
                    else {
                        return Ok(false);
                    };
                    crate::rtmp::parse_url(url.trim())?;
                    // TikTok y los Shorts son verticales: se marca ya.
                    let low = name.to_lowercase();
                    let vertical = low.contains("tiktok") || low.contains("short") || low.contains("vertical");
                    self.engine
                        .update_config(|c| c.destinations.push(crate::config::DestinationConfig { name: name.clone(), url: url.trim().to_owned(), enabled: true, vertical }))?;
                }
            }
            Ok(true)
        })();
        match result {
            Ok(true) => unsafe {
                let _ = DestroyWindow(dlg);
                self.keys_hwnd = None;
                self.open_keys();
            },
            Ok(false) => {}
            Err(e) => message_box(dlg, &format!("{e:#}")),
        }
    }

    /// Guarda lo escrito en la ventana de claves (sin cerrarla).
    fn store_keys(&mut self, dlg: HWND) -> Result<()> {
        let read = |id: i32| -> String {
            let h = item(dlg, id);
            let n = unsafe { GetWindowTextLengthW(h) } as usize;
            let mut buf = vec![0u16; n + 1];
            let got = unsafe { GetWindowTextW(h, &mut buf) } as usize;
            String::from_utf16_lossy(&buf[..got])
        };
        let mut warnings = Vec::new();
        let result: Result<()> = (|| {
            let mut secrets = Secrets::load().unwrap_or_default();
            let cfg = self.engine.config();
            let mut dests = cfg.destinations.clone();
            for (i, d) in dests.iter_mut().enumerate() {
                let i = i as i32;
                d.enabled = theme::is_on(item(dlg, ID_KEY_ON + i));
                d.vertical = theme::is_on(item(dlg, ID_KEY_VERT + i));
                let url = read(ID_KEY_URL + i);
                crate::rtmp::parse_url(&url)?;
                d.url = url.trim().to_owned();
                let key = read(ID_KEY_EDIT + i);
                if !key.trim().is_empty() {
                    warnings.extend(crate::rtmp::twitch_key_warning(&d.name, &d.url, &key));
                    secrets.set(&d.name, &key)?;
                }
            }
            secrets.save()?;
            self.engine.update_config(|c| c.destinations = dests)?;
            Ok(())
        })();
        // Se guarda igual (Twitch podría cambiar el formato), pero se avisa.
        if result.is_ok() && !warnings.is_empty() {
            message_box(dlg, &warnings.join("\n\n"));
        }
        result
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
                    if let Some(s) = a.split_at(x, y) {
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
                }
                LRESULT(0)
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
                        a.source_menu(at, keyboard);
                    } else if from == item(hwnd, ID_SCENES) {
                        a.scene_menu(at, keyboard);
                    } else if from == item(hwnd, ID_STREAM) || from == item(hwnd, ID_RECORD) {
                        let action = if from == item(hwnd, ID_STREAM) { crate::hotkeys::HotkeyAction::ToggleStream } else { crate::hotkeys::HotkeyAction::ToggleRecord };
                        a.hotkey_menu(action, at);
                    } else if from == item(hwnd, ID_CHAT) {
                        a.chat_menu(at);
                    } else if a.preview.as_ref().is_some_and(|p| p.hwnd == from) {
                        a.preview_menu(at);
                    } else if let Some(i) = (0..a.audio_rows as i32).find(|i| from == item(hwnd, ID_AUDIO_LABEL + i)) {
                        a.audio_menu(i as usize, at);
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
            WM_NOTIFY => {
                if let Some(a) = app(hwnd) {
                    a.on_notify(&*(lparam.0 as *const NMHDR), lparam);
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                if let Some(a) = app(hwnd) {
                    // Que termine de grabar o de parar antes de preguntar nada.
                    if let Some(job) = a.record_job.take() {
                        let _ = job.thread.join();
                    }
                    let question = match (a.engine.is_streaming(), a.engine.is_recording()) {
                        (true, true) => Some(w!("Estás en directo y grabando. ¿Cerrar NoOBS y terminar las dos?")),
                        (true, false) => Some(w!("Estás en directo. ¿Cerrar NoOBS y terminar la emisión?")),
                        (false, true) => Some(w!("Estás grabando. ¿Cerrar NoOBS y terminar la grabación?")),
                        _ => None,
                    };
                    if let Some(q) = question
                        && MessageBoxW(Some(hwnd), q, w!("NoOBS"), MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) != IDYES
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

/// Proyector: solo se dibuja (desde el temporizador de la ventana principal). Esc, o clic
/// derecho → Cerrar, lo cierran.
unsafe extern "system" fn projector_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_KEYDOWN if wparam.0 == windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE.0 as usize => {
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_CONTEXTMENU => {
                let menu = CreatePopupMenu().unwrap_or_default();
                menu_add(menu, 1, "Cerrar el proyector", true);
                let at = ((lparam.0 & 0xFFFF) as i16 as i32, ((lparam.0 >> 16) & 0xFFFF) as i16 as i32);
                if popup(hwnd, menu, at) == 1 {
                    let _ = DestroyWindow(hwnd);
                }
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
                // Con el foco, las flechas mueven la fuente elegida.
                let _ = SetFocus(Some(hwnd));
                let (cx, cy) = p.to_canvas(&engine, mx, my);
                match p.hit(&engine, cx, cy) {
                    Some((i, mode)) => {
                        let cfg = engine.config();
                        let it = &cfg.scene(&cfg.current_scene).unwrap().items[i];
                        let source_size = engine.source_size(&it.source);
                        let alt = GetKeyState(VK_MENU.0 as i32) < 0;
                        let mode = if alt && source_size.is_some() { DragMode::Crop(editor::crop_edges((it.x, it.y, it.w, it.h), (cx, cy))) } else { mode };
                        p.selected = Some(i);
                        p.drag = Some(Drag {
                            item: i,
                            start_px: (mx, my),
                            moved: false,
                            before: editor::Layout::of(&cfg),
                            mode,
                            start_mouse: (cx, cy),
                            start_rect: it.rect(),
                            start_crop: it.crop,
                            source_size,
                        });
                        SetCapture(hwnd);
                    }
                    None => p.selected = None,
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let engine = a.engine.clone();
                let Some(p) = &mut a.preview else { return LRESULT(0) };
                let Some(d) = &mut p.drag else { return LRESULT(0) };
                if !d.moved {
                    if (mx - d.start_px.0).abs() < 4 && (my - d.start_px.1).abs() < 4 {
                        return LRESULT(0);
                    }
                    d.moved = true;
                    a.history.borrow_mut().record(d.before.clone());
                }
                let Some(d) = &p.drag else { return LRESULT(0) };
                let (cx, cy) = p.to_canvas(&engine, mx, my);
                let (dx, dy) = (cx - d.start_mouse.0, cy - d.start_mouse.1);
                let (cw, ch) = engine.edit_canvas_size();
                let (cw, ch) = (cw as f32, ch as f32);
                let r0 = d.start_rect;
                let free = GetKeyState(VK_SHIFT.0 as i32) < 0;
                let mut r = r0;
                let mut crop = d.start_crop;
                match d.mode {
                    DragMode::Crop(edges) => {
                        let ((x, y, w, h), c) = editor::drag_crop((r0.x, r0.y, r0.w, r0.h), d.start_crop, d.source_size.unwrap_or((1, 1)), edges, (dx, dy));
                        (r.x, r.y, r.w, r.h) = (x, y, w, h);
                        crop = c;
                    }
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
                let mode = d.mode;
                let _ = engine.update_config_with(
                    |c| {
                        let scene = c.current_scene.clone();
                        if let Some(it) = c.scene_mut(&scene).and_then(|s| s.items.get_mut(i)) {
                            // Al recortar no se redondea: el borde que no se toca no debe moverse.
                            if matches!(mode, DragMode::Crop(_)) {
                                (it.x, it.y, it.w, it.h) = (r.x, r.y, r.w, r.h);
                            } else {
                                (it.x, it.y, it.w, it.h) = (r.x.round(), r.y.round(), r.w.round(), r.h.round());
                            }
                            it.crop = crop;
                        }
                    },
                    false,
                );
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                if let Some(p) = &mut a.preview
                    && let Some(d) = p.drag.take()
                {
                    let _ = ReleaseCapture();
                    a.swallow_alt = matches!(d.mode, DragMode::Crop(_));
                    if d.moved
                        && let Err(e) = a.engine.save_config()
                    {
                        log::warn!("guardar: {e:#}");
                    }
                }
                LRESULT(0)
            }
            WM_KEYDOWN if a.preview.as_ref().is_some_and(|p| p.selected.is_some() && p.drag.is_none()) => {
                let step = if GetKeyState(VK_SHIFT.0 as i32) < 0 { 10.0 } else { 1.0 };
                let (dx, dy) = match VIRTUAL_KEY(wparam.0 as u16) {
                    VK_LEFT => (-step, 0.0),
                    VK_RIGHT => (step, 0.0),
                    VK_UP => (0.0, -step),
                    VK_DOWN => (0.0, step),
                    _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
                };
                let cfg = a.engine.config();
                // Al mantener la tecla, todo el movimiento cuenta como un solo cambio.
                if lparam.0 & (1 << 30) == 0 {
                    a.history.borrow_mut().record(editor::Layout::of(&cfg));
                }
                let i = a.preview.as_ref().and_then(|p| p.selected).unwrap();
                let _ = a.engine.update_config_with(
                    |c| {
                        let scene = c.current_scene.clone();
                        if let Some(it) = c.scene_mut(&scene).and_then(|s| s.items.get_mut(i)) {
                            it.x = (it.x + dx).round();
                            it.y = (it.y + dy).round();
                        }
                    },
                    false,
                );
                LRESULT(0)
            }
            WM_KEYUP if matches!(VIRTUAL_KEY(wparam.0 as u16), VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN) => {
                if let Err(e) = a.engine.save_config() {
                    log::warn!("guardar: {e:#}");
                }
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

/// Elegir carpeta con el diálogo de Windows. `None` si se cancela.
fn pick_folder(owner: HWND, start: &str) -> Option<String> {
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

unsafe extern "system" fn settings_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut App;
        match msg {
            WM_COMMAND if !p.is_null() => {
                match loword(wparam.0) as i32 {
                    ID_SET_SAVE => (*p).save_settings(hwnd),
                    ID_SET_CANCEL => {
                        let _ = DestroyWindow(hwnd);
                    }
                    ID_SET_BROWSE => {
                        let folder = item(hwnd, ID_SET_FOLDER);
                        if let Some(path) = pick_folder(hwnd, &get_text(folder)) {
                            let _ = SetWindowTextW(folder, &HSTRING::from(path));
                        }
                    }
                    ID_SET_JSON => {
                        let _ = (*p).engine.save_config();
                        let path = crate::config::config_dir().join("config.json");
                        ShellExecuteW(Some(hwnd), w!("open"), w!("notepad.exe"), &wide(&format!("\"{}\"", path.display())), PCWSTR::null(), SW_SHOWNORMAL);
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                if !p.is_null() {
                    (*p).settings_hwnd = None;
                }
                LRESULT(0)
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_DRAWITEM => dialog_colors(msg, wparam, lparam),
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
            WM_COMMAND if loword(wparam.0) as i32 == ID_KEY_CANCEL => {
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_COMMAND if loword(wparam.0) as i32 == ID_KEY_ADD && !p.is_null() => {
                (*p).edit_destinations(hwnd, None);
                LRESULT(0)
            }
            WM_COMMAND if (ID_KEY_DEL..ID_KEY_DEL + 100).contains(&(loword(wparam.0) as i32)) && !p.is_null() => {
                (*p).edit_destinations(hwnd, Some(loword(wparam.0) as usize - ID_KEY_DEL as usize));
                LRESULT(0)
            }
            WM_DESTROY => {
                if !p.is_null() {
                    (*p).keys_hwnd = None;
                }
                LRESULT(0)
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_DRAWITEM => dialog_colors(msg, wparam, lparam),
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

/// Colores oscuros de los diálogos (claves, preguntas): textos, cuadros de texto y botones propios.
/// Intro en la caja del chat: se envía (sin el pitido de Windows).
unsafe extern "system" fn chat_input_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, _data: usize) -> LRESULT {
    unsafe {
        match msg {
            WM_KEYDOWN if wp.0 == 0x0D => {
                if let Ok(parent) = GetParent(h) {
                    let _ = PostMessageW(Some(parent), WM_COMMAND, WPARAM(ID_CHAT_SEND as usize), LPARAM(0));
                }
                LRESULT(0)
            }
            WM_CHAR if wp.0 == 13 || wp.0 == 10 => LRESULT(0),
            _ => windows::Win32::UI::Shell::DefSubclassProc(h, msg, wp, lp),
        }
    }
}

fn dialog_colors(msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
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
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let icc = INITCOMMONCONTROLSEX { dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32, dwICC: ICC_LISTVIEW_CLASSES | ICC_PROGRESS_CLASS | ICC_STANDARD_CLASSES };
        let _ = InitCommonControlsEx(&icc);
    }
    // Una sola instancia: si ya hay un NoOBS abierto, se trae al frente y este se cierra.
    // (Dos a la vez se pelearían por los puertos y podrían emitir dos veces.)
    let _instance = unsafe { windows::Win32::System::Threading::CreateMutexW(None, true, w!("Local\\NoOBS.Instancia")) };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        if let Ok(existing) = unsafe { FindWindowW(w!("NoOBSMain"), PCWSTR::null()) } {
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
    let (config, recovered) = Config::load_or_recover()?;
    let engine = Engine::start(config)?;
    let ws_cfg = crate::obsws::obs_config();
    let ws_error = crate::obsws::start(engine.clone(), ws_cfg).err();

    register(w!("NoOBSMain"), Some(main_proc), theme::brush(theme::BG))?;
    register(w!("NoOBSPreview"), Some(preview_proc), HBRUSH::default())?;
    register(w!("NoOBSProjector"), Some(projector_proc), HBRUSH::default())?;
    register(w!("NoOBSKeys"), Some(keys_proc), theme::brush(theme::PANEL))?;
    register(w!("NoOBSSettings"), Some(settings_proc), theme::brush(theme::PANEL))?;
    register(w!("NoOBSPrompt"), Some(prompt_proc), theme::brush(theme::PANEL))?;
    theme::register_meter();
    theme::register_fader();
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
    theme::init(scale);
    theme::dark_window(hwnd);
    let font = theme::fonts().text;
    let events = engine.subscribe();
    let app_box = Box::new(App {
        engine: engine.clone(),
        events,
        hwnd,
        preview: None,
        projectors: Vec::new(),
        font,
        scale,
        updating: false,
        audio_rows: 0,
        last_status: Instant::now(),
        keys_hwnd: None,
        settings_hwnd: None,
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
        chat_w: Cell::new(0),
        chat_pending: RefCell::new(String::new()),
        mixer_hidden: Cell::new(0),
        edit_canvas: Cell::new((0, 0)),
        cpu: RefCell::new(CpuMeter::default()),
        record_job: None,
        chat_out: crate::chat_send::ChatSender::start(engine.config().chat.clone()),
        css_done: crossbeam_channel::unbounded(),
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
    if first_run {
        a.import_obs(true);
    }
    if let Some(e) = ws_error {
        message_box(hwnd, &format!("El control remoto (obs-websocket) no arrancó: {e:#}\n\nEl deck del móvil no podrá controlar NoOBS hasta que cierres OBS y reinicies NoOBS."));
    }
    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if a.keys_hwnd.is_some_and(|k| IsDialogMessageW(k, &msg).as_bool()) || a.settings_hwnd.is_some_and(|k| IsDialogMessageW(k, &msg).as_bool()) {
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

const MENU_MONITOR: u32 = 1000;
const MENU_WINDOW: u32 = 1100;
const MENU_CAMERA: u32 = 1200;
const MENU_IMAGE: u32 = 1300;
const MENU_COLOR: u32 = 1301;
const MENU_WEB: u32 = 1302;
const MENU_EXISTING: u32 = 1400;
const MENU_UP: u32 = 1500;
const MENU_DOWN: u32 = 1501;
const MENU_TOP: u32 = 1502;
const MENU_BOTTOM: u32 = 1503;
const MENU_FIT: u32 = 1504;
const MENU_NATIVE: u32 = 1505;
const MENU_RENAME: u32 = 1506;
const MENU_PROPS: u32 = 1507;
const MENU_REMOVE: u32 = 1508;
const MENU_CROP: u32 = 1509;
const MENU_CSS: u32 = 1510;
const MENU_SHUTDOWN: u32 = 1511;
const MENU_CHAT_OVERLAY: u32 = 1303;
const MENU_TEXT: u32 = 1304;
const MENU_PROJECTOR: u32 = 4000; // 4000–4099: una por pantalla
const MENU_PROJECTOR_WINDOW: u32 = 4100;
const MENU_PROJECTOR_CLOSE: u32 = 4101;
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
const MENU_FILTER_LUT: u32 = 1552;
const MENU_FILTER_LUT_AMOUNT: u32 = 1553;
const MENU_FILTER_LUT_OFF: u32 = 1554;
const MENU_ROT_RIGHT: u32 = 1530;
const MENU_ROT_LEFT: u32 = 1531;
const MENU_ROT_180: u32 = 1532;
const MENU_ROT_ANY: u32 = 1533;
const MENU_FLIP_H: u32 = 1534;
const MENU_FLIP_V: u32 = 1535;
const MENU_TURN_RESET: u32 = 1536;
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
const MENU_STUDIO: u32 = 2220;
const MENU_STUDIO_GO: u32 = 2221;
const MENU_STUDIO_HOTKEY: u32 = 2222;
const MENU_HOTKEY: u32 = 2100;
const MENU_REPLAY_TOGGLE: u32 = 2101;
const MENU_REPLAY_SAVE: u32 = 2102;
const MENU_REPLAY_HOTKEY: u32 = 2103;
const MENU_RECORD_PAUSE: u32 = 2104;
const MENU_RECORD_PAUSE_HOTKEY: u32 = 2105;
const MAX_MENU_ITEMS: usize = 40;

/// Texto de la fila `i` de un LISTBOX.
fn list_text(list: HWND, i: usize) -> String {
    let n = unsafe { SendMessageW(list, LB_GETTEXTLEN, Some(WPARAM(i)), None) }.0;
    if n <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; n as usize + 1];
    let got = unsafe { SendMessageW(list, LB_GETTEXT, Some(WPARAM(i)), Some(LPARAM(buf.as_mut_ptr() as isize))) }.0.max(0) as usize;
    String::from_utf16_lossy(&buf[..got.min(n as usize)])
}

fn get_text(h: HWND) -> String {
    let n = unsafe { GetWindowTextLengthW(h) } as usize;
    let mut buf = vec![0u16; n + 1];
    let got = unsafe { GetWindowTextW(h, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..got])
}

fn short(s: &str, n: usize) -> String {
    if s.chars().count() <= n { s.to_owned() } else { format!("{}…", s.chars().take(n).collect::<String>()) }
}

fn menu_add(menu: HMENU, id: u32, text: &str, enabled: bool) {
    let flags = if enabled { MF_STRING } else { MF_STRING | MF_GRAYED };
    unsafe {
        let _ = AppendMenuW(menu, flags, id as usize, &wide(text));
    }
}

fn menu_sub(menu: HMENU, sub: HMENU, text: &str) {
    unsafe {
        let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, &wide(text));
    }
}

fn menu_sep(menu: HMENU) {
    unsafe {
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    }
}

fn popup(owner: HWND, menu: HMENU, at: (i32, i32)) -> u32 {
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
fn prompt(owner: HWND, font: HFONT, scale: f32, title: &str, label: &str, initial: &str) -> Option<String> {
    prompt_ex(owner, font, scale, title, label, initial, false)
}

/// Como `prompt`; con `password`, lo escrito se ve con puntos. El texto puede tener varias
/// líneas (`\n`): el diálogo crece para que quepan.
fn prompt_ex(owner: HWND, font: HFONT, scale: f32, title: &str, label: &str, initial: &str, password: bool) -> Option<String> {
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
            w!("NoOBSPrompt"),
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

unsafe extern "system" fn prompt_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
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

/// Carpeta de una presentación: se elige una imagen y se usan todas las de su carpeta.
fn pick_slides_folder(owner: HWND) -> Option<String> {
    let image = pick_image(owner)?;
    std::path::Path::new(&image).parent().map(|p| p.to_string_lossy().into_owned())
}

fn pick_image(owner: HWND) -> Option<String> {
    pick_file(owner, "Imágenes\0*.png;*.jpg;*.jpeg;*.bmp;*.gif;*.webp\0Todos\0*.*\0\0")
}

/// Elegir letra, tamaño, negrita y cursiva con el diálogo de Windows. El tamaño se trata
/// como en OBS: el número que se elige es el alto en píxeles.
fn pick_font(owner: HWND, style: &crate::text::TextStyle) -> Option<crate::text::TextStyle> {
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
fn pick_file(owner: HWND, filter: &str) -> Option<String> {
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

fn pick_color(owner: HWND, initial: [u8; 4]) -> Option<[u8; 4]> {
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

fn monitor_size(m: HMONITOR) -> (u32, u32) {
    let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe {
        let _ = GetMonitorInfoW(m, &mut mi);
    }
    let r = mi.rcMonitor;
    ((r.right - r.left).max(1) as u32, (r.bottom - r.top).max(1) as u32)
}

/// Nombre corto para una fuente web a partir de su URL.
fn web_name(url: &str) -> String {
    let rest = url.split("://").nth(1).unwrap_or(url);
    let rest = rest.split(['?', '#']).next().unwrap_or(rest).trim_end_matches('/');
    let last = rest.rsplit('/').next().unwrap_or(rest);
    format!("Web {}", short(if last.is_empty() { rest } else { last }, 24))
}

/// `n` números separados por comas (admite coma decimal si se separan con «;» o espacios).
fn parse_numbers(s: &str, n: usize) -> Option<Vec<f32>> {
    let sep: &[char] = if s.contains(';') { &[';'] } else { &[','] };
    let v: Vec<f32> = s.split(sep).map(|p| p.trim().replace(',', ".").replace('−', "-").parse().ok()).collect::<Option<_>>()?;
    (v.len() == n && v.iter().all(|x| x.is_finite())).then_some(v)
}

fn parse_size(s: &str) -> Option<(u32, u32)> {
    let (w, h) = s.trim().split_once(['x', 'X', '×'])?;
    let (w, h) = (w.trim().parse().ok()?, h.trim().parse().ok()?);
    (w >= 16 && h >= 16 && w <= 7680 && h <= 4320).then_some((w, h))
}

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
            unsafe { SendMessageW(item(self.hwnd, ID_SOURCES), LVM_SETITEMSTATE, Some(WPARAM(row)), Some(LPARAM(&st as *const _ as isize))) };
            self.updating = false;
        }
    }

    /// Menú contextual de la lista de fuentes. `at` en coordenadas de pantalla.
    /// Clic derecho en la vista previa: proyectores.
    fn preview_menu(&mut self, at: (i32, i32)) {
        let monitors = crate::capture::monitors();
        let cmd = unsafe {
            let menu = CreatePopupMenu().unwrap_or_default();
            let full = CreatePopupMenu().unwrap_or_default();
            for (i, m) in monitors.iter().enumerate().take(MAX_MENU_ITEMS) {
                let (w, h) = monitor_size(*m);
                menu_add(full, MENU_PROJECTOR + i as u32, &format!("Pantalla {} ({w}×{h})", i + 1), true);
            }
            let studio = self.engine.studio_mode();
            menu_add(menu, MENU_STUDIO, "Modo estudio (editar sin que salga)", true);
            if studio {
                let _ = CheckMenuItem(menu, MENU_STUDIO, MF_CHECKED.0);
            }
            menu_add(menu, MENU_STUDIO_GO, "Pasar a directo", studio);
            menu_sep(menu);
            menu_sub(menu, full, "Proyector a pantalla completa");
            menu_add(menu, MENU_PROJECTOR_WINDOW, "Proyector en ventana", true);
            menu_sep(menu);
            menu_add(menu, MENU_PROJECTOR_CLOSE, "Cerrar los proyectores", !self.projectors.is_empty());
            menu_sep(menu);
            let sub = CreatePopupMenu().unwrap_or_default();
            self.add_panel_items(sub, None);
            menu_sub(menu, sub, "Paneles");
            popup(self.hwnd, menu, at)
        };
        if self.on_panel_cmd(cmd, None) {
            return;
        }
        match cmd {
            MENU_STUDIO | MENU_STUDIO_GO => {
                let r = if cmd == MENU_STUDIO { self.engine.set_studio_mode(!self.engine.studio_mode()) } else { self.engine.studio_transition() };
                if let Err(e) = r {
                    message_box(self.hwnd, &format!("{e:#}"));
                }
                self.refresh_lists();
            }
            MENU_PROJECTOR_WINDOW => self.open_projector(None),
            MENU_PROJECTOR_CLOSE => {
                for p in self.projectors.drain(..) {
                    unsafe {
                        let _ = DestroyWindow(p.hwnd);
                    }
                }
            }
            _ if (MENU_PROJECTOR..MENU_PROJECTOR + 100).contains(&cmd) => self.open_projector(monitors.get((cmd - MENU_PROJECTOR) as usize).copied()),
            _ => {}
        }
    }

    /// Ocultar el panel `clicked`, mostrar los ocultos, cambiar de lado la columna y restablecer.
    fn add_panel_items(&self, menu: HMENU, clicked: Option<Panel>) {
        let arr = &self.ui.panels;
        if let Some(p) = clicked {
            menu_add(menu, MENU_PANEL_HIDE, &format!("Ocultar «{}»", p.name()), true);
        }
        let hidden = arr.hidden();
        let show = unsafe { CreatePopupMenu().unwrap_or_default() };
        for (i, p) in hidden.iter().enumerate() {
            menu_add(show, MENU_PANEL_SHOW + i as u32, p.name(), true);
        }
        if hidden.is_empty() {
            menu_add(show, 0, "(no hay ninguno oculto)", false);
        }
        menu_sub(menu, show, "Mostrar panel");
        menu_add(menu, MENU_PANEL_SIDE, if arr.column_left { "Columna a la derecha" } else { "Columna a la izquierda" }, !arr.column.is_empty());
        menu_sep(menu);
        menu_add(menu, 0, "Arrastra el título de un panel para moverlo", false);
        menu_add(menu, MENU_PANEL_RESET, "Restablecer paneles", true);
    }

    fn on_panel_cmd(&mut self, cmd: u32, clicked: Option<Panel>) -> bool {
        let hidden = self.ui.panels.hidden();
        match cmd {
            MENU_PANEL_HIDE => {
                if let Some(p) = clicked {
                    self.set_panels(|a| a.hide(p));
                }
            }
            MENU_PANEL_SIDE => self.set_panels(|a| a.column_left = !a.column_left),
            MENU_PANEL_RESET => {
                self.ui.side = UiLayout::default().side;
                self.ui.bottom = UiLayout::default().bottom;
                self.set_panels(|a| *a = Arrangement::default());
            }
            _ if (MENU_PANEL_SHOW..MENU_PANEL_SHOW + 10).contains(&cmd) => {
                if let Some(p) = hidden.get((cmd - MENU_PANEL_SHOW) as usize).copied() {
                    self.set_panels(|a| a.show(p));
                }
            }
            _ => return false,
        }
        true
    }

    fn panel_menu(&mut self, clicked: Option<Panel>, at: (i32, i32)) {
        let cmd = unsafe {
            let menu = CreatePopupMenu().unwrap_or_default();
            self.add_panel_items(menu, clicked);
            popup(self.hwnd, menu, at)
        };
        self.on_panel_cmd(cmd, clicked);
    }

    /// El directo a pantalla completa en `monitor`, o en una ventana normal. Esc lo cierra.
    fn open_projector(&mut self, monitor: Option<HMONITOR>) {
        let result: Result<()> = (|| unsafe {
            let (style, (x, y, w, h)) = match monitor {
                Some(m) => {
                    let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
                    let _ = GetMonitorInfoW(m, &mut mi);
                    let r = mi.rcMonitor;
                    // Si ya hay uno en esa pantalla, se cierra y se abre de nuevo.
                    let at = |p: &Preview| {
                        let mut wr = RECT::default();
                        let _ = GetWindowRect(p.hwnd, &mut wr);
                        wr == r
                    };
                    for p in self.projectors.iter().filter(|p| at(p)) {
                        let _ = DestroyWindow(p.hwnd);
                    }
                    (WS_POPUP | WS_VISIBLE, (r.left, r.top, r.right - r.left, r.bottom - r.top))
                }
                None => (WS_OVERLAPPEDWINDOW | WS_VISIBLE, (CW_USEDEFAULT, CW_USEDEFAULT, 960, 560)),
            };
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("NoOBSProjector"),
                w!("NoOBS · Proyector (Esc para cerrar)"),
                style,
                x,
                y,
                w,
                h,
                None,
                None,
                GetModuleHandleW(None).ok().map(|h| HINSTANCE(h.0)),
                None,
            )?;
            theme::dark_window(hwnd);
            let mut p = Preview::new(&self.engine, hwnd)?;
            p.clear = [0.0, 0.0, 0.0, 1.0];
            p.projector = true;
            self.projectors.push(p);
            let _ = SetForegroundWindow(hwnd);
            Ok(())
        })();
        if let Err(e) = result {
            message_box(self.hwnd, &format!("No se pudo abrir el proyector: {e:#}"));
        }
    }

    fn source_menu(&mut self, at: (i32, i32), keyboard: bool) {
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
        let index = row.and_then(|r| self.source_row_to_index(r));
        if index.is_some() {
            self.select_item(index);
        }
        let cfg = self.engine.config();
        let scene = cfg.current_scene.clone();
        let current = index.and_then(|i| cfg.scene(&scene)?.items.get(i).cloned());
        let kind = current.as_ref().and_then(|it| cfg.sources.iter().find(|s| s.name == it.source)).map(|s| s.kind.clone());

        let own = std::process::id();
        let mut windows: Vec<(HWND, String, String)> = crate::capture::list_windows()
            .into_iter()
            .filter(|(h, exe, _)| {
                let mut pid = 0;
                unsafe { GetWindowThreadProcessId(*h, Some(&mut pid)) };
                pid != own && exe != "explorer.exe" && exe != "textinputhost.exe" && exe != "applicationframehost.exe"
            })
            .collect();
        windows.truncate(MAX_MENU_ITEMS);
        let cameras = crate::sources::list_cameras();
        let monitors = crate::capture::monitors();
        let in_scene: Vec<String> = cfg.scene(&scene).map(|s| s.items.iter().map(|i| i.source.clone()).collect()).unwrap_or_default();
        let mut existing: Vec<String> = cfg.sources.iter().map(|s| s.name.clone()).filter(|n| !in_scene.contains(n)).collect();
        existing.truncate(MAX_MENU_ITEMS);

        let cmd = unsafe {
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
            if !existing.is_empty() {
                menu_sep(add);
                let ex = CreatePopupMenu().unwrap_or_default();
                for (i, n) in existing.iter().enumerate() {
                    menu_add(ex, MENU_EXISTING + i as u32, n, true);
                }
                menu_sub(add, ex, "Fuente de otra escena");
            }
            menu_sub(menu, add, "Añadir");
            let has = current.is_some();
            menu_sep(menu);
            let props = matches!(
                kind,
                Some(SourceKind::Web { .. } | SourceKind::Window { .. } | SourceKind::Image { .. } | SourceKind::Color { .. } | SourceKind::Text { .. } | SourceKind::Media { .. })
            );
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
                for (i, (a, label)) in
                    [(crate::text::TextAlign::Left, "Alinear a la izquierda"), (crate::text::TextAlign::Center, "Centrar"), (crate::text::TextAlign::Right, "Alinear a la derecha")]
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
            if let Some(SourceKind::Web { shutdown, .. }) = &kind {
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
            menu_sep(menu);
            menu_add(menu, MENU_REMOVE, "Quitar de la escena", has);
            popup(self.hwnd, menu, at)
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
                    add_new(self, SourceConfig { name: format!("Pantalla {}", i + 1), kind: SourceKind::Monitor { index: i } }, rect)?;
                }
                _ if (MENU_WINDOW..MENU_WINDOW + 100).contains(&cmd) => {
                    let (h, exe, title) = &windows[(cmd - MENU_WINDOW) as usize];
                    let mut r = RECT::default();
                    unsafe {
                        let _ = GetClientRect(*h, &mut r);
                    }
                    let rect = editor::fit(canvas, ((r.right - r.left) as u32, (r.bottom - r.top) as u32));
                    let matches = if exe.is_empty() { title.clone() } else { exe.clone() };
                    add_new(self, SourceConfig { name: short(title, 30), kind: SourceKind::Window { matches } }, rect)?;
                }
                _ if (MENU_CAMERA..MENU_CAMERA + 100).contains(&cmd) => {
                    let name = &cameras[(cmd - MENU_CAMERA) as usize];
                    // Pequeña, abajo a la derecha, como suele ir una webcam.
                    let (w, h) = (canvas.0 as f32 / 4.0, canvas.1 as f32 / 4.0);
                    let m = canvas.0 as f32 / 80.0;
                    let rect = ((canvas.0 as f32 - w - m).round(), (canvas.1 as f32 - h - m).round(), w.round(), h.round());
                    add_new(self, SourceConfig { name: "Cámara".into(), kind: SourceKind::Camera { device: Some(name.clone()) } }, rect)?;
                }
                MENU_IMAGE => {
                    let Some(path) = pick_image(self.hwnd) else { return Ok(()) };
                    let (w, h, _) = crate::sources::load_image(&path)?;
                    let rect = if w <= canvas.0 && h <= canvas.1 { (0.0, 0.0, w as f32, h as f32) } else { editor::fit(canvas, (w, h)) };
                    let stem = std::path::Path::new(&path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Imagen".into());
                    add_new(self, SourceConfig { name: stem, kind: SourceKind::Image { path } }, rect)?;
                }
                MENU_COLOR => {
                    let Some(bgra) = pick_color(self.hwnd, [0, 0, 0, 255]) else { return Ok(()) };
                    add_new(self, SourceConfig { name: "Color".into(), kind: SourceKind::Color { bgra } }, (0.0, 0.0, canvas.0 as f32, canvas.1 as f32))?;
                }
                MENU_TEXT => {
                    let Some(t) = self.ask("Texto", "Texto (escribe \\n para saltar de línea):", "Texto") else { return Ok(()) };
                    let text = crate::text::unescape(&t);
                    let style = crate::text::TextStyle::default();
                    let (w, h) = crate::sources::measure_text(&text, &style)?;
                    let rect = ((canvas.0 as f32 - w as f32) / 2.0, (canvas.1 as f32 - h as f32) / 2.0, w as f32, h as f32);
                    let name = short(text.lines().next().unwrap_or("Texto"), 24);
                    add_new(self, SourceConfig { name, kind: SourceKind::Text { text, file: None, style, width: w, height: h } }, rect)?;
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
                    add_new(self, SourceConfig { name: stem, kind: SourceKind::Media { path, looping: true } }, rect)?;
                }
                MENU_MEDIA_RESTART => self.engine.restart_source(&current.clone().unwrap().source),
                _ if (MENU_NEST..MENU_NEST + 100).contains(&cmd) => {
                    let inner = cfg.scenes[(cmd - MENU_NEST) as usize].name.clone();
                    let kind = SourceKind::Scene { scene: inner.clone() };
                    add_new(self, SourceConfig { name: inner, kind }, (0.0, 0.0, canvas.0 as f32, canvas.1 as f32))?;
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
                    add_new(self, SourceConfig { name: "Presentación".into(), kind }, rect)?;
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
                    add_new(self, SourceConfig { name: web_name(&url), kind }, (0.0, 0.0, canvas.0 as f32, canvas.1 as f32))?;
                }
                MENU_CHAT_OVERLAY => {
                    let url = format!("{}?max=12&fade=60", self.overlay.as_ref().unwrap().url());
                    // Columna a la derecha, como suele ir el chat; mensajes de abajo arriba.
                    let (cw, ch) = (canvas.0 as f32, canvas.1 as f32);
                    let (w, h) = ((cw * 0.22).round(), (ch * 0.6).round());
                    let rect = ((cw - w - cw * 0.01).round(), ((ch - h) / 2.0).round(), w, h);
                    let kind = SourceKind::Web { url, width: w as u32, height: h as u32, css: None, shutdown: false };
                    add_new(self, SourceConfig { name: "Chat en pantalla".into(), kind }, rect)?;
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

    /// Menú contextual de la lista de escenas.
    fn scene_menu(&mut self, at: (i32, i32), keyboard: bool) {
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
}

// ------------------------------------------------------------------ mezclador

const MENU_AUDIO_DEFAULT_MIC: u32 = 3000;
const MENU_AUDIO_MIC: u32 = 3001;
const MENU_AUDIO_VOLUME: u32 = 3100;
const MENU_AUDIO_RENAME: u32 = 3101;
const MENU_AUDIO_REMOVE: u32 = 3102;
const MENU_AUDIO_ADD_MIC: u32 = 3103;
const MENU_AUDIO_ADD_DESKTOP: u32 = 3104;
const MENU_AUDIO_ADD_WEB: u32 = 3105;
const MENU_AUDIO_ADD_APP: u32 = 3200;
const MENU_PANEL_HIDE: u32 = 3500;
const MENU_PANEL_SIDE: u32 = 3501;
const MENU_PANEL_RESET: u32 = 3502;
const MENU_PANEL_SHOW: u32 = 3510; // 3510–3519: uno por panel oculto
const MENU_CHAT_TWITCH: u32 = 3300;
const MENU_CHAT_KICK: u32 = 3301;
const MENU_CHAT_CLEAR: u32 = 3302;
const MENU_CHAT_LOGIN_TWITCH: u32 = 3303;
const MENU_CHAT_LOGIN_KICK: u32 = 3304;
const MENU_CHAT_LOGOUT_TWITCH: u32 = 3305;
const MENU_CHAT_LOGOUT_KICK: u32 = 3306;
const MENU_CHAT_TO_BOTH: u32 = 3307;
const MENU_CHAT_TO_TWITCH: u32 = 3308;
const MENU_CHAT_TO_KICK: u32 = 3309;
const MENU_CHAT_APPS: u32 = 3310;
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

impl App {
    /// Menú de una entrada del mezclador: dispositivo, volumen, nombre, añadir y quitar.
    fn audio_menu(&mut self, row: usize, at: (i32, i32)) {
        let cfg = self.engine.config();
        let Some(input) = cfg.audio.inputs.get(row).cloned() else { return };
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
            menu_sub(menu, add, "Añadir entrada");
            menu_add(menu, MENU_AUDIO_REMOVE, &format!("Quitar «{}»", input.name), true);
            popup(self.hwnd, menu, at)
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
                    c.audio.inputs.push(crate::config::AudioInputConfig { name: n, kind, gain_db: 0.0, muted: false, delay_ms: 0, filters: Default::default(), monitor: false });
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
                MENU_AUDIO_DENOISE | MENU_AUDIO_GATE | MENU_AUDIO_GATE_TUNE | MENU_AUDIO_COMP | MENU_AUDIO_COMP_TUNE => {
                    let mut f = input.filters;
                    match cmd {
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
                    let q = wide(&format!("¿Quitar la entrada de audio «{name}»?"));
                    if unsafe { MessageBoxW(Some(self.hwnd), &q, w!("NoOBS"), MB_YESNO | MB_ICONQUESTION) } != IDYES {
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

// ------------------------------------------------------------------ CSS de fuentes web

impl App {
    /// Abre el CSS de la fuente en el Bloc de notas; cada vez que se guarda, se aplica
    /// (la página se recarga con el estilo nuevo). Se vigila durante dos horas.
    fn edit_css(&mut self, name: &str) -> Result<()> {
        let cfg = self.engine.config();
        let Some(SourceKind::Web { css, .. }) = cfg.sources.iter().find(|s| s.name == name).map(|s| &s.kind) else { return Ok(()) };
        let dir = std::env::temp_dir().join("NoOBS");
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
    format!("/* CSS de «{name}» en NoOBS. Guarda (Ctrl+S) para aplicarlo. */\r\n")
}

/// Quita la línea de aviso (y la marca BOM que pueda poner el editor).
fn strip_css_header(text: &str) -> String {
    let text = text.trim_start_matches('\u{feff}');
    match text.split_once('\n') {
        Some((first, rest)) if first.starts_with("/* CSS de «") => rest.to_owned(),
        _ => text.to_owned(),
    }
}

// ------------------------------------------------------------------ autoactualización

impl App {
    /// Se llama en cada tick: comprueba de vez en cuando, muestra el botón y reinicia
    /// cuando la versión nueva está compilada (nunca en directo ni grabando).
    fn poll_update(&mut self) {
        if self.last_update_check.elapsed() >= UPDATE_EVERY && matches!(*self.update.lock(), UpdateState::Idle | UpdateState::Failed(_)) {
            self.last_update_check = Instant::now();
            if crate::update::repo_dir().is_some() {
                *self.update.lock() = UpdateState::Checking;
                let state = self.update.clone();
                let _ = std::thread::Builder::new().name("buscar actualización".into()).spawn(move || {
                    let next = match crate::update::check() {
                        Ok(Some(tag)) => UpdateState::Available(tag),
                        Ok(None) => UpdateState::Idle,
                        Err(e) => {
                            // Sin remoto o sin red: no es asunto del usuario ahora mismo.
                            log::debug!("actualización: {e:#}");
                            UpdateState::Idle
                        }
                    };
                    *state.lock() = next;
                });
            }
        }
        let state = self.update.lock().clone();
        let button = item(self.hwnd, ID_UPDATE);
        let (show, label) = match &state {
            UpdateState::Available(tag) => (true, format!("Actualizar a {tag}")),
            UpdateState::Working(_) => (true, "Actualizando…".to_owned()),
            _ => (false, String::new()),
        };
        let visible = unsafe { IsWindowVisible(button) }.as_bool();
        if show != visible {
            unsafe {
                let _ = ShowWindow(button, if show { SW_SHOW } else { SW_HIDE });
            }
            self.layout();
        }
        if show && get_text(button) != label {
            set_text(button, &label);
            unsafe {
                let _ = EnableWindow(button, matches!(state, UpdateState::Available(_)));
            }
        }
        if let UpdateState::Ready(_, exe) = state
            && !self.engine.is_streaming()
            && !self.engine.is_recording()
            && self.relaunch.is_none()
        {
            self.relaunch = Some(exe);
            unsafe {
                let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
    }

    fn start_update(&mut self) {
        let UpdateState::Available(tag) = self.update.lock().clone() else { return };
        if self.engine.is_streaming() || self.engine.is_recording() {
            message_box(self.hwnd, "Termina la emisión y la grabación antes de actualizar.");
            return;
        }
        let q = wide(&format!(
            "¿Actualizar NoOBS de {} a {tag}?\n\nSe descarga y se compila en segundo plano (unos minutos); mientras tanto puedes seguir usándolo. Al terminar, NoOBS se reinicia solo.",
            crate::update::CURRENT
        ));
        if unsafe { MessageBoxW(Some(self.hwnd), &q, w!("NoOBS"), MB_YESNO | MB_ICONQUESTION) } != IDYES {
            return;
        }
        *self.update.lock() = UpdateState::Working("empezando…".into());
        let state = self.update.clone();
        let _ = std::thread::Builder::new().name("actualizar".into()).spawn(move || {
            let progress = |m: &str| *state.lock() = UpdateState::Working(m.to_owned());
            let next = match crate::update::apply(&tag, &progress) {
                Ok(exe) => UpdateState::Ready(tag, exe),
                Err(e) => {
                    log::error!("actualización: {e:#}");
                    UpdateState::Failed(format!("{e:#}").lines().next().unwrap_or("error").to_owned())
                }
            };
            *state.lock() = next;
        });
    }
}

// ------------------------------------------------------------------ atajos de teclado

impl App {
    fn hotkey_for(&self, action: &crate::hotkeys::HotkeyAction) -> Option<String> {
        self.engine.config().hotkeys.iter().find(|h| &h.action == action).map(|h| h.keys.clone())
    }

    /// Mensaje en la barra de estado durante unos segundos.
    fn flash(&mut self, text: &str) {
        set_text(item(self.hwnd, ID_STATUS), text);
        self.last_status = Instant::now() + std::time::Duration::from_secs(4);
    }

    /// Pide la combinación para una acción. Vacío = quitar el atajo.
    fn ask_hotkey(&mut self, action: crate::hotkeys::HotkeyAction) -> Result<()> {
        let current = self.hotkey_for(&action).unwrap_or_default();
        let label = format!("Atajo para {} (ej. Ctrl+Alt+1, Ctrl+Shift+F9). Déjalo vacío para quitarlo:", action.describe());
        let Some(text) = prompt(self.hwnd, self.font, self.scale, "Atajo de teclado", &label, &current) else { return Ok(()) };
        let text = text.trim();
        let keys = if text.is_empty() { None } else { Some(crate::hotkeys::normalize(text)?) };
        if let Some(k) = &keys
            && let Some(other) = self.engine.config().hotkeys.iter().find(|h| &h.keys == k && h.action != action)
        {
            anyhow::bail!("{k} ya es el atajo de {}", other.action.describe());
        }
        self.edit(|c| {
            c.hotkeys.retain(|h| h.action != action);
            if let Some(keys) = keys {
                c.hotkeys.push(crate::hotkeys::Hotkey { keys, action });
            }
            Ok(())
        })
    }

    /// Menú pequeño de los botones de emitir y grabar.
    /// Clic derecho en el chat: canales de Twitch y Kick, y vaciar la lista.
    fn chat_menu(&mut self, at: (i32, i32)) {
        let cfg = self.engine.config().chat.clone();
        let shown = |c: &Option<String>| c.as_deref().map_or("sin poner".to_owned(), str::to_owned);
        let cmd = unsafe {
            let menu = CreatePopupMenu().unwrap_or_default();
            menu_add(menu, MENU_CHAT_TWITCH, &format!("Canal de Twitch… ({})", shown(&cfg.twitch)), true);
            menu_add(menu, MENU_CHAT_KICK, &format!("Canal de Kick… ({})", shown(&cfg.kick)), true);
            menu_sep(menu);
            use crate::chat::Platform;
            if self.chat_out.is_logged(Platform::Twitch) {
                menu_add(menu, MENU_CHAT_LOGOUT_TWITCH, "Cerrar sesión en Twitch", true);
            } else {
                menu_add(menu, MENU_CHAT_LOGIN_TWITCH, "Iniciar sesión en Twitch para escribir…", true);
            }
            if self.chat_out.is_logged(Platform::Kick) {
                menu_add(menu, MENU_CHAT_LOGOUT_KICK, "Cerrar sesión en Kick", true);
            } else {
                menu_add(menu, MENU_CHAT_LOGIN_KICK, "Iniciar sesión en Kick para escribir…", true);
            }
            let to = CreatePopupMenu().unwrap_or_default();
            menu_add(to, MENU_CHAT_TO_BOTH, "Twitch y Kick", true);
            menu_add(to, MENU_CHAT_TO_TWITCH, "Solo Twitch", true);
            menu_add(to, MENU_CHAT_TO_KICK, "Solo Kick", true);
            let checked = match cfg.send_to.as_str() {
                "twitch" => MENU_CHAT_TO_TWITCH,
                "kick" => MENU_CHAT_TO_KICK,
                _ => MENU_CHAT_TO_BOTH,
            };
            let _ = CheckMenuRadioItem(to, MENU_CHAT_TO_BOTH, MENU_CHAT_TO_KICK, checked, MF_BYCOMMAND.0);
            menu_sub(menu, to, "Escribir en");
            menu_add(menu, MENU_CHAT_APPS, "Cambiar las aplicaciones de Twitch y Kick…", true);
            menu_sep(menu);
            menu_add(menu, MENU_CHAT_CLEAR, "Vaciar el chat", true);
            popup(self.hwnd, menu, at)
        };
        match cmd {
            MENU_CHAT_LOGIN_TWITCH => return self.login_chat(crate::chat::Platform::Twitch, false),
            MENU_CHAT_LOGIN_KICK => return self.login_chat(crate::chat::Platform::Kick, false),
            MENU_CHAT_APPS => return self.chat_apps(),
            MENU_CHAT_LOGOUT_TWITCH => return self.chat_out.send(crate::chat_send::Command::Logout(crate::chat::Platform::Twitch)),
            MENU_CHAT_LOGOUT_KICK => return self.chat_out.send(crate::chat_send::Command::Logout(crate::chat::Platform::Kick)),
            MENU_CHAT_TO_BOTH | MENU_CHAT_TO_TWITCH | MENU_CHAT_TO_KICK => {
                let to = match cmd {
                    MENU_CHAT_TO_TWITCH => "twitch",
                    MENU_CHAT_TO_KICK => "kick",
                    _ => "ambos",
                };
                if let Err(e) = self.engine.update_config(|c| c.chat.send_to = to.into()) {
                    message_box(self.hwnd, &format!("{e:#}"));
                }
                return;
            }
            _ => {}
        }
        let platform = match cmd {
            MENU_CHAT_TWITCH => "Twitch",
            MENU_CHAT_KICK => "Kick",
            MENU_CHAT_CLEAR => {
                unsafe {
                    SendMessageW(item(self.hwnd, ID_CHAT), LB_RESETCONTENT, None, None);
                }
                return;
            }
            _ => return,
        };
        let current = if cmd == MENU_CHAT_TWITCH { &cfg.twitch } else { &cfg.kick };
        let Some(answer) = prompt(
            self.hwnd,
            self.font,
            self.scale,
            &format!("Chat de {platform}"),
            &format!("Tu canal de {platform} (el nombre o la dirección; vacío para quitarlo):"),
            current.as_deref().unwrap_or(""),
        ) else {
            return;
        };
        let channel = match channel_name(&answer) {
            Ok(c) => c,
            Err(e) => return message_box(self.hwnd, &e),
        };
        let result = self.engine.update_config(|c| {
            if cmd == MENU_CHAT_TWITCH {
                c.chat.twitch = channel.clone();
            } else {
                c.chat.kick = channel.clone();
            }
        });
        if let Err(e) = result {
            return message_box(self.hwnd, &format!("{e:#}"));
        }
        // Se reconecta con los canales nuevos (el anterior se para al soltarlo).
        self.chat = None;
        self.chat = crate::chat::start(&self.engine.config().chat);
        self.chat_out.send(crate::chat_send::Command::Config(self.engine.config().chat));
        let note = match &channel {
            Some(c) => format!("Conectando al chat de {platform} ({c})…"),
            None => format!("Chat de {platform} quitado."),
        };
        self.add_chat_line(&theme::chat_encode('S', None, "", &note));
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn chat_note(&self, text: &str) {
        self.add_chat_line(&theme::chat_encode('S', None, "", text));
        let list = item(self.hwnd, ID_CHAT);
        unsafe {
            let n = SendMessageW(list, LB_GETCOUNT, None, None).0;
            SendMessageW(list, LB_SETTOPINDEX, Some(WPARAM((n - 1).max(0) as usize)), None);
        }
    }

    /// Intro en la caja del chat.
    fn send_chat(&mut self) {
        use crate::chat::Platform;
        let input = item(self.hwnd, ID_CHAT_INPUT);
        let text = get_text(input);
        if text.trim().is_empty() {
            return;
        }
        let msg = match crate::chat_send::check_message(&text) {
            Ok(m) => m,
            Err(e) => return self.chat_note(&format!("{e:#}")),
        };
        let cfg = self.engine.config().chat;
        let want = match cfg.send_to.as_str() {
            "twitch" => vec![Platform::Twitch],
            "kick" => vec![Platform::Kick],
            _ => vec![Platform::Twitch, Platform::Kick],
        };
        let logged = self.chat_out.logged.lock().clone();
        let to: Vec<Platform> = want.into_iter().filter(|p| logged.contains(p)).collect();
        if to.is_empty() {
            return self.chat_note("Para escribir, inicia sesión: clic derecho en el chat → Iniciar sesión en Twitch o en Kick.");
        }
        self.chat_out.send(crate::chat_send::Command::Send { to, text: msg });
        set_text(input, "");
    }

    /// Pide lo que falte (client id; en Kick también la clave secreta) e inicia sesión.
    /// Con `ask_all`, vuelve a preguntarlo todo (para cambiar de aplicación).
    fn login_chat(&mut self, platform: crate::chat::Platform, ask_all: bool) {
        use crate::chat::Platform;
        let cfg = self.engine.config().chat;
        let redirect = crate::chat_send::kick_redirect(cfg.kick_redirect_port);
        let (current, label) = match platform {
            Platform::Twitch => (
                cfg.twitch_client_id.clone(),
                "Para escribir en Twitch hace falta una aplicación tuya (se hace una vez):\n\
                 1. Entra en dev.twitch.tv/console → Aplicaciones → Registrar tu aplicación.\n\
                 2. Nombre: el que quieras. URL de redirección: http://localhost. Categoría: Chat Bot.\n\
                 3. Tipo de cliente: Público. Guarda y copia aquí su «ID de cliente»:"
                    .to_owned(),
            ),
            Platform::Kick => (
                cfg.kick_client_id.clone(),
                format!(
                    "Para escribir en Kick hace falta una aplicación tuya (se hace una vez; pide 2FA):\n\
                     1. Entra en kick.com/settings/developer y crea una aplicación.\n\
                     2. Dirección de vuelta (redirect URL): {redirect}\n\
                     3. Permisos: leer usuario, leer canal y escribir en el chat. Copia aquí su «Client ID»:"
                ),
            ),
        };
        let _client_id = match (&current, ask_all) {
            (Some(id), false) => id.clone(),
            _ => {
                let Some(v) = prompt(self.hwnd, self.font, self.scale, &format!("Escribir en {platform:?}"), &label, current.as_deref().unwrap_or("")) else { return };
                let v = v.trim().to_owned();
                if v.is_empty() || !v.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
                    return message_box(self.hwnd, "Ese «client id» no parece válido (solo letras, números, - y _).");
                }
                let result = self.engine.update_config(|c| match platform {
                    Platform::Twitch => c.chat.twitch_client_id = Some(v.clone()),
                    Platform::Kick => c.chat.kick_client_id = Some(v.clone()),
                });
                if let Err(e) = result {
                    return message_box(self.hwnd, &format!("{e:#}"));
                }
                v
            }
        };
        self.chat_out.send(crate::chat_send::Command::Config(self.engine.config().chat));
        match platform {
            Platform::Twitch => self.chat_out.send(crate::chat_send::Command::LoginTwitch),
            Platform::Kick => {
                let has_secret = Secrets::load().map(|s| s.has(crate::chat_send::KEY_KICK_SECRET)).unwrap_or(false);
                let secret = if has_secret && !ask_all {
                    None
                } else {
                    let label = "La «Client Secret» de tu aplicación de Kick (se guarda cifrada con tu usuario de Windows):";
                    let Some(v) = prompt_ex(self.hwnd, self.font, self.scale, "Escribir en Kick", label, "", true) else { return };
                    if v.trim().is_empty() {
                        return message_box(self.hwnd, "La clave secreta está vacía.");
                    }
                    Some(v.trim().to_owned())
                };
                self.chat_out.send(crate::chat_send::Command::LoginKick { secret });
            }
        }
        self.chat_note(&format!("{platform:?}: iniciando sesión…"));
    }

    /// Cambiar el client id (y la clave de Kick) de las aplicaciones.
    fn chat_apps(&mut self) {
        let choice = unsafe { MessageBoxW(Some(self.hwnd), w!("¿Cambiar la aplicación de Twitch? (No = la de Kick)"), w!("NoOBS"), MB_YESNOCANCEL | MB_ICONQUESTION) };
        match choice {
            IDYES => self.login_chat(crate::chat::Platform::Twitch, true),
            IDNO => self.login_chat(crate::chat::Platform::Kick, true),
            _ => {}
        }
    }

    fn hotkey_menu(&mut self, action: crate::hotkeys::HotkeyAction, at: (i32, i32)) {
        use crate::hotkeys::HotkeyAction;
        let keys = self.hotkey_for(&action);
        let is_record = action == HotkeyAction::ToggleRecord;
        let replay_on = self.engine.is_replay_active();
        let replay_keys = self.hotkey_for(&HotkeyAction::SaveReplay);
        let cmd = unsafe {
            let menu = CreatePopupMenu().unwrap_or_default();
            menu_add(menu, MENU_HOTKEY, &format!("Atajo de teclado…{}", keys.map(|k| format!(" ({k})")).unwrap_or_default()), true);
            if is_record {
                let recording = self.engine.is_recording();
                let paused = self.engine.is_recording_paused();
                menu_add(menu, MENU_RECORD_PAUSE, if paused { "Reanudar la grabación" } else { "Pausar la grabación" }, recording);
                let pause_keys = self.hotkey_for(&HotkeyAction::ToggleRecordPause);
                menu_add(menu, MENU_RECORD_PAUSE_HOTKEY, &format!("Atajo para pausar…{}", pause_keys.map(|k| format!(" ({k})")).unwrap_or_default()), true);
                menu_sep(menu);
                let secs = self.engine.config().recording.replay_secs;
                menu_add(menu, MENU_REPLAY_TOGGLE, &format!("Repetición instantánea ({secs} s en memoria)"), true);
                if replay_on {
                    let _ = CheckMenuItem(menu, MENU_REPLAY_TOGGLE, MF_CHECKED.0);
                }
                menu_add(menu, MENU_REPLAY_SAVE, "Guardar la repetición ahora", replay_on);
                menu_add(menu, MENU_REPLAY_HOTKEY, &format!("Atajo para guardar la repetición…{}", replay_keys.map(|k| format!(" ({k})")).unwrap_or_default()), true);
            }
            popup(self.hwnd, menu, at)
        };
        let result = match cmd {
            MENU_HOTKEY => self.ask_hotkey(action),
            MENU_REPLAY_TOGGLE if replay_on => {
                self.engine.stop_replay();
                Ok(())
            }
            MENU_REPLAY_TOGGLE => self.engine.start_replay(),
            MENU_REPLAY_SAVE => {
                self.save_replay();
                Ok(())
            }
            MENU_REPLAY_HOTKEY => self.ask_hotkey(HotkeyAction::SaveReplay),
            MENU_RECORD_PAUSE => self.engine.set_recording_paused(!self.engine.is_recording_paused()),
            MENU_RECORD_PAUSE_HOTKEY => self.ask_hotkey(HotkeyAction::ToggleRecordPause),
            _ => Ok(()),
        };
        if let Err(e) = result {
            message_box(self.hwnd, &format!("{e:#}"));
        }
    }

    /// Registra en Windows los atajos de la configuración si han cambiado.
    fn sync_hotkeys(&mut self) {
        let wanted = self.engine.config().hotkeys;
        if wanted == self.registered_hotkeys {
            return;
        }
        unsafe {
            for i in 0..self.registered_hotkeys.len() {
                let _ = UnregisterHotKey(Some(self.hwnd), i as i32 + 1);
            }
        }
        self.hotkey_errors.clear();
        for (i, h) in wanted.iter().enumerate() {
            let result = crate::hotkeys::parse(&h.keys).and_then(|(mods, vk)| {
                // MOD_NOREPEAT: mantener pulsado no repite la acción.
                unsafe { RegisterHotKey(Some(self.hwnd), i as i32 + 1, HOT_KEY_MODIFIERS(mods | 0x4000), vk) }.map_err(|_| anyhow::anyhow!("otro programa ya usa {}", h.keys))
            });
            if let Err(e) = result {
                self.hotkey_errors.push(format!("atajo de {}: {e:#}", h.action.describe()));
            }
        }
        self.registered_hotkeys = wanted;
    }

    fn on_hotkey(&mut self, id: usize) {
        use crate::hotkeys::HotkeyAction;
        let Some(h) = id.checked_sub(1).and_then(|i| self.registered_hotkeys.get(i)).cloned() else { return };
        let engine = self.engine.clone();
        let result: Result<()> = (|| {
            match &h.action {
                HotkeyAction::Scene { scene } => engine.set_scene(scene)?,
                HotkeyAction::ToggleMute { input } => {
                    let muted = engine.config().audio.inputs.iter().find(|i| &i.name == input).map(|i| i.muted).ok_or_else(|| anyhow::anyhow!("no existe la entrada «{input}»"))?;
                    engine.set_audio_muted(input, !muted)?;
                    self.flash(&format!("«{input}» {}", if muted { "activado" } else { "silenciado" }));
                }
                HotkeyAction::ToggleStream => {
                    if !engine.is_streaming() {
                        engine.start_stream()?;
                    } else if self.stop_armed.is_some_and(|t| t.elapsed().as_secs() < 3) {
                        self.stop_armed = None;
                        engine.stop_stream();
                    } else {
                        self.stop_armed = Some(Instant::now());
                        self.flash(&format!("Pulsa {} otra vez para terminar el directo", h.keys));
                    }
                }
                HotkeyAction::ToggleRecord => self.toggle_record(true)?,
                HotkeyAction::Transition => {
                    engine.studio_transition()?;
                    self.refresh_lists();
                }
                HotkeyAction::ToggleRecordPause => {
                    let paused = !engine.is_recording_paused();
                    engine.set_recording_paused(paused)?;
                    self.flash(if paused { "Grabación en pausa" } else { "Grabación reanudada" });
                }
                HotkeyAction::SaveReplay => self.save_replay(),
            }
            Ok(())
        })();
        if let Err(e) = result {
            self.flash(&format!("Atajo {}: {e:#}", h.keys));
        }
    }

    fn save_replay(&mut self) {
        match self.engine.save_replay() {
            Ok(p) => self.flash(&format!("Repetición guardada en {p}")),
            Err(e) => self.flash(&format!("Repetición: {e:#}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interfaz_json_de_antes_conserva_los_tamanos() {
        let ui = UiLayout::from_json(br#"{"side": 360, "bottom": 200, "scenes": 0.3, "sources": 0.6, "window": [1, 2, 3, 4], "maximized": false}"#);
        assert_eq!((ui.side, ui.bottom, ui.window), (360, 200, Some([1, 2, 3, 4])));
        assert_eq!(ui.panels.column, Arrangement::default().column);
        assert_eq!(ui.panels.column_cuts, [0.3, 0.6]);
        // Al guardar ya no se escriben los campos viejos, y al volver a leer sale lo mismo.
        let json = serde_json::to_vec(&ui).unwrap();
        assert!(!String::from_utf8_lossy(&json).contains("scenes"));
        assert_eq!(UiLayout::from_json(&json), ui);
        assert_eq!(UiLayout::from_json(b"basura"), UiLayout::default());
    }

    #[test]
    fn preview_sin_bandas() {
        // Área más alta que 16:9: el marco se ajusta al lienzo y queda centrado en vertical.
        let r = fit_aspect(RECT { left: 8, top: 8, right: 1002, bottom: 700 }, (1920, 1080));
        let (w, h) = (r.right - r.left - 2, r.bottom - r.top - 2);
        assert_eq!(w, 992);
        assert!((w as f32 / h as f32 - 16.0 / 9.0).abs() < 0.01);
        assert!(r.top > 8 && r.bottom < 700);
        // Área más ancha: se centra en horizontal.
        let r = fit_aspect(RECT { left: 0, top: 0, right: 2000, bottom: 562 }, (1920, 1080));
        assert_eq!((r.bottom - r.top, r.left), (562, (2000 - (r.right - r.left)) / 2));
    }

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

    #[test]
    fn nombres_de_canal() {
        assert_eq!(channel_name(" Sbitas "), Ok(Some("sbitas".into())));
        assert_eq!(channel_name("@Sbitas"), Ok(Some("sbitas".into())));
        assert_eq!(channel_name("https://www.twitch.tv/sbitas/"), Ok(Some("sbitas".into())));
        assert_eq!(channel_name("kick.com/sbitas"), Ok(Some("sbitas".into())));
        assert_eq!(channel_name("  "), Ok(None));
        assert!(channel_name("mi canal").is_err());
    }
}
