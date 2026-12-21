//! Presentación de imágenes (como «Presentación de imágenes» de OBS): qué archivos entran
//! y en qué orden. La carga y el dibujo están en `sources.rs`.

/// Extensiones que se muestran (las que lee WIC sin códecs aparte).
const IMAGE_EXT: [&str; 7] = ["png", "jpg", "jpeg", "bmp", "gif", "webp", "tif"];

pub fn is_image(path: &std::path::Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| IMAGE_EXT.contains(&e.to_ascii_lowercase().as_str()))
}

/// Las rutas de la lista, con cada carpeta cambiada por sus imágenes (por nombre, sin
/// distinguir mayúsculas). Lo que no existe se salta.
pub fn expand(paths: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for p in paths {
        let path = std::path::Path::new(p);
        if path.is_dir() {
            let mut files: Vec<String> = std::fs::read_dir(path)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .filter(|f| f.is_file() && is_image(f))
                .map(|f| f.to_string_lossy().into_owned())
                .collect();
            files.sort_by_key(|f| f.to_lowercase());
            out.extend(files);
        } else if path.is_file() {
            out.push(p.clone());
        }
    }
    out
}

/// Orden de las imágenes: seguidas o al azar (sin repetir la misma dos veces seguidas).
pub struct Order {
    len: usize,
    current: usize,
    looping: bool,
    random: bool,
    seed: u64,
}

impl Order {
    pub fn new(len: usize, looping: bool, random: bool, seed: u64) -> Self {
        let mut o = Self { len, current: 0, looping, random, seed: seed | 1 };
        if random && len > 1 {
            o.current = o.rand() % len;
        }
        o
    }

    fn rand(&mut self) -> usize {
        // xorshift: suficiente para barajar fotos.
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 7;
        self.seed ^= self.seed << 17;
        (self.seed >> 16) as usize
    }

    pub fn current(&self) -> usize {
        self.current
    }

    /// La siguiente imagen, o None si se acabó (sin bucle).
    pub fn advance(&mut self) -> Option<usize> {
        if self.len <= 1 {
            return None;
        }
        if self.random {
            let step = 1 + self.rand() % (self.len - 1);
            self.current = (self.current + step) % self.len;
            return Some(self.current);
        }
        if self.current + 1 < self.len {
            self.current += 1;
        } else if self.looping {
            self.current = 0;
        } else {
            return None;
        }
        Some(self.current)
    }
}

/// Dónde va una imagen de `img` dentro de una caja de `boxed`: lo más grande posible sin
/// deformarla, centrada. (x, y, ancho, alto) en píxeles enteros.
pub fn fit(boxed: (u32, u32), img: (u32, u32)) -> (u32, u32, u32, u32) {
    let s = (boxed.0 as f64 / img.0.max(1) as f64).min(boxed.1 as f64 / img.1.max(1) as f64);
    let (w, h) = (((img.0 as f64 * s).round() as u32).clamp(1, boxed.0.max(1)), ((img.1 as f64 * s).round() as u32).clamp(1, boxed.1.max(1)));
    ((boxed.0 - w) / 2, (boxed.1 - h) / 2, w, h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn carpetas_y_orden() {
        let dir = std::env::temp_dir().join(format!("streamingo-slides-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["b.PNG", "a.jpg", "notas.txt", "c.webp"] {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        let extra = dir.join("a.jpg").to_string_lossy().into_owned();
        let list = expand(&[dir.to_string_lossy().into_owned(), extra.clone(), "no-existe.png".into()]);
        let _ = std::fs::remove_dir_all(&dir);
        let names: Vec<String> = list.iter().map(|p| std::path::Path::new(p).file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["a.jpg", "b.PNG", "c.webp", "a.jpg"]);

        let mut o = Order::new(3, false, false, 1);
        assert_eq!((o.current(), o.advance(), o.advance(), o.advance()), (0, Some(1), Some(2), None));
        let mut o = Order::new(3, true, false, 1);
        o.advance();
        o.advance();
        assert_eq!(o.advance(), Some(0));
        // Al azar: nunca la misma dos veces seguidas, y salen todas.
        let mut o = Order::new(4, true, true, 42);
        let mut seen = [false; 4];
        let mut prev = o.current();
        for _ in 0..100 {
            let n = o.advance().unwrap();
            assert_ne!(n, prev);
            seen[n] = true;
            prev = n;
        }
        assert!(seen.iter().all(|s| *s));
    }

    #[test]
    fn encaje() {
        assert_eq!(fit((1920, 1080), (1080, 1080)), (420, 0, 1080, 1080));
        assert_eq!(fit((1920, 1080), (3840, 1080)), (0, 270, 1920, 540));
        assert_eq!(fit((100, 100), (100, 100)), (0, 0, 100, 100));
    }
}
