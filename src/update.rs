//! Autoactualización con git: NoOBS se ejecuta desde su propio repositorio
//! (`target\release\noobs.exe`), así que actualizarse es traer la etiqueta de versión
//! más nueva del remoto, recompilar y reiniciar.
//!
//! - Las versiones son etiquetas `vX.Y.Z` (ver `scripts\publicar.ps1`).
//! - Solo avanza en línea recta (`merge --ff-only`): si hay cambios locales sin guardar
//!   o la rama se separó, no toca nada y lo dice.
//! - Windows no deja sobrescribir un .exe en marcha, pero sí renombrarlo: el actual pasa a
//!   `noobs.old.exe` mientras se compila el nuevo (y se borra en el siguiente arranque).
//!   Si la compilación falla, se devuelve a su sitio.

use anyhow::{Context, Result, anyhow, bail};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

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

/// Carpeta del repositorio desde la que se ejecuta este NoOBS (None si no es un clon).
pub fn repo_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.ancestors().skip(1).find(|d| d.join(".git").exists() && d.join("Cargo.toml").exists()).map(Path::to_path_buf)
}

fn run(program: &Path, args: &[&str], dir: &Path) -> Result<String> {
    let out = Command::new(program)
        .args(args)
        .current_dir(dir)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .with_context(|| format!("no se pudo ejecutar {}", program.display()))?;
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

/// Pregunta al remoto si hay versión nueva. Ok(None) = al día.
pub fn check() -> Result<Option<String>> {
    let repo = repo_dir().ok_or_else(|| anyhow!("este NoOBS no se ejecuta desde su repositorio git"))?;
    check_in(&repo, CURRENT)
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
    let repo = repo_dir().ok_or_else(|| anyhow!("este NoOBS no se ejecuta desde su repositorio git"))?;
    apply_in(&repo, tag, progress)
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

    let exe = repo.join("target").join("release").join("noobs.exe");
    let old = exe.with_file_name("noobs.old.exe");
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
    if let Some(repo) = repo_dir() {
        let old = repo.join("target").join("release").join("noobs.old.exe");
        if old.exists() && std::env::current_exe().ok().as_deref() != Some(old.as_path()) {
            let _ = std::fs::remove_file(old);
        }
    }
}

/// Arranca el ejecutable nuevo, que espera a que este termine antes de abrir puertos
/// (obs-websocket, chat en pantalla). Quien llama debe salir justo después.
pub fn relaunch(exe: &Path) -> Result<()> {
    Command::new(exe).env("NOOBS_WAIT_PID", std::process::id().to_string()).spawn().with_context(|| format!("no se pudo abrir {}", exe.display()))?;
    Ok(())
}

/// Si venimos de una actualización, espera (máximo 15 s) a que se cierre el NoOBS anterior.
pub fn wait_for_previous() {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
    let Some(pid) = std::env::var("NOOBS_WAIT_PID").ok().and_then(|p| p.parse::<u32>().ok()) else { return };
    unsafe {
        std::env::remove_var("NOOBS_WAIT_PID");
        if let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            let _ = WaitForSingleObject(h, 15_000);
            let _ = CloseHandle(h);
        }
    }
}

/// `noobs update [--check]`
pub fn cli(args: &[String]) -> Result<()> {
    println!("NoOBS {CURRENT}");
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
}
