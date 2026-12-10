//! Fuentes web (overlays HTML). Pendiente: WebView2 renderizado fuera de pantalla.
//! Mientras tanto la fuente se declara pero no se abre, y el motor la reintenta.

use crate::gpu::Gpu;
use crate::sources::VideoSource;
use anyhow::{Result, bail};
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;

pub struct WebSource;

impl WebSource {
    pub fn open(_gpu: &Gpu, url: &str, _w: u32, _h: u32) -> Result<Self> {
        bail!("las fuentes web aún no están disponibles ({url})")
    }
}

impl VideoSource for WebSource {
    fn frame(&self) -> Option<(ID3D11Texture2D, u64)> {
        None
    }
}
