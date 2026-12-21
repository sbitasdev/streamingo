//! Alertas propias en pantalla: seguidores, suscripciones, resubs, subs regaladas, bits, raids
//! y Kicks, sin StreamElements, Streamlabs ni Social Stream Ninja.
//!
//! - [`AlertsConfig`]: lo que se guarda en `config.json` (`"alerts"`), una [`AlertStyle`] por
//!   tipo: activada o no, texto con huecos (`{usuario}`, `{meses}`, `{cantidad}`,
//!   `{espectadores}`, `{mensaje}`, `{plataforma}`), imagen o GIF, sonido, volumen, duración y
//!   mínimo (bits, Kicks, espectadores o subs regaladas).
//! - [`fill`]: rellena los huecos y marca qué trozos son datos (el nombre, los meses…) para
//!   que la página los pinte en rosa.
//! - [`AlertQueue`]: la cola. Una alerta no sale hasta que la anterior ha terminado (su
//!   duración más una pausa), así nunca se pisan aunque lleguen diez a la vez.
//!
//! La página que las dibuja la sirve `overlay.rs` en `http://127.0.0.1:4466/alertas`.

use crate::chat::{ChatEvent, Platform};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Los tipos de alerta, en el orden en que salen en los menús.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AlertKind {
    Follow,
    Sub,
    Resub,
    GiftSub,
    Bits,
    Raid,
    Kicks,
}

impl AlertKind {
    pub const ALL: [AlertKind; 7] = [Self::Follow, Self::Sub, Self::Resub, Self::GiftSub, Self::Bits, Self::Raid, Self::Kicks];

    /// Nombre corto (en las direcciones de la página y en el JSON de cada alerta).
    pub fn id(self) -> &'static str {
        match self {
            Self::Follow => "follow",
            Self::Sub => "sub",
            Self::Resub => "resub",
            Self::GiftSub => "gift_sub",
            Self::Bits => "bits",
            Self::Raid => "raid",
            Self::Kicks => "kicks",
        }
    }

    /// Nombre en la interfaz (en español; se traduce al pintarlo).
    pub fn label(self) -> &'static str {
        match self {
            Self::Follow => "Seguidores",
            Self::Sub => "Suscripciones",
            Self::Resub => "Resubs",
            Self::GiftSub => "Subs regaladas",
            Self::Bits => "Bits",
            Self::Raid => "Raids",
            Self::Kicks => "Kicks",
        }
    }

    /// De qué es el mínimo (`None` = este tipo no tiene cantidad).
    pub fn amount_name(self) -> Option<&'static str> {
        match self {
            Self::Bits => Some("bits"),
            Self::Kicks => Some("Kicks"),
            Self::Raid => Some("espectadores"),
            Self::GiftSub => Some("subs regaladas"),
            _ => None,
        }
    }

    /// El evento de Social Stream Ninja que da este tipo (ver `chat.rs`).
    pub fn of_event(event: &str) -> Option<Self> {
        Some(match event {
            "new_follower" => Self::Follow,
            "new_subscriber" => Self::Sub,
            "resub" => Self::Resub,
            "subscription_gift" => Self::GiftSub,
            "cheer" => Self::Bits,
            "raid" => Self::Raid,
            "gift" => Self::Kicks,
            _ => return None,
        })
    }

    /// El texto de serie, en el idioma de la app.
    pub fn default_text(self, english: bool) -> &'static str {
        match (self, english) {
            (Self::Follow, false) => "¡{usuario} te sigue!",
            (Self::Sub, false) => "¡{usuario} se ha suscrito!",
            (Self::Resub, false) => "¡{usuario} lleva {meses} meses suscrito!",
            (Self::GiftSub, false) => "¡{usuario} regala {cantidad} subs!",
            (Self::Bits, false) => "¡{usuario} manda {cantidad} bits!",
            (Self::Raid, false) => "¡Raid de {usuario} con {espectadores} espectadores!",
            (Self::Kicks, false) => "¡{usuario} manda {cantidad} Kicks!",
            (Self::Follow, true) => "{user} just followed!",
            (Self::Sub, true) => "{user} just subscribed!",
            (Self::Resub, true) => "{user} resubscribed for {months} months!",
            (Self::GiftSub, true) => "{user} gifted {amount} subs!",
            (Self::Bits, true) => "{user} cheered {amount} bits!",
            (Self::Raid, true) => "{user} is raiding with {viewers} viewers!",
            (Self::Kicks, true) => "{user} sent {amount} Kicks!",
        }
    }

    /// Una alerta de ejemplo (para «Probar alerta»).
    pub fn sample(self, english: bool) -> AlertData {
        let (amount, months, viewers) = match self {
            Self::GiftSub => (5, 0, 0),
            Self::Bits => (500, 0, 0),
            Self::Kicks => (100, 0, 0),
            Self::Resub => (0, 12, 0),
            Self::Raid => (0, 0, 42),
            _ => (0, 0, 0),
        };
        let message = match self {
            Self::Resub | Self::Bits | Self::Kicks | Self::Raid => {
                if english {
                    "This is a test alert!"
                } else {
                    "¡Esto es una alerta de prueba!"
                }
            }
            _ => "",
        };
        let platform = if self == Self::Kicks { Platform::Kick } else { Platform::Twitch };
        AlertData { kind: self, platform, user: "Streamingo".into(), months, amount, viewers, message: message.into() }
    }
}

/// Cómo sale un tipo de alerta.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AlertStyle {
    pub enabled: bool,
    /// Texto con huecos; `None` = el de serie en el idioma de la app.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Imagen o GIF: ruta de un archivo o dirección `http(s)://`. `None` = el dibujo de serie.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// Sonido (mp3, ogg, wav…): ruta o dirección. `None` = la campanita de serie.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sound: Option<String>,
    /// 0–100; 0 = sin sonido.
    pub volume: u8,
    /// Cuánto se ve la alerta, en milisegundos (con la entrada y la salida).
    pub duration_ms: u32,
    /// Mínimo de bits, Kicks, espectadores o subs regaladas para que salga (0 = siempre).
    #[serde(skip_serializing_if = "is_zero")]
    pub min_amount: u64,
}

fn is_zero(v: &u64) -> bool {
    *v == 0
}

impl Default for AlertStyle {
    fn default() -> Self {
        Self { enabled: true, text: None, image: None, sound: None, volume: 70, duration_ms: DEFAULT_DURATION_MS, min_amount: 0 }
    }
}

pub const DEFAULT_DURATION_MS: u32 = 6000;
/// Límites de la duración: menos no da tiempo a leerla; más tapa el directo.
pub const MIN_DURATION_MS: u32 = 2000;
pub const MAX_DURATION_MS: u32 = 60_000;

/// Las alertas de `config.json`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AlertsConfig {
    pub follow: AlertStyle,
    pub sub: AlertStyle,
    pub resub: AlertStyle,
    pub gift_sub: AlertStyle,
    pub bits: AlertStyle,
    pub raid: AlertStyle,
    pub kicks: AlertStyle,
    /// Pausa entre una alerta y la siguiente, en milisegundos.
    pub gap_ms: u32,
}

impl Default for AlertsConfig {
    fn default() -> Self {
        let s = AlertStyle::default;
        Self {
            follow: AlertStyle { duration_ms: 5000, ..s() },
            sub: s(),
            resub: s(),
            gift_sub: s(),
            bits: s(),
            raid: AlertStyle { duration_ms: 8000, ..s() },
            kicks: s(),
            gap_ms: 800,
        }
    }
}

impl AlertsConfig {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn style(&self, k: AlertKind) -> &AlertStyle {
        match k {
            AlertKind::Follow => &self.follow,
            AlertKind::Sub => &self.sub,
            AlertKind::Resub => &self.resub,
            AlertKind::GiftSub => &self.gift_sub,
            AlertKind::Bits => &self.bits,
            AlertKind::Raid => &self.raid,
            AlertKind::Kicks => &self.kicks,
        }
    }

    pub fn style_mut(&mut self, k: AlertKind) -> &mut AlertStyle {
        match k {
            AlertKind::Follow => &mut self.follow,
            AlertKind::Sub => &mut self.sub,
            AlertKind::Resub => &mut self.resub,
            AlertKind::GiftSub => &mut self.gift_sub,
            AlertKind::Bits => &mut self.bits,
            AlertKind::Raid => &mut self.raid,
            AlertKind::Kicks => &mut self.kicks,
        }
    }

    /// Lo que sale en pantalla para un evento (`None` si ese tipo está apagado o no llega al
    /// mínimo). Las pruebas (`test`) salen siempre.
    pub fn show(&self, data: &AlertData, english: bool, test: bool) -> Option<AlertShow> {
        let st = self.style(data.kind);
        if !test && (!st.enabled || data.amount_value() < st.min_amount) {
            return None;
        }
        let template = st.text.as_deref().filter(|t| !t.trim().is_empty()).unwrap_or(data.kind.default_text(english));
        Some(AlertShow {
            kind: data.kind,
            platform: data.platform,
            parts: fill(template, data),
            message: data.message.clone(),
            duration: Duration::from_millis(st.duration_ms.clamp(MIN_DURATION_MS, MAX_DURATION_MS) as u64),
            volume: st.volume.min(100),
            image: media_value(&st.image),
            sound: media_value(&st.sound),
        })
    }
}

/// Los datos de un evento, ya sacados del formato de cada plataforma.
#[derive(Clone, Debug, PartialEq)]
pub struct AlertData {
    pub kind: AlertKind,
    pub platform: Platform,
    pub user: String,
    pub months: u64,
    /// Bits, Kicks o subs regaladas.
    pub amount: u64,
    pub viewers: u64,
    /// Lo que escribió (resub, bits, raid, Kicks), si escribió algo.
    pub message: String,
}

impl AlertData {
    /// Una alerta del chat (ver `ChatEvent::Alert`) → sus datos.
    pub fn from_event(ev: &ChatEvent) -> Option<Self> {
        let ChatEvent::Alert { platform, event, user, text, meta } = ev else { return None };
        let kind = AlertKind::of_event(event)?;
        let n = |k: &str| meta.get(k).and_then(Value::as_u64).unwrap_or(0);
        let amount = match kind {
            AlertKind::Bits => n("bits"),
            AlertKind::Kicks => n("amount"),
            AlertKind::GiftSub => n("total").max(1),
            _ => 0,
        };
        Some(Self { kind, platform: *platform, user: user.clone(), months: n("cumulativeMonths"), amount, viewers: n("viewers"), message: text.trim().to_owned() })
    }

    /// Lo que se compara con el mínimo.
    fn amount_value(&self) -> u64 {
        if self.kind == AlertKind::Raid { self.viewers } else { self.amount }
    }
}

/// Un trozo del texto de la alerta: `true` si es un dato (el nombre, la cantidad…).
pub type Part = (String, bool);

/// Rellena los huecos de una plantilla. Valen en español y en inglés: `{usuario}`/`{user}`,
/// `{meses}`/`{months}`, `{cantidad}`/`{amount}`, `{espectadores}`/`{viewers}`,
/// `{mensaje}`/`{message}` y `{plataforma}`/`{platform}`. Un hueco desconocido o sin cerrar
/// se deja tal cual.
pub fn fill(template: &str, d: &AlertData) -> Vec<Part> {
    let mut parts: Vec<Part> = Vec::new();
    let mut push = |text: &str, value: bool| {
        if text.is_empty() {
            return;
        }
        match parts.last_mut() {
            Some((t, v)) if *v == value => t.push_str(text),
            _ => parts.push((text.to_owned(), value)),
        }
    };
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        push(&rest[..open], false);
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            push(&rest[open..], false);
            rest = "";
            break;
        };
        let name = after[..close].trim().to_lowercase();
        let value = match name.as_str() {
            "usuario" | "user" | "nombre" | "name" => Some(d.user.clone()),
            "meses" | "months" => Some(d.months.to_string()),
            "cantidad" | "amount" | "bits" | "kicks" => Some(d.amount.to_string()),
            "espectadores" | "viewers" => Some(d.viewers.to_string()),
            "mensaje" | "message" => Some(d.message.clone()),
            "plataforma" | "platform" => Some(if d.platform == Platform::Twitch { "Twitch" } else { "Kick" }.to_owned()),
            _ => None,
        };
        match value {
            Some(v) => push(&v, true),
            None => push(&rest[open..open + close + 2], false),
        }
        rest = &after[close + 1..];
    }
    push(rest, false);
    parts
}

/// Una alerta lista para salir.
#[derive(Clone, Debug, PartialEq)]
pub struct AlertShow {
    pub kind: AlertKind,
    pub platform: Platform,
    pub parts: Vec<Part>,
    pub message: String,
    pub duration: Duration,
    pub volume: u8,
    /// Imagen y sonido tal como estaban en la configuración al ponerla en cola (ruta,
    /// ruta dentro de la carpeta de Streamingo o dirección).
    pub image: Option<String>,
    pub sound: Option<String>,
}

impl AlertShow {
    /// Lo que recibe la página. La imagen y el sonido se piden por el número de la alerta: así
    /// salen los de ese momento aunque luego cambie la configuración (o sea una prueba con
    /// cambios sin guardar).
    pub fn to_json(&self, id: u64) -> String {
        let k = self.kind.id();
        serde_json::json!({
            "id": id,
            "kind": k,
            "platform": if self.platform == Platform::Twitch { "twitch" } else { "kick" },
            "parts": self.parts.iter().map(|(t, v)| serde_json::json!([t, v])).collect::<Vec<_>>(),
            "message": self.message,
            "duration": self.duration.as_millis() as u64,
            "volume": self.volume,
            "image": self.image.as_ref().map(|_| format!("/alertas/media/{id}/image")),
            "sound": self.sound.as_ref().map(|_| format!("/alertas/media/{id}/sound")),
        })
        .to_string()
    }
}

fn media_value(v: &Option<String>) -> Option<String> {
    v.as_deref().map(|s| s.trim().trim_matches('"').to_owned()).filter(|s| !s.is_empty())
}

/// Tamaño máximo de una imagen o un sonido de alerta.
pub const MEDIA_MAX: u64 = 64 * 1024 * 1024;
/// Carpeta (dentro de la de la configuración) donde se copian las imágenes y los sonidos.
pub const MEDIA_DIR: &str = "alertas";

/// Copia una imagen o un sonido elegido por el usuario a `<dir>\alertas\`, para que la alerta
/// siga funcionando aunque se borre o se mueva el original. Devuelve la ruta relativa que se
/// guarda en la configuración (`alertas\bits-caja.mp3`). Si ya hay uno igual, se reutiliza.
pub fn import_media(dir: &std::path::Path, kind: AlertKind, src: &std::path::Path) -> anyhow::Result<String> {
    use anyhow::Context;
    let meta = std::fs::metadata(src).with_context(|| format!("no se puede leer {}", src.display()))?;
    anyhow::ensure!(meta.is_file(), "{} no es un archivo", src.display());
    anyhow::ensure!(meta.len() <= MEDIA_MAX, "{} es demasiado grande (máximo {} MB)", src.display(), MEDIA_MAX / 1024 / 1024);
    let folder = dir.join(MEDIA_DIR);
    std::fs::create_dir_all(&folder).with_context(|| format!("no se pudo crear {}", folder.display()))?;
    // Ya está dentro: no se copia otra vez.
    if let (Ok(a), Ok(b)) = (src.canonicalize(), folder.canonicalize())
        && a.starts_with(&b)
        && let Some(name) = a.file_name()
    {
        return Ok(format!("{MEDIA_DIR}\\{}", name.to_string_lossy()));
    }
    let clean = |s: &str| s.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect::<String>();
    let stem = clean(&src.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default());
    let ext = clean(&src.extension().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default());
    let data = std::fs::read(src).with_context(|| format!("no se puede leer {}", src.display()))?;
    for n in 1.. {
        let suffix = if n == 1 { String::new() } else { format!("-{n}") };
        let name = format!("{}-{stem}{suffix}{}{ext}", kind.id(), if ext.is_empty() { "" } else { "." });
        let dst = folder.join(&name);
        match std::fs::read(&dst) {
            Ok(existing) if existing == data => {}
            Ok(_) => continue,
            Err(_) => std::fs::write(&dst, &data).with_context(|| format!("no se pudo copiar a {}", dst.display()))?,
        }
        return Ok(format!("{MEDIA_DIR}\\{name}"));
    }
    unreachable!()
}

/// Dónde está de verdad una imagen o un sonido: las rutas relativas son de la carpeta de la
/// configuración; `file:///` se pasa a ruta de Windows.
pub fn media_path(dir: &std::path::Path, v: &str) -> std::path::PathBuf {
    let v = v.strip_prefix("file:///").map(|p| p.replace('/', "\\")).unwrap_or_else(|| v.to_owned());
    let p = std::path::PathBuf::from(&v);
    if p.is_relative() { dir.join(p) } else { p }
}

/// Máximo de alertas esperando: con más (una lluvia de seguidores falsos), las nuevas se tiran.
pub const QUEUE_MAX: usize = 100;

/// La cola: una alerta sale cuando la anterior ha terminado y ha pasado la pausa.
#[derive(Debug, Default)]
pub struct AlertQueue {
    pending: VecDeque<AlertShow>,
    busy_until: Option<Instant>,
}

impl AlertQueue {
    /// Pone una alerta a la cola. `false` si la cola está llena y se ha tirado.
    pub fn push(&mut self, a: AlertShow) -> bool {
        if self.pending.len() >= QUEUE_MAX {
            return false;
        }
        self.pending.push_back(a);
        true
    }

    /// La siguiente alerta si ya le toca a las `now`; desde ese momento la pantalla está ocupada
    /// durante su duración más `gap`.
    pub fn next_due(&mut self, now: Instant, gap: Duration) -> Option<AlertShow> {
        if self.busy_until.is_some_and(|b| now < b) {
            return None;
        }
        let a = self.pending.pop_front()?;
        self.busy_until = Some(now + a.duration + gap);
        Some(a)
    }

    /// Cuánto falta para que pueda salir la siguiente (para dormir lo justo).
    pub fn wait(&self, now: Instant) -> Option<Duration> {
        if self.pending.is_empty() {
            return None;
        }
        Some(self.busy_until.map_or(Duration::ZERO, |b| b.saturating_duration_since(now)))
    }

    /// Vacía la cola (las que esperan; la que se está viendo termina sola).
    pub fn clear(&mut self) {
        self.pending.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(kind: AlertKind) -> AlertData {
        AlertData { kind, platform: Platform::Twitch, user: "Ana".into(), months: 7, amount: 300, viewers: 12, message: "hola".into() }
    }

    fn text(parts: &[Part]) -> String {
        parts.iter().map(|(t, _)| t.as_str()).collect()
    }

    #[test]
    fn huecos_rellenos_y_marcados() {
        let d = data(AlertKind::Resub);
        let p = fill("¡{usuario} lleva {meses} meses! {mensaje}", &d);
        assert_eq!(p, vec![("¡".into(), false), ("Ana".into(), true), (" lleva ".into(), false), ("7".into(), true), (" meses! ".into(), false), ("hola".into(), true)]);
        // Los nombres en inglés, con espacios o en mayúsculas también valen.
        assert_eq!(text(&fill("{User} x{ amount } {Viewers} {platform}", &d)), "Ana x300 12 Twitch");
        // Lo desconocido o sin cerrar se queda igual; dos datos seguidos van en un trozo.
        assert_eq!(fill("{nada} {usuario", &d), vec![("{nada} {usuario".into(), false)]);
        assert_eq!(fill("{usuario}{meses}", &d), vec![("Ana7".into(), true)]);
        assert_eq!(fill("", &d), vec![]);
    }

    #[test]
    fn textos_de_serie_en_cada_idioma() {
        let cfg = AlertsConfig::default();
        let d = data(AlertKind::Raid);
        assert_eq!(text(&cfg.show(&d, false, false).unwrap().parts), "¡Raid de Ana con 12 espectadores!");
        assert_eq!(text(&cfg.show(&d, true, false).unwrap().parts), "Ana is raiding with 12 viewers!");
        // Todas las de serie usan solo huecos conocidos.
        for k in AlertKind::ALL {
            for en in [false, true] {
                assert!(!text(&fill(k.default_text(en), &data(k))).contains('{'), "{k:?}");
            }
        }
    }

    #[test]
    fn configuracion_activada_minimo_y_texto() {
        let mut cfg = AlertsConfig::default();
        let bits = |n| AlertData { amount: n, ..data(AlertKind::Bits) };
        cfg.bits.min_amount = 100;
        assert!(cfg.show(&bits(99), false, false).is_none());
        assert!(cfg.show(&bits(100), false, false).is_some());
        // «Probar alerta» sale aunque no llegue al mínimo o esté apagada.
        assert!(cfg.show(&bits(1), false, true).is_some());
        cfg.bits.enabled = false;
        assert!(cfg.show(&bits(500), false, false).is_none());
        // Raids: el mínimo es de espectadores.
        cfg.raid.min_amount = 20;
        assert!(cfg.show(&data(AlertKind::Raid), false, false).is_none());
        cfg.follow.text = Some("Hola {usuario}".into());
        cfg.follow.duration_ms = 100;
        cfg.follow.image = Some("C:\\gif.gif".into());
        let s = cfg.show(&data(AlertKind::Follow), false, false).unwrap();
        assert_eq!((text(&s.parts).as_str(), s.duration, s.image.as_deref(), s.sound), ("Hola Ana", Duration::from_millis(MIN_DURATION_MS as u64), Some("C:\\gif.gif"), None));
        // Un texto vacío vuelve al de serie.
        cfg.follow.text = Some("  ".into());
        assert_eq!(text(&cfg.show(&data(AlertKind::Follow), false, false).unwrap().parts), "¡Ana te sigue!");
    }

    #[test]
    fn configuracion_en_json() {
        // Sin «alerts» o con solo un trozo, lo demás es lo de serie.
        let c: AlertsConfig = serde_json::from_str(r#"{"bits":{"min_amount":100,"text":"{usuario}: {cantidad}"}}"#).unwrap();
        assert_eq!((c.bits.min_amount, c.bits.enabled, c.bits.volume, c.raid.duration_ms), (100, true, 70, 8000));
        assert_eq!(c.bits.text.as_deref(), Some("{usuario}: {cantidad}"));
        let back: AlertsConfig = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(back, c);
        assert!(AlertsConfig::default().is_default() && !c.is_default());
        // Una configuración entera sin «alerts» las trae de serie.
        let full: crate::config::Config = serde_json::from_str("{}").unwrap();
        assert!(full.alerts.is_default());
    }

    #[test]
    fn datos_de_cada_evento() {
        let ev = |event: &str, meta: Value| ChatEvent::Alert { platform: Platform::Kick, event: event.into(), user: "bea".into(), text: " gg ".into(), meta };
        let d = AlertData::from_event(&ev("gift", serde_json::json!({ "amount": 100 }))).unwrap();
        assert_eq!((d.kind, d.amount, d.message.as_str()), (AlertKind::Kicks, 100, "gg"));
        assert_eq!(AlertData::from_event(&ev("cheer", serde_json::json!({ "bits": 50 }))).unwrap().amount, 50);
        assert_eq!(AlertData::from_event(&ev("resub", serde_json::json!({ "cumulativeMonths": 3 }))).unwrap().months, 3);
        assert_eq!(AlertData::from_event(&ev("raid", serde_json::json!({ "viewers": 9 }))).unwrap().viewers, 9);
        assert_eq!(AlertData::from_event(&ev("subscription_gift", Value::Null)).unwrap().amount, 1);
        assert_eq!(AlertData::from_event(&ev("new_follower", Value::Null)).unwrap().kind, AlertKind::Follow);
        assert_eq!(AlertData::from_event(&ev("otra_cosa", Value::Null)), None);
        assert_eq!(AlertData::from_event(&ChatEvent::Status { platform: Platform::Kick, text: "x".into() }), None);
    }

    #[test]
    fn la_cola_no_deja_que_se_pisen() {
        let cfg = AlertsConfig::default();
        let gap = Duration::from_millis(cfg.gap_ms as u64);
        let mut q = AlertQueue::default();
        let t0 = Instant::now();
        assert_eq!((q.next_due(t0, gap), q.wait(t0)), (None, None));
        for k in [AlertKind::Follow, AlertKind::Bits, AlertKind::Raid] {
            assert!(q.push(cfg.show(&data(k), false, false).unwrap()));
        }
        // La primera sale ya; la segunda espera a que acabe la primera (5 s) y la pausa.
        assert_eq!(q.next_due(t0, gap).unwrap().kind, AlertKind::Follow);
        assert_eq!(q.wait(t0), Some(Duration::from_millis(5800)));
        assert!(q.next_due(t0 + Duration::from_millis(5799), gap).is_none());
        let t1 = t0 + Duration::from_millis(5800);
        assert_eq!(q.next_due(t1, gap).unwrap().kind, AlertKind::Bits);
        assert!(q.next_due(t1 + Duration::from_millis(6000), gap).is_none());
        assert_eq!(q.next_due(t1 + Duration::from_millis(6800), gap).unwrap().kind, AlertKind::Raid);
        assert_eq!(q.wait(t1), None);
        // Una que llega con la pantalla libre sale en el momento.
        let later = t1 + Duration::from_secs(60);
        q.push(cfg.show(&data(AlertKind::Sub), false, false).unwrap());
        assert_eq!(q.wait(later), Some(Duration::ZERO));
        assert_eq!(q.next_due(later, gap).unwrap().kind, AlertKind::Sub);
        // Llena, las nuevas se tiran.
        let a = cfg.show(&data(AlertKind::Sub), false, false).unwrap();
        for _ in 0..QUEUE_MAX {
            assert!(q.push(a.clone()));
        }
        assert!(!q.push(a));
        q.clear();
        assert_eq!(q.wait(later), None);
    }

    #[test]
    fn json_para_la_pagina() {
        let mut cfg = AlertsConfig::default();
        cfg.kicks.sound = Some("https://x/y.mp3".into());
        let s = cfg.show(&AlertKind::Kicks.sample(false), false, true).unwrap();
        let v: Value = serde_json::from_str(&s.to_json(7)).unwrap();
        assert_eq!((v["id"].as_u64(), v["kind"].as_str(), v["platform"].as_str()), (Some(7), Some("kicks"), Some("kick")));
        assert_eq!((v["image"].as_str(), v["sound"].as_str()), (None, Some("/alertas/media/7/sound")));
        assert_eq!(v["parts"][1], serde_json::json!(["Streamingo", true]));
    }

    #[test]
    fn archivos_copiados_a_la_carpeta() {
        let dir = std::env::temp_dir().join(format!("streamingo-alertas-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("mi baile!.GIF");
        std::fs::write(&src, b"gif1").unwrap();
        let rel = import_media(&dir, AlertKind::Bits, &src).unwrap();
        assert_eq!(rel, "alertas\\bits-mi_baile_.gif");
        assert_eq!(std::fs::read(media_path(&dir, &rel)).unwrap(), b"gif1");
        // El mismo archivo otra vez: se reutiliza; otro con el mismo nombre: otra copia.
        assert_eq!(import_media(&dir, AlertKind::Bits, &src).unwrap(), rel);
        std::fs::write(&src, b"gif2").unwrap();
        assert_eq!(import_media(&dir, AlertKind::Bits, &src).unwrap(), "alertas\\bits-mi_baile_-2.gif");
        // Uno que ya está en la carpeta no se copia.
        assert_eq!(import_media(&dir, AlertKind::Raid, &media_path(&dir, &rel)).unwrap(), rel);
        // Borrar el original no rompe la alerta.
        std::fs::remove_file(&src).unwrap();
        assert!(media_path(&dir, &rel).is_file());
        assert!(import_media(&dir, AlertKind::Bits, &src).is_err());
        assert_eq!(media_path(&dir, "C:\\x.png"), std::path::PathBuf::from("C:\\x.png"));
        assert_eq!(media_path(&dir, "file:///C:/a/b.png"), std::path::PathBuf::from("C:\\a\\b.png"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
