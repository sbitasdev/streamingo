//! Vista previa (swapchain D3D11 en su propia ventana): dibujo, arrastrar y recortar fuentes,
//! modo estudio y proyectores.

use super::*;
use anyhow::Context;
use windows::Win32::Graphics::Direct3D11::ID3D11Device;

#[derive(Clone, Copy)]
enum DragMode {
    Move,
    Resize,
    /// Alt + arrastrar: recorta los bordes agarrados.
    Crop(editor::CropEdges),
}

pub(super) struct Drag {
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

pub(super) struct Preview {
    pub(super) hwnd: HWND,
    /// None solo un instante al rehacerla (una ventana solo admite un swapchain a la vez).
    swapchain: Option<IDXGISwapChain1>,
    rtv: Option<ID3D11RenderTargetView>,
    /// Con qué dispositivo de la gráfica se creó: si el motor la recupera tras un TDR, se rehace.
    gpu_generation: u64,
    size: (u32, u32),
    comp: Compositor,
    outline: ID3D11Texture2D,
    pub(super) selected: Option<usize>,
    pub(super) drag: Option<Drag>,
    /// Fondo alrededor del lienzo (en los proyectores, negro).
    clear: [f32; 4],
    /// Proyector: siempre el programa, sin partir en modo estudio.
    projector: bool,
    /// Proyector de multiview: lo que sale y cada escena en miniatura, en cuadrícula.
    pub(super) multiview: bool,
    /// Dónde quedó cada miniatura en el último dibujo (para el clic): rectángulo y escena.
    cells: Vec<(Rect, String)>,
    /// Modo estudio en el último dibujo: a la izquierda la vista previa (la que se edita) y a
    /// la derecha el programa.
    studio: bool,
}

impl Preview {
    pub(super) fn new(engine: &Engine, hwnd: HWND) -> Result<Self> {
        let gpu_generation = engine.gpu_generation();
        let (swapchain, comp, outline) = Self::device_parts(engine, hwnd)?;
        Ok(Self {
            hwnd,
            swapchain: Some(swapchain),
            rtv: None,
            gpu_generation,
            size: (0, 0),
            comp,
            outline,
            selected: None,
            drag: None,
            clear: theme::PREVIEW_CLEAR,
            projector: false,
            multiview: false,
            cells: Vec::new(),
            studio: false,
        })
    }

    /// Lo que depende del dispositivo de la gráfica: swapchain, compositor y la textura del marco.
    fn device_parts(engine: &Engine, hwnd: HWND) -> Result<(IDXGISwapChain1, Compositor, ID3D11Texture2D)> {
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
        let swapchain = unsafe { factory.CreateSwapChainForHwnd(&gpu.device, hwnd, &desc, None, None) }.context("crear el swapchain")?;
        let red: Vec<u8> = (0..16).flat_map(|_| [40u8, 60, 255, 255]).collect();
        Ok((swapchain, Compositor::new(&gpu, 2, 2)?, texture_from_pixels(&gpu, 4, 4, &red)?))
    }

    /// El motor cambió de dispositivo (gráfica recuperada tras un TDR): se rehace lo de la
    /// gráfica conservando la selección y el resto.
    fn rebuild(&mut self, engine: &Engine) -> Result<()> {
        self.rtv = None;
        // La ventana solo admite un swapchain: el viejo tiene que soltarse del todo antes de
        // crear el nuevo, y el contexto del dispositivo viejo aún apunta a su búfer.
        if let Some(old) = self.swapchain.take()
            && let Ok(device) = unsafe { old.GetDevice::<ID3D11Device>() }
            && let Ok(ctx) = unsafe { device.GetImmediateContext() }
        {
            unsafe {
                ctx.ClearState();
                ctx.Flush();
            }
        }
        // Se apunta antes de intentarlo: si falla, no se reintenta en cada frame (se queda en
        // negro hasta la próxima recuperación) y el registro no se llena.
        self.gpu_generation = engine.gpu_generation();
        let (swapchain, comp, outline) = Self::device_parts(engine, self.hwnd)?;
        self.swapchain = Some(swapchain);
        self.comp = comp;
        self.outline = outline;
        self.size = (0, 0);
        log::info!("vista previa rehecha con la gráfica nueva");
        Ok(())
    }

    /// Multiview: en cuadrícula, lo que sale (borde rojo) y cada escena; la que se edita, con
    /// borde de color de acento. Las celdas se recuerdan para el clic.
    fn present_multiview(&mut self, engine: &Engine, swapchain: &IDXGISwapChain1, size: (u32, u32)) -> Result<()> {
        let Some(rtv) = self.rtv.clone() else { return Ok(()) };
        let scenes = engine.multiview_scenes();
        let cfg = engine.config();
        let program = engine.program_scene();
        let n = scenes.len() + 1;
        let cols = (n as f32).sqrt().ceil().max(1.0) as usize;
        let rows = n.div_ceil(cols);
        let (w, h) = (size.0 as f32, size.1 as f32);
        let gap = 6.0;
        let cell_w = ((w - gap * (cols as f32 + 1.0)) / cols as f32).max(1.0);
        let cell_h = ((h - gap * (rows as f32 + 1.0)) / rows as f32).max(1.0);
        let full = |texture, rect| DrawItem { texture, rect, crop: Crop::default(), opacity: 1.0, filters: Default::default(), xform: Default::default(), mask: None, lut: None };
        let mut items = Vec::new();
        self.cells.clear();
        let all = std::iter::once((None, engine.canvas())).chain(scenes.into_iter().map(|(n, t)| (Some(n), t)));
        for (i, (name, tex)) in all.enumerate() {
            let (c, r) = (i % cols, i / cols);
            let area = Rect { x: gap + c as f32 * (cell_w + gap), y: gap + r as f32 * (cell_h + gap), w: cell_w, h: cell_h };
            let rect = fit_rect(area, (cfg.video.width, cfg.video.height));
            items.push(full(tex, rect));
            // Lo que sale, en rojo; la escena en directo y la que se edita, marcadas también.
            let mark = match &name {
                None => true,
                Some(n) => *n == program,
            };
            if mark {
                let t = 3.0;
                for edge in [
                    Rect { x: rect.x - t, y: rect.y - t, w: rect.w + 2.0 * t, h: t },
                    Rect { x: rect.x - t, y: rect.y + rect.h, w: rect.w + 2.0 * t, h: t },
                    Rect { x: rect.x - t, y: rect.y, w: t, h: rect.h },
                    Rect { x: rect.x + rect.w, y: rect.y, w: t, h: rect.h },
                ] {
                    items.push(full(self.outline.clone(), edge));
                }
            }
            if let Some(n) = name {
                self.cells.push((rect, n));
            }
        }
        self.comp.render_to(&rtv, size.0, size.1, &items, self.clear)?;
        unsafe {
            let _ = swapchain.Present(0, DXGI_PRESENT(0));
        }
        Ok(())
    }

    /// Multiview: la escena de la celda bajo el punto (en píxeles de la ventana).
    pub(super) fn cell_at(&self, x: i32, y: i32) -> Option<String> {
        self.cells.iter().find(|(r, _)| x as f32 >= r.x && x as f32 <= r.x + r.w && y as f32 >= r.y && y as f32 <= r.y + r.h).map(|(_, n)| n.clone())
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

    pub(super) fn present(&mut self, engine: &Engine) -> Result<()> {
        if engine.gpu_generation() != self.gpu_generation {
            self.rebuild(engine)?;
        }
        let Some(swapchain) = self.swapchain.clone() else { return Ok(()) };
        let size = self.client_size();
        if size != self.size || self.rtv.is_none() {
            self.rtv = None;
            unsafe {
                swapchain.ResizeBuffers(0, size.0, size.1, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0)).context("ResizeBuffers")?;
                let back: ID3D11Texture2D = swapchain.GetBuffer(0)?;
                let mut rtv = None;
                engine.gpu().device.CreateRenderTargetView(&back, None, Some(&mut rtv))?;
                self.rtv = rtv;
            }
            self.size = size;
        }
        if self.multiview {
            return self.present_multiview(engine, &swapchain, size);
        }
        // Escena vertical en edición: se ve (y se edita) el lienzo vertical, solo. Un grupo en
        // edición: su lienzo aparte, solo (lo que sale no cambia).
        let group = if self.projector || !engine.editing_group() { None } else { engine.preview_canvas().map(|t| (t, engine.edit_canvas_size())) };
        let vertical = if self.projector || !engine.editing_vertical() { group } else { engine.vertical_canvas() };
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
            let _ = swapchain.Present(0, DXGI_PRESENT(0));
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

pub(super) const MENU_PROJECTOR: u32 = 4000; // 4000–4099: una por pantalla
pub(super) const MENU_PROJECTOR_WINDOW: u32 = 4100;
pub(super) const MENU_PROJECTOR_CLOSE: u32 = 4101;
pub(super) const MENU_SCREENSHOT: u32 = 4102;
const MENU_SCREENSHOT_HOTKEY: u32 = 4103;
pub(super) const MENU_STATS: u32 = 4104;
pub(super) const MENU_ABOUT: u32 = 4106;
pub(super) const MENU_MULTIVIEW: u32 = 4105;

impl App {
    /// Clic derecho en la vista previa: proyectores.
    pub(super) fn preview_menu(&mut self, at: (i32, i32)) {
        let cmd = unsafe {
            let menu = CreatePopupMenu().unwrap_or_default();
            let full = self.projector_screens_menu();
            let studio = self.engine.studio_mode();
            menu_add(menu, MENU_STUDIO, "Modo estudio (editar sin que salga)", true);
            if studio {
                let _ = CheckMenuItem(menu, MENU_STUDIO, MF_CHECKED.0);
            }
            menu_add(menu, MENU_STUDIO_GO, "Pasar a directo", studio);
            menu_sep(menu);
            menu_sub(menu, full, "Proyector a pantalla completa");
            menu_add(menu, MENU_PROJECTOR_WINDOW, "Proyector en ventana", true);
            menu_add(menu, MENU_MULTIVIEW, "Multiview (todas las escenas)", true);
            menu_sep(menu);
            menu_add(menu, MENU_PROJECTOR_CLOSE, "Cerrar los proyectores", !self.projectors.is_empty());
            menu_sep(menu);
            let shot_keys = self.hotkey_for(&crate::hotkeys::HotkeyAction::Screenshot);
            menu_add(menu, MENU_SCREENSHOT, &format!("Guardar captura (PNG){}", shot_keys.map(|k| format!(" ({k})")).unwrap_or_default()), true);
            menu_add(menu, MENU_SCREENSHOT_HOTKEY, "Atajo para la captura…", true);
            menu_add(menu, MENU_STATS, "Estadísticas…", true);
            menu_sep(menu);
            let sub = CreatePopupMenu().unwrap_or_default();
            self.add_panel_items(sub, None);
            menu_sub(menu, sub, "Paneles");
            menu_sep(menu);
            menu_add(menu, MENU_ABOUT, "Acerca de Streamingo…", true);
            popup(self.hwnd, menu, at)
        };
        if !self.on_panel_cmd(cmd, None) {
            self.on_preview_cmd(cmd);
        }
    }

    /// Submenú con un proyector a pantalla completa por pantalla.
    pub(super) fn projector_screens_menu(&self) -> HMENU {
        let full = unsafe { CreatePopupMenu().unwrap_or_default() };
        for (i, m) in crate::capture::monitors().iter().enumerate().take(MAX_MENU_ITEMS) {
            let (w, h) = monitor_size(*m);
            menu_add(full, MENU_PROJECTOR + i as u32, &format!("Pantalla {} ({w}×{h})", i + 1), true);
        }
        full
    }

    /// Las órdenes del menú de la vista previa (también las usa la barra de menús).
    pub(super) fn on_preview_cmd(&mut self, cmd: u32) -> bool {
        let monitors = crate::capture::monitors();
        match cmd {
            MENU_STUDIO | MENU_STUDIO_GO => {
                let r = if cmd == MENU_STUDIO { self.engine.set_studio_mode(!self.engine.studio_mode()) } else { self.engine.studio_transition() };
                if let Err(e) = r {
                    message_box(self.hwnd, &format!("{e:#}"));
                }
                self.refresh_lists();
            }
            MENU_PROJECTOR_WINDOW => self.open_projector(None, false),
            MENU_MULTIVIEW => self.open_projector(None, true),
            MENU_SCREENSHOT => self.save_screenshot(),
            MENU_STATS => self.open_stats(),
            MENU_ABOUT => unsafe {
                MessageBoxW(Some(self.hwnd), &wide(&crate::legal::about()), &tw("Acerca de Streamingo"), MB_OK | MB_ICONINFORMATION);
            },
            MENU_SCREENSHOT_HOTKEY => {
                if let Err(e) = self.ask_hotkey(crate::hotkeys::HotkeyAction::Screenshot) {
                    message_box(self.hwnd, &format!("{e:#}"));
                }
            }
            MENU_PROJECTOR_CLOSE => {
                for p in self.projectors.drain(..) {
                    unsafe {
                        let _ = DestroyWindow(p.hwnd);
                    }
                }
            }
            _ if (MENU_PROJECTOR..MENU_PROJECTOR + 100).contains(&cmd) => self.open_projector(monitors.get((cmd - MENU_PROJECTOR) as usize).copied(), false),
            _ => return false,
        }
        true
    }

    /// El directo a pantalla completa en `monitor`, o en una ventana normal. Esc lo cierra.
    fn open_projector(&mut self, monitor: Option<HMONITOR>, multiview: bool) {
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
                w!("StreamingoProjector"),
                &tw("Streamingo · Proyector (Esc para cerrar)"),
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
            p.multiview = multiview;
            if multiview {
                let _ = SetWindowTextW(hwnd, &tw("Streamingo · Multiview (clic en una escena para ponerla; Esc para cerrar)"));
                self.engine.set_multiview(true);
            }
            // Para el clic del multiview, la ventana sabe a qué App pertenece.
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, self as *mut App as isize);
            self.projectors.push(p);
            let _ = SetForegroundWindow(hwnd);
            Ok(())
        })();
        if let Err(e) = result {
            message_box(self.hwnd, &format!("No se pudo abrir el proyector: {e:#}"));
        }
    }
}

/// Proyector: solo se dibuja (desde el temporizador de la ventana principal). Esc, o clic
/// derecho → Cerrar, lo cierran.
pub(super) unsafe extern "system" fn projector_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_LBUTTONDOWN => {
                let a = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut App;
                if !a.is_null() {
                    let (x, y) = ((lparam.0 & 0xFFFF) as i16 as i32, ((lparam.0 >> 16) & 0xFFFF) as i16 as i32);
                    let scene = (*a).projectors.iter().find(|p| p.hwnd == hwnd && p.multiview).and_then(|p| p.cell_at(x, y));
                    if let Some(s) = scene
                        && let Err(e) = (*a).engine.set_program_scene(&s)
                    {
                        log::warn!("multiview: {e:#}");
                    }
                }
                LRESULT(0)
            }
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

pub(super) unsafe extern "system" fn preview_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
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
