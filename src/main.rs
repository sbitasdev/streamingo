//! NoOBS: app de directo nativa para Windows. Ver docs/ARQUITECTURA.md.

// En release es una app de ventana (sin consola); los subcomandos se enganchan a la
// consola desde la que se lanzan.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod aac;
mod amf;
mod audio;
mod capture;
mod compositor;
mod config;
mod convert;
mod encoder;
mod engine;
mod flv;
mod gpu;
mod headless;
mod logging;
mod obs_import;
mod obsws;
mod output;
mod recorder;
mod rtmp;
mod secrets;
mod selftest;
mod sink;
mod sources;
mod ui;
mod web;
mod ws;

const HELP: &str = "Uso:
  noobs                         abre la aplicación
  noobs run [--config archivo] [--secs N] [--snapshot lienzo.png] [--record] [--rtmp url] [--ws] [--switch escena]
  noobs selftest --secs 10 --flv prueba.flv [--mic] [--desktop] [--app programa.exe] [--rtmp url]
  noobs sink --port 1935 --dir carpeta        receptor RTMP local para pruebas
  noobs devices                               cámaras y monitores
  noobs import-obs [--coleccion X] [--perfil Y] [--salida archivo] [--claves]";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !args.is_empty() {
        unsafe {
            let _ = windows::Win32::System::Console::AttachConsole(windows::Win32::System::Console::ATTACH_PARENT_PROCESS);
        }
    }
    logging::init();
    let result = match args.first().map(String::as_str) {
        None => ui::run(),
        Some("selftest") => selftest::Options::parse(&args[1..]).and_then(selftest::run),
        Some("sink") => sink::run(&args[1..]),
        Some("run") => headless::run(&args[1..]),
        Some("import-obs") => obs_import::run(&args[1..]),
        Some("devices") => {
            println!("Cámaras: {:?}", sources::list_cameras());
            println!("Monitores: {}", capture::monitors().len());
            Ok(())
        }
        _ => {
            println!("NoOBS {}\n\n{HELP}", env!("CARGO_PKG_VERSION"));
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
                    windows::core::w!("NoOBS"),
                    windows::Win32::UI::WindowsAndMessaging::MB_OK | windows::Win32::UI::WindowsAndMessaging::MB_ICONERROR,
                );
            }
        } else {
            eprintln!("Error: {e:#}");
        }
        std::process::exit(1);
    }
}
