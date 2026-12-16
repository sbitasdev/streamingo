//! Dispositivo D3D11 compartido por captura, compositor y codificador.

use anyhow::{Context, Result};
use parking_lot::Mutex;
use std::sync::Arc;
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_1};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::WinRT::Direct3D11::CreateDirect3D11DeviceFromDXGIDevice;
use windows::core::Interface;

#[derive(Clone)]
pub struct Gpu {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    /// El mismo dispositivo visto desde WinRT (lo pide Windows.Graphics.Capture).
    pub winrt_device: IDirect3DDevice,
    /// SetMultithreadProtected solo protege cada llamada suelta al contexto: una
    /// secuencia de dibujo (render targets, shaders, constantes, Draw) puede mezclarse
    /// con la de otro hilo (directo y vista previa) y salir un fotograma roto. Quien
    /// dibuja con el contexto compartido toma este candado durante toda la secuencia.
    pub draw_lock: Arc<Mutex<()>>,
}

// Los dispositivos D3D11 son libres de hilos y el contexto queda protegido con
// SetMultithreadProtected, así que compartirlos entre hilos es seguro.
unsafe impl Send for Gpu {}
unsafe impl Sync for Gpu {}

impl Gpu {
    pub fn new() -> Result<Self> {
        let mut device = None;
        let mut context = None;
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_1]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .context("no se pudo crear el dispositivo D3D11")?;
        }
        let device = device.unwrap();
        let context = context.unwrap();
        unsafe {
            let mt: ID3D11Multithread = context.cast()?;
            let _ = mt.SetMultithreadProtected(true);
        }
        let dxgi: IDXGIDevice = device.cast()?;
        if let Ok(desc) = unsafe { dxgi.GetAdapter().and_then(|a| a.GetDesc()) } {
            let name = String::from_utf16_lossy(&desc.Description).trim_end_matches('\0').to_string();
            log::info!("gráfica del lienzo: {name} (VEN_{:04X})", desc.VendorId);
        }
        let winrt_device: IDirect3DDevice = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi)? }.cast()?;
        Ok(Self { device, context, winrt_device, draw_lock: Arc::new(Mutex::new(())) })
    }

    pub fn texture(&self, width: u32, height: u32, format: DXGI_FORMAT, bind: D3D11_BIND_FLAG) -> Result<ID3D11Texture2D> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: bind.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut tex = None;
        unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut tex)) }.context("CreateTexture2D")?;
        Ok(tex.unwrap())
    }
}

impl Gpu {
    /// Si el dispositivo se ha perdido (reinicio del controlador por un TDR, gráfica quitada o
    /// actualizada en caliente), el porqué. Tras esto nada de lo creado con él vuelve a dibujar.
    pub fn removed_reason(&self) -> Option<String> {
        if crate::fault::active(&crate::fault::Target::Gpu) {
            return Some("DXGI_ERROR_DEVICE_REMOVED (fallo simulado)".into());
        }
        let err = unsafe { self.device.GetDeviceRemovedReason() }.err()?;
        Some(removed_text(err.code()))
    }
}

/// El código de pérdida del dispositivo en palabras.
pub fn removed_text(code: windows::core::HRESULT) -> String {
    use windows::Win32::Graphics::Dxgi::*;
    let why = match code {
        c if c == DXGI_ERROR_DEVICE_HUNG => "la gráfica se colgó y Windows reinició el controlador (TDR)",
        c if c == DXGI_ERROR_DEVICE_RESET => "la gráfica se reinició por un comando mal formado",
        c if c == DXGI_ERROR_DEVICE_REMOVED => "el controlador de la gráfica se reinició, se actualizó o la gráfica dejó de estar disponible",
        c if c == DXGI_ERROR_DRIVER_INTERNAL_ERROR => "error interno del controlador de la gráfica",
        _ => "el dispositivo de la gráfica se ha perdido",
    };
    format!("{why} (0x{:08X})", code.0 as u32)
}

pub fn texture_size(tex: &ID3D11Texture2D) -> (u32, u32) {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    unsafe { tex.GetDesc(&mut desc) };
    (desc.Width, desc.Height)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texto_de_la_perdida() {
        use windows::Win32::Graphics::Dxgi::*;
        assert_eq!(removed_text(DXGI_ERROR_DEVICE_HUNG), "la gráfica se colgó y Windows reinició el controlador (TDR) (0x887A0006)");
        assert!(removed_text(DXGI_ERROR_DEVICE_REMOVED).ends_with("(0x887A0005)"));
        assert!(removed_text(windows::core::HRESULT(0x80004005u32 as i32)).starts_with("el dispositivo de la gráfica se ha perdido"));
    }
}
