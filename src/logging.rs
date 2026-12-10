//! Registro mínimo: a stderr y a %LOCALAPPDATA%\NoOBS\logs\noobs.log.

use parking_lot::Mutex;
use std::io::Write;

struct Logger {
    file: Option<Mutex<std::fs::File>>,
}

impl log::Log for Logger {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= log::Level::Info || m.target().starts_with("noobs")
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
        let dir = std::path::Path::new(&base).join("NoOBS").join("logs");
        std::fs::create_dir_all(&dir).ok()?;
        std::fs::OpenOptions::new().create(true).append(true).open(dir.join("noobs.log")).ok()
    });
    let logger = Box::leak(Box::new(Logger { file: file.map(Mutex::new) }));
    let _ = log::set_logger(logger);
    log::set_max_level(log::LevelFilter::Debug);
}
