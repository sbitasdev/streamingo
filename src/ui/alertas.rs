//! Menú de las alertas en pantalla: añadirlas a la escena, probarlas y cambiar cada tipo
//! (activada, texto, imagen, sonido, volumen, duración y mínimo) sin tocar el JSON.

use super::*;
use crate::alerts::{AlertKind, AlertStyle, AlertsConfig, MAX_DURATION_MS, MIN_DURATION_MS};

const MENU_ALERTS_ADD: u32 = 4200;
const MENU_ALERTS_TEST_ALL: u32 = 4201;
const MENU_ALERTS_GAP: u32 = 4202;
const MENU_ALERTS_CLEAR: u32 = 4203;
const MENU_ALERTS_RESET: u32 = 4204;
/// 4220–4359: 20 por tipo (ver `KIND_*`).
const MENU_ALERTS_KIND: u32 = 4220;
const KIND_STEP: u32 = 20;
const KIND_ENABLED: u32 = 0;
const KIND_TEST: u32 = 1;
const KIND_TEXT: u32 = 2;
const KIND_IMAGE: u32 = 3;
const KIND_IMAGE_URL: u32 = 4;
const KIND_IMAGE_CLEAR: u32 = 5;
const KIND_SOUND: u32 = 6;
const KIND_SOUND_URL: u32 = 7;
const KIND_SOUND_CLEAR: u32 = 8;
const KIND_VOLUME: u32 = 9;
const KIND_DURATION: u32 = 10;
const KIND_MIN: u32 = 11;
const KIND_RESET: u32 = 12;

const IMAGE_FILTER: &str = "Imágenes, GIF y vídeos\0*.gif;*.png;*.jpg;*.jpeg;*.webp;*.apng;*.svg;*.webm;*.mp4\0Todos\0*.*\0\0";
const SOUND_FILTER: &str = "Sonidos\0*.mp3;*.ogg;*.wav;*.m4a;*.aac;*.flac;*.opus\0Todos\0*.*\0\0";
/// Huecos que se pueden poner en el texto de una alerta.
const HOLES_ES: &str = "{usuario}, {meses}, {cantidad}, {espectadores}, {mensaje}, {plataforma}";
const HOLES_EN: &str = "{user}, {months}, {amount}, {viewers}, {message}, {platform}";

/// Nombre de un archivo o dirección, corto, para el menú.
fn media_label(v: &Option<String>, default: &str) -> String {
    match v.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(p) => short(p.rsplit(['\\', '/']).find(|s| !s.is_empty()).unwrap_or(p), 30),
        None => crate::i18n::t(default).into_owned(),
    }
}

/// «2,5» o «2.5» segundos → milisegundos.
fn parse_secs(s: &str) -> Option<u32> {
    let v: f32 = s.trim().trim_end_matches('s').trim().replace(',', ".").parse().ok()?;
    (v.is_finite() && v >= 0.0).then(|| (v * 1000.0).round() as u32)
}

fn secs_text(ms: u32) -> String {
    let s = format!("{}", ms as f32 / 1000.0);
    if crate::i18n::is_english() { s } else { s.replace('.', ",") }
}

impl App {
    /// La configuración de las alertas al servidor local (cada vuelta: solo cuesta si cambió).
    pub(super) fn sync_alerts(&self) {
        if let Some(o) = &self.overlay {
            o.set_alerts(&self.engine.alerts_config());
        }
    }

    fn set_alert(&self, f: impl FnOnce(&mut AlertsConfig)) -> Result<()> {
        self.engine.update_config(|c| f(&mut c.alerts))?;
        self.sync_alerts();
        Ok(())
    }

    /// Añade a la escena la fuente web de las alertas (todo el lienzo, sin tapar nada: el
    /// fondo es transparente).
    pub(super) fn add_alerts_source(&mut self) -> Result<()> {
        let Some(o) = &self.overlay else { return Ok(()) };
        let url = o.alerts_url();
        let scene = self.engine.config().current_scene;
        let canvas = self.engine.edit_canvas_size();
        let kind = SourceKind::Web { url, width: canvas.0, height: canvas.1, css: None, shutdown: false };
        let rect = (0.0, 0.0, canvas.0 as f32, canvas.1 as f32);
        self.edit(|c| editor::add_source(c, &scene, SourceConfig { name: "Alertas en pantalla".into(), kind, delay_ms: 0 }, rect))?;
        let n = self.engine.config().scene(&scene).map_or(0, |s| s.items.len());
        self.select_item(n.checked_sub(1));
        self.refresh_lists();
        self.flash("Alertas añadidas: prueba una desde el menú Alertas");
        Ok(())
    }

    /// El menú de las alertas.
    pub(super) fn alerts_menu(&mut self, at: (i32, i32)) {
        let cfg = self.engine.alerts_config();
        let has_overlay = self.overlay.is_some();
        let cmd = unsafe {
            let menu = CreatePopupMenu().unwrap_or_default();
            menu_add(menu, MENU_ALERTS_ADD, "Añadir las alertas a la escena", has_overlay);
            menu_add(menu, MENU_ALERTS_TEST_ALL, "Probar todas las alertas", has_overlay);
            menu_sep(menu);
            for (i, k) in AlertKind::ALL.iter().enumerate() {
                let st = cfg.style(*k);
                let base = MENU_ALERTS_KIND + i as u32 * KIND_STEP;
                let sm = CreatePopupMenu().unwrap_or_default();
                menu_add(sm, base + KIND_TEST, "Probar alerta", has_overlay);
                menu_add(sm, base + KIND_ENABLED, "Activada", true);
                if st.enabled {
                    let _ = CheckMenuItem(sm, base + KIND_ENABLED, MF_CHECKED.0);
                }
                menu_sep(sm);
                menu_add(sm, base + KIND_TEXT, &format!("Texto… ({})", short(&self.alert_template(*k, st), 40)), true);
                menu_add(sm, base + KIND_IMAGE, &format!("Imagen o GIF… ({})", media_label(&st.image, "dibujo de serie")), true);
                menu_add(sm, base + KIND_IMAGE_URL, "Imagen o GIF de internet…", true);
                menu_add(sm, base + KIND_IMAGE_CLEAR, "Volver al dibujo de serie", st.image.is_some());
                menu_add(sm, base + KIND_SOUND, &format!("Sonido… ({})", media_label(&st.sound, "campanita de serie")), true);
                menu_add(sm, base + KIND_SOUND_URL, "Sonido de internet…", true);
                menu_add(sm, base + KIND_SOUND_CLEAR, "Volver a la campanita de serie", st.sound.is_some());
                menu_add(sm, base + KIND_VOLUME, &format!("Volumen… ({} %)", st.volume), true);
                menu_add(sm, base + KIND_DURATION, &format!("Duración… ({} s)", secs_text(st.duration_ms)), true);
                if let Some(what) = k.amount_name() {
                    menu_add(sm, base + KIND_MIN, &format!("Mínimo de {}… ({})", crate::i18n::t(what), st.min_amount), true);
                }
                menu_sep(sm);
                menu_add(sm, base + KIND_RESET, "Volver a lo de serie", *st != AlertsConfig::default().style(*k).clone());
                let label = if st.enabled { k.label().to_owned() } else { format!("{} (apagada)", crate::i18n::t(k.label())) };
                menu_sub(menu, sm, &label);
            }
            menu_sep(menu);
            menu_add(menu, MENU_ALERTS_GAP, &format!("Pausa entre alertas… ({} s)", secs_text(cfg.gap_ms)), true);
            menu_add(menu, MENU_ALERTS_CLEAR, "Vaciar la cola de alertas", has_overlay);
            menu_add(menu, MENU_ALERTS_RESET, "Volver a las alertas de serie", !cfg.is_default());
            popup(self.hwnd, menu, at)
        };
        if let Err(e) = self.alerts_command(cmd, &cfg) {
            message_box(self.hwnd, &format!("{e:#}"));
        }
    }

    /// El texto que sale ahora para ese tipo (el propio o el de serie).
    fn alert_template(&self, k: AlertKind, st: &AlertStyle) -> String {
        st.text.clone().filter(|t| !t.trim().is_empty()).unwrap_or_else(|| k.default_text(crate::i18n::is_english()).to_owned())
    }

    fn alerts_command(&mut self, cmd: u32, cfg: &AlertsConfig) -> Result<()> {
        match cmd {
            0 => {}
            MENU_ALERTS_ADD => self.add_alerts_source()?,
            MENU_ALERTS_TEST_ALL => {
                if let Some(o) = &self.overlay {
                    for k in AlertKind::ALL {
                        o.test_alert(k);
                    }
                }
            }
            MENU_ALERTS_CLEAR => {
                if let Some(o) = &self.overlay {
                    o.clear_alerts();
                }
            }
            MENU_ALERTS_RESET => self.set_alert(|a| *a = AlertsConfig::default())?,
            MENU_ALERTS_GAP => {
                let Some(v) = self.ask("Alertas", "Segundos de pausa entre una alerta y la siguiente (0–10):", &secs_text(cfg.gap_ms)) else { return Ok(()) };
                let ms = parse_secs(&v).filter(|ms| *ms <= 10_000).ok_or_else(|| anyhow::anyhow!("pon un número de segundos entre 0 y 10"))?;
                self.set_alert(|a| a.gap_ms = ms)?;
            }
            c if (MENU_ALERTS_KIND..MENU_ALERTS_KIND + KIND_STEP * AlertKind::ALL.len() as u32).contains(&c) => {
                let k = AlertKind::ALL[((c - MENU_ALERTS_KIND) / KIND_STEP) as usize];
                self.alert_kind_command(k, (c - MENU_ALERTS_KIND) % KIND_STEP, cfg.style(k))?;
            }
            _ => {}
        }
        Ok(())
    }

    fn alert_kind_command(&mut self, k: AlertKind, action: u32, st: &AlertStyle) -> Result<()> {
        let title = format!("Alerta: {}", crate::i18n::t(k.label()));
        match action {
            KIND_TEST => {
                if let Some(o) = &self.overlay {
                    o.test_alert(k);
                }
            }
            KIND_ENABLED => self.set_alert(|a| a.style_mut(k).enabled = !st.enabled)?,
            KIND_TEXT => {
                let english = crate::i18n::is_english();
                let label = format!("Texto de la alerta. Huecos: {}. Vacío = el de serie:", if english { HOLES_EN } else { HOLES_ES });
                let Some(v) = prompt(self.hwnd, self.font, self.scale, &title, &label, &self.alert_template(k, st)) else { return Ok(()) };
                let v = v.trim().to_owned();
                let text = (!v.is_empty() && v != k.default_text(english)).then_some(v);
                self.set_alert(|a| a.style_mut(k).text = text)?;
            }
            KIND_IMAGE => {
                let Some(p) = pick_file(self.hwnd, IMAGE_FILTER) else { return Ok(()) };
                self.set_alert(|a| a.style_mut(k).image = Some(p))?;
            }
            KIND_SOUND => {
                let Some(p) = pick_file(self.hwnd, SOUND_FILTER) else { return Ok(()) };
                self.set_alert(|a| a.style_mut(k).sound = Some(p))?;
            }
            KIND_IMAGE_URL | KIND_SOUND_URL => {
                let image = action == KIND_IMAGE_URL;
                let current = if image { &st.image } else { &st.sound };
                let initial = current.clone().filter(|v| v.starts_with("http")).unwrap_or_else(|| "https://".into());
                let label = if image { "Dirección de la imagen o GIF (https://…):" } else { "Dirección del sonido (https://…):" };
                let Some(v) = self.ask(&title, label, &initial) else { return Ok(()) };
                anyhow::ensure!(v.starts_with("https://") || v.starts_with("http://"), "la dirección tiene que empezar por https://");
                self.set_alert(|a| {
                    let s = a.style_mut(k);
                    if image { s.image = Some(v) } else { s.sound = Some(v) }
                })?;
            }
            KIND_IMAGE_CLEAR => self.set_alert(|a| a.style_mut(k).image = None)?,
            KIND_SOUND_CLEAR => self.set_alert(|a| a.style_mut(k).sound = None)?,
            KIND_VOLUME => {
                let Some(v) = self.ask(&title, "Volumen de la alerta (0–100; 0 = sin sonido):", &st.volume.to_string()) else { return Ok(()) };
                let n: u8 = v.trim().trim_end_matches('%').trim().parse().ok().filter(|n| *n <= 100).ok_or_else(|| anyhow::anyhow!("pon un número entre 0 y 100"))?;
                self.set_alert(|a| a.style_mut(k).volume = n)?;
            }
            KIND_DURATION => {
                let label = format!("Segundos que se ve la alerta ({}–{}):", MIN_DURATION_MS / 1000, MAX_DURATION_MS / 1000);
                let Some(v) = self.ask(&title, &label, &secs_text(st.duration_ms)) else { return Ok(()) };
                let ms = parse_secs(&v)
                    .filter(|ms| (MIN_DURATION_MS..=MAX_DURATION_MS).contains(ms))
                    .ok_or_else(|| anyhow::anyhow!("pon un número de segundos entre {} y {}", MIN_DURATION_MS / 1000, MAX_DURATION_MS / 1000))?;
                self.set_alert(|a| a.style_mut(k).duration_ms = ms)?;
            }
            KIND_MIN => {
                let what = crate::i18n::t(k.amount_name().unwrap_or(""));
                let Some(v) = self.ask(&title, &format!("Mínimo de {what} para que salga la alerta (0 = siempre):"), &st.min_amount.to_string()) else { return Ok(()) };
                let n: u64 = v.trim().parse().map_err(|_| anyhow::anyhow!("pon un número entero"))?;
                self.set_alert(|a| a.style_mut(k).min_amount = n)?;
            }
            KIND_RESET => self.set_alert(|a| *a.style_mut(k) = AlertsConfig::default().style(k).clone())?,
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segundos_y_nombres() {
        assert_eq!((parse_secs("2,5"), parse_secs("6 s"), parse_secs("0.8"), parse_secs("x"), parse_secs("-1")), (Some(2500), Some(6000), Some(800), None, None));
        assert_eq!(media_label(&Some("C:\\gifs\\baile.gif".into()), "x"), "baile.gif");
        assert_eq!(media_label(&Some("https://ejemplo.com/a/b.mp3".into()), "x"), "b.mp3");
        assert_eq!(media_label(&None, "dibujo de serie"), "dibujo de serie");
    }
}
