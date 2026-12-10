//! Captura de monitor y ventana con Windows.Graphics.Capture.
//!
//! Cada frame que llega se copia a una textura propia (el pool de WGC hay que
//! devolverlo enseguida). El compositor lee siempre el último frame copiado.

use crate::gpu::{Gpu, texture_size};
use anyhow::{Context, Result};
use parking_lot::Mutex;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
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
}

/// Último frame capturado. `frame_id` sube con cada frame nuevo, para no redibujar si no cambió.
pub struct Latest {
    pub texture: Option<ID3D11Texture2D>,
    pub frame_id: u64,
}

unsafe impl Send for Latest {}

pub struct Capture {
    pub latest: Arc<Mutex<Latest>>,
    pub frames: Arc<AtomicU64>,
    session: GraphicsCaptureSession,
    pool: Direct3D11CaptureFramePool,
}

impl Capture {
    pub fn start(gpu: &Gpu, target: Target) -> Result<Self> {
        let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        let item: GraphicsCaptureItem = unsafe {
            match target {
                Target::PrimaryMonitor => {
                    interop.CreateForMonitor(MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY))
                }
                Target::Monitor(m) => interop.CreateForMonitor(m),
                Target::Window(w) => interop.CreateForWindow(w),
            }
        }
        .context("no se pudo crear el elemento de captura")?;
        let size = item.Size()?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &gpu.winrt_device,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            2,
            size,
        )?;
        let session = pool.CreateCaptureSession(&item)?;
        // Sin el borde amarillo de captura y con cursor. Si el sistema no lo permite, se sigue igual.
        let _ = session.SetIsBorderRequired(false);
        let _ = session.SetIsCursorCaptureEnabled(true);

        let latest = Arc::new(Mutex::new(Latest { texture: None, frame_id: 0 }));
        let frames = Arc::new(AtomicU64::new(0));
        let (latest2, frames2, gpu2) = (latest.clone(), frames.clone(), gpu.clone());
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
            frames2.fetch_add(1, Ordering::Relaxed);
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
        Ok(Self { latest, frames, session, pool })
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}
