//! Fuentes de vídeo: lo que el compositor puede dibujar.
//!
//! Cada fuente expone su último frame como textura D3D11 y un contador que sube con
//! cada frame nuevo; si ningún contador cambia, el lienzo no se vuelve a dibujar.

use crate::capture::{Capture, Target};
use crate::compositor::texture_from_pixels;
use crate::gpu::Gpu;
use anyhow::{Context, Result, anyhow, bail};
use parking_lot::Mutex;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree};
use windows::core::{HSTRING, Interface};

pub trait VideoSource: Send + Sync {
    /// Último frame y su número de frame.
    fn frame(&self) -> Option<(ID3D11Texture2D, u64)>;
}

impl VideoSource for Capture {
    fn frame(&self) -> Option<(ID3D11Texture2D, u64)> {
        let l = self.latest.lock();
        l.texture.clone().map(|t| (t, l.frame_id))
    }
}

unsafe impl Sync for Capture {}
unsafe impl Send for Capture {}

pub fn capture_source(gpu: &Gpu, target: Target) -> Result<Box<dyn VideoSource>> {
    Ok(Box::new(Capture::start(gpu, target)?))
}

// ---------------------------------------------------------------- imagen

pub struct ImageSource {
    texture: ID3D11Texture2D,
}

unsafe impl Send for ImageSource {}
unsafe impl Sync for ImageSource {}

impl VideoSource for ImageSource {
    fn frame(&self) -> Option<(ID3D11Texture2D, u64)> {
        Some((self.texture.clone(), 1))
    }
}

/// Carga PNG, JPG, BMP, GIF (primer frame)… con WIC, ya en BGRA premultiplicado.
pub fn load_image(path: &str) -> Result<(u32, u32, Vec<u8>)> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let decoder = factory
            .CreateDecoderFromFilename(&HSTRING::from(path), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)
            .with_context(|| format!("no se pudo abrir la imagen {path}"))?;
        let frame = decoder.GetFrame(0)?;
        let converted = WICConvertBitmapSource(&GUID_WICPixelFormat32bppPBGRA, &frame)?;
        let (mut w, mut h) = (0u32, 0u32);
        converted.GetSize(&mut w, &mut h)?;
        let mut px = vec![0u8; (w * h * 4) as usize];
        converted.CopyPixels(std::ptr::null(), w * 4, &mut px)?;
        Ok((w, h, px))
    }
}

pub fn image_source(gpu: &Gpu, path: &str) -> Result<Box<dyn VideoSource>> {
    let (w, h, px) = load_image(path)?;
    Ok(Box::new(ImageSource { texture: texture_from_pixels(gpu, w, h, &px)? }))
}

/// Color sólido (BGRA premultiplicado): fondos y pruebas.
pub fn color_source(gpu: &Gpu, bgra: [u8; 4]) -> Result<Box<dyn VideoSource>> {
    let px: Vec<u8> = (0..16).flat_map(|_| bgra).collect();
    Ok(Box::new(ImageSource { texture: texture_from_pixels(gpu, 4, 4, &px)? }))
}

// ---------------------------------------------------------------- cámara

struct Latest {
    texture: Option<ID3D11Texture2D>,
    frame_id: u64,
}

unsafe impl Send for Latest {}

pub struct CameraSource {
    latest: Arc<Mutex<Latest>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    pub name: String,
}

unsafe impl Sync for CameraSource {}

impl VideoSource for CameraSource {
    fn frame(&self) -> Option<(ID3D11Texture2D, u64)> {
        let l = self.latest.lock();
        l.texture.clone().map(|t| (t, l.frame_id))
    }
}

impl Drop for CameraSource {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn camera_devices() -> Result<Vec<(String, IMFActivate)>> {
    unsafe {
        let mut attrs = None;
        MFCreateAttributes(&mut attrs, 1)?;
        let attrs = attrs.unwrap();
        attrs.SetGUID(&MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID)?;
        let mut list: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut count = 0u32;
        MFEnumDeviceSources(&attrs, &mut list, &mut count)?;
        let mut out = Vec::new();
        for i in 0..count as usize {
            if let Some(a) = (*list.add(i)).take() {
                let mut buf = [0u16; 256];
                let mut len = 0u32;
                let name = match a.GetString(&MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME, &mut buf, Some(&mut len)) {
                    Ok(()) => String::from_utf16_lossy(&buf[..len as usize]),
                    Err(_) => format!("cámara {i}"),
                };
                out.push((name, a));
            }
        }
        CoTaskMemFree(Some(list as *const _));
        Ok(out)
    }
}

pub fn list_cameras() -> Vec<String> {
    camera_devices().map(|v| v.into_iter().map(|(n, _)| n).collect()).unwrap_or_default()
}

/// Abre la cámara cuyo nombre contiene `name` (o la primera). Si se desconecta, se reabre sola.
pub fn camera_source(gpu: &Gpu, name: Option<&str>) -> Result<CameraSource> {
    let wanted = name.map(str::to_lowercase);
    let display = {
        let devs = camera_devices()?;
        let found = devs.iter().find(|(n, _)| wanted.as_ref().is_none_or(|w| n.to_lowercase().contains(w)));
        found.map(|(n, _)| n.clone()).ok_or_else(|| anyhow!("no hay ninguna cámara{}", name.map(|n| format!(" llamada «{n}»")).unwrap_or_default()))?
    };
    let latest = Arc::new(Mutex::new(Latest { texture: None, frame_id: 0 }));
    let stop = Arc::new(AtomicBool::new(false));
    let (l, s, g, w) = (latest.clone(), stop.clone(), gpu.clone(), display.clone());
    let thread = std::thread::Builder::new().name(format!("cámara {display}")).spawn(move || {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let mut warned = false;
        while !s.load(Ordering::Relaxed) {
            if let Err(e) = camera_loop(&g, &w, &l, &s) {
                if !warned {
                    log::warn!("cámara {w}: {e:#}; reintentando");
                    warned = true;
                }
                for _ in 0..20 {
                    if s.load(Ordering::Relaxed) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        }
    })?;
    Ok(CameraSource { latest, stop, thread: Some(thread), name: display })
}

/// Elige el modo nativo: el de más resolución hasta 1080p y, a igualdad, más fps.
fn pick_native_type(reader: &IMFSourceReader) -> Option<IMFMediaType> {
    let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
    let mut best: Option<(u64, IMFMediaType)> = None;
    for i in 0.. {
        let Ok(t) = (unsafe { reader.GetNativeMediaType(stream, i) }) else { break };
        let size = unsafe { t.GetUINT64(&MF_MT_FRAME_SIZE) }.unwrap_or(0);
        let rate = unsafe { t.GetUINT64(&MF_MT_FRAME_RATE) }.unwrap_or(0);
        let (w, h) = ((size >> 32) as u32, size as u32);
        let fps = (rate >> 32) as f64 / (rate as u32).max(1) as f64;
        if h > 1080 || fps < 24.0 {
            continue;
        }
        let score = (w as u64 * h as u64) << 16 | (fps.min(60.0) as u64);
        if best.as_ref().is_none_or(|(s, _)| score > *s) {
            best = Some((score, t));
        }
    }
    best.map(|(_, t)| t)
}

fn camera_loop(gpu: &Gpu, name: &str, latest: &Mutex<Latest>, stop: &AtomicBool) -> Result<()> {
    unsafe {
        let (_, activate) = camera_devices()?.into_iter().find(|(n, _)| n == name).ok_or_else(|| anyhow!("desconectada"))?;
        let source: IMFMediaSource = activate.ActivateObject()?;
        let mut token = 0u32;
        let mut manager = None;
        MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
        let manager = manager.unwrap();
        manager.ResetDevice(&gpu.device, token)?;
        let mut attrs = None;
        MFCreateAttributes(&mut attrs, 3)?;
        let attrs = attrs.unwrap();
        attrs.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, &manager)?;
        attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
        attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
        let reader = MFCreateSourceReaderFromMediaSource(&source, &attrs)?;
        let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        let native = pick_native_type(&reader).ok_or_else(|| anyhow!("ningún modo de vídeo utilizable"))?;
        reader.SetCurrentMediaType(stream, None, &native)?;
        let size = native.GetUINT64(&MF_MT_FRAME_SIZE)?;
        let out = MFCreateMediaType()?;
        out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        out.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_ARGB32)?;
        out.SetUINT64(&MF_MT_FRAME_SIZE, size)?;
        reader.SetCurrentMediaType(stream, None, &out).context("la cámara no puede dar BGRA")?;
        let (w, h) = ((size >> 32) as u32, size as u32);
        log::info!("cámara {name}: {w}x{h}");
        let result = (|| -> Result<()> {
            while !stop.load(Ordering::Relaxed) {
                let mut flags = 0u32;
                let mut sample = None;
                reader.ReadSample(stream, 0, None, Some(&mut flags), None, Some(&mut sample))?;
                if flags & (MF_SOURCE_READERF_ERROR.0 as u32 | MF_SOURCE_READERF_ENDOFSTREAM.0 as u32) != 0 {
                    bail!("la cámara dejó de enviar");
                }
                let Some(sample) = sample else { continue };
                let buffer = sample.GetBufferByIndex(0)?;
                let mut l = latest.lock();
                if let Ok(dxgi) = buffer.cast::<IMFDXGIBuffer>() {
                    let mut raw = std::ptr::null_mut();
                    dxgi.GetResource(&ID3D11Texture2D::IID, &mut raw)?;
                    let src = ID3D11Texture2D::from_raw(raw);
                    let index = dxgi.GetSubresourceIndex()?;
                    let mut desc = D3D11_TEXTURE2D_DESC::default();
                    src.GetDesc(&mut desc);
                    if l.texture.as_ref().is_none_or(|t| crate::gpu::texture_size(t) != (desc.Width, desc.Height)) {
                        let own = D3D11_TEXTURE2D_DESC {
                            Width: desc.Width,
                            Height: desc.Height,
                            MipLevels: 1,
                            ArraySize: 1,
                            Format: desc.Format,
                            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                            Usage: D3D11_USAGE_DEFAULT,
                            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                            CPUAccessFlags: 0,
                            MiscFlags: 0,
                        };
                        let mut t = None;
                        gpu.device.CreateTexture2D(&own, None, Some(&mut t))?;
                        l.texture = t;
                    }
                    gpu.context.CopySubresourceRegion(l.texture.as_ref().unwrap(), 0, 0, 0, 0, &src, index, None);
                } else {
                    // Sin GPU en la cadena: copia desde memoria, con alfa opaco.
                    let mut ptr = std::ptr::null_mut();
                    let mut len = 0u32;
                    buffer.Lock(&mut ptr, None, Some(&mut len))?;
                    let mut px = std::slice::from_raw_parts(ptr, len as usize).to_vec();
                    buffer.Unlock()?;
                    for a in px.iter_mut().skip(3).step_by(4) {
                        *a = 255;
                    }
                    if px.len() >= (w * h * 4) as usize {
                        if l.texture.is_none() {
                            l.texture = Some(texture_from_pixels(gpu, w, h, &px)?);
                        } else {
                            gpu.context.UpdateSubresource(l.texture.as_ref().unwrap(), 0, None, px.as_ptr() as *const _, w * 4, 0);
                        }
                    }
                }
                l.frame_id += 1;
            }
            Ok(())
        })();
        let _ = source.Shutdown();
        result
    }
}


/// Guarda píxeles BGRA en PNG con WIC (capturas del lienzo, comprobaciones).
pub fn save_png(path: &str, w: u32, h: u32, bgra: &[u8]) -> Result<()> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let stream = factory.CreateStream()?;
        stream.InitializeFromFilename(&HSTRING::from(path), windows::Win32::Foundation::GENERIC_WRITE.0)?;
        let encoder = factory.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
        encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let mut frame = None;
        encoder.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
        let frame = frame.unwrap();
        frame.Initialize(None)?;
        frame.SetSize(w, h)?;
        let mut fmt = GUID_WICPixelFormat32bppBGRA;
        frame.SetPixelFormat(&mut fmt)?;
        frame.WritePixels(h, w * 4, bgra)?;
        frame.Commit()?;
        encoder.Commit()?;
        Ok(())
    }
}
