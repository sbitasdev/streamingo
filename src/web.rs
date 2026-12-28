//! Fuentes web (los overlays HTML: rangos, alertas, canción, chat…) con WebView2.
//!
//! WebView2 no tiene render fuera de pantalla, pero sí puede dibujar en un Visual de
//! Windows.UI.Composition (composition controller). Ese Visual se captura con
//! Windows.Graphics.Capture, que devuelve texturas D3D11 con alfa: el fondo de la
//! página queda transparente, como en las fuentes de navegador de OBS.
//!
//! Cada fuente vive en su propio hilo STA con su bucle de mensajes y una ventana
//! anfitriona fuera de la pantalla. Los procesos de WebView2 cuelgan de Streamingo, así
//! que su sonido (alertas) se puede capturar con el loopback por proceso.

use crate::capture::{Capture, Target};
use crate::gpu::Gpu;
use crate::sources::VideoSource;
use anyhow::{Context, Result, anyhow};
use parking_lot::Mutex;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Duration;
use webview2_com::Microsoft::Web::WebView2::Win32 as wv;
use webview2_com::{
    CoreWebView2EnvironmentOptions, CreateCoreWebView2CompositionControllerCompletedHandler, CreateCoreWebView2ControllerCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler, NavigationCompletedEventHandler,
};
use windows::Foundation::Numerics::Vector2;
use windows::Graphics::Capture::GraphicsCaptureItem;
use windows::UI::Composition::{Compositor, Visual};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::System::WinRT::{CreateDispatcherQueueController, DQTAT_COM_STA, DQTYPE_THREAD_CURRENT, DispatcherQueueOptions};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Interface, w};
use windows62::core::Interface as Interface62;

/// Argumentos de Chromium: que no frene la página por estar "oculta" fuera de pantalla
/// y que las alertas puedan sonar sin que nadie haga clic.
const BROWSER_ARGS: &str = "--disable-features=CalculateNativeWinOcclusion --disable-background-timer-throttling \
--disable-renderer-backgrounding --disable-backgrounding-occluded-windows --autoplay-policy=no-user-gesture-required";

/// Los argumentos de las fuentes web. Chromium dibuja las páginas a los Hz del monitor: con uno de
/// 144 y un vídeo de 60, más de la mitad del trabajo se tira. Se limitan a los fps del lienzo, como
/// hace OBS, y el gasto de los overlays animados baja a la mitad. Se deciden una vez: todas las
/// fuentes comparten navegador y WebView2 no lo abre con argumentos distintos (y el lienzo tampoco
/// cambia de fps sin reiniciar).
fn source_args(canvas_fps: u32) -> &'static str {
    static ARGS: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ARGS.get_or_init(|| match page_rate(canvas_fps, crate::capture::max_refresh_hz()) {
        Some(rate) => {
            log::info!("fuentes web limitadas a unos {canvas_fps} fps");
            format!("{BROWSER_ARGS} --fake-vsync-rate={rate}")
        }
        None => BROWSER_ARGS.to_owned(),
    })
}

/// El ritmo que se pide a Chromium para que las páginas vayan a `fps`, o `None` si el monitor más
/// rápido (`hz`; 0 = no se sabe) ya va parecido: entonces su propio ritmo sale más regular. Se pide
/// algo más porque Chromium redondea la espera a milisegundos hacia arriba: con 60 dibuja a 57; con
/// 64, a 60. Si una versión futura quita la opción, la ignora y las páginas van como antes.
fn page_rate(fps: u32, hz: u32) -> Option<u32> {
    let fps = fps.max(1);
    (hz == 0 || hz > fps + fps / 4).then(|| fps + fps.div_ceil(15))
}

pub struct WebSource {
    capture: Arc<Mutex<Option<Capture>>>,
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
}

unsafe impl Send for WebSource {}
unsafe impl Sync for WebSource {}

impl VideoSource for WebSource {
    fn frame(&self) -> Option<(ID3D11Texture2D, u64)> {
        let c = self.capture.lock();
        let l = c.as_ref()?.latest.lock();
        l.texture.clone().map(|t| (t, l.frame_id))
    }
}

impl Drop for WebSource {
    fn drop(&mut self) {
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// La URL sin parámetros, para el registro: los parámetros pueden llevar sesiones privadas.
fn short(url: &str) -> &str {
    url.split(['?', '#']).next().unwrap_or(url)
}

fn wv_err(e: webview2_com::Error) -> anyhow::Error {
    anyhow!("WebView2: {e:?}")
}

/// Carpeta de datos de WebView2. Dos Streamingo con la misma carpeta comparten el navegador: las
/// páginas del segundo cuelgan del primero y su sonido no se captura (la captura es por árbol
/// de procesos). Así que cada Streamingo abierto coge un hueco libre: el primero, `WebView2`; los
/// demás, `WebView2-2`, `WebView2-3`… Los huecos se reutilizan, no se acumulan carpetas.
fn user_data_folder() -> String {
    static FOLDER: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    FOLDER
        .get_or_init(|| {
            let base = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".into());
            let slot = claim_slot(|n| {
                use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
                use windows::Win32::System::Threading::CreateMutexW;
                // El mutex con nombre vive mientras viva el proceso (no se cierra a propósito).
                let name = windows::core::HSTRING::from(format!("Local\\Streamingo-WebView2-{n}"));
                let Ok(m) = (unsafe { CreateMutexW(None, false, &name) }) else { return false };
                if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
                    // Es de otro Streamingo: no hay que quedárselo abierto, o seguiría vivo cuando ese se cierre.
                    let _ = unsafe { windows::Win32::Foundation::CloseHandle(m) };
                    return false;
                }
                true
            });
            if slot != 1 {
                log::info!("hay otro Streamingo abierto: las fuentes web usan la carpeta WebView2-{slot}");
            }
            folder_for(&base, slot)
        })
        .clone()
}

/// El primer hueco (1..=8) que `free` consigue coger; si están todos, el 1.
fn claim_slot(mut free: impl FnMut(u32) -> bool) -> u32 {
    (1..=8).find(|&n| free(n)).unwrap_or(1)
}

fn folder_for(base: &str, slot: u32) -> String {
    if slot == 1 { format!("{base}\\Streamingo\\WebView2") } else { format!("{base}\\Streamingo\\WebView2-{slot}") }
}

impl WebSource {
    pub fn open(gpu: &Gpu, url: &str, (width, height): (u32, u32), css: Option<&str>, canvas_fps: u32) -> Result<Self> {
        let args = source_args(canvas_fps);
        crate::sources::pixel_bytes(width, height).context("la página web")?;
        let capture = Arc::new(Mutex::new(None));
        let (ready_tx, ready_rx) = mpsc::channel::<Result<u32>>();
        let (cap, g, u, css) = (capture.clone(), gpu.clone(), url.to_owned(), css.map(str::to_owned));
        let thread = std::thread::Builder::new().name(crate::threads::safe_name(&format!("web {}", short(url)))).spawn(move || {
            let tid = unsafe { GetCurrentThreadId() };
            match host(&g, &u, (width, height), css.as_deref(), args, &cap) {
                Ok(guard) => {
                    let _ = ready_tx.send(Ok(tid));
                    pump(&guard);
                    drop(guard);
                }
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                }
            }
            cap.lock().take();
        })?;
        let thread_id = ready_rx.recv_timeout(Duration::from_secs(20)).map_err(|_| anyhow!("WebView2 no arrancó a tiempo"))??;
        log::info!("fuente web {} ({width}x{height})", short(url));
        Ok(Self { capture, thread_id, thread: Some(thread) })
    }
}

/// Bucle de mensajes del hilo. Cada 5 s, si la página no cargó (servidor de overlays
/// aún apagado, sin internet…), se vuelve a intentar.
fn pump(h: &Hosted) {
    let mut msg = MSG::default();
    unsafe {
        let timer = SetTimer(None, 0, 5000, None);
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.message == WM_TIMER && msg.hwnd.is_invalid() {
                if h.failed.get() {
                    let _ = h.webview.Navigate(&windows62::core::HSTRING::from(h.url.as_str()));
                }
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = KillTimer(None, timer);
    }
}

/// Lo que hay que mantener vivo mientras la fuente existe.
struct Hosted {
    controller: wv::ICoreWebView2Controller,
    webview: wv::ICoreWebView2,
    url: String,
    failed: Rc<Cell<bool>>,
    _composition: wv::ICoreWebView2CompositionController,
    _target: windows::UI::Composition::Desktop::DesktopWindowTarget,
    _queue: windows::System::DispatcherQueueController,
    hwnd: HWND,
}

impl Drop for Hosted {
    fn drop(&mut self) {
        unsafe {
            let _ = self.controller.Close();
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn host(gpu: &Gpu, url: &str, (width, height): (u32, u32), css: Option<&str>, args: &str, capture: &Mutex<Option<Capture>>) -> Result<Hosted> {
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().context("COM STA")?;
        let queue = CreateDispatcherQueueController(DispatcherQueueOptions {
            dwSize: std::mem::size_of::<DispatcherQueueOptions>() as u32,
            threadType: DQTYPE_THREAD_CURRENT,
            apartmentType: DQTAT_COM_STA,
        })?;
        let compositor = Compositor::new()?;
        let root = compositor.CreateContainerVisual()?;
        root.SetSize(Vector2 { x: width as f32, y: height as f32 })?;

        // Ventana anfitriona visible pero fuera de cualquier monitor: nunca se ve ni roba el foco.
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("Streamingo web"),
            WS_POPUP | WS_VISIBLE,
            -32000,
            -32000,
            width as i32,
            height as i32,
            None,
            None,
            None,
            None,
        )?;
        let interop: ICompositorDesktopInterop = compositor.cast()?;
        let target = interop.CreateDesktopWindowTarget(hwnd, false)?;
        target.SetRoot(&root)?;

        let hwnd62 = windows62::Win32::Foundation::HWND(hwnd.0);
        let options = CoreWebView2EnvironmentOptions::default();
        options.set_additional_browser_arguments(args.to_owned());
        let options: wv::ICoreWebView2EnvironmentOptions = options.into();
        let folder = HSTRING::from(user_data_folder());
        let folder62 = windows62::core::PCWSTR(folder.as_ptr());

        let (tx, rx) = mpsc::channel();
        CreateCoreWebView2EnvironmentCompletedHandler::wait_for_async_operation(
            Box::new(move |handler| {
                wv::CreateCoreWebView2EnvironmentWithOptions(windows62::core::PCWSTR::null(), folder62, &options, &handler).map_err(webview2_com::Error::WindowsError)
            }),
            Box::new(move |res, env| {
                res?;
                let _ = tx.send(env);
                Ok(())
            }),
        )
        .map_err(wv_err)?;
        let env = rx.recv()?.ok_or_else(|| anyhow!("WebView2 no está instalado"))?;
        let env3: wv::ICoreWebView2Environment3 = Interface62::cast(&env).map_err(|e| anyhow!("WebView2 demasiado antiguo: {e}"))?;

        let (tx, rx) = mpsc::channel();
        CreateCoreWebView2CompositionControllerCompletedHandler::wait_for_async_operation(
            Box::new(move |handler| env3.CreateCoreWebView2CompositionController(hwnd62, &handler).map_err(webview2_com::Error::WindowsError)),
            Box::new(move |res, ctrl| {
                res?;
                let _ = tx.send(ctrl);
                Ok(())
            }),
        )
        .map_err(wv_err)?;
        let composition = rx.recv()?.ok_or_else(|| anyhow!("sin controlador de WebView2"))?;
        let controller: wv::ICoreWebView2Controller = Interface62::cast(&composition)?;
        controller.SetBounds(windows62::Win32::Foundation::RECT { left: 0, top: 0, right: width as i32, bottom: height as i32 })?;
        controller.SetIsVisible(true)?;
        if let Ok(c2) = Interface62::cast::<wv::ICoreWebView2Controller2>(&controller) {
            c2.SetDefaultBackgroundColor(wv::COREWEBVIEW2_COLOR { A: 0, R: 0, G: 0, B: 0 })?;
        }
        // El Visual es el mismo objeto COM en las dos versiones del crate windows.
        let root_unknown: windows::core::IUnknown = root.cast()?;
        let root62 = <windows62::core::IUnknown as Interface62>::from_raw(root_unknown.into_raw());
        composition.SetRootVisualTarget(&root62)?;

        let webview = controller.CoreWebView2()?;
        // Sin la página de error de Edge: si el servidor no responde, el fallo se ve un
        // instante en el directo antes de pasar a about:blank (y se repite cada 5 s).
        webview.Settings()?.SetIsBuiltInErrorPageEnabled(false)?;
        // El "CSS personalizado" de OBS: se inyecta en cada documento antes de que cargue.
        if let Some(css) = css {
            let js = format!(
                "(()=>{{const s=document.createElement('style');s.textContent={};const add=()=>(document.head||document.documentElement).appendChild(s);document.readyState==='loading'?document.addEventListener('DOMContentLoaded',add):add();}})();",
                serde_json::to_string(css)?
            );
            webview.AddScriptToExecuteOnDocumentCreated(&windows62::core::HSTRING::from(js), None)?;
        }
        // Si la página falla, se deja en blanco (transparente) en vez de la página de error.
        let failed = Rc::new(Cell::new(false));
        let f2 = failed.clone();
        let handler = NavigationCompletedEventHandler::create(Box::new(move |wv: Option<wv::ICoreWebView2>, args: Option<wv::ICoreWebView2NavigationCompletedEventArgs>| {
            let (Some(wv), Some(args)) = (wv, args) else { return Ok(()) };
            let mut ok = windows62::core::BOOL(0);
            args.IsSuccess(&mut ok)?;
            if !ok.as_bool() {
                if !f2.get() {
                    log::warn!("fuente web sin cargar; se reintenta cada 5 s");
                }
                f2.set(true);
                wv.Navigate(&windows62::core::HSTRING::from("about:blank"))?;
            } else {
                let mut src = windows62::core::PWSTR::null();
                wv.Source(&mut src)?;
                let source = webview2_com::take_pwstr(src);
                if source != "about:blank" {
                    f2.set(false);
                }
            }
            Ok(())
        }));
        let mut token = 0i64;
        webview.add_NavigationCompleted(&handler, &mut token)?;
        webview.Navigate(&windows62::core::HSTRING::from(url))?;

        let visual: Visual = root.cast()?;
        let item = GraphicsCaptureItem::CreateFromVisual(&visual)?;
        *capture.lock() = Some(Capture::start(gpu, Target::Item(item))?);
        Ok(Hosted { controller, webview, url: url.to_owned(), failed, _composition: composition, _target: target, _queue: queue, hwnd })
    }
}

/// Navegadores de WebView2 que no son de las fuentes (la vista previa de la ventana de
/// Alertas): su sonido no va al directo, así que la captura de «Sonido web» no los coge.
static PRIVATE_BROWSERS: Mutex<Vec<u32>> = Mutex::new(Vec::new());

/// Si `pid` es el navegador de una vista previa (no de las fuentes).
pub fn is_private_browser(pid: u32) -> bool {
    PRIVATE_BROWSERS.lock().contains(&pid)
}

/// Una página web dentro de una ventana de la interfaz (la vista previa de las alertas), con
/// su propio navegador (otra carpeta de datos): lo que suena en ella se oye en los altavoces
/// pero no entra en la captura de las fuentes web. Vive en su hilo STA (el de la interfaz no
/// lo es) con una ventana hija de la de la interfaz; abrirla no espera a que arranque.
pub struct EmbeddedView {
    thread_id: u32,
}

impl EmbeddedView {
    /// `rect` en píxeles de `parent`; `zoom` encoge la página (1920 de ancho en una caja de
    /// 576 → 0,3); `bg` es el color de debajo de la página transparente. Si no arranca, lo dice
    /// en `status` (un texto de la ventana, debajo de donde iría la página).
    pub fn open(parent: HWND, rect: (i32, i32, i32, i32), url: &str, zoom: f64, bg: [u8; 3], status: HWND) -> Result<Self> {
        let (tx, rx) = mpsc::channel();
        let (url, parent_raw, status_raw) = (url.to_owned(), parent.0 as isize, status.0 as isize);
        std::thread::Builder::new().name("vista previa web".into()).spawn(move || {
            let _ = tx.send(unsafe { GetCurrentThreadId() });
            let (parent, status) = (HWND(parent_raw as *mut _), HWND(status_raw as *mut _));
            match embedded(parent, rect, &url, zoom, bg) {
                Ok((controller, child, pid)) => {
                    let mut msg = MSG::default();
                    unsafe {
                        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                            let _ = TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                        let _ = controller.Close();
                        let _ = DestroyWindow(child);
                    }
                    // El navegador tarda un poco en cerrarse: se sigue apartando un rato, por si
                    // mientras tanto se abre la captura de «Sonido web».
                    std::thread::sleep(Duration::from_secs(10));
                    PRIVATE_BROWSERS.lock().retain(|p| *p != pid);
                }
                Err(e) => {
                    log::warn!("vista previa web: {e:#}");
                    let text = crate::i18n::t("Sin vista previa: WebView2 no arrancó (mira el registro)");
                    unsafe {
                        let _ = SetWindowTextW(status, &HSTRING::from(&*text));
                    }
                }
            }
        })?;
        let thread_id = rx.recv_timeout(Duration::from_secs(5)).map_err(|_| anyhow!("la vista previa no arrancó"))?;
        Ok(Self { thread_id })
    }
}

impl Drop for EmbeddedView {
    fn drop(&mut self) {
        // Sin esperar: el hilo cierra su navegador por su cuenta.
        unsafe {
            let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}

/// Crea, en el hilo actual, la ventana hija y su WebView2. Devuelve el controlador, la ventana
/// y el proceso del navegador.
fn embedded(parent: HWND, rect: (i32, i32, i32, i32), url: &str, zoom: f64, bg: [u8; 3]) -> Result<(wv::ICoreWebView2Controller, HWND, u32)> {
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().context("COM STA")?;
        let (x, y, w, h) = rect;
        // Sin WM_PARENTNOTIFY: la ventana de la interfaz es de otro hilo.
        let child = CreateWindowExW(WS_EX_NOPARENTNOTIFY, w!("STATIC"), w!(""), WS_CHILD | WS_VISIBLE, x, y, w, h, Some(parent), None, None, None)?;
        let options = CoreWebView2EnvironmentOptions::default();
        options.set_additional_browser_arguments(BROWSER_ARGS.to_owned());
        let options: wv::ICoreWebView2EnvironmentOptions = options.into();
        let folder = HSTRING::from(format!("{}-vista", user_data_folder()));
        let folder62 = windows62::core::PCWSTR(folder.as_ptr());
        let (tx, rx) = mpsc::channel();
        CreateCoreWebView2EnvironmentCompletedHandler::wait_for_async_operation(
            Box::new(move |handler| {
                wv::CreateCoreWebView2EnvironmentWithOptions(windows62::core::PCWSTR::null(), folder62, &options, &handler).map_err(webview2_com::Error::WindowsError)
            }),
            Box::new(move |res, env| {
                res?;
                let _ = tx.send(env);
                Ok(())
            }),
        )
        .map_err(wv_err)?;
        let env = rx.recv()?.ok_or_else(|| anyhow!("WebView2 no está instalado"))?;
        let child62 = windows62::Win32::Foundation::HWND(child.0);
        let (tx, rx) = mpsc::channel();
        CreateCoreWebView2ControllerCompletedHandler::wait_for_async_operation(
            Box::new(move |handler| env.CreateCoreWebView2Controller(child62, &handler).map_err(webview2_com::Error::WindowsError)),
            Box::new(move |res, ctrl| {
                res?;
                let _ = tx.send(ctrl);
                Ok(())
            }),
        )
        .map_err(wv_err)?;
        let controller = rx.recv()?.ok_or_else(|| anyhow!("sin controlador de WebView2"))?;
        controller.SetBounds(windows62::Win32::Foundation::RECT { left: 0, top: 0, right: w, bottom: h })?;
        controller.SetZoomFactor(zoom)?;
        if let Ok(c2) = Interface62::cast::<wv::ICoreWebView2Controller2>(&controller) {
            c2.SetDefaultBackgroundColor(wv::COREWEBVIEW2_COLOR { A: 255, R: bg[0], G: bg[1], B: bg[2] })?;
        }
        controller.SetIsVisible(true)?;
        let webview = controller.CoreWebView2()?;
        let settings = webview.Settings()?;
        settings.SetIsBuiltInErrorPageEnabled(false)?;
        settings.SetAreDefaultContextMenusEnabled(false)?;
        settings.SetIsZoomControlEnabled(false)?;
        let mut pid = 0u32;
        webview.BrowserProcessId(&mut pid)?;
        PRIVATE_BROWSERS.lock().push(pid);
        webview.Navigate(&windows62::core::HSTRING::from(url))?;
        log::info!("vista previa web {} (navegador {pid})", short(url));
        Ok((controller, child, pid))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn las_paginas_van_a_los_fps_del_lienzo() {
        // Monitor rápido, o sin saberlo: se limita.
        assert_eq!((page_rate(60, 144), page_rate(60, 0), page_rate(30, 60)), (Some(64), Some(64), Some(32)));
        // Monitor parecido al lienzo: se queda con su ritmo.
        assert_eq!((page_rate(60, 60), page_rate(60, 59), page_rate(60, 75), page_rate(120, 144)), (None, None, None, None));
        assert_eq!(page_rate(0, 60), Some(2));
    }

    #[test]
    fn cada_streamingo_coge_un_hueco_de_webview2() {
        assert_eq!(claim_slot(|_| true), 1);
        assert_eq!(claim_slot(|n| n > 2), 3);
        assert_eq!(claim_slot(|_| false), 1);
        assert_eq!(folder_for("C:\\L", 1), "C:\\L\\Streamingo\\WebView2");
        assert_eq!(folder_for("C:\\L", 2), "C:\\L\\Streamingo\\WebView2-2");
    }
}
