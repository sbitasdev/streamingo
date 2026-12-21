//! Avisos legales que la GPL pide mostrar en la interfaz (sección 5 d): copyright, que no hay
//! garantía y dónde está la licencia.

pub const COPYRIGHT: &str = "Copyright © 2026 sbitasdev y colaboradores de Streamingo";
pub const SOURCE: &str = "https://github.com/sbitasdev/streamingo";

/// Texto de «Acerca de Streamingo».
pub fn about() -> String {
    format!(
        "Streamingo {}\n{COPYRIGHT}\n\n\
         Streamingo es software libre: puedes redistribuirlo y modificarlo según la Licencia Pública \
         General de GNU publicada por la Free Software Foundation, versión 3 o (a tu elección) \
         cualquier versión posterior.\n\n\
         Se distribuye con la esperanza de que sea útil, pero SIN NINGUNA GARANTÍA, ni siquiera la \
         implícita de COMERCIABILIDAD o IDONEIDAD PARA UN FIN DETERMINADO. Los detalles están en la \
         licencia (LICENSE), y los términos de uso y la privacidad en TERMINOS.md y PRIVACIDAD.md, \
         junto al programa.\n\n\
         Código fuente: {SOURCE}\n\n\
         Streamingo no está afiliado al OBS Project, Twitch, Kick ni YouTube; sus nombres son marcas \
         de sus dueños.",
        crate::update::CURRENT
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn el_aviso_lleva_lo_que_pide_la_gpl() {
        let t = super::about();
        for parte in ["Copyright", "versión 3", "SIN NINGUNA GARANTÍA", "LICENSE", super::SOURCE, env!("CARGO_PKG_VERSION")] {
            assert!(t.contains(parte), "falta {parte}");
        }
    }
}
