//! Autoactualización con git: Streamingo se ejecuta desde su propio repositorio
//! (`target\release\streamingo.exe`), así que actualizarse es traer la etiqueta de versión
//! más nueva del remoto, recompilar y reiniciar.
//!
//! - Las versiones son etiquetas `vX.Y.Z` (ver `scripts\publicar.ps1`).
//! - Solo avanza en línea recta (`merge --ff-only`): si hay cambios locales sin guardar
//!   o la rama se separó, no toca nada y lo dice.
//! - Windows no deja sobrescribir un .exe en marcha, pero sí renombrarlo: el actual pasa a
//!   `streamingo.old.exe` mientras se compila el nuevo (y se borra en el siguiente arranque).
//!   Si la compilación falla, se devuelve a su sitio.
//!
//! Canal de binarios (el instalador y la portable): si Streamingo no está en su repositorio, mira
//! el `latest.json` de la última release de GitHub (`DEFAULT_MANIFEST`, o `STREAMINGO_UPDATE_URL`
//! al compilar o al ejecutar), un `latest.json` como `{"version":"1.7.0","url":"https://…/streamingo-1.7.0.exe","sha256":"…"}`
//! (lo sube `scripts\publicar.ps1` a la release), con su firma en `signature` (ver `firma.rs`).
//! Sin firma válida no se ofrece. Se descarga el .exe, se comprueba su SHA-256 y se cambia por el actual con el mismo truco del renombrado.

use anyhow::{Context, Result, anyhow, bail};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Topes de lo que se descarga (el exe ocupa unos 8 MB).
const MAX_MANIFEST: usize = 1024 * 1024;
const MAX_EXE: usize = 256 * 1024 * 1024;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

/// "v1.2.3" o "1.2.3" → (1, 2, 3).
pub fn parse_version(s: &str) -> Option<(u32, u32, u32)> {
    let s = s.trim().strip_prefix('v').unwrap_or(s.trim());
    let mut it = s.split('.').map(|p| p.parse::<u32>().ok());
    let v = (it.next()??, it.next()??, it.next()??);
    it.next().is_none().then_some(v)
}

/// La etiqueta de versión más alta de la lista, si es más nueva que `current`.
pub fn newest_after<'a>(tags: impl Iterator<Item = &'a str>, current: &str) -> Option<String> {
    let cur = parse_version(current)?;
    tags.filter_map(|t| parse_version(t).map(|v| (v, t))).filter(|(v, _)| *v > cur).max_by_key(|(v, _)| *v).map(|(_, t)| t.trim().to_owned())
}

/// Carpeta del repositorio desde la que se ejecuta este Streamingo (None si no es un clon).
pub fn repo_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.ancestors().skip(1).find(|d| d.join(".git").exists() && d.join("Cargo.toml").exists()).map(Path::to_path_buf)
}

fn run(program: &Path, args: &[&str], dir: &Path) -> Result<String> {
    let out = Command::new(program).args(args).current_dir(dir).creation_flags(CREATE_NO_WINDOW).output().with_context(|| format!("no se pudo ejecutar {}", program.display()))?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let tail: Vec<&str> = err.lines().rev().take(8).collect::<Vec<_>>().into_iter().rev().collect();
        bail!("{} {}: {}", program.file_name().unwrap_or_default().to_string_lossy(), args.join(" "), tail.join("\n"));
    }
    Ok(text)
}

fn git(repo: &Path, args: &[&str]) -> Result<String> {
    run(Path::new("git"), args, repo)
}

fn cargo() -> PathBuf {
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default();
    let local = home.join(".cargo").join("bin").join("cargo.exe");
    if local.exists() { local } else { PathBuf::from("cargo") }
}

/// De dónde salen las versiones nuevas.
pub enum Channel {
    /// Ejecutándose desde su repositorio: git + cargo.
    Git(PathBuf),
    /// Un `latest.json` con el binario y su SHA-256.
    Binary(String),
}

/// Dónde están las versiones publicadas: el `latest.json` de la última release de GitHub
/// (lo sube `scripts\publicar.ps1`; GitHub redirige `latest/download` a la más nueva).
pub const DEFAULT_MANIFEST: &str = "https://github.com/sbitasdev/streamingo/releases/latest/download/latest.json";

/// La dirección del `latest.json`: la variable de entorno manda sobre la de compilación, y
/// sin ninguna, las releases de GitHub. `STREAMINGO_UPDATE_URL=no` lo apaga.
fn manifest_url() -> Option<String> {
    let url = std::env::var("STREAMINGO_UPDATE_URL").ok().or_else(|| option_env!("STREAMINGO_UPDATE_URL").map(str::to_owned)).unwrap_or_else(|| DEFAULT_MANIFEST.to_owned());
    Some(url).filter(|u| !u.trim().is_empty() && u.trim() != "no")
}

/// None = este Streamingo no sabe actualizarse (ni repositorio ni dirección de binarios).
pub fn channel() -> Option<Channel> {
    repo_dir().map(Channel::Git).or_else(|| manifest_url().map(Channel::Binary))
}

#[derive(Debug, PartialEq, serde::Deserialize)]
pub struct Manifest {
    pub version: String,
    pub url: String,
    pub sha256: String,
    /// Firma de la versión y el SHA-256 (ver `firma.rs`).
    #[serde(default)]
    pub signature: String,
}

pub fn parse_manifest(body: &[u8]) -> Result<Manifest> {
    let m: Manifest = serde_json::from_slice(body).context("latest.json no válido")?;
    if parse_version(&m.version).is_none() {
        bail!("latest.json: «{}» no es una versión", m.version);
    }
    if m.sha256.len() != 64 || !m.sha256.chars().all(|c| c.is_ascii_hexdigit()) {
        bail!("latest.json: el sha256 no tiene 64 cifras hexadecimales");
    }
    Ok(m)
}

/// Trae el `latest.json` y comprueba su firma con `keys`.
fn fetch_manifest(url: &str, keys: &[Vec<u8>]) -> Result<Manifest> {
    let m = parse_manifest(&http_get(url, MAX_MANIFEST)?)?;
    crate::firma::verify(keys, &m.version, &m.sha256, &m.signature)?;
    Ok(m)
}

/// Pregunta si hay versión nueva. Ok(None) = al día.
pub fn check() -> Result<Option<String>> {
    match channel().ok_or_else(|| anyhow!("este Streamingo no sabe de dónde actualizarse (ni repositorio git ni STREAMINGO_UPDATE_URL)"))? {
        Channel::Git(repo) => check_in(&repo, CURRENT),
        Channel::Binary(url) => {
            let m = fetch_manifest(&url, &crate::firma::public_keys())?;
            Ok(newest_after(std::iter::once(m.version.as_str()), CURRENT).map(|v| format!("v{}", v.trim_start_matches('v'))))
        }
    }
}

pub fn check_in(repo: &Path, current: &str) -> Result<Option<String>> {
    if git(repo, &["remote"])?.trim().is_empty() {
        bail!("el repositorio no tiene remoto (git remote add origin …)");
    }
    git(repo, &["fetch", "--tags", "--force", "--quiet", "origin"])?;
    let tags = git(repo, &["tag", "--list", "v*"])?;
    Ok(newest_after(tags.lines(), current))
}

/// Trae `tag`, recompila y devuelve la ruta del ejecutable nuevo. `progress` recibe
/// mensajes cortos para la barra de estado.
pub fn apply(tag: &str, progress: &dyn Fn(&str)) -> Result<PathBuf> {
    match channel().ok_or_else(|| anyhow!("este Streamingo no sabe de dónde actualizarse"))? {
        Channel::Git(repo) => apply_in(&repo, tag, progress),
        Channel::Binary(url) => {
            let exe = std::env::current_exe()?;
            apply_binary(&url, &crate::firma::public_keys(), tag, &exe, progress)
        }
    }
}

/// Descarga el binario del `latest.json`, comprueba la firma y el SHA-256 y lo pone en lugar de `exe`
/// (el actual pasa a `streamingo.old.exe`). Si algo falla, `exe` queda como estaba.
pub fn apply_binary(manifest_url: &str, keys: &[Vec<u8>], tag: &str, exe: &Path, progress: &dyn Fn(&str)) -> Result<PathBuf> {
    let m = fetch_manifest(manifest_url, keys)?;
    if parse_version(&m.version) != parse_version(tag) {
        bail!("latest.json ya no anuncia {tag} sino {}", m.version);
    }
    progress(&format!("descargando {tag}…"));
    let bytes = http_get(&m.url, MAX_EXE).context("no se pudo descargar la versión nueva")?;
    let got = sha256_hex(&bytes);
    if !got.eq_ignore_ascii_case(&m.sha256) {
        bail!("el archivo descargado no coincide con su SHA-256 (esperado {}, llegó {got}): no se instala", m.sha256);
    }
    let new = exe.with_file_name("streamingo.new.exe");
    let old = exe.with_file_name("streamingo.old.exe");
    std::fs::write(&new, &bytes).with_context(|| format!("no se pudo escribir {}", new.display()))?;
    let _ = std::fs::remove_file(&old);
    std::fs::rename(exe, &old).with_context(|| format!("no se pudo apartar {}", exe.display()))?;
    if let Err(e) = std::fs::rename(&new, exe) {
        let _ = std::fs::rename(&old, exe);
        return Err(e).with_context(|| format!("no se pudo poner la versión nueva en {}", exe.display()));
    }
    Ok(exe.to_path_buf())
}

pub fn sha256_hex(data: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

/// GET de una dirección https:// (o http:// solo a 127.0.0.1/localhost, para pruebas), con
/// hasta 5 redirecciones (GitHub manda los binarios a otro servidor) y `max` bytes de respuesta.
pub fn http_get(url: &str, max: usize) -> Result<Vec<u8>> {
    use crate::chat::read_response;
    use std::io::Write;
    let mut url = url.to_owned();
    for _ in 0..6 {
        let (tls, host, port, path) = split_url(&url)?;
        let req = format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: Streamingo/{CURRENT}\r\nAccept: */*\r\nConnection: close\r\n\r\n");
        let raw = if tls {
            let mut s = crate::chat::tls_connect(&host, port)?;
            s.write_all(req.as_bytes())?;
            s.flush()?;
            read_response(&mut s, max)?
        } else {
            let mut s = std::net::TcpStream::connect((host.as_str(), port))?;
            s.set_read_timeout(Some(std::time::Duration::from_secs(60)))?;
            s.write_all(req.as_bytes())?;
            read_response(&mut s, max)?
        };
        let split = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or_else(|| anyhow!("respuesta vacía de {host}"))?;
        let head = String::from_utf8_lossy(&raw[..split]).into_owned();
        let status = head.lines().next().unwrap_or("").to_owned();
        let code: u16 = status.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
        if (300..400).contains(&code) {
            let loc = head.lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case("location")).map(|(_, v)| v.trim().to_owned()));
            url = loc.ok_or_else(|| anyhow!("{host} redirige sin decir adónde"))?;
            continue;
        }
        if code != 200 {
            bail!("{host} respondió {status}");
        }
        let mut body = raw[split + 4..].to_vec();
        if head.to_ascii_lowercase().contains("transfer-encoding: chunked") {
            body = crate::chat::dechunk(&body)?;
        }
        return Ok(body);
    }
    bail!("demasiadas redirecciones")
}

/// "https://host[:puerto]/ruta" → (tls, host, puerto, ruta).
fn split_url(url: &str) -> Result<(bool, String, u16, String)> {
    let (tls, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (false, r)
    } else {
        bail!("dirección no válida: {url}");
    };
    let (hostport, path) = rest.split_once('/').map_or((rest, "/".to_owned()), |(h, p)| (h, format!("/{p}")));
    let (host, port) = match hostport.rsplit_once(':') {
        Some((h, p)) => (h.to_owned(), p.parse().with_context(|| format!("puerto no válido en {url}"))?),
        None => (hostport.to_owned(), if tls { 443 } else { 80 }),
    };
    if !tls && host != "127.0.0.1" && host != "localhost" {
        bail!("sin cifrar solo se aceptan direcciones locales: {url}");
    }
    Ok((tls, host, port, path))
}

pub fn apply_in(repo: &Path, tag: &str, progress: &dyn Fn(&str)) -> Result<PathBuf> {
    if parse_version(tag).is_none() {
        bail!("«{tag}» no es una etiqueta de versión");
    }
    let dirty = git(repo, &["status", "--porcelain", "--untracked-files=no"])?;
    if !dirty.trim().is_empty() {
        bail!("hay cambios sin guardar en {}; guárdalos (commit) o descártalos antes de actualizar", repo.display());
    }
    progress(&format!("descargando {tag}…"));
    git(repo, &["merge", "--ff-only", "--quiet", tag]).context("la rama local se separó de la publicada: actualiza a mano")?;

    let exe = repo.join("target").join("release").join("streamingo.exe");
    let old = exe.with_file_name("streamingo.old.exe");
    let _ = std::fs::remove_file(&old);
    let moved = exe.exists() && std::fs::rename(&exe, &old).is_ok();
    progress(&format!("compilando {tag} (unos minutos)…"));
    match run(&cargo(), &["build", "--release", "--quiet"], repo) {
        Ok(_) if exe.exists() => Ok(exe),
        result => {
            if moved {
                let _ = std::fs::rename(&old, &exe);
            }
            Err(result.err().unwrap_or_else(|| anyhow!("la compilación no dejó {}", exe.display()))).context("no se pudo compilar la versión nueva (sigue la actual)")
        }
    }
}

/// Al arrancar: borra el ejecutable que quedó de la actualización anterior.
pub fn cleanup_old() {
    let current = std::env::current_exe().ok();
    let candidates = [repo_dir().map(|r| r.join("target").join("release").join("streamingo.old.exe")), current.as_ref().map(|e| e.with_file_name("streamingo.old.exe"))];
    for old in candidates.into_iter().flatten() {
        if old.exists() && current.as_deref() != Some(old.as_path()) {
            let _ = std::fs::remove_file(old);
        }
    }
}

/// Arranca el ejecutable nuevo, que espera a que este termine antes de abrir puertos
/// (obs-websocket, chat en pantalla). Quien llama debe salir justo después.
pub fn relaunch(exe: &Path) -> Result<()> {
    Command::new(exe).env("STREAMINGO_WAIT_PID", std::process::id().to_string()).spawn().with_context(|| format!("no se pudo abrir {}", exe.display()))?;
    Ok(())
}

/// Si venimos de una actualización, espera (máximo 15 s) a que se cierre el Streamingo anterior.
pub fn wait_for_previous() {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
    let Some(pid) = std::env::var("STREAMINGO_WAIT_PID").ok().and_then(|p| p.parse::<u32>().ok()) else { return };
    unsafe {
        std::env::remove_var("STREAMINGO_WAIT_PID");
        if let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            let _ = WaitForSingleObject(h, 15_000);
            let _ = CloseHandle(h);
        }
    }
}

/// `streamingo update [--check]`
pub fn cli(args: &[String]) -> Result<()> {
    println!("Streamingo {CURRENT}");
    match check()? {
        None => println!("Estás en la última versión."),
        Some(tag) => {
            println!("Hay versión nueva: {tag}");
            if args.iter().any(|a| a == "--check") {
                return Ok(());
            }
            let exe = apply(&tag, &|m| println!("  {m}"))?;
            println!("Listo: {}", exe.display());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versiones() {
        assert_eq!(parse_version("v1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_version("0.10.0"), Some((0, 10, 0)));
        assert_eq!(parse_version("v1.2"), None);
        assert_eq!(parse_version("v1.2.3-beta"), None);
        let tags = ["v0.1.0", "v0.2.0", "v0.10.1", "basura", "v0.9.9"];
        assert_eq!(newest_after(tags.iter().copied(), "0.2.0"), Some("v0.10.1".into()));
        assert_eq!(newest_after(tags.iter().copied(), "0.10.1"), None);
    }

    #[test]
    fn manifiesto() {
        let sha = "a".repeat(64);
        let ok = format!(r#"{{"version":"1.7.0","url":"https://x/streamingo.exe","sha256":"{sha}"}}"#);
        assert_eq!(parse_manifest(ok.as_bytes()).unwrap().version, "1.7.0");
        assert!(parse_manifest(br#"{"version":"1.7","url":"u","sha256":"x"}"#).is_err());
        let corto = r#"{"version":"1.7.0","url":"u","sha256":"abc"}"#;
        assert!(parse_manifest(corto.as_bytes()).is_err());
    }

    /// Servidor local que contesta `files` (ruta → contenido) hasta que acaba el test.
    fn server(files: std::sync::Arc<parking_lot::Mutex<std::collections::HashMap<String, Vec<u8>>>>) -> u16 {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                let mut buf = [0u8; 2048];
                let n = s.read(&mut buf).unwrap_or(0);
                let path = String::from_utf8_lossy(&buf[..n]).split_whitespace().nth(1).unwrap_or("").to_owned();
                let body = files.lock().get(&path).cloned().unwrap_or_default();
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = s.write_all(&body);
            }
        });
        port
    }

    #[test]
    fn solo_se_instala_lo_firmado() {
        let dir = std::env::temp_dir().join(format!("streamingo-actualizar-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("streamingo.exe");
        std::fs::write(&exe, b"viejo").unwrap();
        let files = std::sync::Arc::new(parking_lot::Mutex::new(std::collections::HashMap::new()));
        let port = server(files.clone());
        let ((sign, key), (attacker, _)) = (crate::firma::tests::test_signer(), crate::firma::tests::test_signer());
        let publish = |body: &[u8], signature: Option<String>| {
            let mut m = serde_json::json!({ "version": "9.9.9", "url": format!("http://127.0.0.1:{port}/a.exe"), "sha256": sha256_hex(body) });
            if let Some(s) = signature {
                m["signature"] = s.into();
            }
            let mut f = files.lock();
            f.insert("/a.exe".to_owned(), body.to_vec());
            f.insert("/latest.json".to_owned(), m.to_string().into_bytes());
        };
        let apply = |keys: &[Vec<u8>]| apply_binary(&format!("http://127.0.0.1:{port}/latest.json"), keys, "v9.9.9", &exe, &|_| {});
        let keys = [key];
        // Quien controla la release puede poner su exe y su hash, pero no la firma.
        for bad in [None, Some(attacker("9.9.9", &sha256_hex(b"malo"))), Some(sign("9.9.8", &sha256_hex(b"malo"))), Some(sign("9.9.9", &sha256_hex(b"nuevo")))] {
            publish(b"malo", bad);
            assert!(format!("{:#}", apply(&keys).unwrap_err()).contains("firma"));
            assert_eq!(std::fs::read(&exe).unwrap(), b"viejo");
        }
        assert!(http_get(&format!("http://127.0.0.1:{port}/latest.json"), 50).is_err(), "más grande que el tope");
        publish(b"nuevo", Some(sign("9.9.9", &sha256_hex(b"nuevo"))));
        assert!(apply(&[]).is_err(), "una copia sin claves no se actualiza");
        // Firma buena pero otro exe en el servidor: lo para el SHA-256.
        files.lock().insert("/a.exe".to_owned(), b"malo".to_vec());
        assert!(apply(&keys).is_err());
        assert_eq!(std::fs::read(&exe).unwrap(), b"viejo");
        files.lock().insert("/a.exe".to_owned(), b"nuevo".to_vec());
        apply(&keys).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"nuevo");
        assert_eq!(std::fs::read(dir.join("streamingo.old.exe")).unwrap(), b"viejo");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn direcciones() {
        assert_eq!(split_url("https://github.com/a/b").unwrap(), (true, "github.com".into(), 443, "/a/b".into()));
        assert_eq!(split_url("http://127.0.0.1:8080/latest.json").unwrap(), (false, "127.0.0.1".into(), 8080, "/latest.json".into()));
        assert!(split_url("http://ejemplo.com/x").is_err(), "sin cifrar fuera de local, no");
        assert!(split_url("ftp://x").is_err());
    }

    #[test]
    fn sha256_conocido() {
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}
