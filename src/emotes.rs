//! Emotes de 7TV y BetterTTV: los que la gente escribe como texto («OMEGALUL») y las
//! extensiones pintan como imagen. Se descargan una vez (globales + los del canal) y se
//! marcan en los mensajes de Twitch y de Kick, para el chat en pantalla.

use crate::chat::Emote;
use parking_lot::RwLock;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;

/// Nombre del emote → URL de su imagen. Vacío hasta que termina la descarga.
#[derive(Clone, Default)]
pub struct ExtraEmotes(Arc<RwLock<HashMap<String, String>>>);

/// Ids de 7TV y BTTV: letras, números y poco más. Lo demás no entra en una URL.
fn safe_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

impl ExtraEmotes {
    /// Descarga los globales y los del canal de Twitch con ese id (el `room-id` del IRC).
    /// Cada lista que falle se omite: mejor algunos emotes que ninguno.
    pub fn load_twitch_channel(&self, room_id: &str) {
        let mut map = HashMap::new();
        type Parse = fn(&Value) -> Vec<(String, String)>;
        let lists: [(&str, String, Parse); 4] = [
            ("7tv.io", "/v3/emote-sets/global".into(), seventv_set),
            ("7tv.io", format!("/v3/users/twitch/{room_id}"), |v| seventv_set(&v["emote_set"])),
            ("api.betterttv.net", "/3/cached/emotes/global".into(), |v| bttv_list(v)),
            ("api.betterttv.net", format!("/3/cached/users/twitch/{room_id}"), |v| {
                let mut out = bttv_list(&v["channelEmotes"]);
                out.extend(bttv_list(&v["sharedEmotes"]));
                out
            }),
        ];
        for (host, path, parse) in lists {
            match crate::chat::https_get_json(host, &path) {
                Ok(v) => map.extend(parse(&v)),
                // 404 = el canal no usa esa extensión: es normal.
                Err(e) => log::debug!("emotes {host}{path}: {e:#}"),
            }
        }
        log::info!("emotes de 7TV/BTTV cargados: {}", map.len());
        *self.0.write() = map;
    }

    /// Añade a `emotes` las palabras de `text` que son emotes de 7TV/BTTV.
    pub fn mark(&self, text: &str, emotes: &mut Vec<Emote>) {
        let map = self.0.read();
        if map.is_empty() {
            return;
        }
        let mut pos = 0usize;
        for word in text.split(' ') {
            let len = word.chars().count();
            let (start, end) = (pos, pos + len);
            pos = end + 1;
            if len == 0 || emotes.iter().any(|e| e.start < end && start < e.end) {
                continue;
            }
            if let Some(url) = map.get(word) {
                emotes.push(Emote { start, end, url: url.clone() });
            }
        }
        emotes.sort_by_key(|e| e.start);
    }

    #[cfg(test)]
    fn insert(&self, name: &str, url: &str) {
        self.0.write().insert(name.into(), url.into());
    }
}

fn seventv_set(v: &Value) -> Vec<(String, String)> {
    v["emotes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let (name, id) = (e["name"].as_str()?, e["id"].as_str()?);
            safe_id(id).then(|| (name.to_owned(), format!("https://cdn.7tv.app/emote/{id}/2x.webp")))
        })
        .collect()
}

fn bttv_list(v: &Value) -> Vec<(String, String)> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let (name, id) = (e["code"].as_str()?, e["id"].as_str()?);
            safe_id(id).then(|| (name.to_owned(), format!("https://cdn.betterttv.net/emote/{id}/2x")))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn listas_de_7tv_y_bttv() {
        let stv = json!({ "emotes": [{ "name": "OMEGALUL", "id": "01F6ME9" }, { "name": "malo", "id": "../x" }] });
        assert_eq!(seventv_set(&stv), vec![("OMEGALUL".to_string(), "https://cdn.7tv.app/emote/01F6ME9/2x.webp".to_string())]);
        let bttv = json!([{ "code": "monkaS", "id": "56e9f494fff3cc5c35e5287e" }]);
        assert_eq!(bttv_list(&bttv)[0].1, "https://cdn.betterttv.net/emote/56e9f494fff3cc5c35e5287e/2x");
        assert!(seventv_set(&json!({ "error": "not found" })).is_empty());
    }

    #[test]
    fn marca_palabras_sin_pisar_las_de_twitch() {
        let x = ExtraEmotes::default();
        x.insert("OMEGALUL", "u1");
        x.insert("Kappa", "u2");
        // «Kappa» ya viene marcado por Twitch (posiciones 0..5): no se duplica.
        let mut e = vec![Emote { start: 0, end: 5, url: "twitch".into() }];
        x.mark("Kappa qué OMEGALUL jaja OMEGALUL", &mut e);
        let spans: Vec<_> = e.iter().map(|e| (e.start, e.end, e.url.as_str())).collect();
        assert_eq!(spans, [(0, 5, "twitch"), (10, 18, "u1"), (24, 32, "u1")]);
        // Sin coincidencia exacta no hay emote (OMEGALUL! no es OMEGALUL).
        let mut e = vec![];
        x.mark("OMEGALUL!", &mut e);
        assert!(e.is_empty());
    }
}
