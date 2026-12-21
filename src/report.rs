//! Informe de sesión: mientras se emite se toma una muestra por segundo (fps, tiempo de
//! dibujo, procesador, memoria, bitrate) y al parar se escribe un resumen en
//! %LOCALAPPDATA%\Streamingo\informes y en el registro. Es lo que el usuario pasa después de un directo.

use crate::engine::Stats;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::FILETIME;

/// Uso de procesador de Streamingo (en % del equipo entero, como el Administrador de tareas),
/// medido como mucho una vez por segundo para que el número no baile.
#[derive(Default)]
pub struct CpuMeter {
    last: Option<(Instant, u64)>,
    value: Option<f32>,
}

impl CpuMeter {
    pub fn sample(&mut self) -> Option<f32> {
        use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
        let now = Instant::now();
        if self.last.is_some_and(|(t, _)| now.duration_since(t).as_millis() < 1000) {
            return self.value;
        }
        let (mut a, mut b, mut kernel, mut user) = Default::default();
        unsafe { GetProcessTimes(GetCurrentProcess(), &mut a, &mut b, &mut kernel, &mut user) }.ok()?;
        let ticks = |f: FILETIME| (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64;
        let busy = ticks(kernel) + ticks(user);
        if let Some((t, prev)) = self.last {
            let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as f32;
            let wall = now.duration_since(t).as_secs_f32() * 10_000_000.0;
            self.value = Some((busy.saturating_sub(prev) as f32 / wall / cores * 100.0).clamp(0.0, 100.0));
        }
        self.last = Some((now, busy));
        self.value
    }
}

/// Uso de la gráfica por Streamingo (motor 3D y codificador de vídeo, en %), con los contadores
/// «GPU Engine» de Windows, los mismos del Administrador de tareas.
pub struct GpuMeter {
    query: windows::Win32::System::Performance::PDH_HQUERY,
    counter: windows::Win32::System::Performance::PDH_HCOUNTER,
    prefix: String,
}

unsafe impl Send for GpuMeter {}

impl GpuMeter {
    pub fn new() -> Option<Self> {
        use windows::Win32::System::Performance::*;
        let mut query = PDH_HQUERY::default();
        let mut counter = PDH_HCOUNTER::default();
        unsafe {
            if PdhOpenQueryW(None, 0, &mut query) != 0 {
                return None;
            }
            if PdhAddEnglishCounterW(query, windows::core::w!("\\GPU Engine(*)\\Utilization Percentage"), 0, &mut counter) != 0 {
                let _ = PdhCloseQuery(query);
                return None;
            }
            PdhCollectQueryData(query); // la primera lectura solo sirve de referencia
        }
        Some(Self { query, counter, prefix: format!("pid_{}_", std::process::id()) })
    }

    /// (3D, codificador de vídeo) desde la llamada anterior.
    pub fn sample(&mut self) -> Option<(f64, f64)> {
        use windows::Win32::System::Performance::*;
        unsafe {
            if PdhCollectQueryData(self.query) != 0 {
                return None;
            }
            let (mut size, mut count) = (0u32, 0u32);
            let r = PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_DOUBLE, &mut size, &mut count, None);
            if r != PDH_MORE_DATA || size == 0 {
                return None;
            }
            // El búfer lleva los elementos y, detrás, sus nombres: se pide en u64 para que quede alineado.
            let mut buf = vec![0u64; (size as usize).div_ceil(8)];
            let items = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
            if PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_DOUBLE, &mut size, &mut count, Some(items)) != 0 {
                return None;
            }
            let (mut d3, mut enc) = (0.0, 0.0);
            for it in std::slice::from_raw_parts(items, count as usize) {
                let Ok(name) = it.szName.to_string() else { continue };
                if !name.starts_with(&self.prefix) || it.FmtValue.CStatus != 0 {
                    continue;
                }
                let v = it.FmtValue.Anonymous.doubleValue;
                if name.ends_with("engtype_3D") {
                    d3 += v;
                } else if name.ends_with("engtype_VideoEncode") {
                    enc += v;
                }
            }
            Some((d3.min(100.0), enc.min(100.0)))
        }
    }
}

impl Drop for GpuMeter {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::System::Performance::PdhCloseQuery(self.query);
        }
    }
}

/// Memoria privada de Streamingo en MB (la que de verdad es suya; la que crece si hay una fuga).
pub fn private_mb() -> Option<f64> {
    use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
    use windows::Win32::System::Threading::GetCurrentProcess;
    let mut c = PROCESS_MEMORY_COUNTERS_EX { cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32, ..Default::default() };
    unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut c as *mut _ as *mut PROCESS_MEMORY_COUNTERS, c.cb) }.ok()?;
    Some(c.PrivateUsage as f64 / (1024.0 * 1024.0))
}

/// Cómo acabó un destino (se lee de su `DestStatus` justo antes de parar).
#[derive(Clone, Debug, PartialEq)]
pub struct DestSummary {
    pub name: String,
    pub state: String,
    pub bytes_sent: u64,
    pub dropped_frames: u64,
    pub reconnects: u64,
    /// Si su hilo cayó por un fallo inesperado, el porqué.
    pub failure: Option<String>,
}

/// Lo que se va acumulando durante la sesión.
#[derive(Debug, Default, Clone)]
pub struct Totals {
    pub samples: u64,
    pub fps_sum: f64,
    pub fps_min: Option<f64>,
    /// Segundos en los que el lienzo no llegó al 95 % de los fps pedidos.
    pub slow_seconds: u64,
    pub frame_ms_max: f64,
    pub cpu_sum: f64,
    pub cpu_samples: u64,
    pub cpu_max: f32,
    pub mem_start: Option<f64>,
    pub mem_end: Option<f64>,
    pub mem_max: f64,
    pub kbps_min: Option<u32>,
    pub kbps_target: u32,
    pub encoder_dropped: u64,
    /// Desfase entre vídeo y audio (ms): el primero tras el arranque, el último y los extremos.
    pub av_first: Option<i64>,
    pub av_last: Option<i64>,
    pub av_min: Option<i64>,
    pub av_max: Option<i64>,
    /// Entradas de audio que se reabrieron solas durante la sesión (nombre, veces).
    pub audio_reopens: Vec<(String, u32)>,
    /// Uso de la gráfica por Streamingo: sumas para la media, picos y número de muestras.
    pub gpu_3d_sum: f64,
    pub gpu_3d_max: f64,
    pub gpu_enc_sum: f64,
    pub gpu_enc_max: f64,
    pub gpu_samples: u64,
}

/// Cuánto puede moverse el desfase entre audio y vídeo antes de avisar.
const AV_DRIFT_MS: i64 = 100;

/// Tiempo de arranque que no cuenta para los fps.
const WARMUP: Duration = Duration::from_secs(5);

pub struct SessionReport {
    started: Instant,
    /// Fecha y hora de inicio para el nombre del archivo y la cabecera.
    started_label: String,
    target_fps: u32,
    encoder_dropped_start: u64,
    /// Reaperturas de cada entrada de audio al empezar (se cuentan desde que arranca el motor).
    audio_start: Vec<(String, u32)>,
    cpu: CpuMeter,
    gpu: Option<GpuMeter>,
    totals: Totals,
}

impl SessionReport {
    pub fn start(started_label: String, target_fps: u32, stats: &Stats, audio_reopens: Vec<(String, u32)>) -> Self {
        let mut cpu = CpuMeter::default();
        cpu.sample();
        let mem = private_mb();
        Self {
            started: Instant::now(),
            started_label,
            target_fps,
            encoder_dropped_start: stats.encoder_dropped,
            audio_start: audio_reopens,
            cpu,
            gpu: GpuMeter::new(),
            totals: Totals { mem_start: mem, mem_end: mem, mem_max: mem.unwrap_or(0.0), ..Default::default() },
        }
    }

    /// Una vez por segundo, desde el bucle de vídeo.
    pub fn sample(&mut self, stats: &Stats) {
        let t = &mut self.totals;
        // Cada tirón queda en el registro con su hora, para poder cruzarlo con lo que pasaba en
        // el PC (una compilación, otro programa usando la gráfica…): el informe solo da totales.
        let new_drops = stats.encoder_dropped.saturating_sub(self.encoder_dropped_start).saturating_sub(t.encoder_dropped);
        if self.started.elapsed() >= WARMUP && (stats.fps < self.target_fps as f64 * 0.95 || stats.frame_ms_peak > 100.0 || new_drops > 0) {
            log::warn!("tirón de vídeo: {:.1} fps, frame más lento {:.0} ms, {new_drops} frames perdidos en el codificador", stats.fps, stats.frame_ms_peak);
        }
        // Los primeros segundos el codificador y las fuentes aún arrancan: no cuentan para los fps.
        if self.started.elapsed() >= WARMUP {
            t.samples += 1;
            t.fps_sum += stats.fps;
            t.fps_min = Some(t.fps_min.map_or(stats.fps, |m| m.min(stats.fps)));
            if stats.fps < self.target_fps as f64 * 0.95 {
                t.slow_seconds += 1;
            }
            t.frame_ms_max = t.frame_ms_max.max(stats.frame_ms_peak);
        }
        if let Some(c) = self.cpu.sample() {
            t.cpu_sum += c as f64;
            t.cpu_samples += 1;
            t.cpu_max = t.cpu_max.max(c);
        }
        if let Some((d3, enc)) = self.gpu.as_mut().and_then(GpuMeter::sample) {
            t.gpu_3d_sum += d3;
            t.gpu_3d_max = t.gpu_3d_max.max(d3);
            t.gpu_enc_sum += enc;
            t.gpu_enc_max = t.gpu_enc_max.max(enc);
            t.gpu_samples += 1;
        }
        if let Some(m) = private_mb() {
            t.mem_end = Some(m);
            t.mem_max = t.mem_max.max(m);
        }
        if stats.video_kbps > 0 {
            t.kbps_min = Some(t.kbps_min.map_or(stats.video_kbps, |k| k.min(stats.video_kbps)));
            t.kbps_target = stats.video_target_kbps;
        }
        t.encoder_dropped = stats.encoder_dropped.saturating_sub(self.encoder_dropped_start);
        if let Some(av) = stats.av_offset_ms.filter(|_| self.started.elapsed() >= WARMUP) {
            t.av_first.get_or_insert(av);
            t.av_last = Some(av);
            t.av_min = Some(t.av_min.map_or(av, |m| m.min(av)));
            t.av_max = Some(t.av_max.map_or(av, |m| m.max(av)));
        }
    }

    /// `audio_reopens`: las reaperturas de cada entrada ahora (se restan las del principio).
    pub fn finish(mut self, dests: &[DestSummary], audio_reopens: &[(String, u32)]) -> (String, String) {
        self.totals.audio_reopens = audio_reopens
            .iter()
            .filter_map(|(name, now)| {
                let before = self.audio_start.iter().find(|(n, _)| n == name).map_or(0, |(_, b)| *b);
                (*now > before).then(|| (name.clone(), now - before))
            })
            .collect();
        let text = render(&self.started_label, self.started.elapsed(), self.target_fps, &self.totals, dests);
        (self.started_label, text)
    }
}

fn veces(n: u64) -> &'static str {
    if n == 1 { "vez" } else { "veces" }
}

fn duration_text(d: Duration) -> String {
    let s = d.as_secs();
    format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

/// El texto del informe. Aparte para poder probarlo sin GPU ni red.
pub fn render(started: &str, elapsed: Duration, target_fps: u32, t: &Totals, dests: &[DestSummary]) -> String {
    let secs = elapsed.as_secs_f64().max(1.0);
    let mut out = format!("Informe de sesión de Streamingo {}\nInicio: {started}\nDuración: {}\n\n", env!("CARGO_PKG_VERSION"), duration_text(elapsed));
    let mut problems = Vec::new();

    out.push_str("Destinos\n");
    for d in dests {
        let kbps = d.bytes_sent as f64 * 8.0 / 1000.0 / secs;
        out.push_str(&format!(
            "  {}: {:.0} MB enviados ({kbps:.0} kbps de media), {} frames descartados, {} {}, al final: {}\n",
            d.name,
            d.bytes_sent as f64 / 1e6,
            d.dropped_frames,
            d.reconnects,
            if d.reconnects == 1 { "reconexión" } else { "reconexiones" },
            d.state
        ));
        if d.dropped_frames > 0 {
            problems.push(format!("{} descartó {} frames (la conexión no daba abasto)", d.name, d.dropped_frames));
        }
        if d.reconnects > 0 {
            problems.push(format!("{} se reconectó {} {}", d.name, d.reconnects, veces(d.reconnects)));
        }
        if let Some(f) = &d.failure {
            problems.push(format!("{} dejó de enviar por un fallo inesperado ({f})", d.name));
        }
    }
    if dests.is_empty() {
        out.push_str("  (ninguno)\n");
    }

    out.push_str("\nVídeo\n");
    if t.samples > 0 {
        out.push_str(&format!(
            "  {:.1} fps de media (mínimo {:.1}, pedidos {target_fps}); {} s por debajo del 95 %\n  Tiempo por frame: {:.1} ms como máximo (hay {:.1} ms por frame)\n  Frames perdidos en el codificador: {}\n",
            t.fps_sum / t.samples as f64,
            t.fps_min.unwrap_or(0.0),
            t.slow_seconds,
            t.frame_ms_max,
            1000.0 / target_fps.max(1) as f64,
            t.encoder_dropped
        ));
    }
    if let Some(k) = t.kbps_min {
        out.push_str(&format!("  Bitrate de vídeo: {k} kbps como mínimo de {} configurados\n", t.kbps_target));
        if k < t.kbps_target {
            problems.push(format!("el bitrate adaptativo bajó el vídeo hasta {k} kbps"));
        }
    }
    if t.encoder_dropped > 0 {
        problems.push(format!("el codificador perdió {} frames (la GPU no daba abasto)", t.encoder_dropped));
    }
    if let (Some(first), Some(last), Some(min), Some(max)) = (t.av_first, t.av_last, t.av_min, t.av_max) {
        out.push_str(&format!("  Desfase vídeo − audio: {first} ms al empezar, {last} ms al acabar (entre {min} y {max})\n"));
        // Uno fijo es normal (el codificador de vídeo va unos frames por detrás); que se mueva
        // más de 100 ms es que un reloj deriva y el VOD acabará desincronizado.
        if (last - first).abs() > AV_DRIFT_MS {
            problems.push(format!("el desfase entre audio y vídeo cambió {} ms durante la sesión", last - first));
        }
    }
    if t.slow_seconds > 0 {
        problems.push(format!("{} s con el lienzo por debajo de los fps pedidos", t.slow_seconds));
    }

    if !t.audio_reopens.is_empty() {
        out.push_str("\nAudio\n");
        for (name, n) in &t.audio_reopens {
            out.push_str(&format!("  «{name}» se reabrió {n} {} (se desconectó o cambió el dispositivo)\n", veces(*n as u64)));
            problems.push(format!("«{name}» se cortó y se reabrió {n} {}", veces(*n as u64)));
        }
    }

    out.push_str("\nEquipo\n");
    if t.cpu_samples > 0 {
        out.push_str(&format!("  Procesador (Streamingo): {:.1} % de media, {:.1} % de pico\n", t.cpu_sum / t.cpu_samples as f64, t.cpu_max));
    }
    if t.gpu_samples > 0 {
        let n = t.gpu_samples as f64;
        out.push_str(&format!(
            "  Gráfica (Streamingo): 3D {:.1} % de media, {:.1} % de pico; codificador de vídeo {:.1} % de media, {:.1} % de pico\n",
            t.gpu_3d_sum / n,
            t.gpu_3d_max,
            t.gpu_enc_sum / n,
            t.gpu_enc_max
        ));
    }
    if let (Some(a), Some(b)) = (t.mem_start, t.mem_end) {
        out.push_str(&format!("  Memoria privada: {a:.0} MB al empezar, {b:.0} MB al acabar, {:.0} MB de pico\n", t.mem_max));
        // Una subida grande y sostenida en una sesión larga apunta a una fuga.
        if elapsed >= Duration::from_secs(1800) && b - a > 200.0 {
            problems.push(format!("la memoria subió {:.0} MB durante la sesión (posible fuga)", b - a));
        }
    }

    out.push_str("\nResultado: ");
    if problems.is_empty() {
        out.push_str("sin problemas.\n");
    } else {
        out.push_str(&format!("{} aviso(s)\n", problems.len()));
        for p in problems {
            out.push_str(&format!("  - {p}\n"));
        }
    }
    out
}

/// Cuántos avisos tiene un informe (las líneas «  - …» del final).
pub fn problem_count(text: &str) -> usize {
    text.lines().filter(|l| l.starts_with("  - ")).count()
}

/// Guarda el informe en %LOCALAPPDATA%\Streamingo\informes y devuelve la ruta.
pub fn save(label: &str, text: &str) -> Option<String> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    let dir = std::path::Path::new(&base).join("Streamingo").join("informes");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(format!("sesión {label}.txt"));
    std::fs::write(&path, text).ok()?;
    Some(path.display().to_string())
}

/// Lo que enseña el panel de estadísticas (una foto por segundo).
#[derive(Default)]
pub struct StatsView {
    pub fps: f64,
    pub target_fps: u32,
    pub render_ms: f64,
    pub frames_rendered: u64,
    pub encoder_dropped: u64,
    pub video_kbps: u32,
    pub video_target_kbps: u32,
    pub cpu: Option<f32>,
    pub gpu: Option<(f64, f64)>,
    pub memory_mb: Option<f64>,
    pub disk_free_gb: Option<f64>,
    pub streaming: Option<u64>,
    pub recording: Option<u64>,
    /// Por destino: nombre, estado, kbps del último segundo, descartados, reconexiones y MB.
    pub dests: Vec<(String, String, u64, u64, u64, f64)>,
}

fn hms(s: u64) -> String {
    format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

/// El texto del panel de estadísticas.
pub fn stats_text(v: &StatsView) -> String {
    let mut out = String::new();
    let mut line = |l: String| {
        out.push_str(&l);
        out.push_str("\r\n");
    };
    line("IMAGEN".into());
    line(format!("  Fotogramas por segundo: {:.1} de {}", v.fps, v.target_fps));
    line(format!("  Tiempo de dibujo: {:.2} ms", v.render_ms));
    line(format!("  Frames dibujados: {}", v.frames_rendered));
    line(format!("  Frames perdidos en el codificador: {}", v.encoder_dropped));
    if v.video_kbps > 0 {
        let slow = if v.video_kbps < v.video_target_kbps { " (bajado por la conexión)" } else { "" };
        line(format!("  Bitrate de vídeo: {} de {} kbps{slow}", v.video_kbps, v.video_target_kbps));
    }
    line(String::new());
    line("EQUIPO".into());
    line(format!("  Procesador (Streamingo): {}", v.cpu.map_or("—".into(), |c| format!("{c:.1} %"))));
    line(format!("  Gráfica (Streamingo): {}", v.gpu.map_or("—".into(), |(d3, enc)| format!("3D {d3:.1} %, codificador {enc:.1} %"))));
    line(format!("  Memoria: {}", v.memory_mb.map_or("—".into(), |m| format!("{m:.0} MB"))));
    line(format!("  Libre en el disco de las grabaciones: {}", v.disk_free_gb.map_or("—".into(), |g| format!("{g:.1} GB"))));
    line(String::new());
    line("SALIDAS".into());
    line(format!("  Emisión: {}", v.streaming.map_or("parada".into(), hms)));
    line(format!("  Grabación: {}", v.recording.map_or("parada".into(), hms)));
    for (name, state, kbps, dropped, reconnects, mb) in &v.dests {
        line(format!("  {name}: {state}, {kbps} kbps, {dropped} descartados, {reconnects} reconexiones, {mb:.1} MB"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dest(dropped: u64, reconnects: u64) -> DestSummary {
        DestSummary { name: "Twitch".into(), state: "en directo".into(), bytes_sent: 450_000_000, dropped_frames: dropped, reconnects, failure: None }
    }

    #[test]
    fn clean_session_says_no_problems() {
        let t = Totals {
            samples: 600,
            fps_sum: 600.0 * 60.0,
            fps_min: Some(59.8),
            frame_ms_max: 3.2,
            cpu_sum: 1800.0,
            cpu_samples: 600,
            cpu_max: 5.0,
            mem_start: Some(300.0),
            mem_end: Some(305.0),
            mem_max: 310.0,
            kbps_min: Some(6000),
            kbps_target: 6000,
            ..Default::default()
        };
        let r = render("2026-12-16 14-34-14", Duration::from_secs(600), 60, &t, &[dest(0, 0)]);
        assert!(r.contains("Duración: 0:10:00"), "{r}");
        assert!(r.contains("Twitch: 450 MB enviados (6000 kbps de media)"), "{r}");
        assert!(r.contains("60.0 fps de media (mínimo 59.8, pedidos 60)"), "{r}");
        assert!(r.contains("Resultado: sin problemas."), "{r}");
    }

    #[test]
    fn problems_are_listed() {
        let t = Totals {
            samples: 3600,
            fps_sum: 3600.0 * 58.0,
            fps_min: Some(40.0),
            slow_seconds: 12,
            encoder_dropped: 7,
            mem_start: Some(300.0),
            mem_end: Some(700.0),
            mem_max: 700.0,
            kbps_min: Some(3500),
            kbps_target: 6000,
            audio_reopens: vec![("Micro".into(), 2)],
            av_first: Some(-20),
            av_last: Some(150),
            av_min: Some(-25),
            av_max: Some(150),
            ..Default::default()
        };
        let r = render("x", Duration::from_secs(3600), 60, &t, &[dest(30, 2)]);
        assert!(r.contains("Resultado: 8 aviso(s)"), "{r}");
        assert!(r.contains("«Micro» se reabrió 2 veces"), "{r}");
        assert!(r.contains("Desfase vídeo − audio: -20 ms al empezar, 150 ms al acabar (entre -25 y 150)"), "{r}");
        assert!(r.contains("cambió 170 ms"), "{r}");
        assert_eq!(problem_count(&r), 8);
        assert!(r.contains("Twitch descartó 30 frames"), "{r}");
        assert!(r.contains("se reconectó 2 veces"), "{r}");
        assert!(r.contains("hasta 3500 kbps"), "{r}");
        assert!(r.contains("posible fuga"), "{r}");
    }

    #[test]
    fn destino_caido_es_un_aviso() {
        let t = Totals { samples: 60, fps_sum: 60.0 * 60.0, fps_min: Some(60.0), kbps_target: 6000, ..Default::default() };
        let caido = DestSummary { failure: Some("índice fuera de rango".into()), ..dest(0, 0) };
        let r = render("x", Duration::from_secs(60), 60, &t, &[caido]);
        assert!(r.contains("Resultado: 1 aviso(s)"), "{r}");
        assert!(r.contains("Twitch dejó de enviar por un fallo inesperado (índice fuera de rango)"), "{r}");
    }

    #[test]
    fn gpu_line_only_when_measured() {
        let mut t = Totals { gpu_samples: 2, gpu_3d_sum: 10.0, gpu_3d_max: 7.0, gpu_enc_sum: 30.0, gpu_enc_max: 20.0, ..Default::default() };
        let r = render("x", Duration::from_secs(60), 60, &t, &[]);
        assert!(r.contains("Gráfica (Streamingo): 3D 5.0 % de media, 7.0 % de pico; codificador de vídeo 15.0 % de media, 20.0 % de pico"), "{r}");
        t.gpu_samples = 0;
        assert!(!render("x", Duration::from_secs(60), 60, &t, &[]).contains("Gráfica"));
    }

    #[test]
    fn memory_is_measured() {
        assert!(private_mb().is_some_and(|m| m > 0.0));
    }

    #[test]
    fn texto_de_estadisticas() {
        let v = StatsView {
            fps: 59.94,
            target_fps: 60,
            video_kbps: 4200,
            video_target_kbps: 6000,
            cpu: Some(0.4),
            streaming: Some(3725),
            dests: vec![("Twitch".into(), "en directo".into(), 6120, 0, 1, 12.5)],
            ..Default::default()
        };
        let t = stats_text(&v);
        assert!(t.contains("59.9 de 60"));
        assert!(t.contains("4200 de 6000 kbps (bajado por la conexión)"));
        assert!(t.contains("Emisión: 01:02:05"));
        assert!(t.contains("Grabación: parada"));
        assert!(t.contains("Twitch: en directo, 6120 kbps, 0 descartados, 1 reconexiones, 12.5 MB"));
        assert!(t.contains("Gráfica (Streamingo): —"));
    }
}
