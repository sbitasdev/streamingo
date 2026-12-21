use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    // Controles comunes v6 (aspecto moderno) sin archivo .rc: el enlazador incrusta el manifiesto.
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!(
        "cargo:rustc-link-arg-bins=/MANIFESTDEPENDENCY:type='win32' name='Microsoft.Windows.Common-Controls' version='6.0.0.0' processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'"
    );
    icon();
}

/// Incrusta res/streamingo.ico en el ejecutable con rc.exe del SDK de Windows. Si no está, se
/// compila igual (sin icono): la autoactualización no debe romperse por esto.
fn icon() {
    println!("cargo:rerun-if-changed=res/streamingo.rc");
    println!("cargo:rerun-if-changed=res/streamingo.ico");
    let Some(rc) = find_rc() else {
        println!("cargo:warning=no se encontró rc.exe (SDK de Windows): el ejecutable sale sin icono");
        return;
    };
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("streamingo.res");
    let status = Command::new(&rc).args(["/nologo", "/fo"]).arg(&out).arg("res/streamingo.rc").status();
    match status {
        Ok(s) if s.success() => println!("cargo:rustc-link-arg-bins={}", out.display()),
        _ => println!("cargo:warning=rc.exe falló: el ejecutable sale sin icono"),
    }
}

fn find_rc() -> Option<PathBuf> {
    if let Some(rc) = std::env::var_os("RC").map(PathBuf::from).filter(|p| p.is_file()) {
        return Some(rc);
    }
    let base = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut versions: Vec<PathBuf> = std::fs::read_dir(base).ok()?.flatten().map(|e| e.path()).filter(|p| p.join(r"x64\rc.exe").is_file()).collect();
    versions.sort();
    versions.pop().map(|v| v.join(r"x64\rc.exe"))
}
