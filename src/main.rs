//! NoOBS: app de directo nativa para Windows. Ver docs/ARQUITECTURA.md.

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
mod obsws;
mod output;
mod recorder;
mod rtmp;
mod secrets;
mod selftest;
mod sink;
mod sources;
mod web;
mod ws;

fn main() {
    logging::init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("selftest") => selftest::Options::parse(&args[1..]).and_then(selftest::run),
        Some("sink") => sink::run(&args[1..]),
        Some("run") => headless::run(&args[1..]),
        Some("devices") => {
            println!("Cámaras: {:?}", sources::list_cameras());
            println!("Monitores: {}", capture::monitors().len());
            Ok(())
        }
        _ => {
            println!("NoOBS {}\n\nUso:\n  noobs selftest --secs 10 --flv prueba.flv\n  noobs selftest --secs 30 --rtmp rtmp://live.twitch.tv/app   (clave en NOOBS_STREAM_KEY)", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
    };
    if let Err(e) = result {
        eprintln!("Error: {e:#}");
        std::process::exit(1);
    }
}
