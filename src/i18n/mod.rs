//! Idiomas de la interfaz: español (el del código) e inglés.
//!
//! Los textos se escriben en español en el código y se traducen al llegar a la pantalla: los
//! menús, botones, ventanas, avisos y cabeceras pasan por [`t`]. La tabla (`en.rs`) lleva cada
//! texto en español y su versión en inglés; los que tienen huecos (`{}`, `{nombre}`, `{:.1}`…)
//! son plantillas: se reconoce el texto ya formateado, se sacan los valores de los huecos y se
//! ponen en la frase inglesa en el mismo orden (o en el que digan `{0}`, `{1}`…).
//!
//! Lo que no está en la tabla sale tal cual: así un texto nuevo sin traducir se ve en español,
//! nunca vacío. Los nombres que pone el usuario (escenas, fuentes, entradas) se dibujan sin
//! pasar por aquí.

mod en;

use std::borrow::Cow;
use std::collections::HashMap;
#[cfg(not(test))]
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

#[cfg(not(test))]
static ENGLISH: AtomicBool = AtomicBool::new(false);

/// Lo que se guarda en la configuración: `None` = el idioma de Windows.
pub const CHOICES: [(Option<&str>, &str); 3] = [(None, "Automático (el de Windows)"), (Some("es"), "Español"), (Some("en"), "English")];

/// Lo que no sale en la lista de textos del código (frases montadas aparte).
pub(crate) const EXTRA: &[(&str, &str)] = &[
    ("Idioma", "Language"),
    ("ESCENAS", "SCENES"),
    ("FUENTES", "SOURCES"),
    ("MEZCLADOR", "MIXER"),
    ("TRANSICIONES", "TRANSITIONS"),
    ("Pon tus canales", "Set your channels"),
    ("Automático (el de Windows)", "Automatic (Windows language)"),
    ("Los cambios se aplicarán la próxima vez que abras Streamingo.", "The changes will apply the next time you open Streamingo."),
    ("Los cambios necesitan reiniciar Streamingo. ¿Reiniciar ahora?", "The changes need a Streamingo restart. Restart now?"),
];

/// Elige el idioma al arrancar: el de la configuración o, si no hay, el de Windows (español si
/// Windows está en español; si no, inglés).
pub fn init(choice: Option<&str>) {
    let english = match choice {
        Some("es") => false,
        Some("en") => true,
        _ => !windows_is_spanish(),
    };
    set_english(english);
}

#[cfg(not(test))]
fn set_english(on: bool) {
    ENGLISH.store(on, Ordering::Relaxed);
}

#[cfg(not(test))]
pub fn is_english() -> bool {
    ENGLISH.load(Ordering::Relaxed)
}

// En los tests, el idioma es de cada hilo: así los que prueban el inglés no cambian lo que ven
// los demás tests que corren a la vez.
#[cfg(test)]
thread_local! {
    static TEST_ENGLISH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
fn set_english(on: bool) {
    TEST_ENGLISH.with(|e| e.set(on));
}

/// Para los tests de otros módulos: el idioma de este hilo.
#[cfg(test)]
pub fn set_english_for_tests(on: bool) {
    set_english(on);
}

#[cfg(test)]
pub fn is_english() -> bool {
    TEST_ENGLISH.with(|e| e.get())
}

fn windows_is_spanish() -> bool {
    // LANG_SPANISH = 0x0A en los 10 bits bajos del identificador de idioma.
    let lang = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() };
    lang & 0x3FF == 0x0A
}

/// Una plantilla: los trozos fijos alrededor de los huecos.
struct Template {
    parts: Vec<&'static str>,
    english: &'static str,
}

struct Table {
    exact: HashMap<&'static str, &'static str>,
    templates: Vec<Template>,
    /// Lo ya traducido (la barra de estado repite mucho los mismos textos).
    cache: Mutex<HashMap<String, String>>,
}

fn table() -> &'static Table {
    static TABLE: OnceLock<Table> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut exact = HashMap::new();
        let mut templates = Vec::new();
        for &(es, en) in en::EN.iter().chain(EXTRA) {
            match split_holes(es) {
                Some(parts) => templates.push(Template { parts, english: en }),
                None => {
                    exact.insert(es, en);
                }
            }
        }
        // Las más largas antes: una plantilla concreta gana a otra más general.
        templates.sort_by_key(|t| std::cmp::Reverse(t.parts.iter().map(|p| p.len()).sum::<usize>()));
        Table { exact, templates, cache: Mutex::new(HashMap::new()) }
    })
}

/// Los trozos fijos de una plantilla (`None` si no tiene huecos).
fn split_holes(s: &'static str) -> Option<Vec<&'static str>> {
    let mut parts = Vec::new();
    let mut rest = s;
    let mut found = false;
    while let Some(open) = rest.find('{') {
        let close = rest[open..].find('}')? + open;
        parts.push(&rest[..open]);
        rest = &rest[close + 1..];
        found = true;
    }
    parts.push(rest);
    found.then_some(parts)
}

/// Los valores de los huecos si `s` encaja en la plantilla (cada hueco, lo más corto posible).
fn captures<'a>(parts: &[&str], s: &'a str) -> Option<Vec<&'a str>> {
    let (first, last) = (parts[0], parts[parts.len() - 1]);
    if !s.starts_with(first) || !s[first.len()..].ends_with(last) || s.len() < first.len() + last.len() {
        return None;
    }
    let body = &s[first.len()..s.len() - last.len()];
    let mut out = Vec::with_capacity(parts.len() - 1);
    let mut pos = 0;
    for lit in &parts[1..parts.len() - 1] {
        let at = if lit.is_empty() { pos } else { body[pos..].find(lit)? + pos };
        out.push(&body[pos..at]);
        pos = at + lit.len();
    }
    out.push(&body[pos..]);
    Some(out)
}

/// Pone los valores en la frase inglesa: `{}` en orden, `{0}`, `{1}`… donde digan.
fn fill(english: &str, values: &[String]) -> String {
    let mut out = String::with_capacity(english.len() + 16);
    let (mut next, mut rest) = (0usize, english);
    while let Some(open) = rest.find('{') {
        let Some(close) = rest[open..].find('}').map(|c| c + open) else { break };
        out.push_str(&rest[..open]);
        let inside = &rest[open + 1..close];
        let index = inside.split(':').next().and_then(|n| n.parse::<usize>().ok()).unwrap_or_else(|| {
            next += 1;
            next - 1
        });
        if let Some(v) = values.get(index) {
            out.push_str(v);
        }
        rest = &rest[close + 1..];
    }
    out.push_str(rest);
    out
}

/// El texto en el idioma de la interfaz.
pub fn t(s: &str) -> Cow<'_, str> {
    if !is_english() || s.is_empty() {
        return Cow::Borrowed(s);
    }
    english(s, 0).map_or(Cow::Borrowed(s), Cow::Owned)
}

fn english(s: &str, depth: u8) -> Option<String> {
    let table = table();
    // Dentro de un hueco, una palabra suelta suele ser un nombre del usuario («Micro», «Juego»):
    // se deja como está; las frases (un estado, un error) sí se traducen.
    if let Some(en) = table.exact.get(s).filter(|_| depth == 0 || s.contains(' ')) {
        return Some((*en).to_owned());
    }
    if let Some(hit) = table.cache.lock().ok()?.get(s) {
        return Some(hit.clone());
    }
    let found = table.templates.iter().find_map(|tpl| {
        let values = captures(&tpl.parts, s)?;
        // Lo de dentro de un hueco también puede ser un texto con traducción (un estado, un error).
        let values: Vec<String> = values.iter().map(|v| if depth < 2 { english(v, depth + 1).unwrap_or_else(|| (*v).to_owned()) } else { (*v).to_owned() }).collect();
        Some(fill(tpl.english, &values))
    });
    // Los errores encadenados («contexto: causa») se traducen por trozos.
    let found = found.or_else(|| {
        (depth == 0 && s.contains(": ")).then(|| s.split(": ").map(|p| english(p, depth + 1).unwrap_or_else(|| p.to_owned())).collect::<Vec<_>>().join(": ")).filter(|r| r != s)
    });
    if let (Some(f), Ok(mut cache)) = (&found, table.cache.lock()) {
        if cache.len() > 4096 {
            cache.clear();
        }
        cache.insert(s.to_owned(), f.clone());
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plantillas_y_textos_fijos() {
        set_english(true);
        assert_eq!(t("Grabar"), "Record");
        assert_eq!(t("Quitar «Micro»"), "Remove “Micro”");
        assert_eq!(t("EN DIRECTO 01:02:03 + 9:16"), "LIVE 01:02:03 + 9:16");
        assert_eq!(t("Twitch: reconectando (3), 2 perdidos"), "Twitch: reconnecting (3), 2 dropped");
        // Lo que no está en la tabla sale igual.
        assert_eq!(t("Mi escena"), "Mi escena");
        set_english(false);
        assert_eq!(t("Grabar"), "Grabar");
    }

    /// Cada plantilla de la tabla reconoce su propio texto relleno y lo pasa al inglés con
    /// los mismos valores (se rellena con marcas que no son palabras de la tabla).
    #[test]
    fn todas_las_plantillas_se_reconocen() {
        set_english(true);
        let mut fails = Vec::new();
        for &(es, en) in en::EN.iter().chain(EXTRA) {
            let Some(parts) = split_holes(es) else { continue };
            let values: Vec<String> = (0..parts.len() - 1).map(|i| format!("V{i}Z")).collect();
            let mut spanish = String::from(parts[0]);
            for (v, p) in values.iter().zip(&parts[1..]) {
                spanish.push_str(v);
                spanish.push_str(p);
            }
            let got = english(&spanish, 0).unwrap_or_default();
            if got != fill(en, &values) {
                fails.push(format!("«{es}» → «{got}»"));
            }
        }
        set_english(false);
        assert!(fails.is_empty(), "{} plantillas no encajan:\n{}", fails.len(), fails.join("\n"));
    }

    #[test]
    fn las_plantillas_tienen_los_mismos_huecos() {
        for &(es, en) in en::EN {
            let holes = |s: &str| s.matches('{').count() - s.matches("{{").count() * 2;
            assert!(holes(en) <= holes(es), "«{es}» → «{en}» tiene huecos de más");
        }
    }
}
