//! Captura de monitor y ventana con Windows.Graphics.Capture.
//!
//! Cada frame que llega se copia a una textura propia (el pool de WGC hay que
//! devolverlo enseguida). El compositor lee siempre el último frame copiado.

use crate::gpu::{Gpu, texture_size};
use anyhow::{Context, Result};
use parking_lot::Mutex;
use std::sync::Arc;
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Direct3D11::{D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{HMONITOR, MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint};
use windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess;
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::core::Interface;

pub enum Target {
    PrimaryMonitor,
    Monitor(HMONITOR),
    Window(HWND),
    /// Cualquier elemento ya creado (por ejemplo el Visual de una fuente web).
    Item(GraphicsCaptureItem),
}

/// Último frame capturado. `frame_id` sube con cada frame nuevo, para no redibujar si no cambió.
pub struct Latest {
    pub texture: Option<ID3D11Texture2D>,
    pub frame_id: u64,
}

unsafe impl Send for Latest {}

pub struct Capture {
    pub latest: Arc<Mutex<Latest>>,
    session: GraphicsCaptureSession,
    pool: Direct3D11CaptureFramePool,
    /// La ventana capturada (None si es un monitor u otro elemento): se mira si sigue existiendo.
    window: Option<HWND>,
}

impl Capture {
    pub fn start(gpu: &Gpu, target: Target) -> Result<Self> {
        let window = if let Target::Window(w) = &target { Some(*w) } else { None };
        let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        let item: GraphicsCaptureItem = unsafe {
            match target {
                Target::PrimaryMonitor => interop.CreateForMonitor(MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY)),
                Target::Monitor(m) => interop.CreateForMonitor(m),
                Target::Window(w) => interop.CreateForWindow(w),
                Target::Item(item) => Ok(item),
            }
        }
        .context("no se pudo crear el elemento de captura")?;
        let size = item.Size()?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&gpu.winrt_device, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, size)?;
        let session = pool.CreateCaptureSession(&item)?;
        // Sin el borde amarillo de captura y con cursor. Si el sistema no lo permite, se sigue igual.
        let _ = session.SetIsBorderRequired(false);
        let _ = session.SetIsCursorCaptureEnabled(true);

        let latest = Arc::new(Mutex::new(Latest { texture: None, frame_id: 0 }));
        let (latest2, gpu2) = (latest.clone(), gpu.clone());
        let last_size = Mutex::new((size.Width, size.Height));
        pool.FrameArrived(&TypedEventHandler::new(move |pool: windows::core::Ref<Direct3D11CaptureFramePool>, _| {
            let Some(pool) = pool.as_ref() else { return Ok(()) };
            let frame = pool.TryGetNextFrame()?;
            let size = frame.ContentSize()?;
            let surface = frame.Surface()?;
            let access: IDirect3DDxgiInterfaceAccess = surface.cast()?;
            let src: ID3D11Texture2D = unsafe { access.GetInterface()? };
            let (sw, sh) = texture_size(&src);
            let mut latest = latest2.lock();
            let needs_new = match &latest.texture {
                Some(t) => texture_size(t) != (sw, sh),
                None => true,
            };
            if needs_new {
                latest.texture = Some(
                    gpu2.texture(sw, sh, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE)
                        .map_err(|e| windows::core::Error::new(windows::core::HRESULT(-1), e.to_string()))?,
                );
            }
            unsafe { gpu2.context.CopyResource(latest.texture.as_ref().unwrap(), &src) };
            latest.frame_id += 1;
            drop(latest);
            // Si la ventana o el monitor cambian de tamaño, el pool se recrea con el nuevo.
            let mut last = last_size.lock();
            if (size.Width, size.Height) != *last {
                *last = (size.Width, size.Height);
                pool.Recreate(&gpu2.winrt_device, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, size)?;
            }
            Ok(())
        }))?;
        session.StartCapture()?;
        log::info!("captura iniciada ({}x{})", size.Width, size.Height);
        Ok(Self { latest, session, pool, window })
    }

    /// Si la ventana capturada se cerró. Al cerrarse (p. ej. la de la partida, que se cierra y
    /// se abre en cada una) la captura se quedaría con el último frame para siempre. (El aviso
    /// `Closed` de la captura no llega en la práctica: se pregunta a Windows directamente.)
    pub fn is_closed(&self) -> bool {
        self.window.is_some_and(|w| !unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(w)) }.as_bool())
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

/// Monitores en el orden de Windows (el 0 es el principal).
pub fn monitors() -> Vec<HMONITOR> {
    use windows::Win32::Foundation::{LPARAM, RECT};
    use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, MONITORINFO};
    use windows::core::BOOL;
    unsafe extern "system" fn cb(m: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        unsafe { (*(data.0 as *mut Vec<HMONITOR>)).push(m) };
        true.into()
    }
    let mut list: Vec<HMONITOR> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut list as *mut _ as isize));
        // El principal primero (MONITORINFOF_PRIMARY = 1).
        list.sort_by_key(|m| {
            let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(*m, &mut info);
            info.dwFlags & 1 == 0
        });
    }
    list
}

/// Los Hz del monitor más rápido (0 si no se sabe).
pub fn max_refresh_hz() -> u32 {
    use windows::Win32::Graphics::Gdi::{DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW, GetMonitorInfoW, MONITORINFO, MONITORINFOEXW};
    let hz = |m: HMONITOR| unsafe {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if !GetMonitorInfoW(m, &mut info as *mut _ as *mut MONITORINFO).as_bool() {
            return 0;
        }
        let mut mode = DEVMODEW { dmSize: std::mem::size_of::<DEVMODEW>() as u16, ..Default::default() };
        let ok = EnumDisplaySettingsW(windows::core::PCWSTR(info.szDevice.as_ptr()), ENUM_CURRENT_SETTINGS, &mut mode).as_bool();
        // 0 y 1 son «el ritmo de fábrica», no un número.
        if ok && mode.dmDisplayFrequency > 1 { mode.dmDisplayFrequency } else { 0 }
    };
    monitors().into_iter().map(hz).max().unwrap_or(0)
}

/// Ventanas visibles con título: (ventana, ejecutable en minúsculas, título).
pub fn list_windows() -> Vec<(HWND, String, String)> {
    use windows::Win32::Foundation::{CloseHandle, LPARAM};
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GWL_EXSTYLE, GetWindowLongW, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, WS_EX_TOOLWINDOW,
    };
    use windows::core::{BOOL, PWSTR};
    unsafe extern "system" fn cb(hwnd: HWND, data: LPARAM) -> BOOL {
        unsafe {
            let out = &mut *(data.0 as *mut Vec<(HWND, String, String)>);
            if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() || GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0 {
                return true.into();
            }
            let mut title = [0u16; 256];
            let n = GetWindowTextW(hwnd, &mut title);
            if n == 0 {
                return true.into();
            }
            let title = String::from_utf16_lossy(&title[..n as usize]);
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            let mut exe = String::new();
            if let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
                let mut buf = [0u16; 512];
                let mut len = buf.len() as u32;
                if QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok() {
                    let path = String::from_utf16_lossy(&buf[..len as usize]);
                    exe = path.rsplit('\\').next().unwrap_or("").to_lowercase();
                }
                let _ = CloseHandle(h);
            }
            out.push((hwnd, exe, title));
            true.into()
        }
    }
    let mut out = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut out as *mut _ as isize));
    }
    out
}

/// La ventana que se eligió con `matches` (ver `pick_window`).
pub fn find_window(matches: &str) -> Option<HWND> {
    let list = list_windows();
    pick_window(matches, list.iter().map(|(_, exe, title)| (exe.as_str(), title.as_str()))).map(|i| list[i].0)
}

/// Cuál de las ventanas (programa, título) corresponde a `matches`, sin distinguir mayúsculas:
/// - «algo.exe» es un programa: tiene que ser ese, entero. El título no cuenta: lo pone la página
///   que haya en un navegador, y se colaría en el directo al cerrar la ventana de verdad.
/// - Otro texto (escrito a mano, o el título de un programa que Windows no deja ver): el programa
///   con ese nombre, el título exacto, un programa que lo contenga o un título que lo contenga.
fn pick_window<'a>(matches: &str, windows: impl Iterator<Item = (&'a str, &'a str)>) -> Option<usize> {
    let needle = matches.trim().to_lowercase();
    if needle.is_empty() {
        return None;
    }
    let list: Vec<(String, String)> = windows.map(|(e, t)| (e.to_lowercase(), t.to_lowercase())).collect();
    if needle.ends_with(".exe") {
        return list.iter().position(|(exe, _)| *exe == needle);
    }
    let program = format!("{needle}.exe");
    let find = |rule: &dyn Fn(&str, &str) -> bool| list.iter().position(|(e, t)| rule(e, t));
    find(&|e, _| e == program).or_else(|| find(&|_, t| t.trim() == needle)).or_else(|| find(&|e, _| e.contains(&needle))).or_else(|| find(&|_, t| t.contains(&needle)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn la_ventana_de_un_programa_no_se_busca_en_los_titulos() {
        let web = ("chrome.exe", "Mira esto: league of legends.exe - Google Chrome");
        let game = ("league of legends.exe", "League of Legends (TM) Client");
        let other = ("not league of legends.exe", "Otra cosa");
        let pick = |m: &str, l: &[(&'static str, &'static str)]| pick_window(m, l.iter().copied()).map(|i| l[i].0);
        assert_eq!(pick("League of Legends.exe", &[web, other, game]), Some("league of legends.exe"));
        // Cerrado el juego, no se coge ni la web ni un programa parecido.
        assert_eq!(pick("league of legends.exe", &[web, other]), None);
        // Textos escritos a mano en versiones anteriores: siguen valiendo, y el programa manda.
        assert_eq!(pick("league", &[web, game]), Some("league of legends.exe"));
        assert_eq!(pick("chrome", &[("x.exe", "chrome"), web]), Some("chrome.exe"));
        assert_eq!(pick("(TM) Client", &[web, game]), Some("league of legends.exe"));
        // Un programa que Windows no deja ver se guarda por su título.
        assert_eq!(pick("Mi juego", &[("web.exe", "Mi juego - trucos"), ("", "Mi juego")]), Some(""));
        assert_eq!(pick("  ", &[web]), None);
    }
}
