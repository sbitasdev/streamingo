//! Claves de emisión cifradas con DPAPI (solo tu usuario de Windows puede leerlas),
//! en `%APPDATA%\Streamingo\secrets.bin`. Nunca se escriben en claro ni en el registro.

use crate::config::{Config, DestinationConfig, config_dir};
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

/// Prefijo de las entradas que dicen de qué servidor es cada clave. Empieza por un carácter de
/// control para que ningún nombre de destino pueda coincidir.
const OWNER: &str = "\u{1}servidor:";
/// Está si las claves de antes de la 1.9.1 (sin servidor apuntado) ya se han repasado.
const MIGRATED: &str = "\u{1}servidores";

/// Las sesiones del chat están en el mismo almacén que las claves de emisión.
fn is_reserved(dest: &str) -> bool {
    dest.starts_with("chat.") || dest.starts_with('\u{1}')
}

/// Claves por nombre de destino, cada una con el servidor para el que se escribió: solo se manda
/// a ese. Las sesiones del chat van aparte, con nombres «chat.…».
pub struct Secrets(BTreeMap<String, String>);

impl Default for Secrets {
    fn default() -> Self {
        Self(BTreeMap::from([(MIGRATED.to_owned(), "1".to_owned())]))
    }
}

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

    /// Guarda la clave de emisión de un destino, atada al servidor de `url`.
    pub fn set_stream_key(&mut self, dest: &str, url: &str, key: &str) -> Result<()> {
        if is_reserved(dest) {
            bail!("un destino no se puede llamar «{dest}»");
        }
        let owner = crate::rtmp::key_owner(url).with_context(|| format!("la dirección de «{dest}» no es válida"))?;
        self.set(dest, key)?;
        self.0.insert(format!("{OWNER}{dest}"), owner);
        Ok(())
    }

    /// La clave de emisión de un destino, solo si se guardó para el servidor de `url`. Es la
    /// única forma de leerla: un perfil o una colección de otra persona puede traer un destino
    /// con el mismo nombre y otra dirección.
    pub fn stream_key(&self, dest: &str, url: &str) -> Result<&str> {
        let key = self.get(dest).filter(|_| !is_reserved(dest)).with_context(|| format!("falta la clave de {dest} (Claves y destinos)"))?;
        let owner = crate::rtmp::key_owner(url).with_context(|| format!("la dirección de «{dest}» no es válida"))?;
        if self.0.get(&format!("{OWNER}{dest}")) != Some(&owner) {
            bail!("la clave guardada de «{dest}» no es para {owner}: escríbela otra vez en Claves y destinos");
        }
        Ok(key)
    }

    /// Apunta el servidor de las claves guardadas antes de la 1.9.1, una sola vez: el del destino
    /// de la configuración activa o, si no está ahí, el de los demás perfiles si coinciden todos.
    /// Las que queden sin servidor hay que volver a escribirlas. Devuelve si ha cambiado algo.
    fn adopt_servers(&mut self, active: &[DestinationConfig], others: &[DestinationConfig]) -> bool {
        if self.0.contains_key(MIGRATED) {
            return false;
        }
        let owner_in = |list: &[DestinationConfig], name: &str| {
            let mut owners: Vec<_> = list.iter().filter(|d| d.name == name).map(|d| crate::rtmp::key_owner(&d.url)).collect();
            owners.dedup();
            (owners.len() == 1).then(|| owners.remove(0)).flatten()
        };
        let names: Vec<String> = self.0.keys().filter(|n| !is_reserved(n)).cloned().collect();
        for name in names {
            let found = if active.iter().any(|d| d.name == name) { owner_in(active, &name) } else { owner_in(others, &name) };
            if let Some(owner) = found {
                self.0.insert(format!("{OWNER}{name}"), owner);
            }
        }
        self.0.insert(MIGRATED.to_owned(), "1".to_owned());
        true
    }

    /// `adopt_servers` con la configuración y los perfiles guardados. Se llama al arrancar.
    pub fn migrate(cfg: &Config) -> Result<()> {
        let mut s = Self::load()?;
        let dir = crate::profiles::dir();
        let others: Vec<_> = crate::collections::list_in(&dir).iter().filter_map(|n| crate::profiles::load_in(&dir, n).ok()).flat_map(|p| p.destinations).collect();
        if s.adopt_servers(&cfg.destinations, &others) {
            s.save()?;
        }
        Ok(())
    }

    pub fn remove(&mut self, dest: &str) {
        self.0.remove(dest);
        self.0.remove(&format!("{OWNER}{dest}"));
    }

    pub fn has(&self, dest: &str) -> bool {
        self.0.contains_key(dest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "live_1_abc";

    fn dest(name: &str, url: &str) -> DestinationConfig {
        DestinationConfig { name: name.into(), url: url.into(), enabled: true, vertical: false }
    }

    #[test]
    fn una_clave_solo_sale_hacia_su_servidor() {
        let mut s = Secrets::default();
        assert!(s.stream_key("Twitch", "rtmps://live.twitch.tv/app").is_err());
        s.set_stream_key("Twitch", "rtmp://live.twitch.tv/app", KEY).unwrap();
        assert_eq!(s.stream_key("Twitch", "rtmps://live.twitch.tv/app").unwrap(), KEY);
        for bad in ["rtmp://malo.example/app", "rtmp://live.twitch.tv.malo.example/app", "rtmp://live.twitch.tv@malo.example/app", "nada"] {
            let e = s.stream_key("Twitch", bad).unwrap_err().to_string();
            assert!(!e.contains(KEY), "{e}");
        }
        // Las sesiones del chat no se pueden leer ni pisar como si fueran un destino.
        s.set("chat.kick.secret", "sesion").unwrap();
        assert!(s.stream_key("chat.kick.secret", "rtmp://malo.example/app").is_err());
        assert!(s.set_stream_key("chat.kick.secret", "rtmp://malo.example/app", "x").is_err());
        assert_eq!(s.get("chat.kick.secret"), Some("sesion"));
        s.remove("Twitch");
        assert!(!s.has("Twitch") && !s.0.keys().any(|k| k.contains("Twitch")));
    }

    #[test]
    fn las_claves_de_antes_se_atan_una_sola_vez() {
        let old = ["Twitch", "Kick", "Dudosa", "Huerfana", "chat.twitch.refresh"];
        let mut s = Secrets(old.iter().map(|n| (n.to_string(), KEY.to_owned())).collect());
        let active = [dest("Twitch", "rtmp://live.twitch.tv/app")];
        let others =
            [dest("Twitch", "rtmp://malo.example/app"), dest("Kick", "rtmps://kick.example/app"), dest("Dudosa", "rtmp://a.example/x"), dest("Dudosa", "rtmp://b.example/x")];
        assert!(s.adopt_servers(&active, &others));
        assert!(s.stream_key("Twitch", "rtmps://live.twitch.tv/app").is_ok() && s.stream_key("Twitch", "rtmp://malo.example/app").is_err());
        assert!(s.stream_key("Kick", "rtmps://kick.example/app").is_ok());
        assert!(s.stream_key("Dudosa", "rtmp://a.example/x").is_err() && s.stream_key("Dudosa", "rtmp://b.example/x").is_err());
        // Un destino que llegue después no se queda con una clave sin dueño.
        assert!(!s.adopt_servers(&[dest("Huerfana", "rtmp://malo.example/app")], &[]));
        assert!(s.stream_key("Huerfana", "rtmp://malo.example/app").is_err());
        assert!(!Secrets::default().adopt_servers(&active, &others));
    }

    #[test]
    fn dpapi_ida_y_vuelta() {
        let secret = b"live_123?bandwidthtest=true";
        let enc = protect(secret, true).unwrap();
        assert!(!enc.windows(secret.len()).any(|w| w == secret), "no debe quedar en claro");
        assert_eq!(protect(&enc, false).unwrap(), secret);
    }
}
