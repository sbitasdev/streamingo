//! Autoactualización: buscar versiones nuevas en segundo plano y traerlas.

use super::*;

pub(super) const UPDATE_EVERY: std::time::Duration = std::time::Duration::from_secs(6 * 3600);

impl App {
    /// Se llama en cada tick: comprueba de vez en cuando, muestra el botón y reinicia
    /// cuando la versión nueva está compilada (nunca en directo ni grabando).
    pub(super) fn poll_update(&mut self) {
        if self.last_update_check.elapsed() >= UPDATE_EVERY && matches!(*self.update.lock(), UpdateState::Idle | UpdateState::Failed(_)) {
            self.last_update_check = Instant::now();
            if crate::update::channel().is_some() {
                *self.update.lock() = UpdateState::Checking;
                let state = self.update.clone();
                let _ = std::thread::Builder::new().name("buscar actualización".into()).spawn(move || {
                    let next = match crate::update::check() {
                        Ok(Some(tag)) => UpdateState::Available(tag),
                        Ok(None) => UpdateState::Idle,
                        Err(e) => {
                            // Sin remoto o sin red: no es asunto del usuario ahora mismo.
                            log::debug!("actualización: {e:#}");
                            UpdateState::Idle
                        }
                    };
                    *state.lock() = next;
                });
            }
        }
        let state = self.update.lock().clone();
        let button = item(self.hwnd, ID_UPDATE);
        let (show, label) = match &state {
            UpdateState::Available(tag) => (true, format!("Actualizar a {tag}")),
            UpdateState::Working(_) => (true, "Actualizando…".to_owned()),
            _ => (false, String::new()),
        };
        let visible = unsafe { IsWindowVisible(button) }.as_bool();
        if show != visible {
            unsafe {
                let _ = ShowWindow(button, if show { SW_SHOW } else { SW_HIDE });
            }
            self.layout();
        }
        if show && get_text(button) != label {
            set_text(button, &label);
            unsafe {
                let _ = EnableWindow(button, matches!(state, UpdateState::Available(_)));
            }
        }
        if let UpdateState::Ready(_, exe) = state
            && !self.engine.is_streaming()
            && !self.engine.is_recording()
            && self.relaunch.is_none()
        {
            self.relaunch = Some(exe);
            unsafe {
                let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
    }

    pub(super) fn start_update(&mut self) {
        let UpdateState::Available(tag) = self.update.lock().clone() else { return };
        if self.engine.is_streaming() || self.engine.is_recording() {
            message_box(self.hwnd, "Termina la emisión y la grabación antes de actualizar.");
            return;
        }
        let q = wide(&format!(
            "¿Actualizar Streamingo de {} a {tag}?\n\nSe descarga y se compila en segundo plano (unos minutos); mientras tanto puedes seguir usándolo. Al terminar, Streamingo se reinicia solo.",
            crate::update::CURRENT
        ));
        if unsafe { MessageBoxW(Some(self.hwnd), &q, w!("Streamingo"), MB_YESNO | MB_ICONQUESTION) } != IDYES {
            return;
        }
        *self.update.lock() = UpdateState::Working("empezando…".into());
        let state = self.update.clone();
        let _ = std::thread::Builder::new().name("actualizar".into()).spawn(move || {
            let progress = |m: &str| *state.lock() = UpdateState::Working(m.to_owned());
            let next = match crate::update::apply(&tag, &progress) {
                Ok(exe) => UpdateState::Ready(tag, exe),
                Err(e) => {
                    log::error!("actualización: {e:#}");
                    UpdateState::Failed(format!("{e:#}").lines().next().unwrap_or("error").to_owned())
                }
            };
            *state.lock() = next;
        });
    }
}
