//! Firma de las actualizaciones (Ed25519). El SHA-256 de `latest.json` solo detecta una descarga
//! rota: quien pueda cambiar la release cambia los dos. La firma la hace una clave privada que
//! nunca está en GitHub, y Streamingo lleva dentro las públicas (`src/claves_firma.txt`): sin una
//! firma válida de alguna de ellas no se instala nada.
//!
//! Hay dos claves: la principal, cifrada con el usuario de Windows de quien publica, y una de
//! reserva que se guarda fuera del PC, por si se pierde la primera (las copias instaladas solo
//! aceptan las claves que llevan dentro).
//!
//!   streamingo firma nueva CARPETA_RESERVA          crea las dos (una sola vez)
//!   streamingo firma manifiesto latest.json EXE     firma (lo llama publicar.ps1)

use anyhow::{Context, Result, bail};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use std::path::{Path, PathBuf};

/// Las claves públicas: una por línea, `nombre base64`; `#` es comentario.
const KEYS: &str = include_str!("claves_firma.txt");
const KEYS_FILE: &str = "src/claves_firma.txt";
const DPAPI: &str = "streamingo-firma-dpapi";
const PLAIN: &str = "streamingo-firma-sin-cifrar";

pub fn parse_keys(text: &str) -> Vec<Vec<u8>> {
    text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).filter_map(|l| B64.decode(l.split_whitespace().nth(1)?).ok()).filter(|k| k.len() == 32).collect()
}

/// Las claves que lleva este Streamingo.
pub fn public_keys() -> Vec<Vec<u8>> {
    parse_keys(KEYS)
}

/// Lo que se firma: la versión va junto al hash para que no se pueda anunciar un exe viejo
/// (con su firma buena) como si fuera nuevo.
fn message(version: &str, sha256: &str) -> String {
    format!("streamingo-actualizacion-1\n{}\n{}\n", version.trim().trim_start_matches('v'), sha256.to_ascii_lowercase())
}

pub fn verify(keys: &[Vec<u8>], version: &str, sha256: &str, signature: &str) -> Result<()> {
    if keys.is_empty() {
        bail!("esta copia de Streamingo no lleva claves para comprobar actualizaciones: descarga la versión nueva a mano");
    }
    let sig = B64.decode(signature.trim()).unwrap_or_default();
    let msg = message(version, sha256);
    if !keys.iter().any(|k| UnparsedPublicKey::new(&ED25519, k).verify(msg.as_bytes(), &sig).is_ok()) {
        bail!("la actualización no lleva una firma válida de Streamingo: no se instala");
    }
    Ok(())
}

fn sign(pair: &Ed25519KeyPair, version: &str, sha256: &str) -> String {
    B64.encode(pair.sign(message(version, sha256).as_bytes()))
}

fn new_pkcs8() -> Result<Vec<u8>> {
    let doc = Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).map_err(|_| anyhow::anyhow!("no se pudo crear la clave"))?;
    Ok(doc.as_ref().to_vec())
}

fn key_pair(pkcs8: &[u8]) -> Result<Ed25519KeyPair> {
    Ed25519KeyPair::from_pkcs8(pkcs8).map_err(|e| anyhow::anyhow!("clave de firma no válida: {e}"))
}

/// Escribe una clave privada en un archivo nuevo (nunca encima de otro).
fn write_key(path: &Path, kind: &str, data: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(path).with_context(|| format!("no se pudo crear {}", path.display()))?;
    writeln!(f, "{kind}\n{}", B64.encode(data))?;
    f.sync_all()?;
    Ok(())
}

fn read_key(path: &Path) -> Result<Ed25519KeyPair> {
    let text = std::fs::read_to_string(path).with_context(|| format!("no se pudo leer la clave de firma {}", path.display()))?;
    let mut lines = text.lines();
    let kind = lines.next().unwrap_or("").trim();
    let data = B64.decode(lines.next().unwrap_or("").trim()).context("clave de firma dañada")?;
    match kind {
        DPAPI => key_pair(&crate::secrets::protect(&data, false).context("no se pudo descifrar la clave de firma (¿otro usuario de Windows?)")?),
        PLAIN => key_pair(&data),
        _ => bail!("{} no es una clave de firma", path.display()),
    }
}

/// `%USERPROFILE%\.streamingo-firma\principal.key`, o el archivo de `STREAMINGO_FIRMA_CLAVE`.
fn private_key_path() -> PathBuf {
    std::env::var_os("STREAMINGO_FIRMA_CLAVE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join(".streamingo-firma").join("principal.key"))
}

/// Crea la clave principal y la de reserva; devuelve las líneas de `claves_firma.txt`.
fn create(main: &Path, spare: &Path) -> Result<String> {
    for p in [main, spare] {
        if p.exists() {
            bail!("ya existe {}: no se toca (sin ella no se podrían firmar más actualizaciones)", p.display());
        }
    }
    let (a, b) = (new_pkcs8()?, new_pkcs8()?);
    std::fs::create_dir_all(main.parent().context("ruta de la clave no válida")?)?;
    // Primero la de reserva: si el USB falla, no queda una principal suelta.
    write_key(spare, PLAIN, &b)?;
    write_key(main, DPAPI, &crate::secrets::protect(&a, true)?)?;
    // Se releen antes de dar por buenas las públicas.
    let public = |p: &Path| -> Result<String> { Ok(B64.encode(read_key(p)?.public_key())) };
    Ok(format!("principal {}\nreserva {}\n", public(main)?, public(spare)?))
}

/// Firma `manifest` (el `latest.json` de `exe`) y comprueba el resultado con `keys`.
fn sign_manifest(manifest: &Path, exe: &Path, pair: &Ed25519KeyPair, keys: &[Vec<u8>]) -> Result<()> {
    let body = std::fs::read(manifest).with_context(|| format!("no se pudo leer {}", manifest.display()))?;
    let m = crate::update::parse_manifest(&body)?;
    let sha = crate::update::sha256_hex(&std::fs::read(exe).with_context(|| format!("no se pudo leer {}", exe.display()))?);
    if !sha.eq_ignore_ascii_case(&m.sha256) {
        bail!("el SHA-256 de {} no es el de latest.json", exe.display());
    }
    let signature = sign(pair, &m.version, &sha);
    verify(keys, &m.version, &sha, &signature).context("la clave privada no es ninguna de las que lleva este Streamingo")?;
    let mut v: serde_json::Value = serde_json::from_slice(&body)?;
    v["signature"] = signature.into();
    std::fs::write(manifest, serde_json::to_string_pretty(&v)?)?;
    Ok(())
}

pub fn cli(args: &[String]) -> Result<()> {
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["nueva", folder] => {
            let folder = Path::new(folder);
            if !folder.is_dir() {
                bail!("no existe la carpeta {}", folder.display());
            }
            if !public_keys().is_empty() {
                bail!("este Streamingo ya lleva claves de firma ({KEYS_FILE})");
            }
            let (main, spare) = (private_key_path(), folder.join("streamingo-firma-reserva.key"));
            let public = create(&main, &spare)?;
            println!("Clave principal: {} (solo la abre tu usuario de Windows)", main.display());
            println!("Clave de reserva: {}", spare.display());
            println!("La de reserva va SIN CIFRAR: guárdala fuera de este PC y no la subas a ningún sitio.");
            println!("\nClaves públicas (no son secretas):\n{public}");
            if let Some(repo) = crate::update::repo_dir() {
                let file = repo.join(KEYS_FILE);
                let old = std::fs::read_to_string(&file).unwrap_or_default();
                std::fs::write(&file, format!("{old}{public}")).with_context(|| format!("no se pudo escribir {}; copia ahí las dos líneas", file.display()))?;
                println!("Apuntadas en {}. Falta hacer commit y recompilar.", file.display());
            }
            Ok(())
        }
        ["manifiesto", manifest, exe] => {
            sign_manifest(Path::new(manifest), Path::new(exe), &read_key(&private_key_path())?, &public_keys())?;
            println!("Firmado y comprobado: {manifest}");
            Ok(())
        }
        _ => bail!("uso: streamingo firma nueva CARPETA_RESERVA | streamingo firma manifiesto latest.json streamingo-X.Y.Z.exe"),
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Una clave de usar y tirar: (cómo firma, su pública).
    pub fn test_signer() -> (impl Fn(&str, &str) -> String, Vec<u8>) {
        let pair = key_pair(&new_pkcs8().unwrap()).unwrap();
        let public = pair.public_key().as_ref().to_vec();
        (move |v: &str, sha: &str| sign(&pair, v, sha), public)
    }

    #[test]
    fn solo_vale_la_firma_de_esa_version_y_ese_archivo() {
        let ((sign, key), (other, _)) = (test_signer(), test_signer());
        let (_, spare) = test_signer();
        let (sha, sha2) = ("ab".repeat(32), "cd".repeat(32));
        let keys = vec![spare, key];
        let good = sign("1.9.0", &sha);
        verify(&keys, "1.9.0", &sha, &good).unwrap();
        verify(&keys, "v1.9.0", &sha.to_uppercase(), &good).unwrap();
        assert!(verify(&keys, "1.9.1", &sha, &good).is_err(), "otra versión");
        assert!(verify(&keys, "1.9.0", &sha2, &good).is_err(), "otro archivo");
        assert!(verify(&keys, "1.9.0", &sha, &other("1.9.0", &sha)).is_err(), "otra clave");
        assert!(verify(&keys, "1.9.0", &sha, "").is_err() && verify(&keys, "1.9.0", &sha, "basura").is_err());
        assert!(verify(&[], "1.9.0", &sha, &good).is_err(), "sin claves no se acepta nada");
    }

    #[test]
    fn claves_que_lleva_el_programa_bien_escritas() {
        let lines = KEYS.lines().filter(|l| !l.trim().is_empty() && !l.trim().starts_with('#')).count();
        assert_eq!(public_keys().len(), lines, "hay una línea que no es una clave en {KEYS_FILE}");
    }

    #[test]
    fn crear_claves_y_firmar_un_manifiesto() {
        let dir = std::env::temp_dir().join(format!("streamingo-firma-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (main, spare) = (dir.join("pc").join("principal.key"), dir.join("reserva.key"));
        let keys = parse_keys(&create(&main, &spare).unwrap());
        assert_eq!(keys.len(), 2);
        assert!(create(&main, &spare).is_err(), "nunca se pisan");
        let (exe, manifest) = (dir.join("a.exe"), dir.join("latest.json"));
        std::fs::write(&exe, b"programa").unwrap();
        let sha = crate::update::sha256_hex(b"programa");
        // Cualquiera de las dos sirve para publicar.
        for k in [&main, &spare] {
            std::fs::write(&manifest, format!(r#"{{"version":"1.9.0","url":"https://x/a.exe","sha256":"{sha}"}}"#)).unwrap();
            sign_manifest(&manifest, &exe, &read_key(k).unwrap(), &keys).unwrap();
            let m = crate::update::parse_manifest(&std::fs::read(&manifest).unwrap()).unwrap();
            verify(&keys, &m.version, &m.sha256, &m.signature).unwrap();
        }
        // Una clave que la app no lleva, o un exe que no es el del manifiesto: no se firma.
        assert!(sign_manifest(&manifest, &exe, &key_pair(&new_pkcs8().unwrap()).unwrap(), &keys).is_err());
        std::fs::write(&exe, b"otro").unwrap();
        assert!(sign_manifest(&manifest, &exe, &read_key(&main).unwrap(), &keys).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
