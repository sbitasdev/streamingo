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
use std::time::{Duration, Instant};
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree};
use windows::core::{HSTRING, Interface};

/// Lo más grande que puede ser una imagen, un texto o una página: el lado máximo de una textura
/// de Direct3D 11 y, en total, 128 millones de píxeles (512 MB).
pub const MAX_SIDE: u32 = 16_384;
const MAX_PIXELS: u64 = 128 * 1024 * 1024;

/// Lo que ocupa una imagen BGRA de `w`×`h`, o un error si no cabe en los límites. Los tamaños
/// vienen de archivos y de colecciones ajenas: multiplicarlos en 32 bits se desborda.
pub fn pixel_bytes(w: u32, h: u32) -> Result<usize> {
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE || w as u64 * h as u64 > MAX_PIXELS {
        bail!("tamaño no admitido: {w}x{h} (como mucho {MAX_SIDE} por lado y 128 megapíxeles)");
    }
    Ok(w as usize * h as usize * 4)
}

pub trait VideoSource: Send + Sync {
    /// Último frame y su número de frame.
    fn frame(&self) -> Option<(ID3D11Texture2D, u64)>;
    /// Lo que mostraba ya no existe (una ventana que se cerró): el motor la cierra y la vuelve a
    /// buscar cada 2 s, como cualquier fuente que no está disponible.
    fn ended(&self) -> bool {
        false
    }
    /// Si cerrarla puede esperar a un disco: avisa a su hilo de que pare (deja de sonar ya) y
    /// devuelve true, para soltarla fuera del hilo de vídeo.
    fn close_later(&self) -> bool {
        false
    }
    /// La fuente de debajo si esta la envuelve (el retardo de la imagen).
    fn inner_source(&self) -> Option<Arc<dyn VideoSource>> {
        None
    }
}

// ---------------------------------------------------------------- retardo de la imagen

/// Como mucho se retrasa esto (y se guardan como mucho tantos frames: 2 s a 60 fps).
pub const MAX_VIDEO_DELAY_MS: u32 = 2000;
const MAX_DELAYED_FRAMES: usize = 130;

/// Una fuente con la imagen retrasada: guarda en la gráfica copias de sus frames nuevos y
/// enseña el de hace `delay` (para cuadrar una cámara que va adelantada).
pub struct Delayed {
    inner: Arc<dyn VideoSource>,
    gpu: Gpu,
    delay: Duration,
    state: Mutex<DelayState>,
}

#[derive(Default)]
struct DelayState {
    last_id: Option<u64>,
    /// La última vez que se pidió un frame (se pide en cada dibujo, solo si se ve).
    last_asked: Option<Instant>,
    /// Copias de los frames, la más vieja primero, con cuándo llegaron.
    queue: std::collections::VecDeque<(Instant, ID3D11Texture2D, u64)>,
    /// Texturas ya enseñadas, para reutilizarlas.
    pool: Vec<ID3D11Texture2D>,
}

unsafe impl Send for DelayState {}

impl DelayState {
    /// Si llevaba un rato sin dibujarse, lo guardado es de antes de ocultarla (o de mientras):
    /// se tira, para que no salga al volver a mostrarla.
    fn forget_if_hidden(&mut self, now: Instant) {
        if self.last_asked.is_some_and(|t| now.saturating_duration_since(t) > crate::transition::NOT_DRAWN) {
            let old: Vec<_> = self.queue.drain(..).map(|(_, t, _)| t).collect();
            self.pool.extend(old);
            self.last_id = None;
        }
        self.last_asked = Some(now);
    }
}

impl Delayed {
    pub fn new(inner: Arc<dyn VideoSource>, gpu: &Gpu, delay_ms: u32) -> Self {
        Self { inner, gpu: gpu.clone(), delay: Duration::from_millis(delay_ms.min(MAX_VIDEO_DELAY_MS) as u64), state: Mutex::new(DelayState::default()) }
    }

    fn copy_of(&self, st: &mut DelayState, tex: &ID3D11Texture2D) -> Option<ID3D11Texture2D> {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { tex.GetDesc(&mut desc) };
        let fits = |t: &ID3D11Texture2D| {
            let mut d = D3D11_TEXTURE2D_DESC::default();
            unsafe { t.GetDesc(&mut d) };
            (d.Width, d.Height, d.Format, d.MipLevels, d.ArraySize) == (desc.Width, desc.Height, desc.Format, desc.MipLevels, desc.ArraySize)
        };
        let copy = match st.pool.iter().position(fits) {
            Some(i) => st.pool.swap_remove(i),
            None => {
                let d = D3D11_TEXTURE2D_DESC {
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                    CPUAccessFlags: 0,
                    MiscFlags: 0,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    ..desc
                };
                let mut t = None;
                unsafe { self.gpu.device.CreateTexture2D(&d, None, Some(&mut t)) }.ok()?;
                t?
            }
        };
        let _g = self.gpu.draw_lock.lock();
        unsafe { self.gpu.context.CopyResource(&copy, tex) };
        Some(copy)
    }
}

impl VideoSource for Delayed {
    fn frame(&self) -> Option<(ID3D11Texture2D, u64)> {
        let mut st = self.state.lock();
        let now = Instant::now();
        st.forget_if_hidden(now);
        if let Some((tex, id)) = self.inner.frame()
            && st.last_id != Some(id)
        {
            st.last_id = Some(id);
            if let Some(copy) = self.copy_of(&mut st, &tex) {
                st.queue.push_back((now, copy, id));
            }
            while st.queue.len() > MAX_DELAYED_FRAMES {
                if let Some((_, t, _)) = st.queue.pop_front() {
                    st.pool.push(t);
                }
            }
        }
        // El más nuevo de los que ya llevan `delay` esperando; los anteriores ya no hacen falta.
        while st.queue.len() >= 2 && now.duration_since(st.queue[1].0) >= self.delay {
            if let Some((_, t, _)) = st.queue.pop_front() {
                st.pool.push(t);
            }
        }
        st.queue.front().map(|(_, t, id)| (t.clone(), *id))
    }

    fn ended(&self) -> bool {
        self.inner.ended()
    }

    fn close_later(&self) -> bool {
        self.inner.close_later()
    }

    fn inner_source(&self) -> Option<Arc<dyn VideoSource>> {
        Some(self.inner.clone())
    }
}

impl VideoSource for Capture {
    fn frame(&self) -> Option<(ID3D11Texture2D, u64)> {
        let l = self.latest.lock();
        l.texture.clone().map(|t| (t, l.frame_id))
    }

    fn ended(&self) -> bool {
        self.is_closed()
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
        let mut px = vec![0u8; pixel_bytes(w, h).with_context(|| format!("no se pudo abrir la imagen {path}"))?];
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

// ---------------------------------------------------------------- presentación de imágenes

/// Imagen encajada (sin deformar, centrada) en una caja de `bw`×`bh`, con transparente
/// alrededor, en BGRA premultiplicado. WIC la escala con buena calidad (Fant).
pub fn load_image_boxed(path: &str, bw: u32, bh: u32) -> Result<Vec<u8>> {
    let (bw, bh) = (bw.max(1), bh.max(1));
    let box_bytes = pixel_bytes(bw, bh)?;
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let decoder = factory
            .CreateDecoderFromFilename(&HSTRING::from(path), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)
            .with_context(|| format!("no se pudo abrir la imagen {path}"))?;
        let frame = decoder.GetFrame(0)?;
        let (mut iw, mut ih) = (0u32, 0u32);
        frame.GetSize(&mut iw, &mut ih)?;
        let (x, y, w, h) = crate::slides::fit((bw, bh), (iw, ih));
        let scaler = factory.CreateBitmapScaler()?;
        scaler.Initialize(&frame, w, h, WICBitmapInterpolationModeFant)?;
        let converted = WICConvertBitmapSource(&GUID_WICPixelFormat32bppPBGRA, &scaler)?;
        let mut px = vec![0u8; pixel_bytes(w, h)?];
        converted.CopyPixels(std::ptr::null(), w * 4, &mut px)?;
        let mut out = vec![0u8; box_bytes];
        let (line, stride) = (w as usize * 4, bw as usize * 4);
        for row in 0..h as usize {
            let dst = (y as usize + row) * stride + x as usize * 4;
            out[dst..dst + line].copy_from_slice(&px[row * line..(row + 1) * line]);
        }
        Ok(out)
    }
}

/// Las imágenes de una lista (o carpeta) una tras otra cada `interval_ms`, encajadas en una
/// caja fija. Si se acaban (sin bucle), se queda la última.
pub struct SlideshowSource {
    latest: Arc<Mutex<Latest>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

unsafe impl Sync for SlideshowSource {}

impl VideoSource for SlideshowSource {
    fn frame(&self) -> Option<(ID3D11Texture2D, u64)> {
        let l = self.latest.lock();
        l.texture.clone().map(|t| (t, l.frame_id))
    }

    fn close_later(&self) -> bool {
        self.stop.store(true, Ordering::Relaxed);
        true
    }
}

impl Drop for SlideshowSource {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

pub struct SlideshowParams<'a> {
    pub files: &'a [String],
    pub interval_ms: u32,
    pub looping: bool,
    pub random: bool,
    pub width: u32,
    pub height: u32,
}

pub fn slideshow_source(gpu: &Gpu, p: SlideshowParams) -> Result<SlideshowSource> {
    let list = crate::slides::expand(p.files);
    if list.is_empty() {
        bail!("no hay imágenes en la presentación");
    }
    let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1);
    let mut order = crate::slides::Order::new(list.len(), p.looping, p.random, seed);
    let (w, h) = (p.width.max(1), p.height.max(1));
    let first = texture_from_pixels(gpu, w, h, &load_image_boxed(&list[order.current()], w, h)?)?;
    let latest = Arc::new(Mutex::new(Latest { texture: Some(first), frame_id: 1 }));
    let stop = Arc::new(AtomicBool::new(false));
    let (l, s, g) = (latest.clone(), stop.clone(), gpu.clone());
    let interval = Duration::from_millis(p.interval_ms.clamp(100, 3_600_000) as u64);
    let thread = std::thread::Builder::new()
        .name("presentación".into())
        .spawn(move || {
            loop {
                if !wait_until(std::time::Instant::now() + interval, &s) {
                    return;
                }
                let Some(next) = order.advance() else { return };
                match load_image_boxed(&list[next], w, h).and_then(|px| texture_from_pixels(&g, w, h, &px)) {
                    Ok(t) => {
                        let mut l = l.lock();
                        l.texture = Some(t);
                        l.frame_id += 1;
                    }
                    Err(e) => log::warn!("presentación: {e:#}"),
                }
            }
        })
        .context("no se pudo crear el hilo de la presentación")?;
    Ok(SlideshowSource { latest, stop, thread: Some(thread) })
}

// ---------------------------------------------------------------- texto

/// Dibuja `text` con GDI en blanco sobre negro dentro de una caja de `w`×`h` (con el
/// margen del contorno) y devuelve la máscara: lo que tapa cada píxel (0–255). Con `calc` solo
/// mide lo que ocupa (la máscara sale vacía).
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
            let unmeasured = r.right <= r.left && !text.trim().is_empty();
            ((if unmeasured { i32::MAX } else { r.right - r.left + 2 * pad }).max(1) as u32, (r.bottom - r.top + 2 * pad).max(1) as u32)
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
        let result = (|| -> Result<Vec<u8>> {
            let bytes = pixel_bytes(w, h).context("el texto no cabe")?;
            if calc {
                return Ok(Vec::new());
            }
            let mut bits = std::ptr::null_mut();
            let bmp = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0).context("GDI no pudo crear el lienzo del texto")?;
            let old_bmp = SelectObject(dc, bmp.into());
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, windows::Win32::Foundation::COLORREF(0x00FF_FFFF));
            let mut r = RECT { left: pad, top: pad, right: w as i32 - pad, bottom: h as i32 - pad };
            DrawTextW(dc, &mut wide, &mut r, DT_WORDBREAK | DT_NOPREFIX | DT_EXPANDTABS | align);
            let _ = GdiFlush();
            let px = std::slice::from_raw_parts(bits as *const u8, bytes);
            // Blanco sobre negro con suavizado en grises: cualquier canal sirve; el mayor.
            let mask = px.as_chunks::<4>().0.iter().map(|p| p[0].max(p[1]).max(p[2])).collect();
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
        Some(f) => {
            use std::io::Read;
            let mut bytes = Vec::new();
            let read = std::fs::File::open(f).and_then(|file| file.take(crate::text::MAX_FILE as u64).read_to_end(&mut bytes));
            read.with_context(|| format!("no se pudo leer {f}"))?;
            Ok(crate::text::decode_file(&bytes))
        }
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

    fn close_later(&self) -> bool {
        self.stop.store(true, Ordering::Relaxed);
        true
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

// ---------------------------------------------------------------- multimedia

/// Vídeo o audio de un archivo, decodificado con Media Foundation (en la GPU si se puede)
/// al ritmo de sus marcas de tiempo. El sonido va a `audio` (una entrada del mezclador).
pub struct MediaSource {
    latest: Arc<Mutex<Latest>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

unsafe impl Sync for MediaSource {}

impl VideoSource for MediaSource {
    fn frame(&self) -> Option<(ID3D11Texture2D, u64)> {
        let l = self.latest.lock();
        l.texture.clone().map(|t| (t, l.frame_id))
    }

    fn close_later(&self) -> bool {
        self.stop.store(true, Ordering::Relaxed);
        true
    }
}

impl Drop for MediaSource {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

pub fn media_source(gpu: &Gpu, path: &str, looping: bool, audio: Arc<crate::audio::SourceBuffer>) -> Result<MediaSource> {
    if !std::path::Path::new(path).is_file() && !path.contains("://") {
        bail!("no existe el archivo {path}");
    }
    let latest = Arc::new(Mutex::new(Latest { texture: None, frame_id: 0 }));
    let stop = Arc::new(AtomicBool::new(false));
    let (l, s, g, p) = (latest.clone(), stop.clone(), gpu.clone(), path.to_owned());
    let name = std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let thread = std::thread::Builder::new()
        .name(crate::threads::safe_name(&format!("multimedia {name}")))
        .spawn(move || {
            let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            if let Err(e) = media_loop(&g, &p, looping, &l, &s, &audio) {
                log::warn!("multimedia {p}: {e:#}");
            }
        })
        .context("no se pudo crear el hilo de multimedia")?;
    Ok(MediaSource { latest, stop, thread: Some(thread) })
}

/// Espera hasta `due` (o a que pidan parar). Devuelve false si hay que parar.
fn wait_until(due: std::time::Instant, stop: &AtomicBool) -> bool {
    loop {
        if stop.load(Ordering::Relaxed) {
            return false;
        }
        let now = std::time::Instant::now();
        if now >= due {
            return true;
        }
        std::thread::sleep((due - now).min(Duration::from_millis(20)));
    }
}

fn media_reader(gpu: &Gpu, path: &str) -> Result<(IMFSourceReader, IMFDXGIDeviceManager)> {
    unsafe {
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
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path), &attrs).with_context(|| format!("no se pudo abrir {path}"))?;
        Ok((reader, manager))
    }
}

/// Tamaño del vídeo de un archivo (None si no tiene vídeo o no se puede abrir).
pub fn media_size(path: &str) -> Option<(u32, u32)> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path), None).ok()?;
        let native = reader.GetNativeMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, 0).ok()?;
        let size = native.GetUINT64(&MF_MT_FRAME_SIZE).ok()?;
        Some(((size >> 32) as u32, size as u32)).filter(|(w, h)| *w > 0 && *h > 0)
    }
}

fn media_loop(gpu: &Gpu, path: &str, looping: bool, latest: &Mutex<Latest>, stop: &AtomicBool, audio: &crate::audio::SourceBuffer) -> Result<()> {
    use crate::audio::{CHANNELS, SAMPLE_RATE};
    unsafe {
        let (reader, _manager) = media_reader(gpu, path)?;
        let all = MF_SOURCE_READER_ALL_STREAMS.0 as u32;
        let first_video = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        let first_audio = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
        reader.SetStreamSelection(all, false)?;
        // Vídeo: BGRA (el procesador de vídeo convierte desde lo que sea).
        let video = (|| -> Result<(u32, u32)> {
            reader.SetStreamSelection(first_video, true)?;
            let out = MFCreateMediaType()?;
            out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            out.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_ARGB32)?;
            reader.SetCurrentMediaType(first_video, None, &out)?;
            let size = reader.GetCurrentMediaType(first_video)?.GetUINT64(&MF_MT_FRAME_SIZE)?;
            Ok(((size >> 32) as u32, size as u32))
        })();
        if video.is_err() {
            let _ = reader.SetStreamSelection(first_video, false);
        }
        // Audio: f32 a 48 kHz estéreo si Media Foundation lo convierte; si no, en su
        // formato y se convierte aquí.
        let audio_fmt = (|| -> Result<(u32, usize)> {
            reader.SetStreamSelection(first_audio, true)?;
            let want = MFCreateMediaType()?;
            want.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            want.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
            want.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, SAMPLE_RATE)?;
            want.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, CHANNELS as u32)?;
            want.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 32)?;
            want.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4 * CHANNELS as u32)?;
            want.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 4 * CHANNELS as u32 * SAMPLE_RATE)?;
            if reader.SetCurrentMediaType(first_audio, None, &want).is_err() {
                let plain = MFCreateMediaType()?;
                plain.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                plain.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
                reader.SetCurrentMediaType(first_audio, None, &plain)?;
            }
            let t = reader.GetCurrentMediaType(first_audio)?;
            Ok((t.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?, t.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)?.max(1) as usize))
        })();
        if audio_fmt.is_err() {
            let _ = reader.SetStreamSelection(first_audio, false);
        }
        let ((w, h), (rate, channels)) = match (&video, &audio_fmt) {
            (Err(_), Err(_)) => bail!("no tiene vídeo ni audio que Windows sepa leer"),
            _ => (*video.as_ref().unwrap_or(&(0, 0)), *audio_fmt.as_ref().unwrap_or(&(SAMPLE_RATE, CHANNELS))),
        };
        let selected = video.is_ok() as u32 + audio_fmt.is_ok() as u32;
        log::info!("multimedia {path}: vídeo {w}x{h}, audio {rate} Hz {channels} canales");
        let mut resampler = ((rate, channels) != (SAMPLE_RATE, CHANNELS)).then(|| crate::resample::Resampler::new(rate, channels));
        // Índices reales de los flujos (el lector los da al leer con ANY_STREAM).
        let mut is_video: Vec<(u32, bool)> = Vec::new();
        let mut t0 = std::time::Instant::now();
        let mut first_ts: Option<i64> = None;
        let mut ended = 0u32;
        while !stop.load(Ordering::Relaxed) {
            let (mut index, mut flags, mut ts) = (0u32, 0u32, 0i64);
            let mut sample = None;
            reader.ReadSample(MF_SOURCE_READER_ANY_STREAM.0 as u32, 0, Some(&mut index), Some(&mut flags), Some(&mut ts), Some(&mut sample))?;
            if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
                bail!("error al leer el archivo");
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                ended += 1;
                if ended < selected {
                    continue;
                }
                if !looping {
                    return Ok(()); // se queda el último frame, como OBS
                }
                // Al principio otra vez.
                use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0};
                let start = PROPVARIANT {
                    Anonymous: PROPVARIANT_0 {
                        Anonymous: std::mem::ManuallyDrop::new(PROPVARIANT_0_0 {
                            vt: windows::Win32::System::Variant::VT_I8,
                            wReserved1: 0,
                            wReserved2: 0,
                            wReserved3: 0,
                            Anonymous: PROPVARIANT_0_0_0 { hVal: 0 },
                        }),
                    },
                };
                reader.SetCurrentPosition(&windows::core::GUID::zeroed(), &start)?;
                (ended, first_ts, t0) = (0, None, std::time::Instant::now());
                continue;
            }
            let Some(sample) = sample else { continue };
            let video_stream = match is_video.iter().find(|(i, _)| *i == index) {
                Some((_, v)) => *v,
                None => {
                    let v = reader.GetCurrentMediaType(index).and_then(|t| t.GetGUID(&MF_MT_MAJOR_TYPE)).is_ok_and(|g| g == MFMediaType_Video);
                    is_video.push((index, v));
                    v
                }
            };
            let base = *first_ts.get_or_insert(ts);
            let due = t0 + Duration::from_nanos(((ts - base).max(0) as u64) * 100);
            if video_stream {
                if !wait_until(due, stop) {
                    break;
                }
                let buffer = sample.GetBufferByIndex(0)?;
                store_frame(gpu, latest, &buffer, w, h)?;
            } else {
                // El audio un poco por delante, para que el mezclador no se quede sin nada
                // (pero sin pasarse: lo que le sobra lo tira).
                if !wait_until(due.checked_sub(Duration::from_millis(30)).unwrap_or(due), stop) {
                    break;
                }
                let buffer = sample.ConvertToContiguousBuffer()?;
                let mut ptr = std::ptr::null_mut();
                let mut len = 0u32;
                buffer.Lock(&mut ptr, None, Some(&mut len))?;
                let data = std::slice::from_raw_parts(ptr as *const f32, len as usize / 4);
                match &mut resampler {
                    Some(r) => audio.push(&r.process(data)),
                    None => audio.push(data),
                }
                buffer.Unlock()?;
            }
        }
        Ok(())
    }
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

/// Lo más que una cámara abierta puede pasar sin entregar un frame antes de reabrirla. Las
/// cámaras dan frames sin parar (aunque no cambie la imagen): esto es un cuelgue o un cable.
const CAMERA_STALL: Duration = Duration::from_secs(3);
/// Hasta el primer frame se espera más: hay cámaras que tardan en arrancar.
const CAMERA_FIRST_FRAME: Duration = Duration::from_secs(10);

/// Si la cámara lleva demasiado sin dar frames.
fn camera_stalled(got_frame: bool, last_frame: Instant, now: Instant) -> bool {
    let limit = if got_frame { CAMERA_STALL } else { CAMERA_FIRST_FRAME };
    now.saturating_duration_since(last_frame) > limit
}

/// Lo que entrega una lectura asíncrona: resultado, banderas y la muestra.
struct ReadResult(windows::core::HRESULT, u32, Option<IMFSample>);
// Las muestras de Media Foundation se pueden pasar entre hilos (MTA).
unsafe impl Send for ReadResult {}

/// La lectura de la cámara es asíncrona: así el hilo nunca se queda bloqueado en ReadSample
/// si la cámara se cuelga (cerrar la fuente con una lectura síncrona pendiente bloquea).
#[windows::core::implement(IMFSourceReaderCallback)]
struct ReaderCallback(Mutex<Option<crossbeam_channel::Sender<ReadResult>>>);

impl IMFSourceReaderCallback_Impl for ReaderCallback_Impl {
    fn OnReadSample(&self, hr: windows::core::HRESULT, _stream: u32, flags: u32, _ts: i64, sample: windows::core::Ref<IMFSample>) -> windows::core::Result<()> {
        if let Some(tx) = self.0.lock().as_ref() {
            let _ = tx.send(ReadResult(hr, flags, sample.cloned()));
        }
        Ok(())
    }
    fn OnFlush(&self, _stream: u32) -> windows::core::Result<()> {
        Ok(())
    }
    fn OnEvent(&self, _stream: u32, _event: windows::core::Ref<IMFMediaEvent>) -> windows::core::Result<()> {
        Ok(())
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
    let (l, st, g, w) = (latest.clone(), stop.clone(), gpu.clone(), display.clone());
    let thread = std::thread::Builder::new().name(crate::threads::safe_name(&format!("cámara {display}"))).spawn(move || {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        // Desde cuándo no hay imagen (se queda el último frame en pantalla mientras tanto).
        let mut lost: Option<Instant> = None;
        while !st.load(Ordering::Relaxed) {
            if let Err(e) = camera_loop(&g, &w, &l, &st, &mut lost) {
                if lost.is_none() {
                    log::warn!("cámara {w}: {e:#}; se queda el último frame y se reintenta sola");
                    lost = Some(Instant::now());
                }
                for _ in 0..20 {
                    if st.load(Ordering::Relaxed) {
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

fn camera_loop(gpu: &Gpu, name: &str, latest: &Mutex<Latest>, stop: &AtomicBool, lost: &mut Option<Instant>) -> Result<()> {
    unsafe {
        if crate::fault::active(&crate::fault::Target::Camera) {
            bail!("desconectada (fallo simulado)");
        }
        let (_, activate) = camera_devices()?.into_iter().find(|(n, _)| n == name).ok_or_else(|| anyhow!("desconectada"))?;
        let source: IMFMediaSource = activate.ActivateObject()?;
        let mut token = 0u32;
        let mut manager = None;
        MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
        let manager = manager.unwrap();
        manager.ResetDevice(&gpu.device, token)?;
        let mut attrs = None;
        MFCreateAttributes(&mut attrs, 4)?;
        let attrs = attrs.unwrap();
        let (tx, rx) = crossbeam_channel::unbounded::<ReadResult>();
        let callback: IMFSourceReaderCallback = ReaderCallback(Mutex::new(Some(tx))).into();
        attrs.SetUnknown(&MF_SOURCE_READER_ASYNC_CALLBACK, &callback)?;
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
            let (mut pending, mut got_frame, mut last_frame) = (false, false, Instant::now());
            while !stop.load(Ordering::Relaxed) {
                // Fallo simulado: no se piden más frames, como una cámara colgada que no responde.
                if !pending && !crate::fault::active(&crate::fault::Target::Camera) {
                    reader.ReadSample(stream, 0, None, None, None, None)?;
                    pending = true;
                }
                let ReadResult(hr, flags, sample) = match rx.recv_timeout(Duration::from_millis(200)) {
                    Ok(r) => r,
                    Err(_) => {
                        if camera_stalled(got_frame, last_frame, Instant::now()) {
                            let secs = if got_frame { CAMERA_STALL } else { CAMERA_FIRST_FRAME }.as_secs();
                            bail!("no entrega frames desde hace {secs} s");
                        }
                        continue;
                    }
                };
                pending = false;
                hr.ok().context("la cámara falló al leer")?;
                if flags & (MF_SOURCE_READERF_ERROR.0 as u32 | MF_SOURCE_READERF_ENDOFSTREAM.0 as u32) != 0 {
                    bail!("la cámara dejó de enviar");
                }
                let Some(sample) = sample else { continue };
                let buffer = sample.GetBufferByIndex(0)?;
                store_frame(gpu, latest, &buffer, w, h)?;
                (got_frame, last_frame) = (true, Instant::now());
                if let Some(t) = lost.take() {
                    log::info!("cámara {name}: vuelve a dar imagen tras {:.1} s", t.elapsed().as_secs_f64());
                }
            }
            Ok(())
        })();
        let _ = source.Shutdown();
        result
    }
}

/// Copia un frame decodificado (BGRA, en la GPU si se puede) a la textura de la fuente.
unsafe fn store_frame(gpu: &Gpu, latest: &Mutex<Latest>, buffer: &IMFMediaBuffer, w: u32, h: u32) -> Result<()> {
    unsafe {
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
            if px.len() >= pixel_bytes(w, h)? {
                match &l.texture {
                    Some(t) => gpu.context.UpdateSubresource(t, 0, None, px.as_ptr() as *const _, w * 4, 0),
                    None => l.texture = Some(texture_from_pixels(gpu, w, h, &px)?),
                }
            }
        }
        l.frame_id += 1;
    }
    Ok(())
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

    #[test]
    fn una_fuente_con_retardo_olvida_lo_de_antes_de_ocultarla() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let mut st = DelayState::default();
        st.forget_if_hidden(at(0));
        st.last_id = Some(7);
        for t in [16, 33, 133, 233] {
            st.forget_if_hidden(at(t));
            assert_eq!(st.last_id, Some(7), "dibujándose no se tira nada");
        }
        st.forget_if_hidden(at(5000));
        assert_eq!(st.last_id, None);
        assert!(st.queue.is_empty());
    }

    #[test]
    fn los_tamanos_enormes_dan_error_y_no_se_desbordan() {
        assert_eq!(pixel_bytes(7680, 4320).unwrap(), 7680 * 4320 * 4);
        // En 32 bits, varios de estos productos dan 0 o un número pequeño.
        for (w, h) in [(0, 10), (10, 0), (65_536, 65_536), (32_768, 32_768), (16_385, 1), (1, u32::MAX), (u32::MAX, u32::MAX), (16_384, 16_384)] {
            assert!(pixel_bytes(w, h).is_err(), "{w}x{h}");
        }
        let style = crate::text::TextStyle::default();
        assert!(render_text("hola", &style, 65_536, 16_384).is_err());
        assert!(render_text("hola", &style, 1, 1 << 30).is_err());
        assert!(measure_text(&"línea\n".repeat(50_000), &style).is_err());
        // Las muy largas GDI no las sabe medir y da un ancho de 0.
        assert!(measure_text(&"ancho ".repeat(100), &style).is_err() && measure_text(&"ancho ".repeat(50_000), &style).is_err());
        assert!(measure_text("  ", &style).is_ok() && measure_text("", &style).is_ok());
        let (w, h) = measure_text("hola", &style).unwrap();
        assert_eq!(render_text("hola", &style, w, h).unwrap().len(), (w * h * 4) as usize);
        assert!(load_image_boxed("no-existe.png", 32_768, 32_768).unwrap_err().to_string().contains("tamaño no admitido"));
    }

    #[test]
    fn vigilante_de_la_camara() {
        use super::camera_stalled;
        use std::time::{Duration, Instant};
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        // Dando frames: 3 s sin ninguno es un cuelgue.
        assert!(!camera_stalled(true, t0, at(3_000)));
        assert!(camera_stalled(true, t0, at(3_001)));
        // Recién abierta: hasta 10 s para el primer frame.
        assert!(!camera_stalled(false, t0, at(9_000)));
        assert!(camera_stalled(false, t0, at(10_001)));
        // Un último frame «posterior» a ahora no cuenta como atasco.
        assert!(!camera_stalled(true, at(5_000), t0));
    }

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

    /// Una imagen apaisada en una caja cuadrada: ocupa el ancho y queda centrada en alto.
    #[test]
    fn imagen_encajada_en_la_caja() {
        let path = std::env::temp_dir().join(format!("streamingo-caja-{}.png", std::process::id()));
        let red: Vec<u8> = (0..4 * 2).flat_map(|_| [0u8, 0, 255, 255]).collect();
        save_png(&path.to_string_lossy(), 4, 2, &red).unwrap();
        let px = load_image_boxed(&path.to_string_lossy(), 8, 8).unwrap();
        let _ = std::fs::remove_file(&path);
        let at = |x: usize, y: usize| &px[(y * 8 + x) * 4..(y * 8 + x) * 4 + 4];
        assert_eq!(at(0, 0), &[0, 0, 0, 0], "arriba queda transparente");
        assert_eq!(at(4, 4), &[0, 0, 255, 255]);
        assert_eq!(at(7, 7), &[0, 0, 0, 0], "abajo también");
    }
}
