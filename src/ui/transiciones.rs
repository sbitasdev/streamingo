//! Panel de transiciones, como el de OBS: la misma para todas las escenas. Tipo, duración,
//! modo estudio y pasar a directo; en «⋯», el vídeo del stinger y el atajo.

use super::*;
use crate::transition::{Direction, TransitionKind};

const MENU_TRANS_KIND: u32 = 2200;
const MENU_TRANS_DIR: u32 = 2210;
const MENU_TRANS_TIME: u32 = 2230;
const MENU_STUDIO_HOTKEY: u32 = 2222;
const MENU_STINGER: u32 = 2223;

/// Texto del botón de duración: el vídeo si es un stinger, nada si es un corte.
fn time_label(cfg: &Config) -> String {
    match cfg.video.transition {
        TransitionKind::Cut => "Sin duración".to_owned(),
        TransitionKind::Stinger => match cfg.video.stinger.as_ref().and_then(|s| std::path::Path::new(&s.path).file_stem().map(|n| n.to_string_lossy().into_owned())) {
            Some(n) => format!("{n} · {} ms", cfg.video.transition_ms),
            None => "Elegir vídeo…".to_owned(),
        },
        _ => format!("{} ms", cfg.video.transition_ms),
    }
}

impl App {
    pub(super) fn create_transition_controls(&self) {
        let h = self.hwnd;
        theme::button(h, "Fundido", ID_TRANS_KIND, Style::Neutral, Some(theme::ICON_TRANSITION));
        theme::button(h, "300 ms", ID_TRANS_TIME, Style::Neutral, Some(theme::ICON_TIMER));
        theme::button(h, "Modo estudio", ID_TRANS_STUDIO, Style::Toggle, None);
        theme::button(h, "Pasar a directo", ID_TRANS_GO, Style::Primary, Some(theme::ICON_GO));
    }

    /// Lo que dicen los botones según la configuración y el modo estudio.
    pub(super) fn update_transition_buttons(&self) {
        let cfg = self.engine.config();
        let kind = item(self.hwnd, ID_TRANS_KIND);
        let arrow = |d: Direction| match d {
            Direction::Left => "←",
            Direction::Right => "→",
            Direction::Up => "↑",
            Direction::Down => "↓",
        };
        let dir = if cfg.video.transition.has_direction() { format!(" {}", arrow(cfg.video.transition_dir)) } else { String::new() };
        set_text(kind, &format!("{}{dir}", cfg.video.transition.label()));
        let time = item(self.hwnd, ID_TRANS_TIME);
        set_text(time, &time_label(&cfg));
        let studio = self.engine.studio_mode();
        let toggle = item(self.hwnd, ID_TRANS_STUDIO);
        if theme::is_on(toggle) != studio {
            theme::set_on(toggle, studio);
            unsafe {
                let _ = InvalidateRect(Some(toggle), None, false);
            }
        }
        unsafe {
            let _ = EnableWindow(time, cfg.video.transition != TransitionKind::Cut);
            let _ = EnableWindow(item(self.hwnd, ID_TRANS_GO), studio);
        }
    }

    pub(super) fn on_transition_button(&mut self, id: i32) -> Result<()> {
        let r = {
            let mut r = RECT::default();
            unsafe {
                let _ = GetWindowRect(item(self.hwnd, id), &mut r);
            }
            r
        };
        match id {
            ID_TRANS_KIND => self.transition_kind_menu((r.left, r.bottom + self.px(2)))?,
            ID_TRANS_TIME => {
                if self.engine.config().video.transition == TransitionKind::Stinger {
                    self.ask_stinger()?;
                } else {
                    self.ask_transition_time()?;
                }
            }
            ID_TRANS_STUDIO => self.engine.set_studio_mode(!self.engine.studio_mode())?,
            ID_TRANS_GO => self.engine.studio_transition()?,
            _ => {}
        }
        self.update_transition_buttons();
        Ok(())
    }

    /// Tipo de transición y, en las que se mueven, hacia dónde.
    fn transition_kind_menu(&mut self, at: (i32, i32)) -> Result<()> {
        let cfg = self.engine.config();
        let (tk, td) = (cfg.video.transition, cfg.video.transition_dir);
        let menu = unsafe { CreatePopupMenu() }.unwrap_or_default();
        for (i, k) in TransitionKind::ALL.iter().enumerate() {
            menu_add(menu, MENU_TRANS_KIND + i as u32, k.label(), true);
            if *k == tk {
                unsafe {
                    let _ = CheckMenuItem(menu, MENU_TRANS_KIND + i as u32, MF_CHECKED.0);
                }
            }
        }
        if tk.has_direction() {
            menu_sep(menu);
            for (i, d) in Direction::ALL.iter().enumerate() {
                menu_add(menu, MENU_TRANS_DIR + i as u32, d.label(), true);
                if *d == td {
                    unsafe {
                        let _ = CheckMenuItem(menu, MENU_TRANS_DIR + i as u32, MF_CHECKED.0);
                    }
                }
            }
        }
        let cmd = popup(self.hwnd, menu, at);
        self.on_transition_cmd(cmd)
    }

    /// El «⋯» de la cabecera: lo que no está a la vista.
    pub(super) fn transition_more_menu(&mut self, at: (i32, i32)) {
        let cfg = self.engine.config();
        let tk = cfg.video.transition;
        let menu = unsafe { CreatePopupMenu() }.unwrap_or_default();
        menu_add(menu, MENU_TRANS_TIME, &format!("Duración… ({} ms)", cfg.video.transition_ms), tk.animated());
        let stinger_name = cfg.video.stinger.as_ref().and_then(|s| std::path::Path::new(&s.path).file_name()).map(|n| format!(" ({})", n.to_string_lossy())).unwrap_or_default();
        menu_add(menu, MENU_STINGER, &format!("Vídeo del stinger y punto de corte…{stinger_name}"), true);
        menu_sep(menu);
        let go_keys = self.hotkey_for(&crate::hotkeys::HotkeyAction::Transition);
        menu_add(menu, MENU_STUDIO_HOTKEY, &format!("Atajo para pasar a directo…{}", go_keys.map(|k| format!(" ({k})")).unwrap_or_default()), true);
        let cmd = popup(self.hwnd, menu, at);
        if let Err(e) = self.on_transition_cmd(cmd) {
            message_box(self.hwnd, &format!("{e:#}"));
        }
        self.update_transition_buttons();
    }

    fn on_transition_cmd(&mut self, cmd: u32) -> Result<()> {
        match cmd {
            0 => {}
            MENU_TRANS_TIME => self.ask_transition_time()?,
            MENU_STINGER => self.ask_stinger()?,
            MENU_STUDIO_HOTKEY => self.ask_hotkey(crate::hotkeys::HotkeyAction::Transition)?,
            _ if (MENU_TRANS_KIND..MENU_TRANS_KIND + TransitionKind::ALL.len() as u32).contains(&cmd) => {
                let kind = TransitionKind::ALL[(cmd - MENU_TRANS_KIND) as usize];
                // Un stinger sin vídeo: se pide antes de elegirlo.
                if kind == TransitionKind::Stinger && self.engine.config().video.stinger.is_none() {
                    self.ask_stinger()?;
                    if self.engine.config().video.stinger.is_none() {
                        return Ok(());
                    }
                }
                self.edit(|c| {
                    c.video.transition = kind;
                    // Volver de «corte» con duración 0 no haría nada: se pone la de OBS.
                    if kind.animated() && c.video.transition_ms == 0 {
                        c.video.transition_ms = 300;
                    }
                    Ok(())
                })?;
            }
            _ if (MENU_TRANS_DIR..MENU_TRANS_DIR + Direction::ALL.len() as u32).contains(&cmd) => {
                let dir = Direction::ALL[(cmd - MENU_TRANS_DIR) as usize];
                self.edit(|c| {
                    c.video.transition_dir = dir;
                    Ok(())
                })?;
            }
            _ => {}
        }
        Ok(())
    }

    fn ask_transition_time(&mut self) -> Result<()> {
        let cfg = self.engine.config();
        let Some(v) =
            self.ask("Transición", "Duración de la transición al cambiar de escena, en milisegundos (0 = corte seco, máximo 5000):", &cfg.video.transition_ms.to_string())
        else {
            return Ok(());
        };
        let ms: u32 = v.trim_end_matches("ms").trim().parse().map_err(|_| anyhow::anyhow!("«{v}» no es un número de milisegundos"))?;
        self.edit(|c| {
            c.video.transition_ms = ms.min(5000);
            Ok(())
        })
    }

    /// Elegir el vídeo del stinger, su duración y cuándo cambia la escena.
    fn ask_stinger(&mut self) -> Result<()> {
        const VIDEO: &str = "Vídeo\0*.mp4;*.mov;*.webm;*.mkv;*.avi;*.wmv\0Todos\0*.*\0\0";
        let Some(path) = pick_file(self.hwnd, VIDEO) else { return Ok(()) };
        let cfg = self.engine.config();
        let now = cfg.video.stinger.as_ref().map_or(cfg.video.transition_ms.max(1000) / 2, |s| s.cut_ms);
        let total = if cfg.video.transition_ms >= 500 { cfg.video.transition_ms } else { 1500 };
        let Some(v) = self.ask(
            "Stinger",
            "Duración de la transición (lo que dura el vídeo) y punto de corte, en ms: cuándo cambia la escena por debajo, normalmente cuando el vídeo tapa toda la pantalla:",
            &format!("{total}, {now}"),
        ) else {
            return Ok(());
        };
        let n = parse_numbers(&v, 2).ok_or_else(|| anyhow::anyhow!("escribe dos números, por ejemplo 1500, 700"))?;
        let total = (n[0] as u32).clamp(300, 5000);
        let cut = (n[1] as u32).min(total);
        self.edit(|c| {
            c.video.stinger = Some(crate::config::Stinger { path: path.clone(), cut_ms: cut });
            c.video.transition = TransitionKind::Stinger;
            c.video.transition_ms = total;
            Ok(())
        })
    }
}
