//! `streamingo run`: el motor sin interfaz, para pruebas y para automatizar.
//!
//!   streamingo run --config escena.json --secs 10 --snapshot lienzo.png --record
//!   streamingo run --secs 30 --rtmp rtmp://127.0.0.1:1935/app        (clave en STREAMINGO_STREAM_KEY)
//!   streamingo run --chat-demo           (chat en pantalla con mensajes de ejemplo, para ver el estilo)
//!   streamingo run --alertas-demo --secs 40 --captura "5:a.png"   (una alerta de prueba de cada tipo, en cola)
//!   streamingo run --record-cycles 5 --record-dir carpeta   (graba, pausa, reanuda y para N veces, midiendo)
//!   streamingo run --config prueba.json --secs 600 --destino Twitch --bandwidthtest
//!       (emite a un destino guardado con su clave cifrada; en Twitch, sin salir en directo)

use crate::config::Config;
use crate::engine::Engine;
use crate::output::Destination;
use anyhow::{Context, Result};
use std::time::{Duration, Instant};

pub fn run(args: &[String]) -> Result<()> {
    let mut config = None;
    let mut secs = 5u64;
    let mut snapshot = None;
    let mut snapshot_vertical: Option<String> = None;
    let mut record = false;
    let mut rtmp = Vec::new();
    let mut rtmp_vertical: Vec<String> = Vec::new();
    let mut scene_after = None;
    // Pruebas: ocultar una fuente de la escena actual a los N s, y capturas del lienzo a los N s.
    let mut hide: Vec<(String, f64)> = Vec::new();
    let mut shots: Vec<(f64, String)> = Vec::new();
    let mut multiview_dir: Option<String> = None;
    let mut ws = false;
    let mut chat_demo = false;
    let mut alerts_demo = false;
    let mut replay = false;
    let mut cycles = 0u32;
    let mut cycle_video = Vec::new();
    let mut record_dir = None;
    let mut saved_dests: Vec<String> = Vec::new();
    let mut bandwidthtest = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = || it.next().cloned().with_context(|| format!("falta el valor de {a}"));
        match a.as_str() {
            "--config" => config = Some(val()?),
            "--secs" => secs = val()?.parse()?,
            "--snapshot" => snapshot = Some(val()?),
            "--snapshot-vertical" => snapshot_vertical = Some(val()?),
            "--record" => record = true,
            "--rtmp" => rtmp.push(val()?),
            // Emisión vertical (necesita una escena vertical en la configuración).
            "--rtmp-vertical" => rtmp_vertical.push(val()?),
            // Cambia de escena a mitad de la prueba: --switch "Nombre"
            "--switch" => scene_after = Some(val()?),
            // --multiview carpeta: dibuja las miniaturas y las guarda al acabar.
            "--multiview" => multiview_dir = Some(val()?),
            // --ocultar "Fuente@3.5": oculta esa fuente de la escena actual a los 3,5 s.
            "--ocultar" => {
                let v = val()?;
                let (name, at) = v.rsplit_once('@').context("--ocultar Fuente@segundos")?;
                hide.push((name.to_owned(), at.parse()?));
            }
            // --captura "4.2:lienzo.png": guarda el lienzo a los 4,2 s.
            "--captura" => {
                let v = val()?;
                let (at, path) = v.split_once(':').context("--captura segundos:archivo.png")?;
                shots.push((at.parse()?, path.to_owned()));
            }
            "--ws" => ws = true,
            "--chat-demo" => chat_demo = true,
            // Una alerta de prueba de cada tipo, seguidas (a los 3 s, cuando la página ya ha cargado).
            "--alertas-demo" => alerts_demo = true,
            // Activa la repetición instantánea y la guarda al final.
            "--replay" => replay = true,
            // Mide cuánto tardan Grabar/Pausa/Reanudar/Parar (los tiempos van al registro).
            "--record-cycles" => cycles = val()?.parse()?,
            // Ajustes de la grabación de cada ciclo: --record-video "h264:20000,hevc:3000,hevc:"
            // (códec:kbps; vacío = como la emisión). Prueba a cambiarlos sin parar el directo.
            "--record-video" => cycle_video = val()?.split(',').map(cycle_video_of).collect::<Result<_>>()?,
            "--record-dir" => record_dir = Some(val()?),
            // Un destino de «Claves y destinos» (su URL y su clave guardada; la clave no se muestra).
            "--destino" => saved_dests.push(val()?),
            // Twitch recibe la emisión pero no la publica (se ve en inspector.twitch.tv).
            "--bandwidthtest" => bandwidthtest = true,
            other => anyhow::bail!("opción desconocida: {other}"),
        }
    }
    let mut cfg = match &config {
        Some(p) => Config::load_from(std::path::Path::new(p))?,
        None => Config::load()?,
    };
    let saved = saved_destinations(&saved_dests, bandwidthtest)?;
    if let Some(d) = record_dir {
        cfg.recording.folder = d;
    }
    // En pruebas no se toca la configuración guardada del usuario.
    unsafe { std::env::set_var("STREAMINGO_NO_SAVE", "1") };
    // El chat en pantalla tiene que estar escuchando antes de que las fuentes web lo abran.
    let demo = if chat_demo || alerts_demo { Some(crate::overlay::Overlay::start(cfg.chat.overlay_port)?) } else { None };
    if let (Some(o), true) = (&demo, alerts_demo) {
        o.set_alerts(&cfg.alerts);
        println!("Alertas de ejemplo en {}", o.alerts_url());
        let o = o.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(3));
            for k in crate::alerts::AlertKind::ALL {
                o.test_alert(k);
            }
        });
    }
    if let (Some(o), true) = (&demo, chat_demo) {
        use crate::chat::{ChatEvent, Platform};
        let msgs = [
            (Platform::Twitch, "Pixelina__", Some("#1E90FF"), "buenas sbitas!! hoy toca subir a diamante"),
            (Platform::Kick, "lucas_kick", None, "vamos esa jungla 🔥"),
            (Platform::Twitch, "pepito99", None, "qué tal el nuevo programa de stream?"),
            (Platform::Kick, "ana.lol", Some("#FF69B4"), "gg wp"),
        ];
        for (platform, user, color, text) in msgs {
            o.publish(&ChatEvent::Message { platform, user: user.into(), color: color.map(str::to_owned), text: text.into(), emotes: vec![] });
        }
        // Con emotes de verdad (los sirven Twitch y Kick).
        if let Some(ev) = crate::chat::parse_twitch("@color=#9ACD32;display-name=Rata;emotes=25:3-7 :rata!rata@rata.tmi.twitch.tv PRIVMSG #sbitas :gg Kappa wp") {
            o.publish(&ev);
        }
        let kick =
            r##"{"event":"App\\Events\\ChatMessageEvent","data":{"content":"[emote:37226:KEKW] qué jugada","sender":{"username":"kicker","identity":{"color":"#00FFAA"}}}}"##;
        if let Some(ev) = crate::chat::parse_kick(kick) {
            o.publish(&ev);
        }
        println!("Chat en pantalla de ejemplo en {}", o.url());
    }
    let engine = Engine::start(cfg)?;
    let remote = crate::obsws::Remote::new(engine.clone());
    if ws {
        remote.start(&crate::obsws::access(false)?)?;
    }
    if !rtmp.is_empty() || !rtmp_vertical.is_empty() {
        let key = std::env::var("STREAMINGO_STREAM_KEY").unwrap_or_else(|_| "prueba".into());
        let mk = |v: &Vec<String>| v.iter().map(|u| Destination { name: u.clone(), url: u.clone(), key: key.clone(), video_fourcc: None }).collect::<Vec<_>>();
        engine.start_with_destinations(mk(&rtmp))?;
        if !rtmp_vertical.is_empty() {
            engine.start_vertical_with(mk(&rtmp_vertical))?;
        }
    }
    if !saved.is_empty() {
        engine.start_with_destinations(saved)?;
    }
    if record {
        println!("Grabando en {}", engine.start_recording()?);
    }
    if replay {
        engine.start_replay()?;
    }
    for i in 0..cycles {
        // Un poco de margen para que el motor (y el directo, si lo hay) esté en marcha.
        std::thread::sleep(Duration::from_secs(1));
        if let Some((codec, kbps)) = cycle_video.get(i as usize).copied() {
            engine.update_config(|c| (c.recording.codec, c.recording.kbps) = (codec, kbps))?;
        }
        let t = Instant::now();
        engine.start_recording()?;
        let start_ms = t.elapsed().as_millis();
        std::thread::sleep(Duration::from_millis(2500));
        engine.set_recording_paused(true)?;
        std::thread::sleep(Duration::from_millis(1000));
        let t = Instant::now();
        engine.set_recording_paused(false)?;
        let resume_ms = t.elapsed().as_millis();
        std::thread::sleep(Duration::from_millis(2500));
        let t = Instant::now();
        let p = engine.stop_recording();
        println!("Ciclo {}: grabar {start_ms} ms, reanudar {resume_ms} ms, parar {} ms → {}", i + 1, t.elapsed().as_millis(), p.unwrap_or_default());
    }
    if multiview_dir.is_some() {
        engine.set_multiview(true);
    }
    let start = Instant::now();
    let mut switched = false;
    let mut peaks: Vec<(String, f32)> = Vec::new();
    let mut last_report = 0;
    while start.elapsed() < Duration::from_secs(secs) {
        // Cada 10 ms: el nivel es el del último paquete, y con menos un pitido corto pasa sin verse.
        std::thread::sleep(Duration::from_millis(10));
        for (name, level) in engine.audio_levels() {
            match peaks.iter_mut().find(|(n, _)| *n == name) {
                Some(p) => p.1 = p.1.max(level),
                None => peaks.push((name, level)),
            }
        }
        let el = start.elapsed().as_secs();
        if el > 0 && el.is_multiple_of(30) && el != last_report {
            last_report = el;
            for s in engine.stream_statuses() {
                use std::sync::atomic::Ordering::Relaxed;
                // También al registro: lanzado desde PowerShell, la salida de una app de ventana se pierde.
                // (La memoria, para ver en una prueba larga si crece.)
                log::info!(
                    "[{el:>4} s] {}: {:?}, {} kbps de media, {} descartados, {} reconexiones; memoria {:.0} MB",
                    s.name,
                    s.state.lock(),
                    s.bytes_sent.load(Relaxed) * 8 / 1000 / el,
                    s.dropped_frames.load(Relaxed),
                    s.reconnects.load(Relaxed),
                    crate::report::private_mb().unwrap_or(0.0)
                );
                if let Some(f) = s.failure.lock().as_deref() {
                    log::error!("[{el:>4} s] {}: caído por un fallo inesperado ({f})", s.name);
                }
            }
            if let Some(f) = engine.recording_failure() {
                log::error!("[{el:>4} s] grabación parada: {f}");
            }
            if let Some(g) = engine.gpu_lost() {
                log::error!("[{el:>4} s] gráfica perdida: {g}");
            }
        }
        let now_s = start.elapsed().as_secs_f64();
        if let Some(i) = hide.iter().position(|(_, at)| now_s >= *at) {
            let (name, _) = hide.remove(i);
            let scene = engine.config().current_scene;
            engine.set_item_visible(&scene, &name, false)?;
            println!("[{now_s:.2} s] oculta «{name}»");
        }
        if let Some(i) = shots.iter().position(|(at, _)| now_s >= *at) {
            let (_, path) = shots.remove(i);
            engine.snapshot(&path)?;
            println!("[{now_s:.2} s] lienzo en {path}");
        }
        if !switched && start.elapsed() > Duration::from_secs(secs / 2) {
            switched = true;
            if let Some(s) = &scene_after {
                engine.set_scene(s)?;
                println!("Escena → {s}");
            }
        }
    }
    if let Some(d) = &multiview_dir {
        println!("Multiview: {} miniaturas en {d}", engine.save_multiview(d)?);
    }
    if replay {
        println!("Repetición: {}", engine.save_replay()?);
        engine.stop_replay();
    }
    if let Some(p) = &snapshot_vertical {
        engine.snapshot_vertical(p)?;
        println!("Lienzo vertical guardado en {p}");
    }
    if let Some(p) = &snapshot {
        engine.snapshot(p)?;
        println!("Lienzo guardado en {p}");
    }
    let stats = engine.stats();
    if let Some(p) = engine.stop_recording() {
        println!("Grabación: {p}");
    }
    for s in engine.stream_statuses() {
        use std::sync::atomic::Ordering::Relaxed;
        log::info!("final {}: {} kB, {} descartados, {} reconexiones", s.name, s.bytes_sent.load(Relaxed) / 1000, s.dropped_frames.load(Relaxed), s.reconnects.load(Relaxed));
    }
    for a in engine.audio_input_status() {
        log::info!("final audio «{}»: {} reaperturas, {}", a.name, a.reopens, a.failure.as_deref().unwrap_or("capturando"));
    }
    remote.stop();
    engine.shutdown();
    for (name, p) in &peaks {
        let db = if *p > 0.0 { 20.0 * p.log10() } else { f32::NEG_INFINITY };
        println!("Audio «{name}»: pico {db:.1} dBFS");
    }
    log::info!(
        "Motor: {:.1} fps, {} frames dibujados, {} sin cambios (no redibujados), último dibujo {:.2} ms, {} descartados por el codificador",
        stats.fps,
        stats.frames_rendered,
        stats.frames_skipped_unchanged,
        stats.render_ms,
        stats.encoder_dropped
    );
    Ok(())
}

/// «hevc:3000», «h264:», «:20000»…
fn cycle_video_of(s: &str) -> Result<(Option<crate::config::VideoCodec>, Option<u32>)> {
    use crate::config::VideoCodec;
    let (codec, kbps) = s.split_once(':').context("--record-video códec:kbps")?;
    let codec = match codec {
        "" => None,
        "h264" => Some(VideoCodec::H264),
        "hevc" => Some(VideoCodec::Hevc),
        "av1" => Some(VideoCodec::Av1),
        _ => anyhow::bail!("códec desconocido: {codec}"),
    };
    Ok((codec, if kbps.is_empty() { None } else { Some(kbps.parse()?) }))
}

/// Destinos guardados del usuario (URL de su configuración y clave cifrada), por nombre.
/// Con `bandwidthtest`, los de Twitch emiten en modo prueba: no salen en directo.
fn saved_destinations(names: &[String], bandwidthtest: bool) -> Result<Vec<Destination>> {
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let user = Config::load()?;
    crate::secrets::Secrets::migrate(&user)?;
    let secrets = crate::secrets::Secrets::load()?;
    names
        .iter()
        .map(|n| {
            let d = user.destinations.iter().find(|d| d.name.eq_ignore_ascii_case(n)).with_context(|| format!("no hay ningún destino «{n}» en Claves y destinos"))?;
            let mut key = secrets.stream_key(&d.name, &d.url)?.to_owned();
            let twitch = crate::rtmp::is_twitch(&d.url);
            if let Some(w) = crate::rtmp::twitch_key_warning(&d.name, &d.url, &key) {
                println!("Aviso: {w}");
            }
            if bandwidthtest {
                anyhow::ensure!(twitch, "«{}» no es Twitch: solo Twitch tiene modo prueba (bandwidthtest)", d.name);
                if !key.contains("bandwidthtest") {
                    key.push_str(if key.contains('?') { "&bandwidthtest=true" } else { "?bandwidthtest=true" });
                }
            }
            println!("Destino «{}» → {}{}", d.name, d.url, if bandwidthtest { " (modo prueba, no sale en directo)" } else { "" });
            Ok(Destination { name: d.name.clone(), url: d.url.clone(), key, video_fourcc: None })
        })
        .collect()
}
