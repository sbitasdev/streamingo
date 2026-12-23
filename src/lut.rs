//! Tablas de color (LUT) para el filtro «Aplicar LUT», como en OBS: archivos `.cube`
//! (de Resolve, Premiere, Photoshop…) y las imágenes PNG de 512×512 que usa OBS.
//!
//! Todo se convierte a una tabla 3D de `n`×`n`×`n` colores con el rojo variando más rápido
//! (como en `.cube`), que va a la GPU como textura 3D.

use anyhow::{Context, Result, bail};

#[derive(Clone, Debug, PartialEq)]
pub struct Lut3d {
    pub size: u32,
    /// `size³` colores RGB en 0..1; índice = r + g·n + b·n².
    pub data: Vec<[f32; 3]>,
}

impl Lut3d {
    /// En RGBA de 16 bits por canal, para la textura.
    pub fn to_rgba16(&self) -> Vec<u16> {
        let q = |v: f32| (v.clamp(0.0, 1.0) * 65535.0).round() as u16;
        self.data.iter().flat_map(|c| [q(c[0]), q(c[1]), q(c[2]), 65535]).collect()
    }

    /// El color que da la tabla (vecino más cercano; para los tests).
    #[cfg(test)]
    fn at(&self, r: u32, g: u32, b: u32) -> [f32; 3] {
        self.data[(r + g * self.size + b * self.size * self.size) as usize]
    }
}

/// La tabla más grande que se admite (256³) y lo que puede medir un `.cube`: el más grande de los
/// normales (129³) ronda los 60 MB.
const MAX_ROWS: usize = 256 * 256 * 256;
const MAX_CUBE_FILE: u64 = 128 * 1024 * 1024;

/// Lee un `.cube` (3D o 1D).
pub fn parse_cube(text: &str) -> Result<Lut3d> {
    let mut size3 = None;
    let mut size1 = None;
    let (mut min, mut max) = ([0.0f32; 3], [1.0f32; 3]);
    let mut rows: Vec<[f32; 3]> = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let first = parts.next().unwrap_or("");
        let nums = |parts: std::str::SplitWhitespace| -> Result<[f32; 3]> {
            let v: Vec<f32> = parts.map(|p| p.parse::<f32>()).collect::<Result<_, _>>().with_context(|| format!("línea {}: número no válido", n + 1))?;
            match v[..] {
                [a, b, c] => Ok([a, b, c]),
                _ => bail!("línea {}: se esperaban tres números", n + 1),
            }
        };
        match first {
            "TITLE" => {}
            "LUT_3D_SIZE" => size3 = Some(parts.next().and_then(|s| s.parse::<u32>().ok()).context("LUT_3D_SIZE sin número")?),
            "LUT_1D_SIZE" => size1 = Some(parts.next().and_then(|s| s.parse::<u32>().ok()).context("LUT_1D_SIZE sin número")?),
            "DOMAIN_MIN" => min = nums(parts)?,
            "DOMAIN_MAX" => max = nums(parts)?,
            // Otras palabras clave (LUT_3D_INPUT_RANGE…) no cambian nada aquí.
            _ if first.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) => {}
            _ if rows.len() >= MAX_ROWS => bail!("la tabla tiene demasiados colores"),
            _ => rows.push(nums(line.split_whitespace())?),
        }
    }
    if min != [0.0; 3] || max != [1.0; 3] {
        bail!("solo se admiten tablas con el dominio 0–1 (esta usa {min:?}–{max:?})");
    }
    match (size3, size1) {
        (Some(n), _) => {
            if !(2..=256).contains(&n) {
                bail!("tamaño de tabla 3D no válido: {n}");
            }
            if rows.len() != (n * n * n) as usize {
                bail!("la tabla dice {n}³ = {} colores pero trae {}", n * n * n, rows.len());
            }
            Ok(Lut3d { size: n, data: rows })
        }
        (None, Some(n)) => {
            if !(2..=65536).contains(&n) || rows.len() != n as usize {
                bail!("la tabla 1D dice {n} colores pero trae {}", rows.len());
            }
            Ok(from_1d(&rows))
        }
        _ => bail!("no es un archivo .cube (falta LUT_3D_SIZE o LUT_1D_SIZE)"),
    }
}

/// Una curva por canal pasada a tabla 3D de 33 (lo justo para que la interpolación no se note).
fn from_1d(curve: &[[f32; 3]]) -> Lut3d {
    let n = 33u32;
    let sample = |ch: usize, x: f32| {
        let pos = x * (curve.len() - 1) as f32;
        let i = (pos.floor() as usize).min(curve.len() - 2);
        let t = pos - i as f32;
        curve[i][ch] * (1.0 - t) + curve[i + 1][ch] * t
    };
    let step = |i: u32| i as f32 / (n - 1) as f32;
    let mut data = Vec::with_capacity((n * n * n) as usize);
    for b in 0..n {
        for g in 0..n {
            for r in 0..n {
                data.push([sample(0, step(r)), sample(1, step(g)), sample(2, step(b))]);
            }
        }
    }
    Lut3d { size: n, data }
}

/// PNG de OBS: 512×512 con 8×8 cuadros de 64×64 (el azul elige el cuadro, el rojo va a lo
/// ancho y el verde a lo alto). `bgra` como sale de `load_image` (premultiplicado; opaco).
pub fn from_png(w: u32, h: u32, bgra: &[u8]) -> Result<Lut3d> {
    if (w, h) != (512, 512) {
        bail!("las LUT en imagen tienen que ser de 512×512 (como las de OBS); esta es de {w}×{h}");
    }
    let n = 64u32;
    let mut data = Vec::with_capacity((n * n * n) as usize);
    for b in 0..n {
        for g in 0..n {
            for r in 0..n {
                let (x, y) = ((b % 8) * 64 + r, (b / 8) * 64 + g);
                let i = ((y * w + x) * 4) as usize;
                data.push([bgra[i + 2] as f32 / 255.0, bgra[i + 1] as f32 / 255.0, bgra[i] as f32 / 255.0]);
            }
        }
    }
    Ok(Lut3d { size: n, data })
}

/// Carga una LUT de un archivo `.cube` o de una imagen.
pub fn load(path: &str) -> Result<Lut3d> {
    if path.to_ascii_lowercase().ends_with(".cube") {
        use std::io::Read;
        let mut text = String::new();
        let read = std::fs::File::open(path).and_then(|f| f.take(MAX_CUBE_FILE + 1).read_to_string(&mut text));
        read.with_context(|| format!("no se pudo leer {path}"))?;
        if text.len() as u64 > MAX_CUBE_FILE {
            bail!("LUT {path}: el archivo pasa de 128 MB");
        }
        parse_cube(&text).with_context(|| format!("LUT {path}"))
    } else {
        let (w, h, px) = crate::sources::load_image(path)?;
        from_png(w, h, &px).with_context(|| format!("LUT {path}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cube_3d_identidad() {
        let mut s = String::from("# comentario\nTITLE \"prueba\"\nLUT_3D_SIZE 2\n\n");
        for b in 0..2 {
            for g in 0..2 {
                for r in 0..2 {
                    s += &format!("{r}.0 {g}.0 {b}.0\n");
                }
            }
        }
        let l = parse_cube(&s).unwrap();
        assert_eq!(l.size, 2);
        assert_eq!(l.at(1, 0, 0), [1.0, 0.0, 0.0]);
        assert_eq!(l.at(0, 1, 1), [0.0, 1.0, 1.0]);
        let px = l.to_rgba16();
        assert_eq!(&px[4..8], &[65535, 0, 0, 65535]);
    }

    #[test]
    fn cube_1d_invertido() {
        let l = parse_cube("LUT_1D_SIZE 2\n1 1 1\n0 0 0\n").unwrap();
        assert_eq!(l.size, 33);
        assert_eq!(l.at(0, 0, 0), [1.0, 1.0, 1.0]);
        assert_eq!(l.at(32, 0, 32), [0.0, 1.0, 0.0]);
        let mid = l.at(16, 16, 16);
        assert!((mid[0] - 0.5).abs() < 1e-5);
    }

    #[test]
    fn cube_con_errores() {
        assert!(parse_cube("LUT_3D_SIZE 2\n0 0 0\n").is_err()); // faltan colores
        assert!(parse_cube("0 0 0\n").is_err()); // sin tamaño
        assert!(parse_cube("LUT_3D_SIZE 2\nDOMAIN_MAX 2 2 2\n").is_err());
        assert!(parse_cube("LUT_3D_SIZE 2\n0 0\n").is_err());
    }

    #[test]
    fn png_de_obs() {
        // Identidad: cada píxel guarda el color que representa.
        let mut px = vec![0u8; 512 * 512 * 4];
        for b in 0..64u32 {
            for g in 0..64u32 {
                for r in 0..64u32 {
                    let (x, y) = ((b % 8) * 64 + r, (b / 8) * 64 + g);
                    let i = ((y * 512 + x) * 4) as usize;
                    let v = |c: u32| (c * 255 / 63) as u8;
                    px[i..i + 4].copy_from_slice(&[v(b), v(g), v(r), 255]);
                }
            }
        }
        let l = from_png(512, 512, &px).unwrap();
        assert_eq!(l.at(63, 0, 0), [1.0, 0.0, 0.0]);
        assert_eq!(l.at(0, 63, 63), [0.0, 1.0, 1.0]);
        assert!(from_png(256, 16, &px).is_err());
    }
}
