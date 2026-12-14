//! Entradas de audio con WASAPI y mezclador.
//!
//! - Micro (o cualquier entrada): el de captura por defecto, o uno concreto por id o nombre.
//! - Escritorio: loopback del dispositivo de salida por defecto (todo lo que suena).
//! - Aplicación: loopback **por proceso** (Windows 10 2004+). Solo el audio de ese
//!   programa y sus procesos hijos: el juego, Discord o la música por separado.
//!
//! Todas se piden a WASAPI ya en f32 a 48 kHz estéreo (AUTOCONVERTPCM), así el
//! mezclador no tiene que remuestrear. Si un dispositivo desaparece, se reabre solo.

use anyhow::{Context, Result, anyhow};
use parking_lot::Mutex;
use std::collections::VecDeque;
use std::mem::ManuallyDrop;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0};
use windows::Win32::System::Com::{BLOB, CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::Win32::System::Variant::VT_BLOB;
use windows::core::{IUnknown, Interface, implement};

pub const SAMPLE_RATE: u32 = 48_000;
pub const CHANNELS: usize = 2;
/// Lo que una fuente puede acumular antes de tirar lo más viejo (deriva de reloj, cuelgues).
const MAX_BUFFERED_FRAMES: usize = SAMPLE_RATE as usize / 5;

#[derive(Clone, Debug)]
pub enum Input {
    /// `None` = el predeterminado de Windows; si no, id del dispositivo o parte de su nombre.
    Mic(Option<String>),
    Desktop,
    App(String),
    /// Un proceso concreto y sus hijos (las fuentes web cuelgan del propio NoOBS).
    Process(u32),
}

impl Input {
    pub fn label(&self) -> String {
        match self {
            Input::Mic(None) => "micro".into(),
            Input::Mic(Some(d)) => format!("micro {d}"),
            Input::Desktop => "escritorio".into(),
            Input::App(exe) => exe.clone(),
            Input::Process(_) => "fuentes web".into(),
        }
    }
}

/// Muestras intercaladas (L, R, L, R…) que la captura deja y el mezclador recoge.
pub struct SourceBuffer {
    samples: Mutex<VecDeque<f32>>,
    /// Nivel de pico de la última lectura (0–1, en bits de f32), para los medidores.
    pub peak: AtomicU32,
    pub gain: Mutex<f32>,
    pub muted: AtomicBool,
    /// Retraso que el mezclador mantiene en la cola, en muestras por canal.
    pub delay_frames: AtomicU32,
    /// Puerta de ruido y compresor de esta entrada.
    pub filters: Mutex<crate::audio_fx::AudioFilters>,
    /// Escuchar por los cascos: la captura deja una copia aparte para el monitor.
    pub monitor: AtomicBool,
    monitor_samples: Mutex<VecDeque<f32>>,
}

impl SourceBuffer {
    pub fn new() -> Self {
        Self {
            samples: Mutex::new(VecDeque::with_capacity(MAX_BUFFERED_FRAMES * CHANNELS)),
            peak: AtomicU32::new(0),
            gain: Mutex::new(1.0),
            muted: AtomicBool::new(false),
            delay_frames: AtomicU32::new(0),
            filters: Mutex::new(Default::default()),
            monitor: AtomicBool::new(false),
            monitor_samples: Mutex::new(VecDeque::new()),
        }
    }

    /// Deja muestras (estéreo intercalado a 48 kHz) desde fuera de WASAPI: el audio de un
    /// archivo multimedia. Igual que la captura: nivel, copia para los cascos y tope.
    pub fn push(&self, s: &[f32]) {
        let peak = s.iter().fold(0f32, |m, v| m.max(v.abs()));
        let mut q = self.samples.lock();
        q.extend(s);
        self.feed_monitor(s.iter().copied());
        let keep = MAX_BUFFERED_FRAMES + self.delay_frames.load(Ordering::Relaxed) as usize;
        let excess = q.len().saturating_sub(keep * CHANNELS);
        q.drain(..excess);
        drop(q);
        self.peak.store(peak.to_bits(), Ordering::Relaxed);
    }

    /// Copia para el monitor (solo si se está escuchando esta entrada).
    fn feed_monitor(&self, s: impl Iterator<Item = f32>) {
        if !self.monitor.load(Ordering::Relaxed) {
            return;
        }
        let mut q = self.monitor_samples.lock();
        q.extend(s);
        let excess = q.len().saturating_sub(MONITOR_MAX_FRAMES * CHANNELS);
        q.drain(..excess);
    }
}

impl Default for SourceBuffer {
    fn default() -> Self {
        Self::new()
    }
}

/// El retraso máximo admitido por entrada.
pub const MAX_DELAY_MS: u32 = 2000;

pub fn delay_frames(ms: u32) -> u32 {
    ms.min(MAX_DELAY_MS) * SAMPLE_RATE / 1000
}

pub struct AudioSource {
    pub label: String,
    pub buffer: Arc<SourceBuffer>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl AudioSource {
    pub fn start(input: Input) -> Self {
        let buffer = Arc::new(SourceBuffer::new());
        let stop = Arc::new(AtomicBool::new(false));
        let label = input.label();
        let (b, s, l) = (buffer.clone(), stop.clone(), label.clone());
        let thread = std::thread::Builder::new()
            .name(format!("audio {label}"))
            .spawn(move || {
                let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
                let mut warned = false;
                while !s.load(Ordering::Relaxed) {
                    match capture_loop(&input, &b, &s) {
                        Ok(()) => break,
                        Err(e) => {
                            // Programa cerrado, micro desenchufado…: se reintenta cada 2 s.
                            if !warned {
                                log::warn!("audio {l}: {e:#}; reintentando");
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
                }
            })
            .expect("hilo de audio");
        Self { label, buffer, stop, thread: Some(thread) }
    }
}

impl AudioSource {
    /// Entrada sin captura propia: otro (una fuente multimedia) llena `buffer`.
    pub fn external(label: String, buffer: Arc<SourceBuffer>) -> Self {
        Self { label, buffer, stop: Arc::new(AtomicBool::new(false)), thread: None }
    }
}

impl Drop for AudioSource {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn float_format() -> WAVEFORMATEX {
    WAVEFORMATEX {
        wFormatTag: 3, // WAVE_FORMAT_IEEE_FLOAT
        nChannels: CHANNELS as u16,
        nSamplesPerSec: SAMPLE_RATE,
        nAvgBytesPerSec: SAMPLE_RATE * 4 * CHANNELS as u32,
        nBlockAlign: 4 * CHANNELS as u16,
        wBitsPerSample: 32,
        cbSize: 0,
    }
}

/// Hijo directo de `parent` con ese ejecutable.
fn child_process(parent: u32, exe: &str) -> Option<u32> {
    snapshot().into_iter().find(|(_, p, n)| *p == parent && n.eq_ignore_ascii_case(exe)).map(|(pid, _, _)| pid)
}

fn snapshot() -> Vec<(u32, u32, String)> {
    let mut procs = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return procs };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        if Process32FirstW(snap, &mut e).is_ok() {
            loop {
                let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
                procs.push((e.th32ProcessID, e.th32ParentProcessID, String::from_utf16_lossy(&e.szExeFile[..len])));
                if Process32NextW(snap, &mut e).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    procs
}

/// Busca el proceso raíz de un ejecutable (el que no tiene por padre a otro igual).
pub fn find_process(exe: &str) -> Option<u32> {
    let procs = snapshot();
    pick_process(&procs, &audio_session_pids(), exe)
}

/// Elige qué proceso capturar entre `(pid, padre, nombre)`.
///
/// Si hay varias instancias, gana la que tiene una sesión de audio (la que suena);
/// de ella se sube hasta el antepasado más alto con el mismo nombre, para que el
/// loopback incluya todo el árbol (Chrome y Discord reproducen desde procesos hijos).
fn pick_process(procs: &[(u32, u32, String)], session_pids: &[u32], exe: &str) -> Option<u32> {
    let find = |pid: u32| procs.iter().find(|(p, _, _)| *p == pid);
    let top_ancestor = |pid: u32| -> Option<u32> {
        let mut best = None;
        let mut cur = pid;
        for _ in 0..16 {
            let Some((p, parent, name)) = find(cur) else { break };
            if name.eq_ignore_ascii_case(exe) {
                best = Some(*p);
            }
            if *parent == 0 || *parent == *p {
                break;
            }
            cur = *parent;
        }
        best
    };
    if let Some(pid) = session_pids.iter().find_map(|&s| top_ancestor(s)) {
        return Some(pid);
    }
    let matching: Vec<_> = procs.iter().filter(|(_, _, n)| n.eq_ignore_ascii_case(exe)).collect();
    matching.iter().find(|(_, parent, _)| !matching.iter().any(|(pid, _, _)| pid == parent)).or(matching.first()).map(|(pid, _, _)| *pid)
}

/// Procesos con una sesión de audio en el dispositivo de salida por defecto.
fn audio_session_pids() -> Vec<u32> {
    let res = (|| -> Result<Vec<u32>> {
        unsafe {
            let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?;
            let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
            let sessions = manager.GetSessionEnumerator()?;
            let mut pids = Vec::new();
            for i in 0..sessions.GetCount()? {
                let control: IAudioSessionControl2 = sessions.GetSession(i)?.cast()?;
                if let Ok(pid) = control.GetProcessId() {
                    // Las sesiones activas primero: son las que están sonando ahora.
                    if control.GetState().map(|s| s == AudioSessionStateActive).unwrap_or(false) {
                        pids.insert(0, pid);
                    } else {
                        pids.push(pid);
                    }
                }
            }
            Ok(pids)
        }
    })();
    res.unwrap_or_default()
}

// `implement` ya hace el objeto ágil (IAgileObject), que es lo que pide ActivateAudioInterfaceAsync.
#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Activated(Mutex<Option<std::sync::mpsc::Sender<()>>>);

impl IActivateAudioInterfaceCompletionHandler_Impl for Activated_Impl {
    fn ActivateCompleted(&self, _op: windows::core::Ref<IActivateAudioInterfaceAsyncOperation>) -> windows::core::Result<()> {
        if let Some(tx) = self.0.lock().take() {
            let _ = tx.send(());
        }
        Ok(())
    }
}

fn process_loopback_client(pid: u32) -> Result<IAudioClient> {
    let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS { TargetProcessId: pid, ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE },
        },
    };
    // ManuallyDrop: el blob apunta a `params` (en la pila); PropVariantClear intentaría liberarlo.
    let prop = ManuallyDrop::new(PROPVARIANT {
        Anonymous: PROPVARIANT_0 {
            Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                vt: VT_BLOB,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: PROPVARIANT_0_0_0 { blob: BLOB { cbSize: std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32, pBlobData: &mut params as *mut _ as *mut u8 } },
            }),
        },
    });
    let (tx, rx) = std::sync::mpsc::channel();
    let handler: IActivateAudioInterfaceCompletionHandler = Activated(Mutex::new(Some(tx))).into();
    let op = unsafe { ActivateAudioInterfaceAsync(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, &IAudioClient::IID, Some(&*prop as *const _), &handler)? };
    rx.recv_timeout(Duration::from_secs(5)).map_err(|_| anyhow!("Windows no respondió al pedir el audio del proceso"))?;
    let mut hr = windows::core::HRESULT(0);
    let mut unk: Option<IUnknown> = None;
    unsafe { op.GetActivateResult(&mut hr, &mut unk)? };
    hr.ok().context("activar el loopback del proceso")?;
    Ok(unk.ok_or_else(|| anyhow!("sin interfaz de audio"))?.cast()?)
}

/// Micros conectados: (id, nombre), como en Configuración de sonido.
pub fn capture_devices() -> Vec<(String, String)> {
    capture_endpoints().map(|v| v.into_iter().map(|(_, id, name)| (id, name)).collect()).unwrap_or_default()
}

/// Salidas de audio (altavoces, cascos…): id y nombre.
pub fn render_devices() -> Vec<(String, String)> {
    endpoints(eRender).map(|v| v.into_iter().map(|(_, id, name)| (id, name)).collect()).unwrap_or_default()
}

/// Id de la salida predeterminada de Windows (la que captura «Sonido del escritorio»).
pub fn default_render_id() -> Option<String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
        let p = device.GetId().ok()?;
        let id = p.to_string().ok();
        windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const _));
        id
    }
}

/// La salida elegida para escuchar, si existe y no es la predeterminada: solo entonces se puede
/// escuchar el escritorio sin que se oiga a sí mismo.
pub fn monitor_is_separate(wanted: Option<&str>) -> bool {
    let Some(w) = wanted else { return false };
    let needle = w.to_lowercase();
    let Some((id, _)) = render_devices().into_iter().find(|(id, name)| id == w || name.to_lowercase().contains(&needle)) else { return false };
    default_render_id().is_some_and(|d| d != id)
}

fn capture_endpoints() -> Result<Vec<(IMMDevice, String, String)>> {
    endpoints(eCapture)
}

fn endpoints(flow: EDataFlow) -> Result<Vec<(IMMDevice, String, String)>> {
    use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
    use windows::Win32::System::Com::{CoTaskMemFree, STGM_READ};
    let mut out = Vec::new();
    unsafe {
        // Por si se llama desde un hilo sin COM (la línea de comandos); si ya estaba, no hace nada.
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let list = enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)?;
        for i in 0..list.GetCount()? {
            let device = list.Item(i)?;
            let id_ptr = device.GetId()?;
            let id = id_ptr.to_string().unwrap_or_default();
            CoTaskMemFree(Some(id_ptr.0 as *const _));
            let name = device
                .OpenPropertyStore(STGM_READ)
                .and_then(|store| store.GetValue(&PKEY_Device_FriendlyName))
                .ok()
                .and_then(|v| {
                    let p = v.Anonymous.Anonymous.Anonymous.pwszVal;
                    (!p.is_null()).then(|| p.to_string().unwrap_or_default())
                })
                .unwrap_or_else(|| id.clone());
            out.push((device, id, name));
        }
    }
    Ok(out)
}

/// El micro cuyo id es `wanted` o cuyo nombre lo contiene (sin distinguir mayúsculas).
fn find_capture_device(wanted: &str) -> Result<IMMDevice> {
    let needle = wanted.to_lowercase();
    capture_endpoints()?
        .into_iter()
        .find(|(_, id, name)| id == wanted || name.to_lowercase().contains(&needle))
        .map(|(d, _, _)| d)
        .ok_or_else(|| anyhow!("no está conectado el micro «{wanted}»"))
}

fn open(input: &Input) -> Result<(IAudioClient, bool)> {
    unsafe {
        match input {
            Input::App(exe) => {
                let pid = find_process(exe).ok_or_else(|| anyhow!("{exe} no está abierto"))?;
                Ok((process_loopback_client(pid)?, true))
            }
            // Windows no deja capturar el árbol del propio proceso que captura: se apunta al
            // navegador de WebView2 que cuelga de él (su árbol incluye el proceso de audio).
            Input::Process(pid) => {
                let child = child_process(*pid, "msedgewebview2.exe").ok_or_else(|| anyhow!("aún no hay fuentes web abiertas"))?;
                Ok((process_loopback_client(child)?, true))
            }
            Input::Mic(Some(wanted)) => {
                let device = find_capture_device(wanted)?;
                Ok((device.Activate(CLSCTX_ALL, None)?, false))
            }
            Input::Mic(None) | Input::Desktop => {
                let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
                let flow = if matches!(input, Input::Mic(_)) { eCapture } else { eRender };
                let device = enumerator.GetDefaultAudioEndpoint(flow, eConsole).context("no hay dispositivo por defecto")?;
                Ok((device.Activate(CLSCTX_ALL, None)?, matches!(input, Input::Desktop)))
            }
        }
    }
}

fn capture_loop(input: &Input, buf: &SourceBuffer, stop: &AtomicBool) -> Result<()> {
    let (client, loopback) = open(input)?;
    let fmt = float_format();
    let mut flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
    if loopback {
        flags |= AUDCLNT_STREAMFLAGS_LOOPBACK;
    }
    unsafe {
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 200 * 10_000, 0, &fmt, None).context("IAudioClient::Initialize")?;
        let event = CreateEventW(None, false, false, None)?;
        let _guard = EventGuard(event);
        client.SetEventHandle(event)?;
        let capture: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        log::info!("audio {}: capturando", input.label());
        let res = (|| -> Result<()> {
            while !stop.load(Ordering::Relaxed) {
                // El loopback no avisa mientras no suena nada: se mira cada 20 ms de todos modos.
                let _ = WaitForSingleObject(event, 20) == WAIT_OBJECT_0;
                loop {
                    let n = capture.GetNextPacketSize()?;
                    if n == 0 {
                        break;
                    }
                    let mut data = std::ptr::null_mut();
                    let mut frames = 0u32;
                    let mut pflags = 0u32;
                    capture.GetBuffer(&mut data, &mut frames, &mut pflags, None, None)?;
                    let count = frames as usize * CHANNELS;
                    let silent = pflags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null();
                    let mut q = buf.samples.lock();
                    let mut peak = 0f32;
                    if silent {
                        q.extend(std::iter::repeat_n(0.0, count));
                        buf.feed_monitor(std::iter::repeat_n(0.0, count));
                    } else {
                        let s = std::slice::from_raw_parts(data as *const f32, count);
                        for &v in s {
                            peak = peak.max(v.abs());
                        }
                        q.extend(s);
                        buf.feed_monitor(s.iter().copied());
                    }
                    let keep = MAX_BUFFERED_FRAMES + buf.delay_frames.load(Ordering::Relaxed) as usize;
                    let excess = q.len().saturating_sub(keep * CHANNELS);
                    q.drain(..excess);
                    drop(q);
                    buf.peak.store(peak.to_bits(), Ordering::Relaxed);
                    capture.ReleaseBuffer(frames)?;
                }
            }
            Ok(())
        })();
        let _ = client.Stop();
        res
    }
}

struct EventGuard(HANDLE);

impl Drop for EventGuard {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Une las fuentes en bloques de `frames` muestras estéreo, al ritmo del reloj del sistema.
///
/// Cada fuente lleva su propio reloj (el de su tarjeta); para que no se desfasen con el
/// vídeo, el mezclador mantiene cada búfer en torno a `TARGET` y tira o rellena lo que sobre.
/// Entradas que suenan en la mezcla. Compartida con el motor: se pueden añadir y quitar
/// entradas en pleno directo y el mezclador las recoge en el siguiente bloque.
pub type MixList = Arc<Mutex<Vec<Arc<SourceBuffer>>>>;

pub struct Mixer {
    sources: MixList,
    frames: usize,
    /// Entradas que ya han sonado y con qué retraso: a las nuevas (o si cambia el retraso)
    /// se les ajusta la cola de golpe.
    seen: Vec<(*const SourceBuffer, usize)>,
    /// Ganancia del limitador de la mezcla (1 = sin tocar).
    limiter: f32,
    /// Estado de los filtros de cada entrada.
    fx: std::collections::HashMap<*const SourceBuffer, crate::audio_fx::FxState>,
}

/// Techo de la mezcla (−0,2 dBFS) y vuelta del limitador a 1 en unos 100 ms.
const LIMIT_CEILING: f32 = 0.977;
const LIMIT_RELEASE: f32 = 1.0 / (0.1 * SAMPLE_RATE as f32);

unsafe impl Send for Mixer {}

const TARGET_FRAMES: usize = SAMPLE_RATE as usize * 40 / 1000;
const DRIFT_FRAMES: usize = SAMPLE_RATE as usize * 120 / 1000;

impl Mixer {
    pub fn new(sources: MixList, frames: usize) -> Self {
        Self { sources, frames, seen: Vec::new(), limiter: 1.0, fx: Default::default() }
    }

    /// Mezcla el siguiente bloque a 16 bits intercalados (lo que pide el codificador AAC).
    pub fn mix(&mut self) -> Vec<i16> {
        let n = self.frames * CHANNELS;
        let mut acc = vec![0f32; n];
        let sources = self.sources.lock().clone();
        let mut seen = Vec::with_capacity(sources.len());
        for src in &sources {
            let id = Arc::as_ptr(src);
            let delay = src.delay_frames.load(Ordering::Relaxed) as usize;
            seen.push((id, delay));
            let mut q = src.samples.lock();
            let desired = (TARGET_FRAMES + delay) * CHANNELS;
            if !self.seen.contains(&(id, delay)) {
                // Entrada nueva o retraso cambiado: la cola pasa a medir objetivo + retraso.
                // Sobra → se tira lo más viejo; falta → silencio delante (el audio se retrasa).
                if q.len() > desired {
                    let excess = q.len() - desired;
                    q.drain(..excess);
                } else if delay > 0 || self.seen.iter().any(|(p, _)| *p == id) {
                    for _ in q.len()..desired {
                        q.push_front(0.0);
                    }
                }
            } else if q.len() > (DRIFT_FRAMES + delay + self.frames) * CHANNELS {
                let excess = q.len() - desired - self.frames * CHANNELS;
                q.drain(..excess);
            }
            let take = q.len().min(n);
            let gain = if src.muted.load(Ordering::Relaxed) { 0.0 } else { *src.gain.lock() };
            let filters = *src.filters.lock();
            if filters.is_empty() {
                for (a, s) in acc.iter_mut().zip(q.drain(..take)) {
                    *a += s * gain;
                }
            } else {
                let mut block: Vec<f32> = q.drain(..take).collect();
                drop(q);
                self.fx.entry(id).or_default().process(&filters, &mut block);
                for (a, s) in acc.iter_mut().zip(block) {
                    *a += s * gain;
                }
            }
        }
        self.fx.retain(|k, _| seen.iter().any(|(p, _)| p == k));
        self.seen = seen;
        // Limitador: si la suma pasa del techo baja la ganancia al instante y la recupera
        // despacio, en vez de recortar la onda (que suena a distorsión).
        for frame in acc.chunks_mut(CHANNELS) {
            let peak = frame.iter().fold(0f32, |m, v| m.max(v.abs()));
            self.limiter += (1.0 - self.limiter) * LIMIT_RELEASE;
            if peak > 0.0 {
                self.limiter = self.limiter.min(LIMIT_CEILING / peak);
            }
            for v in frame {
                *v *= self.limiter;
            }
        }
        acc.into_iter().map(|v| (v.clamp(-1.0, 1.0) * i16::MAX as f32) as i16).collect()
    }
}

// ------------------------------------------------------------------ monitor (cascos)

/// Lo que la copia del monitor puede acumular: más sería oírse con retraso.
const MONITOR_MAX_FRAMES: usize = SAMPLE_RATE as usize * 150 / 1000;
/// Audio que se intenta tener en la tarjeta: poco retraso sin cortes.
const MONITOR_TARGET_FRAMES: usize = SAMPLE_RATE as usize * 40 / 1000;

/// Suma las entradas que se escuchan (con su volumen y silencio) en `frames` muestras estéreo.
/// Lo que aún no ha llegado se rellena con silencio.
fn monitor_mix(sources: &[Arc<SourceBuffer>], frames: usize) -> Vec<f32> {
    let mut out = vec![0f32; frames * CHANNELS];
    for src in sources.iter().filter(|s| s.monitor.load(Ordering::Relaxed)) {
        let mut q = src.monitor_samples.lock();
        let take = q.len().min(out.len());
        let gain = if src.muted.load(Ordering::Relaxed) { 0.0 } else { *src.gain.lock() };
        for (o, s) in out.iter_mut().zip(q.drain(..take)) {
            *o += s * gain;
        }
    }
    for v in &mut out {
        *v = v.clamp(-1.0, 1.0);
    }
    out
}

/// Reproduce por la salida de audio predeterminada las entradas marcadas para escuchar.
/// Funciona emitiendo o no. Si cambia el dispositivo (cascos desconectados), se reabre solo.
pub struct Monitor {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Monitor {
    /// `device`: id o parte del nombre de la salida; `None` = la predeterminada.
    pub fn start(sources: MixList, device: Option<String>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        let thread = std::thread::Builder::new()
            .name("monitor de audio".into())
            .spawn(move || {
                let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
                while !s.load(Ordering::Relaxed) {
                    if let Err(e) = monitor_loop(&sources, &s, device.as_deref()) {
                        log::warn!("monitor de audio: {e:#}");
                        std::thread::sleep(Duration::from_secs(1));
                    }
                }
            })
            .ok();
        Self { stop, thread }
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn monitor_loop(sources: &MixList, stop: &AtomicBool, wanted: Option<&str>) -> Result<()> {
    unsafe {
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        // La salida elegida; si no está conectada, la predeterminada (mejor oír algo que nada).
        let chosen = wanted.and_then(|w| {
            let needle = w.to_lowercase();
            endpoints(eRender).ok()?.into_iter().find(|(_, id, name)| id == w || name.to_lowercase().contains(&needle)).map(|(d, _, _)| d)
        });
        let which = if chosen.is_some() { wanted.unwrap_or_default().to_owned() } else { "la salida predeterminada".to_owned() };
        let device = match chosen {
            Some(d) => d,
            None => enumerator.GetDefaultAudioEndpoint(eRender, eConsole).context("no hay salida de audio")?,
        };
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        let fmt = float_format();
        let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 100 * 10_000, 0, &fmt, None).context("IAudioClient::Initialize (salida)")?;
        let size = client.GetBufferSize()? as usize;
        let render: IAudioRenderClient = client.GetService()?;
        // Las copias viejas se tiran: se empieza a escuchar desde ahora.
        for s in sources.lock().iter() {
            s.monitor_samples.lock().clear();
        }
        client.Start()?;
        log::info!("monitor de audio: sonando por {which}");
        let res = (|| -> Result<()> {
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(10));
                let padding = client.GetCurrentPadding()? as usize;
                let frames = MONITOR_TARGET_FRAMES.min(size).saturating_sub(padding);
                if frames == 0 {
                    continue;
                }
                let list = sources.lock().clone();
                let pcm = monitor_mix(&list, frames);
                let data = render.GetBuffer(frames as u32)?;
                std::ptr::copy_nonoverlapping(pcm.as_ptr(), data as *mut f32, pcm.len());
                render.ReleaseBuffer(frames as u32, 0)?;
            }
            Ok(())
        })();
        let _ = client.Stop();
        res
    }
}

/// Lanza el hilo del mezclador: entrega un bloque cada `frames / 48 kHz` con su PTS.
pub fn run_mixer(
    sources: MixList,
    frames: usize,
    start: Instant,
    stop: Arc<AtomicBool>,
    mut sink: impl FnMut(Vec<i16>, i64) -> Result<()> + Send + 'static,
) -> Result<JoinHandle<()>> {
    Ok(std::thread::Builder::new().name("mezclador".into()).spawn(move || {
        let mut mixer = Mixer::new(sources, frames);
        let block = Duration::from_secs_f64(frames as f64 / SAMPLE_RATE as f64);
        let mut k: u64 = 0;
        while !stop.load(Ordering::Relaxed) {
            let due = start + block * k as u32;
            let now = Instant::now();
            if due > now {
                std::thread::sleep(due - now);
            }
            let pcm = mixer.mix();
            let pts = (k as i64 * frames as i64 * 10_000_000) / SAMPLE_RATE as i64;
            if let Err(e) = sink(pcm, pts) {
                log::error!("mezclador: {e:#}");
                break;
            }
            k += 1;
        }
    })?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(v: Vec<Arc<SourceBuffer>>) -> MixList {
        Arc::new(Mutex::new(v))
    }

    fn source(samples: &[f32]) -> Arc<SourceBuffer> {
        let b = SourceBuffer::new();
        b.samples.lock().extend(samples.iter().copied());
        Arc::new(b)
    }

    #[test]
    fn monitor_solo_lo_marcado() {
        let a = source(&[]);
        let b = source(&[]);
        *a.gain.lock() = 0.5;
        a.monitor.store(true, Ordering::Relaxed);
        a.feed_monitor([0.4; 8].into_iter());
        // `b` no se escucha: su audio no llega al monitor.
        b.feed_monitor([0.9; 8].into_iter());
        let out = monitor_mix(&[a.clone(), b.clone()], 6);
        assert_eq!(&out[..8], &[0.2; 8]);
        // Lo que falta se rellena con silencio, sin esperar.
        assert_eq!(&out[8..], &[0.0; 4]);
        assert!(a.monitor_samples.lock().is_empty());
        assert!(b.monitor_samples.lock().is_empty());
        // Silenciada: no suena tampoco por los cascos.
        a.muted.store(true, Ordering::Relaxed);
        a.feed_monitor([0.4; 4].into_iter());
        assert_eq!(monitor_mix(&[a], 2), vec![0.0; 4]);
    }

    #[test]
    fn limitador_sin_recortar() {
        let loud = source(&vec![0.8; 4800 * CHANNELS]);
        let loud2 = source(&vec![0.8; 4800 * CHANNELS]);
        let mut m = Mixer::new(list(vec![loud, loud2]), 4800);
        // 0,8 + 0,8 = 1,6: sin limitador sería recorte duro a 1,0.
        let out = m.mix();
        let max = out.iter().map(|s| s.unsigned_abs()).max().unwrap() as f32 / i16::MAX as f32;
        assert!(max <= LIMIT_CEILING + 0.001, "{max}");
        assert!(max > 0.95, "no debería bajar de más: {max}");
        // Cuando vuelve a sonar flojo, la ganancia se recupera.
        let quiet = source(&vec![0.3; 48000 * CHANNELS]);
        *m.sources.lock() = vec![quiet];
        m.mix();
        for _ in 0..9 {
            m.mix();
        }
        assert!(m.limiter > 0.99, "{}", m.limiter);
    }

    #[test]
    fn retraso_por_entrada() {
        let a = source(&[0.5; 16]);
        let shared = list(vec![a.clone()]);
        let mut m = Mixer::new(shared, 4);
        assert_eq!(m.mix()[0], (0.5 * i16::MAX as f32) as i16);
        // 10 ms de retraso: lo siguiente que suena es silencio durante 10 ms.
        a.delay_frames.store(delay_frames(10), Ordering::Relaxed);
        let silent_blocks = (0..1000).take_while(|_| m.mix()[0] == 0).count();
        assert!(silent_blocks >= (TARGET_FRAMES + 480) / 4 - 4, "{silent_blocks}");
        // La deriva no se come el retraso: con 1 s la cola aguanta más de lo normal.
        a.delay_frames.store(delay_frames(1000), Ordering::Relaxed);
        m.mix();
        a.samples.lock().extend(std::iter::repeat_n(0.1, 2 * DRIFT_FRAMES * CHANNELS));
        m.mix();
        assert!(a.samples.lock().len() > DRIFT_FRAMES * CHANNELS);
    }

    #[test]
    fn mezcla_suma_y_rellena_con_silencio() {
        let a = source(&[0.25; 8]);
        let b = source(&[0.25; 4]);
        let mut m = Mixer::new(list(vec![a, b]), 4);
        let out = m.mix();
        assert_eq!(out.len(), 8);
        assert_eq!(out[0], (0.5 * i16::MAX as f32) as i16);
        assert_eq!(out[7], (0.25 * i16::MAX as f32) as i16);
    }

    #[test]
    fn mezcla_recorta_y_silencia() {
        let a = source(&[0.9; 4]);
        let b = source(&[0.9; 4]);
        let c = source(&[0.5; 4]);
        c.muted.store(true, Ordering::Relaxed);
        let mut m = Mixer::new(list(vec![a, b, c]), 2);
        // 0,9 + 0,9 pasa del techo: el limitador lo deja justo debajo (la silenciada no suma).
        let ceiling = (LIMIT_CEILING * i16::MAX as f32) as i16;
        let out = m.mix();
        assert!(out.iter().all(|&s| (ceiling - 2..=ceiling).contains(&s)), "{out:?} techo {ceiling}");
    }

    #[test]
    fn elige_la_instancia_que_suena() {
        let p = |pid, parent, name: &str| (pid, parent, name.to_string());
        let procs = vec![
            p(1, 0, "explorer.exe"),
            p(10, 1, "powershell.exe"), // otra consola, callada
            p(20, 1, "powershell.exe"),
            p(21, 20, "powershell.exe"),
            p(30, 1, "chrome.exe"),
            p(31, 30, "chrome.exe"), // servicio de audio de Chrome
        ];
        assert_eq!(pick_process(&procs, &[21], "powershell.exe"), Some(20));
        assert_eq!(pick_process(&procs, &[31], "Chrome.exe"), Some(30));
        assert_eq!(pick_process(&procs, &[], "chrome.exe"), Some(30));
        assert_eq!(pick_process(&procs, &[31], "discord.exe"), None);
    }

    #[test]
    fn mezcla_corrige_deriva() {
        let a = source(&vec![0.1; (DRIFT_FRAMES + 2000) * CHANNELS]);
        let mut m = Mixer::new(list(vec![a.clone()]), 1024);
        m.mix();
        assert!(a.samples.lock().len() <= TARGET_FRAMES * CHANNELS);
    }

    #[test]
    fn entradas_en_caliente() {
        let a = source(&[0.25; 24]);
        let shared = list(vec![a]);
        let mut m = Mixer::new(shared.clone(), 4);
        m.mix();
        // Entra una nueva con mucho acumulado: suena ya, recortada al objetivo de retraso.
        let b = source(&vec![0.5; (TARGET_FRAMES + 500) * CHANNELS]);
        shared.lock().push(b.clone());
        let out = m.mix();
        assert_eq!(out[0], (0.75 * i16::MAX as f32) as i16);
        assert!(b.samples.lock().len() <= TARGET_FRAMES * CHANNELS);
        // Y al quitarla deja de sonar: queda solo la primera.
        shared.lock().pop();
        assert_eq!(m.mix()[0], (0.25 * i16::MAX as f32) as i16);
    }
}
