//! Servidor compatible con obs-websocket v5: así el deck del móvil, `server.js` y
//! `herramientas/obs.js` del kit controlan Streamingo sin cambiar una línea.
//!
//! Puerto y contraseña salen del mismo archivo que usa OBS
//! (`%APPDATA%\obs-studio\plugin_config\obs-websocket\config.json`), que es de donde
//! los leen esas herramientas. Si no existe, puerto 4455 sin contraseña.

use crate::config::{AudioKind, SourceKind};
use crate::engine::{Engine, Event};
use crate::ws;
use anyhow::{Context, Result};
use base64::Engine as _;
use parking_lot::Mutex;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

// Intents de eventos (EventSubscription).
const SUB_SCENES: u32 = 1 << 2;
const SUB_INPUTS: u32 = 1 << 3;
const SUB_OUTPUTS: u32 = 1 << 6;
const SUB_SCENE_ITEMS: u32 = 1 << 7;
const SUB_UI: u32 = 1 << 10;
const SUB_ALL: u32 = 0x7FF;

// Códigos de RequestStatus.
const OK: u32 = 100;
const MISSING_FIELD: u32 = 300;
const STUDIO_MODE_NOT_ACTIVE: u32 = 506;
const OUT_OF_RANGE: u32 = 402;
const INVALID_FIELD: u32 = 400;
const UNKNOWN_REQUEST: u32 = 204;
const NOT_FOUND: u32 = 600;
const INVALID_STATE: u32 = 501;
const FAILED: u32 = 702;

#[derive(Clone)]
pub struct WsConfig {
    pub port: u16,
    pub password: Option<String>,
}

pub fn obs_config() -> WsConfig {
    let path = std::env::var_os("APPDATA").map(|a| std::path::Path::new(&a).join("obs-studio/plugin_config/obs-websocket/config.json"));
    let parsed: Option<Value> = path.and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok());
    let port = parsed.as_ref().and_then(|v| v["server_port"].as_u64()).unwrap_or(4455) as u16;
    let auth = parsed.as_ref().and_then(|v| v["auth_required"].as_bool()).unwrap_or(false);
    let password = parsed.as_ref().and_then(|v| v["server_password"].as_str()).filter(|p| auth && !p.is_empty()).map(str::to_owned);
    WsConfig { port, password }
}

fn b64(data: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(data)
}

fn sha256_b64(a: &str, b: &str) -> String {
    let mut h = Sha256::new();
    h.update(a.as_bytes());
    h.update(b.as_bytes());
    b64(&h.finalize())
}

/// Lo que el cliente debe mandar en Identify para esta sal y este reto.
pub fn expected_auth(password: &str, salt: &str, challenge: &str) -> String {
    sha256_b64(&sha256_b64(password, salt), challenge)
}

fn random_b64() -> String {
    let mut b = [0u8; 32];
    let _ = getrandom::fill(&mut b);
    b64(&b)
}

pub fn start(engine: Engine, cfg: WsConfig) -> Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", cfg.port)).with_context(|| format!("el puerto {} está ocupado (¿OBS abierto?)", cfg.port))?;
    log::info!("obs-websocket en ws://127.0.0.1:{}{}", cfg.port, if cfg.password.is_some() { " (con contraseña)" } else { "" });
    std::thread::Builder::new().name("obs-websocket".into()).spawn(move || {
        for conn in listener.incoming().flatten() {
            let (e, c) = (engine.clone(), cfg.clone());
            let _ = std::thread::Builder::new().name("obs-websocket cliente".into()).spawn(move || {
                if let Err(err) = serve(conn, e, c) {
                    log::debug!("obs-websocket: {err:#}");
                }
            });
        }
    })?;
    Ok(())
}

struct Client {
    out: Mutex<TcpStream>,
    identified: AtomicBool,
    subs: AtomicU32,
}

impl Client {
    fn send(&self, op: u8, d: Value) {
        let text = json!({ "op": op, "d": d }).to_string();
        let _ = ws::write_text(&mut *self.out.lock(), &text);
    }
}

fn serve(mut stream: TcpStream, engine: Engine, cfg: WsConfig) -> Result<()> {
    stream.set_nodelay(true)?;
    // Con contraseña manda la contraseña (hay mandos web legítimos); sin ella, nada de fuera.
    ws::handshake(&mut stream, cfg.password.is_none())?;
    let client = Arc::new(Client { out: Mutex::new(stream.try_clone()?), identified: AtomicBool::new(false), subs: AtomicU32::new(SUB_ALL) });
    let (salt, challenge) = (random_b64(), random_b64());
    let mut hello = json!({ "obsWebSocketVersion": "5.5.0", "rpcVersion": 1, "obsStudioVersion": concat!("Streamingo ", env!("CARGO_PKG_VERSION")) });
    if cfg.password.is_some() {
        hello["authentication"] = json!({ "challenge": challenge, "salt": salt });
    }
    client.send(0, hello);

    // Eventos del motor → este cliente (si se identificó y está suscrito).
    let events = engine.subscribe();
    let (c2, e2) = (client.clone(), engine.clone());
    let alive = Arc::new(AtomicBool::new(true));
    let alive2 = alive.clone();
    std::thread::spawn(move || {
        while alive2.load(Ordering::Relaxed) {
            let Ok(ev) = events.recv_timeout(std::time::Duration::from_millis(500)) else { continue };
            if !c2.identified.load(Ordering::Relaxed) {
                continue;
            }
            if let Some((intent, kind, data)) = event_json(&e2, &ev)
                && c2.subs.load(Ordering::Relaxed) & intent != 0
            {
                c2.send(5, json!({ "eventType": kind, "eventIntent": intent, "eventData": data }));
            }
        }
    });

    let result = (|| -> Result<()> {
        loop {
            let text = match ws::read_message(&mut stream)? {
                ws::Frame::Text(t) => t,
                ws::Frame::Binary(_) => continue,
                ws::Frame::Close => return Ok(()),
            };
            let msg: Value = serde_json::from_str(&text).context("JSON no válido")?;
            let d = &msg["d"];
            match msg["op"].as_u64() {
                Some(1) => {
                    if let Some(pw) = &cfg.password {
                        let got = d["authentication"].as_str().unwrap_or("");
                        if got != expected_auth(pw, &salt, &challenge) {
                            let _ = ws::write_frame(&mut *client.out.lock(), 0x8, &[0x0F, 0xAA]); // 4010: autenticación fallida
                            anyhow::bail!("contraseña incorrecta");
                        }
                    }
                    if let Some(s) = d["eventSubscriptions"].as_u64() {
                        client.subs.store(s as u32, Ordering::Relaxed);
                    }
                    client.identified.store(true, Ordering::Relaxed);
                    client.send(2, json!({ "negotiatedRpcVersion": 1 }));
                }
                Some(3) if client.identified.load(Ordering::Relaxed) => {
                    if let Some(s) = d["eventSubscriptions"].as_u64() {
                        client.subs.store(s as u32, Ordering::Relaxed);
                    }
                    client.send(2, json!({ "negotiatedRpcVersion": 1 }));
                }
                Some(6) if client.identified.load(Ordering::Relaxed) => {
                    let kind = d["requestType"].as_str().unwrap_or("");
                    let (code, comment, data) = match request(&engine, kind, &d["requestData"]) {
                        Ok(data) => (OK, None, data),
                        Err((code, c)) => (code, Some(c), Value::Null),
                    };
                    let mut status = json!({ "result": code == OK, "code": code });
                    if let Some(c) = comment {
                        status["comment"] = json!(c);
                    }
                    let mut resp = json!({ "requestType": kind, "requestId": d["requestId"], "requestStatus": status });
                    if !data.is_null() {
                        resp["responseData"] = data;
                    }
                    client.send(7, resp);
                }
                Some(8) if client.identified.load(Ordering::Relaxed) => {
                    let results: Vec<Value> = d["requests"]
                        .as_array()
                        .map(|reqs| {
                            reqs.iter()
                                .map(|r| {
                                    let kind = r["requestType"].as_str().unwrap_or("");
                                    let (code, data) = match request(&engine, kind, &r["requestData"]) {
                                        Ok(v) => (OK, v),
                                        Err((c, _)) => (c, Value::Null),
                                    };
                                    json!({ "requestType": kind, "requestId": r["requestId"], "requestStatus": { "result": code == OK, "code": code }, "responseData": data })
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    client.send(9, json!({ "requestId": d["requestId"], "results": results }));
                }
                _ => {}
            }
        }
    })();
    alive.store(false, Ordering::Relaxed);
    result
}

type ReqResult = std::result::Result<Value, (u32, String)>;

fn field<'a>(data: &'a Value, name: &str) -> std::result::Result<&'a Value, (u32, String)> {
    let v = &data[name];
    if v.is_null() { Err((MISSING_FIELD, format!("falta {name}"))) } else { Ok(v) }
}

fn str_field<'a>(data: &'a Value, name: &str) -> std::result::Result<&'a str, (u32, String)> {
    field(data, name)?.as_str().ok_or((MISSING_FIELD, format!("{name} debe ser texto")))
}

/// Fuente cambiada y su tamaño antes y después (un texto más largo crece).
type Changed = (SourceKind, (u32, u32), (u32, u32));

/// SetInputSettings con los nombres de ajustes de OBS (texto, archivo, URL, color…).
fn apply_input_settings(kind: &SourceKind, st: &Value) -> anyhow::Result<Changed> {
    let s = |k: &str| st[k].as_str().map(str::to_owned);
    Ok(match kind.clone() {
        SourceKind::Text { mut text, mut file, style, width, height } => {
            if let Some(t) = s("text") {
                text = t;
            }
            match st["read_from_file"].as_bool().or(st["from_file"].as_bool()) {
                Some(true) => file = s("file").or_else(|| s("text_file")).or(file),
                Some(false) => file = None,
                None => {}
            }
            // Texto escrito: la caja se ajusta a él. Con archivo, la caja se queda.
            let new = if file.is_none() { crate::sources::measure_text(&text, &style)? } else { (width, height) };
            (SourceKind::Text { text, file, style, width: new.0, height: new.1 }, (width, height), new)
        }
        SourceKind::Web { url, width, height, css, shutdown } => {
            let w = st["width"].as_u64().map_or(width, |v| v as u32);
            let h = st["height"].as_u64().map_or(height, |v| v as u32);
            (SourceKind::Web { url: s("url").unwrap_or(url), width: w, height: h, css: s("css").map(Some).unwrap_or(css), shutdown }, (width, height), (w, h))
        }
        SourceKind::Image { path } => (SourceKind::Image { path: s("file").map(|f| f.replace('/', "\\")).unwrap_or(path) }, (1, 1), (1, 1)),
        SourceKind::Color { bgra } => {
            let c = st["color"].as_u64().map(|c| c as u32);
            (SourceKind::Color { bgra: c.map_or(bgra, |c| [(c >> 16) as u8, (c >> 8) as u8, c as u8, (c >> 24) as u8]) }, (1, 1), (1, 1))
        }
        SourceKind::Window { matches } => (SourceKind::Window { matches: s("window").unwrap_or(matches) }, (1, 1), (1, 1)),
        SourceKind::Media { path, looping } => {
            let path = s("local_file").or_else(|| s("input")).map(|f| f.replace('/', "\\")).unwrap_or(path);
            (SourceKind::Media { path, looping: st["looping"].as_bool().unwrap_or(looping) }, (1, 1), (1, 1))
        }
        other => anyhow::bail!("Streamingo no cambia ajustes de {} desde obs-websocket", input_kind(&other)),
    })
}

fn input_kind(kind: &SourceKind) -> &'static str {
    match kind {
        SourceKind::Monitor { .. } => "monitor_capture",
        SourceKind::Window { .. } => "window_capture",
        SourceKind::Camera { .. } => "dshow_input",
        SourceKind::Image { .. } => "image_source",
        SourceKind::Color { .. } => "color_source_v3",
        SourceKind::Web { .. } => "browser_source",
        SourceKind::Text { .. } => "text_gdiplus_v3",
        SourceKind::Media { .. } => "ffmpeg_source",
        SourceKind::Slideshow { .. } => "slideshow_v2",
        SourceKind::Scene { .. } => "scene",
    }
}

fn audio_kind(kind: &AudioKind) -> &'static str {
    match kind {
        AudioKind::Mic { .. } => "wasapi_input_capture",
        AudioKind::Desktop => "wasapi_output_capture",
        AudioKind::App { .. } => "wasapi_process_output_capture",
        AudioKind::Web => "browser_source_audio",
        AudioKind::Media { .. } => "ffmpeg_source",
    }
}

fn duration_ms(since: Option<std::time::Instant>) -> u64 {
    since.map(|s| s.elapsed().as_millis() as u64).unwrap_or(0)
}

fn timecode(ms: u64) -> String {
    format!("{:02}:{:02}:{:02}.{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
}

fn request(engine: &Engine, kind: &str, data: &Value) -> ReqResult {
    let cfg = engine.config();
    let fail = |e: anyhow::Error| (FAILED, format!("{e:#}"));
    match kind {
        "GetVersion" => Ok(json!({
            "obsVersion": "30.0.0", "obsWebSocketVersion": "5.5.0", "rpcVersion": 1,
            "platform": "windows", "platformDescription": concat!("Streamingo ", env!("CARGO_PKG_VERSION")),
            "availableRequests": [], "supportedImageFormats": ["png"]
        })),
        "GetStats" => {
            let s = engine.stats();
            Ok(json!({ "activeFps": s.fps, "averageFrameRenderTime": s.render_ms, "renderSkippedFrames": 0, "outputSkippedFrames": s.encoder_dropped }))
        }
        "GetSceneList" => {
            // OBS lista las escenas de abajo arriba: el índice 0 es la última.
            let n = cfg.scenes.len();
            let scenes: Vec<Value> = cfg.scenes.iter().enumerate().rev().map(|(i, s)| json!({ "sceneIndex": n - 1 - i, "sceneName": s.name, "sceneUuid": s.name })).collect();
            let program = engine.program_scene();
            let preview = engine.studio_mode().then(|| cfg.current_scene.clone());
            Ok(
                json!({ "currentProgramSceneName": program, "currentProgramSceneUuid": program, "currentPreviewSceneName": preview, "currentPreviewSceneUuid": preview, "scenes": scenes }),
            )
        }
        "GetCurrentProgramScene" => {
            let program = engine.program_scene();
            Ok(json!({ "currentProgramSceneName": program, "currentProgramSceneUuid": program, "sceneName": program, "sceneUuid": program }))
        }
        "SetCurrentProgramScene" => {
            let name = str_field(data, "sceneName").or_else(|_| str_field(data, "sceneUuid"))?;
            engine.set_program_scene(name).map_err(|e| (NOT_FOUND, format!("{e:#}")))?;
            Ok(Value::Null)
        }
        "GetStudioModeEnabled" => Ok(json!({ "studioModeEnabled": engine.studio_mode() })),
        "SetStudioModeEnabled" => {
            let on = field(data, "studioModeEnabled")?.as_bool().ok_or((MISSING_FIELD, "studioModeEnabled".into()))?;
            engine.set_studio_mode(on).map_err(fail)?;
            Ok(Value::Null)
        }
        "GetCurrentPreviewScene" | "SetCurrentPreviewScene" | "TriggerStudioModeTransition" => {
            if !engine.studio_mode() {
                return Err((STUDIO_MODE_NOT_ACTIVE, "el modo estudio no está activado".into()));
            }
            match kind {
                "GetCurrentPreviewScene" => {
                    let s = &cfg.current_scene;
                    Ok(json!({ "currentPreviewSceneName": s, "currentPreviewSceneUuid": s, "sceneName": s, "sceneUuid": s }))
                }
                "SetCurrentPreviewScene" => {
                    let name = str_field(data, "sceneName").or_else(|_| str_field(data, "sceneUuid"))?;
                    engine.set_scene(name).map_err(|e| (NOT_FOUND, format!("{e:#}")))?;
                    Ok(Value::Null)
                }
                _ => {
                    engine.studio_transition().map_err(fail)?;
                    Ok(Value::Null)
                }
            }
        }
        "GetSceneTransitionList" => {
            let list: Vec<Value> = crate::transition::TransitionKind::ALL
                .iter()
                .map(|k| json!({ "transitionName": k.label(), "transitionUuid": k.label(), "transitionKind": k.obs_kind(), "transitionFixed": !k.animated(), "transitionConfigurable": k.has_direction() }))
                .collect();
            let k = cfg.video.transition;
            Ok(json!({ "currentSceneTransitionName": k.label(), "currentSceneTransitionUuid": k.label(), "currentSceneTransitionKind": k.obs_kind(), "transitions": list }))
        }
        "GetCurrentSceneTransition" => {
            let k = cfg.video.transition;
            Ok(json!({
                "transitionName": k.label(), "transitionUuid": k.label(), "transitionKind": k.obs_kind(), "transitionFixed": !k.animated(),
                "transitionDuration": k.animated().then_some(cfg.video.transition_ms), "transitionConfigurable": k.has_direction(), "transitionSettings": {}
            }))
        }
        "SetCurrentSceneTransition" => {
            let name = str_field(data, "transitionName").or_else(|_| str_field(data, "transitionUuid"))?;
            let kind = crate::transition::TransitionKind::from_name(name).ok_or((NOT_FOUND, format!("no hay ninguna transición «{name}»")))?;
            engine.update_config(|c| c.video.transition = kind).map_err(fail)?;
            Ok(Value::Null)
        }
        "SetCurrentSceneTransitionDuration" => {
            let ms = data["transitionDuration"].as_u64().ok_or((MISSING_FIELD, "falta transitionDuration".into()))?;
            if !(50..=20_000).contains(&ms) {
                return Err((OUT_OF_RANGE, "transitionDuration va de 50 a 20000".into()));
            }
            engine.update_config(|c| c.video.transition_ms = (ms as u32).min(5000)).map_err(fail)?;
            Ok(Value::Null)
        }
        "GetGroupList" => Ok(json!({ "groups": [] })),
        "GetGroupSceneItemList" => Err((NOT_FOUND, "Streamingo no usa grupos".into())),
        "GetSceneItemList" => {
            let name = str_field(data, "sceneName").or_else(|_| str_field(data, "sceneUuid"))?;
            let scene = cfg.scene(name).ok_or((NOT_FOUND, format!("no existe la escena «{name}»")))?;
            let items: Vec<Value> = scene
                .items
                .iter()
                .enumerate()
                .map(|(i, it)| {
                    let kind = cfg.sources.iter().find(|s| s.name == it.source).map(|s| input_kind(&s.kind)).unwrap_or("");
                    json!({
                        "sceneItemId": i + 1, "sceneItemIndex": i, "sourceName": it.source, "sourceUuid": it.source,
                        "sceneItemEnabled": it.visible, "sceneItemLocked": false, "isGroup": false,
                        "sourceType": "OBS_SOURCE_TYPE_INPUT", "inputKind": kind,
                        "sceneItemTransform": { "positionX": it.x, "positionY": it.y, "width": it.w, "height": it.h,
                            "cropLeft": it.crop[0], "cropTop": it.crop[1], "cropRight": it.crop[2], "cropBottom": it.crop[3],
                            "rotation": it.rotation, "scaleX": if it.flip_h { -1.0 } else { 1.0 }, "scaleY": if it.flip_v { -1.0 } else { 1.0 } }
                    })
                })
                .collect();
            Ok(json!({ "sceneItems": items }))
        }
        "GetSceneItemId" => {
            let name = str_field(data, "sceneName")?;
            let source = str_field(data, "sourceName")?;
            let scene = cfg.scene(name).ok_or((NOT_FOUND, format!("no existe la escena «{name}»")))?;
            let i = scene.items.iter().position(|it| it.source == source).ok_or((NOT_FOUND, format!("«{source}» no está en «{name}»")))?;
            Ok(json!({ "sceneItemId": i + 1 }))
        }
        "GetSceneItemEnabled" | "SetSceneItemEnabled" => {
            let name = str_field(data, "sceneName").or_else(|_| str_field(data, "sceneUuid"))?;
            let id = field(data, "sceneItemId")?.as_u64().ok_or((MISSING_FIELD, "sceneItemId".into()))? as usize;
            let scene = cfg.scene(name).ok_or((NOT_FOUND, format!("no existe la escena «{name}»")))?;
            let item = id.checked_sub(1).and_then(|i| scene.items.get(i)).ok_or((NOT_FOUND, format!("no hay elemento {id}")))?;
            if kind == "GetSceneItemEnabled" {
                return Ok(json!({ "sceneItemEnabled": item.visible }));
            }
            let on = field(data, "sceneItemEnabled")?.as_bool().ok_or((MISSING_FIELD, "sceneItemEnabled".into()))?;
            engine.set_item_visible(name, &item.source.clone(), on).map_err(fail)?;
            Ok(Value::Null)
        }
        "GetInputList" => {
            let filter = data["inputKind"].as_str();
            let mut inputs: Vec<Value> = cfg
                .sources
                .iter()
                .map(|s| json!({ "inputName": s.name, "inputUuid": s.name, "inputKind": input_kind(&s.kind), "unversionedInputKind": input_kind(&s.kind) }))
                .collect();
            inputs.extend(
                cfg.audio.inputs.iter().map(|a| json!({ "inputName": a.name, "inputUuid": a.name, "inputKind": audio_kind(&a.kind), "unversionedInputKind": audio_kind(&a.kind) })),
            );
            if let Some(f) = filter {
                inputs.retain(|i| i["inputKind"] == f);
            }
            Ok(json!({ "inputs": inputs }))
        }
        "GetInputSettings" => {
            let name = str_field(data, "inputName").or_else(|_| str_field(data, "inputUuid"))?;
            if let Some(s) = cfg.sources.iter().find(|s| s.name == name) {
                let mut settings = serde_json::to_value(&s.kind).unwrap_or(Value::Null);
                if let Some(o) = settings.as_object_mut() {
                    o.remove("kind");
                }
                return Ok(json!({ "inputKind": input_kind(&s.kind), "inputSettings": settings }));
            }
            if let Some(a) = cfg.audio.inputs.iter().find(|a| a.name == name) {
                return Ok(json!({ "inputKind": audio_kind(&a.kind), "inputSettings": serde_json::to_value(&a.kind).unwrap_or(Value::Null) }));
            }
            Err((NOT_FOUND, format!("no existe «{name}»")))
        }
        "SetInputSettings" => {
            let name = str_field(data, "inputName").or_else(|_| str_field(data, "inputUuid"))?;
            let src = cfg.sources.iter().find(|s| s.name == name).ok_or((NOT_FOUND, format!("no existe «{name}»")))?;
            let st = field(data, "inputSettings")?;
            let (kind, old, new) = apply_input_settings(&src.kind, st).map_err(|e| (INVALID_FIELD, format!("{e:#}")))?;
            engine
                .update_config(|c| {
                    let _ = crate::editor::replace_source_kind(c, name, kind, old, new);
                })
                .map_err(fail)?;
            Ok(Value::Null)
        }
        "TriggerMediaInputAction" => {
            let name = str_field(data, "inputName").or_else(|_| str_field(data, "inputUuid"))?;
            if !cfg.sources.iter().any(|s| s.name == name && matches!(s.kind, SourceKind::Media { .. })) {
                return Err((NOT_FOUND, format!("«{name}» no es una fuente multimedia")));
            }
            match str_field(data, "mediaAction")? {
                "OBS_WEBSOCKET_MEDIA_INPUT_ACTION_RESTART" | "OBS_WEBSOCKET_MEDIA_INPUT_ACTION_PLAY" => engine.restart_source(name),
                other => return Err((INVALID_FIELD, format!("Streamingo solo sabe reiniciar las fuentes multimedia, no {other}"))),
            }
            Ok(Value::Null)
        }
        "GetInputMute" | "SetInputMute" | "ToggleInputMute" | "GetInputVolume" | "SetInputVolume" | "GetInputAudioSyncOffset" | "SetInputAudioSyncOffset" => {
            let name = str_field(data, "inputName").or_else(|_| str_field(data, "inputUuid"))?;
            let input = cfg.audio.inputs.iter().find(|a| a.name == name).ok_or((NOT_FOUND, format!("«{name}» no tiene audio")))?;
            match kind {
                "GetInputMute" => Ok(json!({ "inputMuted": input.muted })),
                "SetInputMute" => {
                    let m = field(data, "inputMuted")?.as_bool().ok_or((MISSING_FIELD, "inputMuted".into()))?;
                    engine.set_audio_muted(name, m).map_err(fail)?;
                    Ok(Value::Null)
                }
                "ToggleInputMute" => {
                    engine.set_audio_muted(name, !input.muted).map_err(fail)?;
                    Ok(json!({ "inputMuted": !input.muted }))
                }
                "GetInputVolume" => Ok(json!({ "inputVolumeDb": input.gain_db, "inputVolumeMul": 10f32.powf(input.gain_db / 20.0) })),
                "GetInputAudioSyncOffset" => Ok(json!({ "inputAudioSyncOffset": input.delay_ms })),
                "SetInputAudioSyncOffset" => {
                    let ms = field(data, "inputAudioSyncOffset")?.as_i64().ok_or((MISSING_FIELD, "inputAudioSyncOffset".into()))?;
                    engine.set_audio_delay_ms(name, ms.max(0) as u32).map_err(fail)?;
                    Ok(Value::Null)
                }
                _ => {
                    let db = data["inputVolumeDb"].as_f64().map(|d| d as f32).or_else(|| data["inputVolumeMul"].as_f64().map(|m| 20.0 * (m.max(1e-5) as f32).log10()));
                    let db = db.ok_or((MISSING_FIELD, "falta inputVolumeDb o inputVolumeMul".into()))?;
                    engine.set_audio_volume_db(name, db).map_err(fail)?;
                    Ok(Value::Null)
                }
            }
        }
        "GetStreamStatus" => {
            let ms = duration_ms(engine.stream_since());
            let st = engine.stream_statuses();
            let bytes: u64 = st.iter().map(|s| s.bytes_sent.load(Ordering::Relaxed)).sum();
            let skipped: u64 = st.iter().map(|s| s.dropped_frames.load(Ordering::Relaxed)).sum();
            let reconnecting = st.iter().any(|s| matches!(*s.state.lock(), crate::output::DestState::Reconnecting { .. }));
            Ok(json!({
                "outputActive": engine.is_streaming(), "outputReconnecting": reconnecting, "outputTimecode": timecode(ms),
                "outputDuration": ms, "outputCongestion": 0.0, "outputBytes": bytes, "outputSkippedFrames": skipped,
                "outputTotalFrames": ms * cfg.video.fps as u64 / 1000
            }))
        }
        "StartStream" => {
            if engine.is_streaming() {
                return Err((INVALID_STATE, "ya se está emitiendo".into()));
            }
            engine.start_stream().map_err(fail)?;
            Ok(Value::Null)
        }
        "StopStream" => {
            if !engine.is_streaming() {
                return Err((INVALID_STATE, "no se está emitiendo".into()));
            }
            engine.stop_stream();
            Ok(Value::Null)
        }
        "ToggleStream" => {
            let active = engine.is_streaming();
            if active {
                engine.stop_stream()
            } else {
                engine.start_stream().map_err(fail)?
            }
            Ok(json!({ "outputActive": !active }))
        }
        "GetReplayBufferStatus" => Ok(json!({ "outputActive": engine.is_replay_active() })),
        "StartReplayBuffer" => {
            engine.start_replay().map_err(fail)?;
            Ok(Value::Null)
        }
        "StopReplayBuffer" => {
            engine.stop_replay();
            Ok(Value::Null)
        }
        "ToggleReplayBuffer" => {
            let active = engine.is_replay_active();
            if active {
                engine.stop_replay()
            } else {
                engine.start_replay().map_err(fail)?
            }
            Ok(json!({ "outputActive": !active }))
        }
        "SaveReplayBuffer" => {
            engine.save_replay().map_err(|e| (INVALID_STATE, format!("{e:#}")))?;
            Ok(Value::Null)
        }
        "GetRecordStatus" => {
            let rec = engine.record_since();
            let ms = engine.record_duration().map_or(0, |d| d.as_millis() as u64);
            let bytes = rec.as_ref().and_then(|r| std::fs::metadata(&r.1).ok()).map(|m| m.len()).unwrap_or(0);
            Ok(json!({ "outputActive": rec.is_some(), "outputPaused": engine.is_recording_paused(), "outputTimecode": timecode(ms), "outputDuration": ms, "outputBytes": bytes }))
        }
        "PauseRecord" | "ResumeRecord" | "ToggleRecordPause" => {
            let paused = match kind {
                "PauseRecord" => true,
                "ResumeRecord" => false,
                _ => !engine.is_recording_paused(),
            };
            engine.set_recording_paused(paused).map_err(|e| (INVALID_STATE, format!("{e:#}")))?;
            Ok(Value::Null)
        }
        "StartRecord" => {
            engine.start_recording().map_err(|e| (INVALID_STATE, format!("{e:#}")))?;
            Ok(Value::Null)
        }
        "StopRecord" => {
            let p = engine.stop_recording().ok_or((INVALID_STATE, "no se está grabando".into()))?;
            Ok(json!({ "outputPath": p }))
        }
        "ToggleRecord" => {
            if engine.is_recording() {
                engine.stop_recording();
                Ok(json!({ "outputActive": false }))
            } else {
                engine.start_recording().map_err(fail)?;
                Ok(json!({ "outputActive": true }))
            }
        }
        "GetSourceScreenshot" | "SaveSourceScreenshot" => {
            let name = str_field(data, "sourceName").or_else(|_| str_field(data, "sourceUuid"))?;
            if name != engine.program_scene() {
                return Err((FAILED, "Streamingo solo captura la escena que está en programa".into()));
            }
            if kind == "SaveSourceScreenshot" {
                let path = str_field(data, "imageFilePath")?;
                engine.snapshot(path).map_err(fail)?;
                return Ok(Value::Null);
            }
            let tmp = std::env::temp_dir().join(format!("streamingo-captura-{}.png", std::process::id()));
            let tmp_s = tmp.display().to_string();
            engine.snapshot(&tmp_s).map_err(fail)?;
            let bytes = std::fs::read(&tmp).map_err(|e| (FAILED, e.to_string()))?;
            let _ = std::fs::remove_file(&tmp);
            Ok(json!({ "imageData": format!("data:image/png;base64,{}", b64(&bytes)) }))
        }
        "CallVendorRequest" => {
            // Aitum Multistream ya no hace falta: Streamingo emite a todos los destinos él mismo.
            if data["vendorName"] == "aitum-multistream" {
                return Ok(json!({ "vendorName": "aitum-multistream", "requestType": data["requestType"], "responseData": { "outputs": [], "success": true } }));
            }
            Err((NOT_FOUND, "no hay ese vendor".into()))
        }
        _ => Err((UNKNOWN_REQUEST, format!("Streamingo no implementa {kind}"))),
    }
}

fn event_json(engine: &Engine, ev: &Event) -> Option<(u32, &'static str, Value)> {
    Some(match ev {
        Event::SceneChanged(s) => (SUB_SCENES, "CurrentProgramSceneChanged", json!({ "sceneName": s, "sceneUuid": s })),
        Event::StreamStarted => (SUB_OUTPUTS, "StreamStateChanged", json!({ "outputActive": true, "outputState": "OBS_WEBSOCKET_OUTPUT_STARTED" })),
        Event::StreamStopped => (SUB_OUTPUTS, "StreamStateChanged", json!({ "outputActive": false, "outputState": "OBS_WEBSOCKET_OUTPUT_STOPPED" })),
        Event::RecordStarted(p) => (SUB_OUTPUTS, "RecordStateChanged", json!({ "outputActive": true, "outputState": "OBS_WEBSOCKET_OUTPUT_STARTED", "outputPath": p })),
        Event::RecordStopped(p) => (SUB_OUTPUTS, "RecordStateChanged", json!({ "outputActive": false, "outputState": "OBS_WEBSOCKET_OUTPUT_STOPPED", "outputPath": p })),
        Event::RecordPaused(paused) => {
            let state = if *paused { "OBS_WEBSOCKET_OUTPUT_PAUSED" } else { "OBS_WEBSOCKET_OUTPUT_RESUMED" };
            (SUB_OUTPUTS, "RecordStateChanged", json!({ "outputActive": true, "outputState": state }))
        }
        Event::PreviewSceneChanged(s) => (SUB_SCENES, "CurrentPreviewSceneChanged", json!({ "sceneName": s, "sceneUuid": s })),
        Event::StudioMode(on) => (SUB_UI, "StudioModeStateChanged", json!({ "studioModeEnabled": on })),
        Event::ReplayStarted => (SUB_OUTPUTS, "ReplayBufferStateChanged", json!({ "outputActive": true, "outputState": "OBS_WEBSOCKET_OUTPUT_STARTED" })),
        Event::ReplayStopped => (SUB_OUTPUTS, "ReplayBufferStateChanged", json!({ "outputActive": false, "outputState": "OBS_WEBSOCKET_OUTPUT_STOPPED" })),
        Event::ReplaySaved(p) => (SUB_OUTPUTS, "ReplayBufferSaved", json!({ "savedReplayPath": p })),
        Event::ReportSaved { .. } => return None, // OBS no tiene nada parecido
        Event::InputMute { input, muted } => (SUB_INPUTS, "InputMuteStateChanged", json!({ "inputName": input, "inputUuid": input, "inputMuted": muted })),
        Event::SourceVisibility { scene, source, visible } => {
            let cfg = engine.config();
            let id = cfg.scene(scene)?.items.iter().position(|i| &i.source == source)? + 1;
            (SUB_SCENE_ITEMS, "SceneItemEnableStateChanged", json!({ "sceneName": scene, "sceneUuid": scene, "sceneItemId": id, "sceneItemEnabled": visible }))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Comprobado contra la fórmula de la documentación de obs-websocket 5.
    #[test]
    fn autenticacion() {
        let secret = sha256_b64("supersecretpassword", "lM1GncleQOaCu9lT1yeUZhFYnqhsLLP1G5lAGo3ixaI=");
        let auth = sha256_b64(&secret, "+IxH4CnCiqpX1rM9scsNynZzbOe4KhDeYcTNS3PDaeY=");
        assert_eq!(auth, expected_auth("supersecretpassword", "lM1GncleQOaCu9lT1yeUZhFYnqhsLLP1G5lAGo3ixaI=", "+IxH4CnCiqpX1rM9scsNynZzbOe4KhDeYcTNS3PDaeY="));
        assert_eq!(timecode(3_723_004), "01:02:03.004");
    }
}
