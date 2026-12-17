//! Atajos de teclado globales (funcionan con el juego en primer plano), con RegisterHotKey.
//! Se escriben como texto: "Ctrl+Alt+1", "Ctrl+Shift+F9", "Alt+NumPad3".

use anyhow::{Result, anyhow, bail};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Hotkey {
    pub keys: String,
    #[serde(flatten)]
    pub action: HotkeyAction,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum HotkeyAction {
    Scene {
        scene: String,
    },
    ToggleMute {
        input: String,
    },
    ToggleStream,
    ToggleRecord,
    /// Pausar o reanudar la grabación.
    ToggleRecordPause,
    /// Modo estudio: pasar la vista previa al directo.
    Transition,
    SaveReplay,
    /// Guardar una captura del lienzo (PNG).
    Screenshot,
}

impl HotkeyAction {
    pub fn describe(&self) -> String {
        match self {
            Self::Scene { scene } => format!("escena «{scene}»"),
            Self::ToggleMute { input } => format!("silenciar «{input}»"),
            Self::ToggleStream => "emitir / terminar".into(),
            Self::ToggleRecord => "grabar / parar".into(),
            Self::ToggleRecordPause => "pausar / reanudar la grabación".into(),
            Self::Transition => "pasar a directo (modo estudio)".into(),
            Self::SaveReplay => "guardar repetición".into(),
            Self::Screenshot => "captura del lienzo (PNG)".into(),
        }
    }
}

pub const MOD_ALT: u32 = 0x1;
pub const MOD_CONTROL: u32 = 0x2;
pub const MOD_SHIFT: u32 = 0x4;
pub const MOD_WIN: u32 = 0x8;

/// "Ctrl+Alt+1" → (modificadores de RegisterHotKey, tecla virtual).
pub fn parse(keys: &str) -> Result<(u32, u32)> {
    let mut mods = 0;
    let mut vk = None;
    for part in keys.split('+').map(str::trim).filter(|p| !p.is_empty()) {
        let up = part.to_ascii_uppercase();
        match up.as_str() {
            "CTRL" | "CONTROL" => mods |= MOD_CONTROL,
            "ALT" => mods |= MOD_ALT,
            "SHIFT" | "MAYÚS" | "MAYUS" => mods |= MOD_SHIFT,
            "WIN" => mods |= MOD_WIN,
            _ => {
                if vk.is_some() {
                    bail!("«{keys}» tiene dos teclas; usa una tecla con Ctrl, Alt, Shift o Win");
                }
                vk = Some(key_code(&up).ok_or_else(|| anyhow!("no conozco la tecla «{part}»"))?);
            }
        }
    }
    let vk = vk.ok_or_else(|| anyhow!("falta la tecla en «{keys}»"))?;
    // Sin modificador solo se permiten F13–F24 y el teclado numérico con Bloq Num: lo
    // demás robaría la tecla a todos los programas (y al juego).
    let lone_ok = (0x7C..=0x87).contains(&vk);
    if mods == 0 && !lone_ok {
        bail!("añade Ctrl, Alt o Shift a «{keys}» para no quitarle la tecla al juego");
    }
    Ok((mods, vk))
}

fn key_code(k: &str) -> Option<u32> {
    let b = k.as_bytes();
    if b.len() == 1 && (b[0].is_ascii_uppercase() || b[0].is_ascii_digit()) {
        return Some(b[0] as u32);
    }
    if let Some(n) = k.strip_prefix('F').and_then(|n| n.parse::<u32>().ok()).filter(|n| (1..=24).contains(n)) {
        return Some(0x70 + n - 1);
    }
    if let Some(n) = k.strip_prefix("NUMPAD").or_else(|| k.strip_prefix("NUM")).and_then(|n| n.parse::<u32>().ok()).filter(|n| *n <= 9) {
        return Some(0x60 + n);
    }
    Some(match k {
        "SPACE" | "ESPACIO" => 0x20,
        "PAGEUP" | "REPÁG" => 0x21,
        "PAGEDOWN" | "AVPÁG" => 0x22,
        "END" | "FIN" => 0x23,
        "HOME" | "INICIO" => 0x24,
        "LEFT" | "IZQUIERDA" => 0x25,
        "UP" | "ARRIBA" => 0x26,
        "RIGHT" | "DERECHA" => 0x27,
        "DOWN" | "ABAJO" => 0x28,
        "INSERT" | "INSERTAR" => 0x2D,
        "DELETE" | "SUPR" => 0x2E,
        "PAUSE" | "PAUSA" => 0x13,
        _ => return None,
    })
}

/// Forma normalizada para mostrar y guardar ("ctrl + alt + 1" → "Ctrl+Alt+1").
pub fn normalize(keys: &str) -> Result<String> {
    let (mods, _) = parse(keys)?;
    let key = keys.split('+').map(str::trim).rfind(|p| !matches!(p.to_ascii_uppercase().as_str(), "CTRL" | "CONTROL" | "ALT" | "SHIFT" | "MAYÚS" | "MAYUS" | "WIN")).unwrap_or("");
    let mut parts = Vec::new();
    for (flag, name) in [(MOD_CONTROL, "Ctrl"), (MOD_ALT, "Alt"), (MOD_SHIFT, "Shift"), (MOD_WIN, "Win")] {
        if mods & flag != 0 {
            parts.push(name.to_owned());
        }
    }
    let mut k = key.to_ascii_uppercase();
    if k.len() > 1 {
        // F9, NumPad3, Space…: primera en mayúscula.
        k = k[..1].to_owned() + &k[1..].to_ascii_lowercase();
        if let Some(n) = k.strip_prefix("Numpad").or_else(|| k.strip_prefix("Num")) {
            k = format!("NumPad{n}");
        }
    }
    parts.push(k);
    Ok(parts.join("+"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combinaciones() {
        assert_eq!(parse("Ctrl+Alt+1").unwrap(), (MOD_CONTROL | MOD_ALT, b'1' as u32));
        assert_eq!(parse("ctrl + shift + f9").unwrap(), (MOD_CONTROL | MOD_SHIFT, 0x78));
        assert_eq!(parse("Alt+NumPad3").unwrap(), (MOD_ALT, 0x63));
        assert_eq!(parse("F13").unwrap(), (0, 0x7C));
        assert!(parse("K").is_err(), "sin modificador robaría la tecla");
        assert!(parse("Ctrl+A+B").is_err());
        assert!(parse("Ctrl+Patata").is_err());
        assert!(parse("Ctrl+Alt").is_err());
        assert_eq!(normalize("ctrl + alt + num3").unwrap(), "Ctrl+Alt+NumPad3");
        assert_eq!(normalize("shift+ctrl+f9").unwrap(), "Ctrl+Shift+F9");
    }

    #[test]
    fn se_registra_en_windows() {
        use windows::Win32::UI::Input::KeyboardAndMouse::{HOT_KEY_MODIFIERS, RegisterHotKey, UnregisterHotKey};
        let (mods, vk) = parse("Ctrl+Alt+Shift+F24").unwrap();
        // Sin ventana: el atajo va a la cola del hilo. Basta con que Windows lo acepte.
        unsafe {
            RegisterHotKey(None, 0xB00, HOT_KEY_MODIFIERS(mods | 0x4000), vk).expect("Windows rechazó el atajo");
            UnregisterHotKey(None, 0xB00).unwrap();
        }
    }

    #[test]
    fn json() {
        let h: Hotkey = serde_json::from_str(r#"{"keys":"Ctrl+Alt+1","action":"scene","scene":"LoL Juego"}"#).unwrap();
        assert_eq!(h.action, HotkeyAction::Scene { scene: "LoL Juego".into() });
        let h: Hotkey = serde_json::from_str(r#"{"keys":"Ctrl+Alt+R","action":"save_replay"}"#).unwrap();
        assert_eq!(h.action, HotkeyAction::SaveReplay);
    }
}
