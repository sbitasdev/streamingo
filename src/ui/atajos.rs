//! Atajos de teclado globales: registrarlos, su menú, qué hace cada uno y la repetición.

use super::*;

const MENU_HOTKEY: u32 = 2100;
const MENU_REPLAY_TOGGLE: u32 = 2101;
const MENU_REPLAY_SAVE: u32 = 2102;
const MENU_REPLAY_HOTKEY: u32 = 2103;
const MENU_RECORD_PAUSE: u32 = 2104;
const MENU_RECORD_PAUSE_HOTKEY: u32 = 2105;

impl App {
    pub(super) fn hotkey_for(&self, action: &crate::hotkeys::HotkeyAction) -> Option<String> {
        self.engine.config().hotkeys.iter().find(|h| &h.action == action).map(|h| h.keys.clone())
    }

    /// Captura del lienzo a PNG; la barra de estado dice dónde.
    pub(super) fn save_screenshot(&mut self) {
        match self.engine.save_screenshot() {
            Ok(p) => self.flash(&format!("Captura guardada: {p}")),
            Err(e) => message_box(self.hwnd, &format!("No se pudo guardar la captura: {e:#}")),
        }
    }

    /// Mensaje en la barra de estado durante unos segundos.
    pub(super) fn flash(&mut self, text: &str) {
        set_text(item(self.hwnd, ID_STATUS), text);
        self.last_status = Instant::now() + std::time::Duration::from_secs(4);
    }

    /// Pide la combinación para una acción. Vacío = quitar el atajo.
    pub(super) fn ask_hotkey(&mut self, action: crate::hotkeys::HotkeyAction) -> Result<()> {
        let current = self.hotkey_for(&action).unwrap_or_default();
        let label = format!("Atajo para {} (ej. Ctrl+Alt+1, Ctrl+Shift+F9). Déjalo vacío para quitarlo:", action.describe());
        let Some(text) = prompt(self.hwnd, self.font, self.scale, "Atajo de teclado", &label, &current) else { return Ok(()) };
        let text = text.trim();
        let keys = if text.is_empty() { None } else { Some(crate::hotkeys::normalize(text)?) };
        if let Some(k) = &keys
            && let Some(other) = self.engine.config().hotkeys.iter().find(|h| &h.keys == k && h.action != action)
        {
            anyhow::bail!("{k} ya es el atajo de {}", other.action.describe());
        }
        self.edit(|c| {
            c.hotkeys.retain(|h| h.action != action);
            if let Some(keys) = keys {
                c.hotkeys.push(crate::hotkeys::Hotkey { keys, action });
            }
            Ok(())
        })
    }

    pub(super) fn hotkey_menu(&mut self, action: crate::hotkeys::HotkeyAction, at: (i32, i32)) {
        use crate::hotkeys::HotkeyAction;
        let keys = self.hotkey_for(&action);
        let is_record = action == HotkeyAction::ToggleRecord;
        let replay_on = self.engine.is_replay_active();
        let replay_keys = self.hotkey_for(&HotkeyAction::SaveReplay);
        let cmd = unsafe {
            let menu = CreatePopupMenu().unwrap_or_default();
            menu_add(menu, MENU_HOTKEY, &format!("Atajo de teclado…{}", keys.map(|k| format!(" ({k})")).unwrap_or_default()), true);
            if is_record {
                let recording = self.engine.is_recording();
                let paused = self.engine.is_recording_paused();
                menu_add(menu, MENU_RECORD_PAUSE, if paused { "Reanudar la grabación" } else { "Pausar la grabación" }, recording);
                let pause_keys = self.hotkey_for(&HotkeyAction::ToggleRecordPause);
                menu_add(menu, MENU_RECORD_PAUSE_HOTKEY, &format!("Atajo para pausar…{}", pause_keys.map(|k| format!(" ({k})")).unwrap_or_default()), true);
                menu_sep(menu);
                let secs = self.engine.config().recording.replay_secs;
                menu_add(menu, MENU_REPLAY_TOGGLE, &format!("Repetición instantánea ({secs} s en memoria)"), true);
                if replay_on {
                    let _ = CheckMenuItem(menu, MENU_REPLAY_TOGGLE, MF_CHECKED.0);
                }
                menu_add(menu, MENU_REPLAY_SAVE, "Guardar la repetición ahora", replay_on);
                menu_add(menu, MENU_REPLAY_HOTKEY, &format!("Atajo para guardar la repetición…{}", replay_keys.map(|k| format!(" ({k})")).unwrap_or_default()), true);
            }
            popup(self.hwnd, menu, at)
        };
        let result = match cmd {
            MENU_HOTKEY => self.ask_hotkey(action),
            MENU_REPLAY_TOGGLE if replay_on => {
                self.engine.stop_replay();
                Ok(())
            }
            MENU_REPLAY_TOGGLE => self.engine.start_replay(),
            MENU_REPLAY_SAVE => {
                self.save_replay();
                Ok(())
            }
            MENU_REPLAY_HOTKEY => self.ask_hotkey(HotkeyAction::SaveReplay),
            MENU_RECORD_PAUSE => self.engine.set_recording_paused(!self.engine.is_recording_paused()),
            MENU_RECORD_PAUSE_HOTKEY => self.ask_hotkey(HotkeyAction::ToggleRecordPause),
            _ => Ok(()),
        };
        if let Err(e) = result {
            message_box(self.hwnd, &format!("{e:#}"));
        }
    }

    /// Registra en Windows los atajos de la configuración si han cambiado.
    pub(super) fn sync_hotkeys(&mut self) {
        let wanted = self.engine.config().hotkeys;
        if wanted == self.registered_hotkeys {
            return;
        }
        unsafe {
            for i in 0..self.registered_hotkeys.len() {
                let _ = UnregisterHotKey(Some(self.hwnd), i as i32 + 1);
            }
        }
        self.hotkey_errors.clear();
        for (i, h) in wanted.iter().enumerate() {
            let result = crate::hotkeys::parse(&h.keys).and_then(|(mods, vk)| {
                // MOD_NOREPEAT: mantener pulsado no repite la acción.
                unsafe { RegisterHotKey(Some(self.hwnd), i as i32 + 1, HOT_KEY_MODIFIERS(mods | 0x4000), vk) }.map_err(|_| anyhow::anyhow!("otro programa ya usa {}", h.keys))
            });
            if let Err(e) = result {
                self.hotkey_errors.push(format!("atajo de {}: {e:#}", h.action.describe()));
            }
        }
        self.registered_hotkeys = wanted;
    }

    pub(super) fn on_hotkey(&mut self, id: usize) {
        use crate::hotkeys::HotkeyAction;
        let Some(h) = id.checked_sub(1).and_then(|i| self.registered_hotkeys.get(i)).cloned() else { return };
        let engine = self.engine.clone();
        let result: Result<()> = (|| {
            match &h.action {
                HotkeyAction::Scene { scene } => engine.set_scene(scene)?,
                HotkeyAction::ToggleMute { input } => {
                    let muted = engine.config().audio.inputs.iter().find(|i| &i.name == input).map(|i| i.muted).ok_or_else(|| anyhow::anyhow!("no existe la entrada «{input}»"))?;
                    engine.set_audio_muted(input, !muted)?;
                    self.flash(&format!("«{input}» {}", if muted { "activado" } else { "silenciado" }));
                }
                HotkeyAction::ToggleStream => {
                    if !engine.is_streaming() {
                        engine.start_stream()?;
                    } else if self.stop_armed.is_some_and(|t| t.elapsed().as_secs() < 3) {
                        self.stop_armed = None;
                        engine.stop_stream();
                    } else {
                        self.stop_armed = Some(Instant::now());
                        self.flash(&format!("Pulsa {} otra vez para terminar el directo", h.keys));
                    }
                }
                HotkeyAction::ToggleRecord => self.toggle_record(true)?,
                HotkeyAction::Transition => {
                    engine.studio_transition()?;
                    self.refresh_lists();
                }
                HotkeyAction::ToggleRecordPause => {
                    let paused = !engine.is_recording_paused();
                    engine.set_recording_paused(paused)?;
                    self.flash(if paused { "Grabación en pausa" } else { "Grabación reanudada" });
                }
                HotkeyAction::SaveReplay => self.save_replay(),
                HotkeyAction::Screenshot => self.save_screenshot(),
            }
            Ok(())
        })();
        if let Err(e) = result {
            self.flash(&format!("Atajo {}: {e:#}", h.keys));
        }
    }

    fn save_replay(&mut self) {
        match self.engine.save_replay() {
            Ok(p) => self.flash(&format!("Repetición guardada en {p}")),
            Err(e) => self.flash(&format!("Repetición: {e:#}")),
        }
    }
}
