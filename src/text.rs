//! Fuente de texto: lo que no depende de Windows. GDI dibuja el texto en blanco sobre
//! negro (la «máscara»: cuánto tapa cada píxel); aquí se le pone color y contorno y se
//! lee el texto de un archivo, como «Leer desde archivo» de OBS.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextAlign {
    #[default]
    Left,
    Center,
    Right,
}

impl TextAlign {
    pub fn from_obs(s: &str) -> Self {
        match s {
            "center" => Self::Center,
            "right" => Self::Right,
            _ => Self::Left,
        }
    }
}

/// Tipo de letra, color y contorno del texto.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TextStyle {
    pub font: String,
    /// Alto de la letra en píxeles.
    pub size: u32,
    pub bold: bool,
    pub italic: bool,
    /// BGRA sin premultiplicar.
    pub color: [u8; 4],
    /// Grosor del contorno en píxeles (0 = sin contorno).
    pub outline: u32,
    pub outline_color: [u8; 4],
    pub align: TextAlign,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self { font: "Segoe UI".into(), size: 64, bold: false, italic: false, color: [255, 255, 255, 255], outline: 0, outline_color: [0, 0, 0, 255], align: TextAlign::Left }
    }
}

/// Lo que mide el contorno de más por cada lado.
pub fn padding(outline: u32) -> u32 {
    outline.min(MAX_OUTLINE) + 2
}

pub const MAX_OUTLINE: u32 = 40;

/// Lo que se lee de un archivo de texto, como mucho.
pub const MAX_FILE: usize = 64 * 1024;

/// Ensancha la máscara `r` píxeles en todas direcciones (un disco): el contorno.
pub fn dilate(mask: &[u8], w: usize, h: usize, r: u32) -> Vec<u8> {
    let r = r.min(MAX_OUTLINE) as i32;
    if r == 0 {
        return mask.to_vec();
    }
    // Por filas: para cada desplazamiento vertical, el ancho horizontal del disco.
    let spans: Vec<(i32, i32)> = (-r..=r).map(|dy| (dy, ((r * r - dy * dy) as f32).sqrt().round() as i32)).collect();
    let mut out = vec![0u8; w * h];
    // `m`: el máximo horizontal de cada fila a `dx` píxeles o menos. Crece de uno en uno (cada
    // anchura sale de la anterior), así que basta con una copia por muy grande que sea la caja.
    let mut m = mask.to_vec();
    let mut line = vec![0u8; w];
    for dx in 0..=r {
        if dx > 0 {
            for row in m.chunks_exact_mut(w) {
                line.copy_from_slice(row);
                for x in 0..w {
                    row[x] = line[x].max(line[x.saturating_sub(1)]).max(line[(x + 1).min(w - 1)]);
                }
            }
        }
        for (dy, _) in spans.iter().filter(|s| s.1 == dx) {
            for y in 0..h as i32 {
                let sy = y + dy;
                if sy < 0 || sy >= h as i32 {
                    continue;
                }
                let (dst, src) = (y as usize * w, sy as usize * w);
                for (o, v) in out[dst..dst + w].iter_mut().zip(&m[src..src + w]) {
                    *o = (*o).max(*v);
                }
            }
        }
    }
    out
}

/// Píxeles BGRA premultiplicados del texto: `mask` en `color` (BGRA sin premultiplicar)
/// encima de su contorno de `outline` píxeles en `outline_color`.
pub fn compose(mask: &[u8], w: usize, h: usize, color: [u8; 4], outline: u32, outline_color: [u8; 4]) -> Vec<u8> {
    let ring = if outline > 0 { dilate(mask, w, h, outline) } else { Vec::new() };
    let mut px = vec![0u8; w * h * 4];
    for i in 0..w * h {
        let ta = mask[i] as f32 / 255.0 * color[3] as f32 / 255.0;
        let oa = ring.get(i).map_or(0.0, |v| *v as f32 / 255.0 * outline_color[3] as f32 / 255.0);
        let a = ta + oa * (1.0 - ta);
        for c in 0..3 {
            let v = color[c] as f32 * ta + outline_color[c] as f32 * oa * (1.0 - ta);
            px[i * 4 + c] = v.round().clamp(0.0, 255.0) as u8;
        }
        px[i * 4 + 3] = (a * 255.0).round() as u8;
    }
    px
}

/// Texto de un archivo: UTF-8 (con o sin BOM) o UTF-16 con BOM, como los que escriben los
/// programas de «ahora suena». Sin el salto de línea final; como mucho 64 KB.
pub fn decode_file(bytes: &[u8]) -> String {
    let bytes = &bytes[..bytes.len().min(MAX_FILE)];
    let text = match bytes {
        [0xFF, 0xFE, rest @ ..] => String::from_utf16_lossy(&rest.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect::<Vec<_>>()),
        [0xFE, 0xFF, rest @ ..] => String::from_utf16_lossy(&rest.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes(*c)).collect::<Vec<_>>()),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    };
    text.replace("\r\n", "\n").trim_end_matches(['\n', '\r']).to_owned()
}

/// En los cuadros de texto de Streamingo, «\n» escrito a mano es un salto de línea.
pub fn unescape(s: &str) -> String {
    s.replace("\\n", "\n")
}

pub fn escape(s: &str) -> String {
    s.replace('\n', "\\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contorno_y_color() {
        // Un punto en el centro de 7x7.
        let mut mask = vec![0u8; 49];
        mask[24] = 255;
        let d = dilate(&mask, 7, 7, 2);
        assert_eq!(d[24 - 2], 255); // dos a la izquierda
        assert_eq!(d[24 - 14], 255); // dos arriba
        assert_eq!(d[0], 0, "la esquina queda fuera del disco");
        assert_eq!(d.iter().filter(|v| **v == 255).count(), 17);
        // Texto blanco con contorno negro opaco: el centro blanco, alrededor negro opaco.
        let px = compose(&mask, 7, 7, [255, 255, 255, 255], 1, [0, 0, 0, 255]);
        assert_eq!(&px[24 * 4..24 * 4 + 4], &[255, 255, 255, 255]);
        assert_eq!(&px[23 * 4..23 * 4 + 4], &[0, 0, 0, 255]);
        assert_eq!(&px[0..4], &[0, 0, 0, 0]);
        // Sin contorno y con color semitransparente: premultiplicado.
        let px = compose(&mask, 7, 7, [0, 0, 200, 128], 0, [0; 4]);
        assert_eq!(&px[24 * 4..24 * 4 + 4], &[0, 0, 100, 128]);
    }

    /// El contorno por pasos da lo mismo que mirar todo el disco alrededor de cada píxel.
    #[test]
    fn el_contorno_es_un_disco() {
        let (w, h) = (37usize, 23usize);
        let mask: Vec<u8> = (0..w * h).map(|i| if (i * 7919) % 61 == 0 { (i % 251) as u8 } else { 0 }).collect();
        for r in [1i32, 2, 5, 9, 40] {
            let got = dilate(&mask, w, h, r as u32);
            for y in 0..h as i32 {
                for x in 0..w as i32 {
                    let mut want = 0;
                    for dy in -r..=r {
                        let dx = ((r * r - dy * dy) as f32).sqrt().round() as i32;
                        for sx in (x - dx).max(0)..=(x + dx).min(w as i32 - 1) {
                            if (0..h as i32).contains(&(y + dy)) {
                                want = want.max(mask[(y + dy) as usize * w + sx as usize]);
                            }
                        }
                    }
                    assert_eq!(got[y as usize * w + x as usize], want, "r={r} ({x},{y})");
                }
            }
        }
    }

    #[test]
    fn archivos_de_texto() {
        assert_eq!(decode_file(b"\xEF\xBB\xBFCanci\xC3\xB3n\r\n"), "Canción");
        let utf16: Vec<u8> = [0xFF, 0xFE].into_iter().chain("Año".encode_utf16().flat_map(|u| u.to_le_bytes())).collect();
        assert_eq!(decode_file(&utf16), "Año");
        assert_eq!(unescape("una\\ndos"), "una\ndos");
        assert_eq!(escape("una\ndos"), "una\\ndos");
    }

    #[test]
    fn estilo_en_json() {
        #[derive(Debug, PartialEq, Serialize, Deserialize)]
        #[serde(tag = "kind", rename_all = "snake_case")]
        enum Kind {
            Text {
                text: String,
                #[serde(flatten)]
                style: TextStyle,
                width: u32,
                height: u32,
            },
        }
        let k: Kind = serde_json::from_str(r#"{"kind":"text","text":"Hola","size":40,"bold":true,"width":300,"height":60}"#).unwrap();
        let Kind::Text { style, .. } = &k;
        assert_eq!((style.size, style.bold, style.font.as_str(), style.color), (40, true, "Segoe UI", [255, 255, 255, 255]));
        let back: Kind = serde_json::from_str(&serde_json::to_string(&k).unwrap()).unwrap();
        assert_eq!(back, k);
    }
}
