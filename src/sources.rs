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

// ---------------------------------------------------------------- texto

/// Dibuja `text` con GDI en blanco sobre negro dentro de una caja de `w`×`h` (con el
/// margen del contorno) y devuelve la máscara: lo que tapa cada píxel (0–255).
fn text_mask(text: &str, style: &crate::text::TextStyle, w: u32, h: u32, calc: bool) -> Result<(Vec<u8>, u32, u32)> {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::*;
    let pad = crate::text::padding(style.outline) as i32;
    unsafe {
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            bail!("GDI no pudo crear un contexto de dibujo");
        }
        let face = HSTRING::from(style.font.as_str());
        let font = CreateFontW(
            -(style.size.clamp(4, 1000) as i32),
            0,
            0,
            0,
            if style.bold { FW_BOLD.0 as i32 } else { FW_NORMAL.0 as i32 },
            style.italic as u32,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_TT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            ANTIALIASED_QUALITY,
            DEFAULT_PITCH.0 as u32,
            &face,
        );
        let old_font = SelectObject(dc, font.into());
        let align = match style.align {
            crate::text::TextAlign::Left => DT_LEFT,
            crate::text::TextAlign::Center => DT_CENTER,
            crate::text::TextAlign::Right => DT_RIGHT,
        };
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        if wide.is_empty() {
            wide.push(b' ' as u16);
        }
        // Medir: sin partir líneas (solo los saltos que haya en el texto).
        let (w, h) = if calc {
            let mut r = RECT { left: 0, top: 0, right: 1, bottom: 1 };
            DrawTextW(dc, &mut wide, &mut r, DT_CALCRECT | DT_NOPREFIX | DT_EXPANDTABS | align);
            ((r.right - r.left + 2 * pad).max(1) as u32, (r.bottom - r.top + 2 * pad).max(1) as u32)
        } else {
            (w.max(1), h.max(1))
        };
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32), // de arriba abajo
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let bmp = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0);
        let result = (|| -> Result<Vec<u8>> {
            let bmp = bmp.context("GDI no pudo crear el lienzo del texto")?;
            let old_bmp = SelectObject(dc, bmp.into());
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, windows::Win32::Foundation::COLORREF(0x00FF_FFFF));
            let mut r = RECT { left: pad, top: pad, right: w as i32 - pad, bottom: h as i32 - pad };
            DrawTextW(dc, &mut wide, &mut r, DT_WORDBREAK | DT_NOPREFIX | DT_EXPANDTABS | align);
            let _ = GdiFlush();
            let px = std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize);
            // Blanco sobre negro con suavizado en grises: cualquier canal sirve; el mayor.
            let mask = px.chunks_exact(4).map(|p| p[0].max(p[1]).max(p[2])).collect();
            SelectObject(dc, old_bmp);
            let _ = DeleteObject(bmp.into());
            Ok(mask)
        })();
        SelectObject(dc, old_font);
        let _ = DeleteObject(font.into());
        let _ = DeleteDC(dc);
        Ok((result?, w, h))
    }
}

/// Tamaño de caja justo para `text` con `style` (contorno incluido).
pub fn measure_text(text: &str, style: &crate::text::TextStyle) -> Result<(u32, u32)> {
    let (_, w, h) = text_mask(text, style, 0, 0, true)?;
    Ok((w, h))
}

/// Píxeles BGRA premultiplicados del texto en su caja.
pub fn render_text(text: &str, style: &crate::text::TextStyle, w: u32, h: u32) -> Result<Vec<u8>> {
    let (mask, w, h) = text_mask(text, style, w, h, false)?;
    Ok(crate::text::compose(&mask, w as usize, h as usize, style.color, style.outline, style.outline_color))
}

/// Texto de la fuente: el escrito o, si hay archivo, lo que tenga el archivo.
pub fn text_content(text: &str, file: Option<&str>) -> Result<String> {
    match file {
        Some(f) => Ok(crate::text::decode_file(&std::fs::read(f).with_context(|| format!("no se pudo leer {f}"))?)),
        None => Ok(text.to_owned()),
    }
}

/// Texto fijo: una textura. Leído de archivo: un hilo mira cada medio segundo si el
/// archivo cambió y vuelve a dibujarlo.
pub struct TextSource {
    latest: Arc<Mutex<Latest>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

unsafe impl Sync for TextSource {}

impl VideoSource for TextSource {
    fn frame(&self) -> Option<(ID3D11Texture2D, u64)> {
        let l = self.latest.lock();
        l.texture.clone().map(|t| (t, l.frame_id))
    }
}

impl Drop for TextSource {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

pub fn text_source(gpu: &Gpu, text: &str, file: Option<&str>, style: &crate::text::TextStyle, w: u32, h: u32) -> Result<TextSource> {
    let draw = |content: &str| -> Result<ID3D11Texture2D> { texture_from_pixels(gpu, w.max(1), h.max(1), &render_text(content, style, w, h)?) };
    let first = text_content(text, file)?;
    let latest = Arc::new(Mutex::new(Latest { texture: Some(draw(&first)?), frame_id: 1 }));
    let stop = Arc::new(AtomicBool::new(false));
    let thread = match file {
        None => None,
        Some(path) => {
            let (latest, stop, gpu, style, path) = (latest.clone(), stop.clone(), gpu.clone(), style.clone(), path.to_owned());
            let stamp = |p: &str| std::fs::metadata(p).ok().map(|m| (m.modified().ok(), m.len()));
            let mut last = (stamp(&path), first);
            Some(
                std::thread::Builder::new()
                    .name("texto".into())
                    .spawn(move || {
                        while !stop.load(Ordering::Relaxed) {
                            std::thread::sleep(Duration::from_millis(500));
                            let now = stamp(&path);
                            if now == last.0 {
                                continue;
                            }
                            // Si el programa lo está escribiendo, se lee en la próxima vuelta.
                            let Ok(content) = text_content("", Some(&path)) else { continue };
                            last.0 = now;
                            if content == last.1 {
                                continue;
                            }
                            match render_text(&content, &style, w, h).and_then(|px| texture_from_pixels(&gpu, w.max(1), h.max(1), &px)) {
                                Ok(t) => {
                                    let mut l = latest.lock();
                                    l.texture = Some(t);
                                    l.frame_id += 1;
                                    last.1 = content;
                                }
                                Err(e) => log::warn!("texto de {path}: {e:#}"),
                            }
                        }
                    })
                    .context("no se pudo crear el hilo del texto")?,
            )
        }
    };
    Ok(TextSource { latest, stop, thread })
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
    log::info!("cámara: {display}");
    Ok(CameraSource { latest, stop, thread: Some(thread) })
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
                        match &l.texture {
                            Some(t) => gpu.context.UpdateSubresource(t, 0, None, px.as_ptr() as *const _, w * 4, 0),
                            None => l.texture = Some(texture_from_pixels(gpu, w, h, &px)?),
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

#[cfg(test)]
mod tests {
    use super::*;

    /// GDI dibuja el texto dentro de la caja; con contorno ocupa más que sin él.
    #[test]
    fn dibuja_texto_con_contorno() {
        let style = crate::text::TextStyle { size: 40, ..Default::default() };
        let (w, h) = measure_text("Hola", &style).unwrap();
        assert!(w > 40 && h >= 40, "{w}x{h}");
        let px = render_text("Hola", &style, w, h).unwrap();
        let covered = |px: &[u8]| px.chunks(4).filter(|p| p[3] > 128).count();
        let plain = covered(&px);
        assert!(plain > 50, "apenas hay texto: {plain} píxeles");
        // Blanco: los píxeles opacos tienen los tres canales a tope.
        assert!(px.chunks(4).filter(|p| p[3] == 255).all(|p| p[0] == 255 && p[1] == 255 && p[2] == 255));
        let outlined = crate::text::TextStyle { outline: 3, ..style };
        let (w2, h2) = measure_text("Hola", &outlined).unwrap();
        assert_eq!((w2 - w, h2 - h), (6, 6));
        assert!(covered(&render_text("Hola", &outlined, w2, h2).unwrap()) > plain * 3 / 2);
    }
}
