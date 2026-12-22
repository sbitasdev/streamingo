//! Claves de emisión cifradas con DPAPI (solo tu usuario de Windows puede leerlas),
//! en `%APPDATA%\Streamingo\secrets.bin`. Nunca se escriben en claro ni en el registro.

use crate::config::config_dir;
use anyhow::{Context, Result, bail};
use std::collections::BTreeMap;
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData};

pub(crate) fn protect(data: &[u8], encrypt: bool) -> Result<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        if encrypt {
            CryptProtectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)?;
        } else {
            CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)?;
        }
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(out.pbData as *mut _)));
        Ok(v)
    }
}

/// Claves por nombre de destino.
#[derive(Default)]
pub struct Secrets(BTreeMap<String, String>);

impl Secrets {
    pub fn load() -> Result<Self> {
        let path = config_dir().join("secrets.bin");
        if !path.exists() {
            return Ok(Self::default());
        }
        let plain = protect(&std::fs::read(&path)?, false).context("no se pudieron descifrar las claves (¿otro usuario de Windows?)")?;
        Ok(Self(serde_json::from_slice(&plain)?))
    }

    pub fn save(&self) -> Result<()> {
        let dir = config_dir();
        std::fs::create_dir_all(&dir)?;
        let enc = protect(&serde_json::to_vec(&self.0)?, true)?;
        let tmp = dir.join("secrets.bin.tmp");
        std::fs::write(&tmp, enc)?;
        std::fs::rename(&tmp, dir.join("secrets.bin"))?;
        Ok(())
    }

    pub fn get(&self, dest: &str) -> Option<&str> {
        self.0.get(dest).map(String::as_str)
    }

    pub fn set(&mut self, dest: &str, key: &str) -> Result<()> {
        if key.trim().is_empty() {
            bail!("la clave está vacía");
        }
        self.0.insert(dest.to_owned(), key.trim().to_owned());
        Ok(())
    }

    pub fn remove(&mut self, dest: &str) {
        self.0.remove(dest);
    }

    pub fn has(&self, dest: &str) -> bool {
        self.0.contains_key(dest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dpapi_ida_y_vuelta() {
        let secret = b"live_123?bandwidthtest=true";
        let enc = protect(secret, true).unwrap();
        assert!(!enc.windows(secret.len()).any(|w| w == secret), "no debe quedar en claro");
        assert_eq!(protect(&enc, false).unwrap(), secret);
    }
}
