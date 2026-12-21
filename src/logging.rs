//! Registro mínimo: a stderr y a %LOCALAPPDATA%\Streamingo\logs\streamingo.log.

use parking_lot::Mutex;
use std::io::Write;

struct Logger {
    file: Option<Mutex<std::fs::File>>,
}

impl log::Log for Logger {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= log::Level::Info || m.target().starts_with("streamingo")
    }

    fn log(&self, r: &log::Record) {
        if !self.enabled(r.metadata()) {
            return;
        }
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
        let line = format!("{secs:.3} {:<5} [{}] {}\n", r.level(), std::thread::current().name().unwrap_or("?"), r.args());
        eprint!("{line}");
        if let Some(f) = &self.file {
            let _ = f.lock().write_all(line.as_bytes());
        }
    }

    fn flush(&self) {}
}

pub fn init() {
    let file = std::env::var_os("LOCALAPPDATA").and_then(|base| {
        let dir = std::path::Path::new(&base).join("Streamingo").join("logs");
        std::fs::create_dir_all(&dir).ok()?;
        let path = dir.join("streamingo.log");
        // Que no crezca sin fin: pasado 5 MB se aparta como streamingo.1.log.
        if std::fs::metadata(&path).is_ok_and(|m| m.len() > 5 * 1024 * 1024) {
            let _ = std::fs::rename(&path, dir.join("streamingo.1.log"));
        }
        std::fs::OpenOptions::new().create(true).append(true).open(path).ok()
    });
    let logger = Box::leak(Box::new(Logger { file: file.map(Mutex::new) }));
    let _ = log::set_logger(logger);
    log::set_max_level(log::LevelFilter::Debug);
    // Un fallo inesperado queda en el registro (con dónde pasó) antes de cerrar.
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let bt = std::backtrace::Backtrace::force_capture();
        log::error!("fallo inesperado: {info}\n{bt}");
        // Si cae el hilo principal, la ventana desaparece: al menos que se sepa por qué.
        if std::thread::current().name() == Some("main") && cfg!(not(test)) {
            let text = format!("Streamingo se ha cerrado por un fallo inesperado:\n\n{info}\n\nEl detalle está en %LOCALAPPDATA%\\Streamingo\\logs\\streamingo.log");
            unsafe {
                windows::Win32::UI::WindowsAndMessaging::MessageBoxW(
                    None,
                    &windows::core::HSTRING::from(text),
                    windows::core::w!("Streamingo"),
                    windows::Win32::UI::WindowsAndMessaging::MB_OK | windows::Win32::UI::WindowsAndMessaging::MB_ICONERROR,
                );
            }
        }
        default(info);
    }));
}
