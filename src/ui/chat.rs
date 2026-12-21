//! Panel de chat: líneas recibidas, caja de escribir y su menú.

use super::*;

const CHAT_LINES: usize = 300;
const MENU_CHAT_TWITCH: u32 = 3300;
const MENU_CHAT_KICK: u32 = 3301;
const MENU_CHAT_CLEAR: u32 = 3302;
const MENU_CHAT_LOGIN_TWITCH: u32 = 3303;
const MENU_CHAT_LOGIN_KICK: u32 = 3304;
const MENU_CHAT_LOGOUT_TWITCH: u32 = 3305;
const MENU_CHAT_LOGOUT_KICK: u32 = 3306;
const MENU_CHAT_TO_BOTH: u32 = 3307;
const MENU_CHAT_TO_TWITCH: u32 = 3308;
const MENU_CHAT_TO_KICK: u32 = 3309;
const MENU_CHAT_APPS: u32 = 3310;
const MENU_CHAT_ALERTS: u32 = 3311;

/// Nombre de canal a partir de lo que escribe el usuario: «sbitas», «@Sbitas» o la dirección
/// entera (twitch.tv/sbitas, https://kick.com/sbitas). Vacío = quitar el canal.
fn channel_name(input: &str) -> std::result::Result<Option<String>, String> {
    let t = input.trim().trim_end_matches('/');
    let t = t.rsplit('/').next().unwrap_or(t).trim_start_matches('@').to_lowercase();
    if t.is_empty() {
        return Ok(None);
    }
    if t.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        Ok(Some(t))
    } else {
        Err(format!("«{}» no parece un nombre de canal: usa solo letras, números, - y _.", input.trim()))
    }
}

/// Una alerta contada en el panel de chat.
fn alert_text(event: &str, user: &str, meta: &serde_json::Value) -> String {
    let n = |k: &str| meta[k].as_u64().unwrap_or(0);
    match event {
        "new_follower" => format!("{user} te sigue"),
        "new_subscriber" => format!("{user} se ha suscrito"),
        "resub" => format!("{user} sigue suscrito ({} meses)", n("cumulativeMonths")),
        "subscription_gift" => format!("{user} regala {} sub(s)", n("total").max(1)),
        "cheer" => format!("{user}: {} bits", n("bits")),
        "gift" => format!("{user}: {} Kicks", n("amount")),
        "raid" => format!("raid de {user} con {} espectadores", n("viewers")),
        other => format!("{user}: {other}"),
    }
}

impl App {
    fn add_chat_line(&self, line: &str) {
        let list = item(self.hwnd, ID_CHAT);
        *self.chat_pending.borrow_mut() = line.to_owned();
        let t = wide(line);
        unsafe {
            SendMessageW(list, LB_ADDSTRING, None, Some(LPARAM(t.as_ptr() as isize)));
        }
    }

    pub(super) fn remeasure_chat(&self) {
        let list = item(self.hwnd, ID_CHAT);
        let n = unsafe { SendMessageW(list, LB_GETCOUNT, None, None) }.0.max(0) as usize;
        let lines: Vec<String> = (0..n).map(|i| list_text(list, i)).collect();
        unsafe {
            SendMessageW(list, WM_SETREDRAW, Some(WPARAM(0)), None);
            SendMessageW(list, LB_RESETCONTENT, None, None);
        }
        for l in &lines {
            self.add_chat_line(l);
        }
        unsafe {
            SendMessageW(list, LB_SETTOPINDEX, Some(WPARAM(n.saturating_sub(1))), None);
            SendMessageW(list, WM_SETREDRAW, Some(WPARAM(1)), None);
            let _ = InvalidateRect(Some(list), None, true);
        }
    }

    pub(super) fn pump_chat(&mut self) {
        let list = item(self.hwnd, ID_CHAT);
        let mut added = false;
        // Lo que llega del chat va también al chat en pantalla; los avisos de escribir, no.
        let mut events: Vec<(crate::chat::ChatEvent, bool)> = Vec::new();
        if let Some(chat) = &self.chat {
            events.extend(chat.rx.try_iter().map(|e| (e, true)));
        }
        events.extend(self.chat_out.rx.try_iter().map(|e| (e, false)));
        for (ev, publish) in events {
            use crate::chat::{ChatEvent, Platform};
            // Las alertas (también los seguidores de Twitch, que llegan por la sesión) van siempre.
            if (publish || matches!(ev, ChatEvent::Alert { .. }))
                && let Some(o) = &self.overlay
            {
                o.publish(&ev);
            }
            let tag = |p: Platform| if p == Platform::Twitch { "Twitch" } else { "Kick" };
            let line = match ev {
                ChatEvent::Message { platform, user, color, text, .. } => theme::chat_encode(if platform == Platform::Twitch { 'T' } else { 'K' }, color.as_deref(), &user, &text),
                ChatEvent::Status { platform, text } => theme::chat_encode('S', None, "", &format!("{} {text}", tag(platform))),
                ChatEvent::Alert { platform, event, user, meta, .. } => theme::chat_encode('S', None, "", &format!("★ {} {}", tag(platform), alert_text(&event, &user, &meta))),
            };
            self.add_chat_line(&line);
            unsafe {
                if SendMessageW(list, LB_GETCOUNT, None, None).0 as usize > CHAT_LINES {
                    SendMessageW(list, LB_DELETESTRING, Some(WPARAM(0)), None);
                }
            }
            added = true;
        }
        if added {
            unsafe {
                let n = SendMessageW(list, LB_GETCOUNT, None, None).0;
                SendMessageW(list, LB_SETTOPINDEX, Some(WPARAM((n - 1).max(0) as usize)), None);
            }
        }
    }

    /// Menú pequeño de los botones de emitir y grabar.
    /// Clic derecho en el chat: canales de Twitch y Kick, y vaciar la lista.
    pub(super) fn chat_menu(&mut self, at: (i32, i32)) {
        let cfg = self.engine.config().chat.clone();
        let shown = |c: &Option<String>| c.as_deref().map_or("sin poner".to_owned(), str::to_owned);
        let cmd = unsafe {
            let menu = CreatePopupMenu().unwrap_or_default();
            menu_add(menu, MENU_CHAT_TWITCH, &format!("Canal de Twitch… ({})", shown(&cfg.twitch)), true);
            menu_add(menu, MENU_CHAT_KICK, &format!("Canal de Kick… ({})", shown(&cfg.kick)), true);
            menu_sep(menu);
            use crate::chat::Platform;
            if self.chat_out.is_logged(Platform::Twitch) {
                menu_add(menu, MENU_CHAT_LOGOUT_TWITCH, "Cerrar sesión en Twitch", true);
            } else {
                menu_add(menu, MENU_CHAT_LOGIN_TWITCH, "Iniciar sesión en Twitch para escribir…", true);
            }
            if self.chat_out.is_logged(Platform::Kick) {
                menu_add(menu, MENU_CHAT_LOGOUT_KICK, "Cerrar sesión en Kick", true);
            } else {
                menu_add(menu, MENU_CHAT_LOGIN_KICK, "Iniciar sesión en Kick para escribir…", true);
            }
            let to = CreatePopupMenu().unwrap_or_default();
            menu_add(to, MENU_CHAT_TO_BOTH, "Twitch y Kick", true);
            menu_add(to, MENU_CHAT_TO_TWITCH, "Solo Twitch", true);
            menu_add(to, MENU_CHAT_TO_KICK, "Solo Kick", true);
            let checked = match cfg.send_to.as_str() {
                "twitch" => MENU_CHAT_TO_TWITCH,
                "kick" => MENU_CHAT_TO_KICK,
                _ => MENU_CHAT_TO_BOTH,
            };
            let _ = CheckMenuRadioItem(to, MENU_CHAT_TO_BOTH, MENU_CHAT_TO_KICK, checked, MF_BYCOMMAND.0);
            menu_sub(menu, to, "Escribir en");
            menu_add(menu, MENU_CHAT_APPS, "Cambiar las aplicaciones de Twitch y Kick…", true);
            menu_sep(menu);
            menu_add(menu, MENU_CHAT_ALERTS, "Alertas en pantalla…", true);
            menu_sep(menu);
            menu_add(menu, MENU_CHAT_CLEAR, "Vaciar el chat", true);
            popup(self.hwnd, menu, at)
        };
        match cmd {
            MENU_CHAT_LOGIN_TWITCH => return self.login_chat(crate::chat::Platform::Twitch, false),
            MENU_CHAT_LOGIN_KICK => return self.login_chat(crate::chat::Platform::Kick, false),
            MENU_CHAT_APPS => return self.chat_apps(),
            MENU_CHAT_ALERTS => return self.alerts_menu(at),
            MENU_CHAT_LOGOUT_TWITCH => return self.chat_out.send(crate::chat_send::Command::Logout(crate::chat::Platform::Twitch)),
            MENU_CHAT_LOGOUT_KICK => return self.chat_out.send(crate::chat_send::Command::Logout(crate::chat::Platform::Kick)),
            MENU_CHAT_TO_BOTH | MENU_CHAT_TO_TWITCH | MENU_CHAT_TO_KICK => {
                let to = match cmd {
                    MENU_CHAT_TO_TWITCH => "twitch",
                    MENU_CHAT_TO_KICK => "kick",
                    _ => "ambos",
                };
                if let Err(e) = self.engine.update_config(|c| c.chat.send_to = to.into()) {
                    message_box(self.hwnd, &format!("{e:#}"));
                }
                return;
            }
            _ => {}
        }
        let platform = match cmd {
            MENU_CHAT_TWITCH => "Twitch",
            MENU_CHAT_KICK => "Kick",
            MENU_CHAT_CLEAR => {
                unsafe {
                    SendMessageW(item(self.hwnd, ID_CHAT), LB_RESETCONTENT, None, None);
                }
                return;
            }
            _ => return,
        };
        let current = if cmd == MENU_CHAT_TWITCH { &cfg.twitch } else { &cfg.kick };
        let Some(answer) = prompt(
            self.hwnd,
            self.font,
            self.scale,
            &format!("Chat de {platform}"),
            &format!("Tu canal de {platform} (el nombre o la dirección; vacío para quitarlo):"),
            current.as_deref().unwrap_or(""),
        ) else {
            return;
        };
        let channel = match channel_name(&answer) {
            Ok(c) => c,
            Err(e) => return message_box(self.hwnd, &e),
        };
        let result = self.engine.update_config(|c| {
            if cmd == MENU_CHAT_TWITCH {
                c.chat.twitch = channel.clone();
            } else {
                c.chat.kick = channel.clone();
            }
        });
        if let Err(e) = result {
            return message_box(self.hwnd, &format!("{e:#}"));
        }
        // Se reconecta con los canales nuevos (el anterior se para al soltarlo).
        self.chat = None;
        self.chat = crate::chat::start(&self.engine.config().chat);
        self.chat_out.send(crate::chat_send::Command::Config(self.engine.config().chat));
        let note = match &channel {
            Some(c) => format!("Conectando al chat de {platform} ({c})…"),
            None => format!("Chat de {platform} quitado."),
        };
        self.add_chat_line(&theme::chat_encode('S', None, "", &note));
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn chat_note(&self, text: &str) {
        self.add_chat_line(&theme::chat_encode('S', None, "", text));
        let list = item(self.hwnd, ID_CHAT);
        unsafe {
            let n = SendMessageW(list, LB_GETCOUNT, None, None).0;
            SendMessageW(list, LB_SETTOPINDEX, Some(WPARAM((n - 1).max(0) as usize)), None);
        }
    }

    /// Intro en la caja del chat.
    pub(super) fn send_chat(&mut self) {
        use crate::chat::Platform;
        let input = item(self.hwnd, ID_CHAT_INPUT);
        let text = get_text(input);
        if text.trim().is_empty() {
            return;
        }
        let msg = match crate::chat_send::check_message(&text) {
            Ok(m) => m,
            Err(e) => return self.chat_note(&format!("{e:#}")),
        };
        let cfg = self.engine.config().chat;
        let want = match cfg.send_to.as_str() {
            "twitch" => vec![Platform::Twitch],
            "kick" => vec![Platform::Kick],
            _ => vec![Platform::Twitch, Platform::Kick],
        };
        let logged = self.chat_out.logged.lock().clone();
        let to: Vec<Platform> = want.into_iter().filter(|p| logged.contains(p)).collect();
        if to.is_empty() {
            return self.chat_note("Para escribir, inicia sesión: clic derecho en el chat → Iniciar sesión en Twitch o en Kick.");
        }
        self.chat_out.send(crate::chat_send::Command::Send { to, text: msg });
        set_text(input, "");
    }

    /// Pide lo que falte (client id; en Kick también la clave secreta) e inicia sesión.
    /// Con `ask_all`, vuelve a preguntarlo todo (para cambiar de aplicación).
    fn login_chat(&mut self, platform: crate::chat::Platform, ask_all: bool) {
        use crate::chat::Platform;
        let cfg = self.engine.config().chat;
        let redirect = crate::chat_send::kick_redirect(cfg.kick_redirect_port);
        let (current, label) = match platform {
            Platform::Twitch => (
                cfg.twitch_client_id.clone(),
                "Para escribir en Twitch hace falta una aplicación tuya (se hace una vez):\n\
                 1. Entra en dev.twitch.tv/console → Aplicaciones → Registrar tu aplicación.\n\
                 2. Nombre: el que quieras. URL de redirección: http://localhost. Categoría: Chat Bot.\n\
                 3. Tipo de cliente: Público. Guarda y copia aquí su «ID de cliente»:"
                    .to_owned(),
            ),
            Platform::Kick => (
                cfg.kick_client_id.clone(),
                format!(
                    "Para escribir en Kick hace falta una aplicación tuya (se hace una vez; pide 2FA):\n\
                     1. Entra en kick.com/settings/developer y crea una aplicación.\n\
                     2. Dirección de vuelta (redirect URL): {redirect}\n\
                     3. Permisos: leer usuario, leer canal y escribir en el chat. Copia aquí su «Client ID»:"
                ),
            ),
        };
        let _client_id = match (&current, ask_all) {
            (Some(id), false) => id.clone(),
            _ => {
                let Some(v) = prompt(self.hwnd, self.font, self.scale, &format!("Escribir en {platform:?}"), &label, current.as_deref().unwrap_or("")) else { return };
                let v = v.trim().to_owned();
                if v.is_empty() || !v.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
                    return message_box(self.hwnd, "Ese «client id» no parece válido (solo letras, números, - y _).");
                }
                let result = self.engine.update_config(|c| match platform {
                    Platform::Twitch => c.chat.twitch_client_id = Some(v.clone()),
                    Platform::Kick => c.chat.kick_client_id = Some(v.clone()),
                });
                if let Err(e) = result {
                    return message_box(self.hwnd, &format!("{e:#}"));
                }
                v
            }
        };
        self.chat_out.send(crate::chat_send::Command::Config(self.engine.config().chat));
        match platform {
            Platform::Twitch => self.chat_out.send(crate::chat_send::Command::LoginTwitch),
            Platform::Kick => {
                let has_secret = Secrets::load().map(|s| s.has(crate::chat_send::KEY_KICK_SECRET)).unwrap_or(false);
                let secret = if has_secret && !ask_all {
                    None
                } else {
                    let label = "La «Client Secret» de tu aplicación de Kick (se guarda cifrada con tu usuario de Windows):";
                    let Some(v) = prompt_ex(self.hwnd, self.font, self.scale, "Escribir en Kick", label, "", true) else { return };
                    if v.trim().is_empty() {
                        return message_box(self.hwnd, "La clave secreta está vacía.");
                    }
                    Some(v.trim().to_owned())
                };
                self.chat_out.send(crate::chat_send::Command::LoginKick { secret });
            }
        }
        self.chat_note(&format!("{platform:?}: iniciando sesión…"));
    }

    /// Cambiar el client id (y la clave de Kick) de las aplicaciones.
    fn chat_apps(&mut self) {
        let choice = unsafe { MessageBoxW(Some(self.hwnd), &tw("¿Cambiar la aplicación de Twitch? (No = la de Kick)"), w!("Streamingo"), MB_YESNOCANCEL | MB_ICONQUESTION) };
        match choice {
            IDYES => self.login_chat(crate::chat::Platform::Twitch, true),
            IDNO => self.login_chat(crate::chat::Platform::Kick, true),
            _ => {}
        }
    }
}

/// Intro en la caja del chat: se envía (sin el pitido de Windows).
pub(super) unsafe extern "system" fn chat_input_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM, _id: usize, _data: usize) -> LRESULT {
    unsafe {
        match msg {
            WM_KEYDOWN if wp.0 == 0x0D => {
                if let Ok(parent) = GetParent(h) {
                    let _ = PostMessageW(Some(parent), WM_COMMAND, WPARAM(ID_CHAT_SEND as usize), LPARAM(0));
                }
                LRESULT(0)
            }
            WM_CHAR if wp.0 == 13 || wp.0 == 10 => LRESULT(0),
            _ => windows::Win32::UI::Shell::DefSubclassProc(h, msg, wp, lp),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nombres_de_canal() {
        assert_eq!(channel_name(" Sbitas "), Ok(Some("sbitas".into())));
        assert_eq!(channel_name("@Sbitas"), Ok(Some("sbitas".into())));
        assert_eq!(channel_name("https://www.twitch.tv/sbitas/"), Ok(Some("sbitas".into())));
        assert_eq!(channel_name("kick.com/sbitas"), Ok(Some("sbitas".into())));
        assert_eq!(channel_name("  "), Ok(None));
        assert!(channel_name("mi canal").is_err());
    }
}
