//! Entradas de audio con WASAPI y mezclador.
//!
//! - Micro (o cualquier entrada): el de captura por defecto, o uno concreto por id o nombre.
//! - Escritorio: loopback del dispositivo de salida por defecto (todo lo que suena).
//! - Aplicación: loopback **por proceso** (Windows 10 2004+). Solo el audio de ese
//!   programa y sus procesos hijos: el juego, Discord o la música por separado.
//!
//! Todas se piden a WASAPI ya en f32 a 48 kHz estéreo (AUTOCONVERTPCM), así el
//! mezclador no tiene que remuestrear.
//!
//! Recuperación: si un dispositivo desaparece (AUDCLNT_E_DEVICE_INVALIDATED) la entrada da
//! silencio y se reabre sola en cuanto vuelve; las que siguen al predeterminado de Windows
//! (micro sin elegir, escritorio, escucha) se reabren en el nuevo cuando cambia. El mezclador
//! no se para nunca: lo que falta lo rellena con silencio.

use anyhow::{Context, Result, anyhow, bail};
use parking_lot::Mutex;
use std::collections::VecDeque;
use std::mem::ManuallyDrop;
use std::sync::Arc;
use std::sync::OnceLock;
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
    /// Un proceso concreto y sus hijos (las fuentes web cuelgan del propio Streamingo).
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
    /// Por qué no está capturando (None = captura bien): dispositivo desconectado, programa cerrado…
    pub failure: Mutex<Option<String>>,
    /// Veces que se ha vuelto a abrir tras perder el dispositivo o cambiar el predeterminado.
    pub reopens: AtomicU32,
    /// Solo en directo: fuera de la pista del VOD de Twitch y de la grabación (la música).
    pub live_only: AtomicBool,
    /// Nombre de la entrada (para grabarla en su propia pista).
    pub label: Mutex<String>,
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
            failure: Mutex::new(None),
            reopens: AtomicU32::new(0),
            live_only: AtomicBool::new(false),
            label: Mutex::new(String::new()),
        }
    }

    /// Deja muestras (estéreo intercalado a 48 kHz) desde fuera de WASAPI: el audio de un
    /// archivo multimedia. Igual que la captura: nivel, copia para los cascos y tope.
    pub fn push(&self, s: &[f32]) {
        let peak = s.iter().fold(0f32, |m, v| m.max(v.abs()));
        let mut q = self.samples.lock();
        self.store(&mut q, s);
        let keep = MAX_BUFFERED_FRAMES + self.delay_frames.load(Ordering::Relaxed) as usize;
        let excess = q.len().saturating_sub(keep * CHANNELS);
        q.drain(..excess);
        drop(q);
        self.peak.store(peak.to_bits(), Ordering::Relaxed);
    }

    /// Guarda lo capturado en la cola (y en la de los cascos). En silencio se guarda silencio: con
    /// retraso, lo dicho mientras tanto saldría al quitarlo.
    fn store(&self, q: &mut VecDeque<f32>, s: &[f32]) {
        if self.muted.load(Ordering::Relaxed) {
            q.extend(std::iter::repeat_n(0.0, s.len()));
            self.feed_monitor(std::iter::repeat_n(0.0, s.len()));
        } else {
            q.extend(s);
            self.feed_monitor(s.iter().copied());
        }
    }

    /// Pone o quita el silencio. Al ponerlo se borra lo que quedaba por sonar (la cola mide lo
    /// mismo, así que el retraso no cambia).
    pub fn set_muted(&self, muted: bool) {
        // Con la cola cogida: la captura no puede colar un bloque a medio cambiar.
        let mut q = self.samples.lock();
        if !self.muted.swap(muted, Ordering::Relaxed) && muted {
            q.iter_mut().for_each(|v| *v = 0.0);
            self.monitor_samples.lock().clear();
        }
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
        watch_devices();
        let buffer = Arc::new(SourceBuffer::new());
        let stop = Arc::new(AtomicBool::new(false));
        let label = input.label();
        let (b, s, l) = (buffer.clone(), stop.clone(), label.clone());
        let thread = std::thread::Builder::new()
            .name(crate::threads::safe_name(&format!("audio {label}")))
            .spawn(move || {
                let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
                // Desde cuándo falta (para decir cuánto duró el silencio) y cuántos intentos van.
                let mut lost: Option<Instant> = None;
                let mut attempt = 0u32;
                let mut first = true;
                while !s.load(Ordering::Relaxed) {
                    let res = capture_loop(&input, &b, &s, &mut || {
                        if let Some(t) = lost.take()
                            && !first
                        {
                            b.reopens.fetch_add(1, Ordering::Relaxed);
                            log::info!("audio {l}: vuelve a capturar tras {:.1} s sin señal", t.elapsed().as_secs_f64());
                        }
                        first = false;
                        attempt = 0;
                        *b.failure.lock() = None;
                    });
                    let e = match res {
                        Ok(()) => break,
                        Err(e) => e,
                    };
                    if e.downcast_ref::<DefaultChanged>().is_some() {
                        // Otro predeterminado (cascos ↔ altavoces): se abre ya el nuevo, sin esperar.
                        log::info!("audio {l}: {e}; se abre el nuevo");
                        lost.get_or_insert_with(Instant::now);
                        continue;
                    }
                    let msg = describe(&e);
                    if lost.is_none() || first {
                        // Una vez por corte, no en cada reintento.
                        log::warn!("audio {l}: {msg}; da silencio hasta que vuelva (se reintenta solo)");
                    }
                    lost.get_or_insert_with(Instant::now);
                    first = false;
                    *b.failure.lock() = Some(msg);
                    // El medidor no se queda congelado en el último nivel.
                    b.peak.store(0, Ordering::Relaxed);
                    attempt += 1;
                    // Se espera un poco, pero si Windows avisa de un dispositivo nuevo se prueba ya.
                    let devices = devices_generation();
                    let until = Instant::now() + retry_delay(attempt);
                    while Instant::now() < until && devices_generation() == devices {
                        if s.load(Ordering::Relaxed) {
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(50));
                    }
                }
            })
            .expect("hilo de audio");
        Self { label, buffer, stop, thread: Some(thread) }
    }
}

/// Espera antes de volver a abrir una entrada que falla: rápido al principio (un cable que se
/// mueve vuelve enseguida) y luego cada 2 s (un programa cerrado puede tardar en abrirse).
pub fn retry_delay(attempt: u32) -> Duration {
    Duration::from_millis(if attempt <= 4 { 500 } else { 2000 })
}

/// Cambió el dispositivo predeterminado: hay que reabrir la entrada en el nuevo.
#[derive(Debug)]
struct DefaultChanged;

impl std::fmt::Display for DefaultChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ha cambiado el dispositivo predeterminado de Windows")
    }
}

impl std::error::Error for DefaultChanged {}

/// El error en palabras: los códigos de WASAPI más comunes se explican.
fn describe(e: &anyhow::Error) -> String {
    let code = e.chain().find_map(|c| c.downcast_ref::<windows::core::Error>()).map(|w| w.code());
    match code {
        Some(c) if c == AUDCLNT_E_DEVICE_INVALIDATED => format!("el dispositivo se ha desconectado (AUDCLNT_E_DEVICE_INVALIDATED; {e:#})"),
        Some(c) if c == AUDCLNT_E_SERVICE_NOT_RUNNING => format!("el servicio de audio de Windows no está en marcha ({e:#})"),
        Some(c) if c == AUDCLNT_E_DEVICE_IN_USE => format!("otro programa usa el dispositivo en exclusiva ({e:#})"),
        _ => format!("{e:#}"),
    }
}

// ------------------------------------------------------------------ vigilante de dispositivos

/// Cambios que avisa Windows: del predeterminado de salida, del de entrada y de dispositivos
/// que aparecen, desaparecen o cambian de estado. Las capturas comparan contadores (gratis).
static RENDER_DEFAULT_GEN: AtomicU32 = AtomicU32::new(0);
static CAPTURE_DEFAULT_GEN: AtomicU32 = AtomicU32::new(0);
static DEVICES_GEN: AtomicU32 = AtomicU32::new(0);

/// Cuántas veces ha cambiado el predeterminado (de salida si `render`), contando los simulados.
pub fn default_generation(render: bool) -> u32 {
    let (counter, fault) = if render { (&RENDER_DEFAULT_GEN, crate::fault::Target::DefaultOutput) } else { (&CAPTURE_DEFAULT_GEN, crate::fault::Target::DefaultInput) };
    counter.load(Ordering::Relaxed) + crate::fault::started(&fault)
}

/// Sube cuando aparece, desaparece o cambia de estado algún dispositivo de audio.
pub fn devices_generation() -> u32 {
    DEVICES_GEN.load(Ordering::Relaxed) + crate::fault::started(&crate::fault::Target::DefaultOutput) + crate::fault::started(&crate::fault::Target::DefaultInput)
}

#[implement(IMMNotificationClient)]
struct DeviceWatcher;

impl IMMNotificationClient_Impl for DeviceWatcher_Impl {
    fn OnDeviceStateChanged(&self, _id: &windows::core::PCWSTR, _state: DEVICE_STATE) -> windows::core::Result<()> {
        DEVICES_GEN.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
    fn OnDeviceAdded(&self, _id: &windows::core::PCWSTR) -> windows::core::Result<()> {
        DEVICES_GEN.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
    fn OnDeviceRemoved(&self, _id: &windows::core::PCWSTR) -> windows::core::Result<()> {
        DEVICES_GEN.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, role: ERole, _id: &windows::core::PCWSTR) -> windows::core::Result<()> {
        // Streamingo abre siempre el de la función «consola» (el que se elige en Configuración).
        if role == eConsole {
            if flow == eRender {
                RENDER_DEFAULT_GEN.fetch_add(1, Ordering::Relaxed);
            } else if flow == eCapture {
                CAPTURE_DEFAULT_GEN.fetch_add(1, Ordering::Relaxed);
            }
        }
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _id: &windows::core::PCWSTR, _key: &windows::Win32::Foundation::PROPERTYKEY) -> windows::core::Result<()> {
        Ok(())
    }
}

/// El enumerador y el vigilante registrado viven mientras el programa (Windows llama desde sus hilos).
struct Registered(#[allow(dead_code)] IMMDeviceEnumerator, #[allow(dead_code)] IMMNotificationClient);
unsafe impl Send for Registered {}
unsafe impl Sync for Registered {}

static WATCHER: OnceLock<Option<Registered>> = OnceLock::new();

/// Pide a Windows que avise de los cambios de dispositivos (una vez por programa).
pub fn watch_devices() {
    WATCHER.get_or_init(|| {
        let res = (|| -> Result<Registered> {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
                let client: IMMNotificationClient = DeviceWatcher.into();
                enumerator.RegisterEndpointNotificationCallback(&client)?;
                Ok(Registered(enumerator, client))
            }
        })();
        match res {
            Ok(r) => Some(r),
            Err(e) => {
                // Sin avisos se sigue recuperando por errores, solo que no sigue al predeterminado.
                log::warn!("audio: no se pudo vigilar los cambios de dispositivos: {e:#}");
                None
            }
        }
    });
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

/// Los procesos abiertos: (pid, padre, ejecutable).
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

/// Los programas abiertos cuyo ejecutable está en `wanted` (normalizados, ver
/// `autoscene::normalize`), con cuándo se abrió cada uno (para las escenas automáticas).
pub fn running_programs(wanted: &[String]) -> Vec<crate::autoscene::Running> {
    use windows::Win32::Foundation::{CloseHandle, FILETIME};
    use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    snapshot()
        .into_iter()
        .filter_map(|(pid, _, name)| {
            let name = crate::autoscene::normalize(&name);
            if !wanted.contains(&name) {
                return None;
            }
            let started = unsafe {
                OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok().map_or(0, |h| {
                    let (mut c, mut e, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
                    let t = if GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u).is_ok() { ((c.dwHighDateTime as u64) << 32) | c.dwLowDateTime as u64 } else { 0 };
                    let _ = CloseHandle(h);
                    t
                })
            };
            Some((name, started))
        })
        .collect()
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
                // La vista previa de la ventana de Alertas tiene su propio navegador: ese no.
                let child = snapshot()
                    .into_iter()
                    .find(|(c, p, n)| *p == *pid && n.eq_ignore_ascii_case("msedgewebview2.exe") && !crate::web::is_private_browser(*c))
                    .map(|(c, _, _)| c)
                    .ok_or_else(|| anyhow!("aún no hay fuentes web abiertas"))?;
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

/// Lo más que un micro puede pasar sin entregar nada: WASAPI da paquetes (aunque sean de
/// silencio) cada 10 ms, así que esto es un dispositivo colgado. El loopback no cuenta: calla
/// mientras no suena nada.
const MIC_STALL: Duration = Duration::from_secs(3);

/// Captura hasta que se pide parar (Ok) o falla el dispositivo (Err). `on_open` se llama al
/// empezar a capturar.
fn capture_loop(input: &Input, buf: &SourceBuffer, stop: &AtomicBool, on_open: &mut dyn FnMut()) -> Result<()> {
    let label = input.label();
    let simulated = crate::fault::Target::Audio(label.clone());
    if crate::fault::active(&simulated) {
        bail!("no está conectado (fallo simulado)");
    }
    // Las que siguen al predeterminado miran si cambia mientras capturan.
    let follows = match input {
        Input::Mic(None) => Some(false),
        Input::Desktop => Some(true),
        _ => None,
    };
    let generation = follows.map(default_generation);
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
        log::info!("audio {label}: capturando");
        on_open();
        let mut last_packet = Instant::now();
        let res = (|| -> Result<()> {
            while !stop.load(Ordering::Relaxed) {
                // El loopback no avisa mientras no suena nada: se mira cada 20 ms de todos modos.
                let _ = WaitForSingleObject(event, 20) == WAIT_OBJECT_0;
                if crate::fault::active(&simulated) {
                    return Err(windows::core::Error::from(AUDCLNT_E_DEVICE_INVALIDATED)).context("fallo simulado");
                }
                if let (Some(render), Some(g)) = (follows, generation)
                    && default_generation(render) != g
                {
                    return Err(DefaultChanged.into());
                }
                if !loopback && last_packet.elapsed() > MIC_STALL {
                    bail!("no llegan datos desde hace {} s", MIC_STALL.as_secs());
                }
                loop {
                    let n = capture.GetNextPacketSize()?;
                    if n == 0 {
                        break;
                    }
                    last_packet = Instant::now();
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
                        buf.store(&mut q, s);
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
    /// Ganancia del limitador de la mezcla (1 = sin tocar), y el de la mezcla del VOD.
    limiter: f32,
    limiter_vod: f32,
    /// Estado de los filtros de cada entrada.
    fx: std::collections::HashMap<*const SourceBuffer, crate::audio_fx::FxState>,
    /// Entregar también cada entrada sola (para grabarlas en pistas aparte).
    split: bool,
}

/// Techo de la mezcla (−0,2 dBFS) y vuelta del limitador a 1 en unos 100 ms.
const LIMIT_CEILING: f32 = 0.977;
const LIMIT_RELEASE: f32 = 1.0 / (0.1 * SAMPLE_RATE as f32);

unsafe impl Send for Mixer {}

const TARGET_FRAMES: usize = SAMPLE_RATE as usize * 40 / 1000;
const DRIFT_FRAMES: usize = SAMPLE_RATE as usize * 120 / 1000;

impl Mixer {
    pub fn new(sources: MixList, frames: usize) -> Self {
        Self { sources, frames, seen: Vec::new(), limiter: 1.0, limiter_vod: 1.0, fx: Default::default(), split: false }
    }

    /// Mezcla el siguiente bloque a 16 bits intercalados (lo que pide el codificador AAC).
    #[cfg(test)]
    pub fn mix(&mut self) -> Vec<i16> {
        self.mix_both().main
    }

    /// El siguiente bloque: la mezcla completa (directo) y la del VOD, sin las entradas
    /// marcadas «solo en directo».
    pub fn mix_both(&mut self) -> Mix {
        let n = self.frames * CHANNELS;
        let mut acc = vec![0f32; n];
        let mut acc_vod = vec![0f32; n];
        let mut any_live_only = false;
        let mut per_input = Vec::new();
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
            let live_only = src.live_only.load(Ordering::Relaxed);
            any_live_only |= live_only;
            let filters = *src.filters.lock();
            let mut block: Vec<f32> = q.drain(..take).collect();
            drop(q);
            if !filters.is_empty() {
                self.fx.entry(id).or_default().process(&filters, &mut block);
            }
            if self.split {
                let mut alone = vec![0i16; n];
                for (o, s) in alone.iter_mut().zip(&block) {
                    *o = ((s * gain).clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
                }
                per_input.push((src.label.lock().clone(), alone));
            }
            for (i, s) in block.into_iter().enumerate() {
                acc[i] += s * gain;
                if !live_only {
                    acc_vod[i] += s * gain;
                }
            }
        }
        self.fx.retain(|k, _| seen.iter().any(|(p, _)| p == k));
        self.seen = seen;
        Mix { main: limit(&mut self.limiter, acc), vod: limit(&mut self.limiter_vod, acc_vod), any_live_only, per_input }
    }
}

/// Un bloque mezclado: el completo, el del VOD y si alguna entrada es «solo en directo» (si
/// no, las dos mezclas son iguales).
pub struct Mix {
    pub main: Vec<i16>,
    pub vod: Vec<i16>,
    pub any_live_only: bool,
    /// Con `split`: cada entrada sola (nombre, muestras), con su volumen y sus filtros.
    pub per_input: Vec<(String, Vec<i16>)>,
}

/// Limitador: si la suma pasa del techo baja la ganancia al instante y la recupera despacio,
/// en vez de recortar la onda (que suena a distorsión). Devuelve el bloque a 16 bits.
fn limit(limiter: &mut f32, mut acc: Vec<f32>) -> Vec<i16> {
    for frame in acc.chunks_mut(CHANNELS) {
        let peak = frame.iter().fold(0f32, |m, v| m.max(v.abs()));
        *limiter += (1.0 - *limiter) * LIMIT_RELEASE;
        if peak > 0.0 {
            *limiter = limiter.min(LIMIT_CEILING / peak);
        }
        for v in frame {
            *v *= *limiter;
        }
    }
    acc.into_iter().map(|v| (v.clamp(-1.0, 1.0) * i16::MAX as f32) as i16).collect()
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
        watch_devices();
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        let thread = std::thread::Builder::new()
            .name("monitor de audio".into())
            .spawn(move || {
                let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
                let mut failing = false;
                while !s.load(Ordering::Relaxed) {
                    match monitor_loop(&sources, &s, device.as_deref()) {
                        Ok(()) => failing = false,
                        Err(e) => {
                            if !failing {
                                log::warn!("monitor de audio: {}; se reintenta solo", describe(&e));
                                failing = true;
                            }
                            let devices = devices_generation();
                            let until = Instant::now() + Duration::from_secs(1);
                            while Instant::now() < until && devices_generation() == devices && !s.load(Ordering::Relaxed) {
                                std::thread::sleep(Duration::from_millis(50));
                            }
                        }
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
        // Con la predeterminada se sigue a la nueva si cambia; si la elegida no estaba, se vuelve
        // a ella en cuanto aparezca.
        let on_default = chosen.is_none();
        let fallback = on_default && wanted.is_some();
        let (render_gen, devices_gen) = (default_generation(true), devices_generation());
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
                if on_default && default_generation(true) != render_gen {
                    log::info!("monitor de audio: ha cambiado la salida predeterminada; se pasa a la nueva");
                    return Ok(());
                }
                if fallback && devices_generation() != devices_gen {
                    return Ok(()); // quizá ha vuelto la salida elegida
                }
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
    split: bool,
    mut sink: impl FnMut(Mix, i64) -> Result<()> + Send + 'static,
) -> Result<JoinHandle<()>> {
    Ok(std::thread::Builder::new().name("mezclador".into()).spawn(move || {
        let mut mixer = Mixer::new(sources, frames);
        mixer.split = split;
        let block = Duration::from_secs_f64(frames as f64 / SAMPLE_RATE as f64);
        let mut k: u64 = 0;
        while !stop.load(Ordering::Relaxed) {
            let due = start + block * k as u32;
            let now = Instant::now();
            if due > now {
                std::thread::sleep(due - now);
            }
            let pcm = mixer.mix_both();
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
    fn reintentos_rapidos_y_luego_cada_2_s() {
        let v: Vec<_> = (1..=6).map(|a| retry_delay(a).as_millis()).collect();
        assert_eq!(v, [500, 500, 500, 500, 2000, 2000]);
    }

    /// Mientras una entrada falta, el mezclador sigue dando bloques (de silencio) al mismo
    /// ritmo, y cuando vuelve suena otra vez sin tocar nada.
    #[test]
    fn el_mezclador_sigue_si_falta_una_entrada() {
        let mic = source(&[0.5; 8]);
        let other = source(&[0.25; 8 * 200]);
        let mut m = Mixer::new(list(vec![mic.clone(), other.clone()]), 4);
        assert_eq!(m.mix()[0], (0.75 * i16::MAX as f32) as i16);
        // El micro se ha desconectado: no llega nada suyo. La otra sigue sonando.
        let out = m.mix();
        assert_eq!(out.len(), 8);
        assert_eq!(out[0], (0.25 * i16::MAX as f32) as i16);
        for _ in 0..100 {
            assert_eq!(m.mix().len(), 8, "siempre un bloque entero");
        }
        // Vuelve: su audio se oye de nuevo, sumado a la otra.
        mic.push(&[0.5; 8]);
        assert_eq!(m.mix()[0], (0.75 * i16::MAX as f32) as i16);
    }

    #[test]
    fn cada_entrada_sola_para_su_pista() {
        let mic = source(&[0.25; 8]);
        let music = source(&[0.5; 8]);
        *mic.label.lock() = "Micro".into();
        *music.label.lock() = "Música".into();
        *music.gain.lock() = 0.5;
        let mut m = Mixer::new(list(vec![mic.clone(), music.clone()]), 4);
        assert!(m.mix_both().per_input.is_empty(), "sin pedirlo no se separa");
        m.split = true;
        mic.push(&[0.25; 8]);
        music.push(&[0.5; 8]);
        let mix = m.mix_both();
        let alone = |n: &str| mix.per_input.iter().find(|(l, _)| l == n).map(|(_, v)| v[0]).unwrap();
        assert_eq!(alone("Micro"), (0.25 * i16::MAX as f32) as i16);
        assert_eq!(alone("Música"), (0.25 * i16::MAX as f32) as i16, "con su volumen");
        assert_eq!(mix.main[0], (0.5 * i16::MAX as f32) as i16);
    }

    #[test]
    fn la_musica_solo_en_directo_no_va_al_vod() {
        let mic = source(&[0.25; 8]);
        let music = source(&[0.5; 8]);
        let mut m = Mixer::new(list(vec![mic.clone(), music.clone()]), 4);
        let mix = m.mix_both();
        // Sin nada marcado, las dos mezclas son iguales.
        assert!(!mix.any_live_only);
        assert_eq!(mix.main, mix.vod);
        music.live_only.store(true, Ordering::Relaxed);
        mic.push(&[0.25; 8]);
        music.push(&[0.5; 8]);
        let mix = m.mix_both();
        assert!(mix.any_live_only);
        assert_eq!(mix.main[0], (0.75 * i16::MAX as f32) as i16, "el directo lleva las dos");
        assert_eq!(mix.vod[0], (0.25 * i16::MAX as f32) as i16, "el VOD, solo el micro");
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
    fn lo_dicho_en_silencio_no_sale_al_quitarlo() {
        const FRAMES: usize = 480;
        let mic = Arc::new(SourceBuffer::new());
        mic.delay_frames.store(delay_frames(500), Ordering::Relaxed);
        mic.monitor.store(true, Ordering::Relaxed);
        let mut m = Mixer::new(list(vec![mic.clone()]), FRAMES);
        // Se habla (a 0,5) sin parar; en silencio, `n` bloques; el máximo de lo que sale.
        let mut run = |n: usize, voice: f32| {
            (0..n)
                .map(|_| {
                    mic.push(&[voice; FRAMES * CHANNELS]);
                    m.mix().into_iter().map(i16::unsigned_abs).max().unwrap()
                })
                .max()
                .unwrap()
        };
        assert!(run(100, 0.5) > 10_000, "con el micro abierto se oye");
        mic.set_muted(true);
        assert_eq!(run(80, 0.5), 0);
        assert!(mic.monitor_samples.lock().iter().all(|v| *v == 0.0));
        mic.set_muted(false);
        // Lo que sale en el medio segundo siguiente es lo de mientras estaba en silencio: nada.
        assert_eq!(run(45, 0.5), 0);
        assert!(run(30, 0.5) > 10_000, "y después vuelve a oírse");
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
