//! Streamingo: app de directo nativa para Windows. Ver docs/ARQUITECTURA.md.

// En release es una app de ventana (sin consola); los subcomandos se enganchan a la
// consola desde la que se lanzan.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod aac;
mod abr;
mod alerts;
mod amf;
mod audio;
mod audio_fx;
mod autoscene;
mod capture;
mod chat;
mod chat_send;
mod codec;
mod collections;
mod compositor;
mod config;
mod conntest;
mod convert;
mod editor;
mod emotes;
mod encoder;
mod engine;
mod fault;
mod firma;
mod flv;
mod gpu;
mod headless;
mod hotkeys;
mod i18n;
mod legal;
mod logging;
mod lut;
mod migrar;
mod obs_import;
mod obsws;
mod output;
mod overlay;
mod panels;
mod probe;
mod profiles;
mod recorder;
mod report;
mod resample;
mod rtmp;
mod secrets;
mod selftest;
mod settings;
mod sink;
mod slides;
mod sources;
mod text;
mod theme;
mod threads;
mod transition;
mod ui;
mod update;
mod web;
mod wizard;
mod ws;

const HELP: &str = "Uso:
  streamingo                         abre la aplicación
  streamingo run [--config archivo] [--secs N] [--snapshot lienzo.png] [--record] [--rtmp url] [--ws] [--switch escena]
  streamingo selftest --secs 10 --flv prueba.flv [--mic] [--desktop] [--app programa.exe] [--rtmp url]
  streamingo sink --port 1935 --dir carpeta        receptor RTMP local para pruebas
  streamingo devices                               cámaras y monitores
  streamingo import-obs [--coleccion X] [--perfil Y] [--salida archivo] [--claves] [--carpetas-de-red]
  streamingo update [--check]                      trae la última versión publicada y recompila";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !args.is_empty() {
        unsafe {
            let _ = windows::Win32::System::Console::AttachConsole(windows::Win32::System::Console::ATTACH_PARENT_PROCESS);
        }
    }
    // Herramienta para publicar: no toca la configuración ni el registro.
    if args.first().is_some_and(|a| a == "firma") {
        if let Err(e) = firma::cli(&args[1..]) {
            eprintln!("Error: {e:#}");
            std::process::exit(1);
        }
        return;
    }
    let migrado = migrar::desde_noobs();
    logging::init();
    for m in migrado {
        log::info!("de NoOBS a Streamingo: {m}");
    }
    update::wait_for_previous();
    update::cleanup_old();
    let result = match args.first().map(String::as_str) {
        None => ui::run(),
        Some("selftest") => selftest::Options::parse(&args[1..]).and_then(selftest::run),
        Some("sink") => sink::run(&args[1..]),
        Some("probe") => probe::run(&args[1..]),
        Some("run") => headless::run(&args[1..]),
        Some("update") => update::cli(&args[1..]),
        Some("import-obs") => obs_import::run(&args[1..]),
        // streamingo chat twitch:canal kick:canal — muestra el chat en la consola (pruebas)
        Some("chat") => {
            let mut cfg = config::ChatSettings::default();
            for a in &args[1..] {
                if let Some(c) = a.strip_prefix("twitch:") {
                    cfg.twitch = Some(c.into())
                }
                if let Some(c) = a.strip_prefix("kick:") {
                    cfg.kick = Some(c.into())
                }
                if let Some(c) = a.strip_prefix("kickid:") {
                    cfg.kick_chatroom_id = c.parse().ok()
                }
            }
            let secs: u64 = std::env::var("STREAMINGO_CHAT_SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(30);
            match chat::start(&cfg) {
                Some(c) => {
                    let end = std::time::Instant::now() + std::time::Duration::from_secs(secs);
                    while let Some(left) = end.checked_duration_since(std::time::Instant::now()) {
                        if let Ok(ev) = c.rx.recv_timeout(left) {
                            println!("{ev:?}")
                        }
                    }
                    Ok(())
                }
                None => Err(anyhow::anyhow!("indica twitch:canal y/o kick:canal")),
            }
        }
        Some("devices") => {
            println!("Cámaras: {:?}", sources::list_cameras());
            println!("Monitores: {}", capture::monitors().len());
            println!("Micros:");
            for (id, name) in audio::capture_devices() {
                println!("  {name}    ({id})");
            }
            println!("Salidas (* = predeterminada):");
            let default = audio::default_render_id();
            for (id, name) in audio::render_devices() {
                println!("  {}{name}    ({id})", if default.as_deref() == Some(id.as_str()) { "* " } else { "  " });
            }
            match encoder::startup().and_then(|_| gpu::Gpu::new()) {
                Ok(g) => println!("Códecs por hardware en la gráfica del lienzo: {}", encoder::available(&g).iter().map(|c| c.label()).collect::<Vec<_>>().join(", ")),
                Err(e) => println!("Códecs: no se pudo abrir la gráfica ({e:#})"),
            }
            Ok(())
        }
        _ => {
            println!("Streamingo {}\n\n{HELP}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
    };
    if let Err(e) = result {
        log::error!("{e:#}");
        if args.is_empty() {
            unsafe {
                windows::Win32::UI::WindowsAndMessaging::MessageBoxW(
                    None,
                    &windows::core::HSTRING::from(format!("{e:#}")),
                    windows::core::w!("Streamingo"),
                    windows::Win32::UI::WindowsAndMessaging::MB_OK | windows::Win32::UI::WindowsAndMessaging::MB_ICONERROR,
                );
            }
        } else {
            eprintln!("Error: {e:#}");
        }
        std::process::exit(1);
    }
}
