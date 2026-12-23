//! Transiciones entre escenas, como las de OBS: corte, fundido, deslizar y barrido.
//!
//! Aquí solo está la geometría (dónde va cada capa y con qué opacidad en cada momento);
//! el motor congela el último frame de la escena anterior y dibuja las capas.

use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransitionKind {
    /// Cambio seco.
    Cut,
    /// La escena nueva aparece encima, cada vez más opaca.
    #[default]
    Fade,
    /// Las dos escenas se mueven: la vieja sale y la nueva entra por el lado contrario.
    Slide,
    /// La nueva entra por encima de la vieja, que se queda quieta.
    Swipe,
    /// Un vídeo por encima («stinger»): la escena cambia de golpe en su punto de corte.
    Stinger,
}

impl TransitionKind {
    pub const ALL: [TransitionKind; 5] = [Self::Cut, Self::Fade, Self::Slide, Self::Swipe, Self::Stinger];

    pub fn label(self) -> &'static str {
        match self {
            Self::Cut => "Corte",
            Self::Fade => "Fundido",
            Self::Slide => "Deslizar",
            Self::Swipe => "Barrido",
            Self::Stinger => "Vídeo (stinger)",
        }
    }

    /// Identificador de OBS (obs-websocket e importación).
    pub fn obs_kind(self) -> &'static str {
        match self {
            Self::Cut => "cut_transition",
            Self::Fade => "fade_transition",
            Self::Slide => "slide_transition",
            Self::Swipe => "swipe_transition",
            Self::Stinger => "obs_stinger_transition",
        }
    }

    pub fn from_obs_kind(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.obs_kind() == id)
    }

    /// Por nombre visible, en español o con el nombre por defecto de OBS en inglés.
    pub fn from_name(name: &str) -> Option<Self> {
        let n = name.trim().to_lowercase();
        Self::ALL.into_iter().find(|k| k.label().to_lowercase() == n).or(match n.as_str() {
            "cut" => Some(Self::Cut),
            "fade" => Some(Self::Fade),
            "slide" => Some(Self::Slide),
            "swipe" => Some(Self::Swipe),
            "stinger" => Some(Self::Stinger),
            _ => None,
        })
    }

    /// Si dura algo (el corte no).
    pub fn animated(self) -> bool {
        self != Self::Cut
    }

    pub fn has_direction(self) -> bool {
        matches!(self, Self::Slide | Self::Swipe)
    }
}

/// Hacia dónde se mueve la imagen en deslizar y barrido.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    #[default]
    Left,
    Right,
    Up,
    Down,
}

impl Direction {
    pub const ALL: [Direction; 4] = [Self::Left, Self::Right, Self::Up, Self::Down];

    pub fn label(self) -> &'static str {
        match self {
            Self::Left => "Hacia la izquierda",
            Self::Right => "Hacia la derecha",
            Self::Up => "Hacia arriba",
            Self::Down => "Hacia abajo",
        }
    }

    /// Como lo guarda OBS en los ajustes de la transición.
    pub fn from_obs(s: &str) -> Option<Self> {
        match s {
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            "up" => Some(Self::Up),
            "down" => Some(Self::Down),
            _ => None,
        }
    }

    fn vector(self) -> (f32, f32) {
        match self {
            Self::Left => (-1.0, 0.0),
            Self::Right => (1.0, 0.0),
            Self::Up => (0.0, -1.0),
            Self::Down => (0.0, 1.0),
        }
    }
}

/// Una capa a pantalla completa: la escena anterior (congelada) o la nueva.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layer {
    pub new: bool,
    pub x: f32,
    pub y: f32,
    pub opacity: f32,
}

/// Empieza y acaba despacio, como las transiciones de OBS.
pub fn ease(p: f32) -> f32 {
    let p = p.clamp(0.0, 1.0);
    p * p * (3.0 - 2.0 * p)
}

/// Capas a dibujar, de abajo arriba, en el avance `p` (0–1) de una transición sobre un
/// lienzo de `w`×`h`.
pub fn layers(kind: TransitionKind, dir: Direction, p: f32, w: f32, h: f32) -> Vec<Layer> {
    let e = ease(p);
    let (vx, vy) = dir.vector();
    let at = |new: bool, t: f32, opacity: f32| Layer { new, x: (vx * t * w).round(), y: (vy * t * h).round(), opacity };
    match kind {
        TransitionKind::Cut => vec![at(true, 0.0, 1.0)],
        TransitionKind::Fade => vec![at(false, 0.0, 1.0), at(true, 0.0, e)],
        // La vieja avanza en la dirección y la nueva llega desde detrás.
        TransitionKind::Slide => vec![at(false, e, 1.0), at(true, e - 1.0, 1.0)],
        TransitionKind::Swipe => vec![at(false, 0.0, 1.0), at(true, e - 1.0, 1.0)],
        // Sin el punto de corte, a la mitad (el motor usa `stinger_layer` con el de verdad).
        TransitionKind::Stinger => vec![stinger_layer(p, 0.5)],
    }
}

/// Stinger: la escena vieja hasta el punto de corte (`cut`, 0–1) y la nueva desde ahí; el vídeo
/// va encima de las dos.
pub fn stinger_layer(p: f32, cut: f32) -> Layer {
    Layer { new: p >= cut, x: 0.0, y: 0.0, opacity: 1.0 }
}

/// Si un elemento lleva este rato sin mirarse, es que su escena no se estaba dibujando. Se mira en
/// cada frame: a 10 fps, el mínimo, son 100 ms.
pub const NOT_DRAWN: Duration = Duration::from_millis(250);

/// El fundido de un elemento: si estaba visible, desde cuándo y cuándo se miró por última vez.
#[derive(Clone, Copy, Debug, Default)]
pub struct FadeState(Option<(bool, Option<Instant>, Instant)>);

/// Cuánto se ve un elemento (0–1) mientras aparece o desaparece con su fundido. Lo que cambió con
/// la escena sin dibujar no se funde: un elemento ocultado entonces saldría entero al volver.
pub fn item_fade(state: &mut FadeState, visible: bool, fade_ms: u32, now: Instant) -> f32 {
    let since = match state.0 {
        Some((was, since, seen)) if now.saturating_duration_since(seen) <= NOT_DRAWN => {
            if was == visible {
                since
            } else {
                Some(now)
            }
        }
        _ => None,
    };
    state.0 = Some((visible, since, now));
    let t = match since {
        Some(t0) if fade_ms > 0 => (now.saturating_duration_since(t0).as_secs_f32() * 1000.0 / fade_ms as f32).min(1.0),
        _ => 1.0,
    };
    if visible { t } else { 1.0 - t }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geometria() {
        let (w, h) = (1920.0, 1080.0);
        // Al principio solo se ve la vieja; al final, solo la nueva en su sitio.
        for kind in [TransitionKind::Slide, TransitionKind::Swipe] {
            let start = layers(kind, Direction::Left, 0.0, w, h);
            assert_eq!((start[0].x, start[1].x), (0.0, 1920.0), "{kind:?}");
            let end = layers(kind, Direction::Left, 1.0, w, h);
            assert_eq!((end[1].x, end[1].y), (0.0, 0.0), "{kind:?}");
        }
        // Deslizar hacia abajo: la vieja baja y la nueva baja desde arriba.
        let mid = layers(TransitionKind::Slide, Direction::Down, 0.5, w, h);
        assert_eq!((mid[0].y, mid[1].y), (540.0, -540.0));
        // Barrido: la vieja no se mueve.
        let mid = layers(TransitionKind::Swipe, Direction::Right, 0.5, w, h);
        assert_eq!((mid[0].x, mid[1].x), (0.0, -960.0));
        // Fundido: misma posición, la nueva a medias.
        let mid = layers(TransitionKind::Fade, Direction::Left, 0.5, w, h);
        assert_eq!((mid[1].x, mid[1].opacity), (0.0, 0.5));
        assert_eq!(layers(TransitionKind::Cut, Direction::Left, 0.3, w, h).len(), 1);
    }

    #[test]
    fn nombres() {
        assert_eq!(TransitionKind::from_name("Fade"), Some(TransitionKind::Fade));
        assert_eq!(TransitionKind::from_name("corte"), Some(TransitionKind::Cut));
        assert_eq!(TransitionKind::from_obs_kind("slide_transition"), Some(TransitionKind::Slide));
        assert_eq!(TransitionKind::from_obs_kind("obs_stinger_transition"), Some(TransitionKind::Stinger));
        assert!(!stinger_layer(0.3, 0.4).new && stinger_layer(0.4, 0.4).new);
        let v: crate::transition::TransitionKind = serde_json::from_str("\"swipe\"").unwrap();
        assert_eq!(v, TransitionKind::Swipe);
    }

    #[test]
    fn fundido_al_mostrar_y_ocultar() {
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        let mut st = FadeState::default();
        // Como el motor: se mira en cada frame. Devuelve lo que se ve en `to`.
        let run = |st: &mut FadeState, visible: bool, from: u64, to: u64| (from..=to).step_by(20).map(|t| item_fade(st, visible, 400, ms(t))).last().unwrap();
        // La primera vez, sin fundido.
        assert_eq!(run(&mut st, true, 0, 980), 1.0);
        // Se oculta: baja en 400 ms y se queda en 0.
        assert_eq!(item_fade(&mut st, false, 400, ms(1000)), 1.0);
        assert!((run(&mut st, false, 1020, 1200) - 0.5).abs() < 0.01);
        assert_eq!(run(&mut st, false, 1220, 1980), 0.0);
        // Se muestra: sube igual.
        assert_eq!(item_fade(&mut st, true, 400, ms(2000)), 0.0);
        assert!((run(&mut st, true, 2020, 2100) - 0.25).abs() < 0.01);
        assert_eq!(run(&mut st, true, 2120, 2600), 1.0);
        // Se oculta con la escena sin dibujar: al volver no sale ni un instante.
        assert_eq!(item_fade(&mut st, false, 400, ms(9000)), 0.0);
        assert_eq!(run(&mut st, false, 9020, 9400), 0.0);
        // Y si la escena se fue a medio fundido, al volver ya ha terminado.
        assert_eq!(run(&mut st, true, 9420, 9600), 0.45);
        assert_eq!(item_fade(&mut st, true, 400, ms(12_000)), 1.0);
        // Sin fundido: de golpe.
        let mut st = FadeState::default();
        assert_eq!(item_fade(&mut st, true, 0, ms(0)), 1.0);
        assert_eq!(item_fade(&mut st, false, 0, ms(1)), 0.0);
    }
}
