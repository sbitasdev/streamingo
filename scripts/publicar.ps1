<#
.SYNOPSIS
  Publica una versión nueva de Streamingo: sube el número, compila, pasa los tests,
  hace commit, etiqueta vX.Y.Z y lo sube al remoto. Los Streamingo instalados desde este
  repositorio verán el botón «Actualizar a vX.Y.Z» (o con: streamingo update).

.EXAMPLE
  .\scripts\publicar.ps1 0.2.0
#>
param([Parameter(Mandatory = $true)][string]$Version)
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)

if ($Version -notmatch '^\d+\.\d+\.\d+$') { throw "La versión tiene que ser X.Y.Z (por ejemplo 0.2.0)" }
if (git status --porcelain --untracked-files=no) { throw "Hay cambios sin commit: guárdalos antes de publicar." }
if (-not (git remote)) { throw "El repositorio no tiene remoto (git remote add origin <url>)." }
if (git tag --list "v$Version") { throw "La etiqueta v$Version ya existe." }
# Las actualizaciones van firmadas (src/firma.rs): sin claves, las copias instaladas no la aceptarían.
$clave = if ($env:STREAMINGO_FIRMA_CLAVE) { $env:STREAMINGO_FIRMA_CLAVE } else { Join-Path $env:USERPROFILE '.streamingo-firma\principal.key' }
if (-not (Test-Path $clave)) { throw "No está la clave de firma ($clave). Créala con: streamingo firma nueva CARPETA_RESERVA" }
if (-not (Select-String -Path 'src\claves_firma.txt' -Pattern '^\s*[^#\s]' -Quiet)) { throw 'src\claves_firma.txt no tiene claves públicas.' }

# Cargo.toml sin BOM (PowerShell 5 lo pondría con Set-Content).
$utf8 = New-Object System.Text.UTF8Encoding($false)
$toml = [IO.File]::ReadAllText("$PWD\Cargo.toml")
$new = [regex]::Replace($toml, '(?m)^version = "[^"]+"', "version = `"$Version`"", 1)
[IO.File]::WriteAllText("$PWD\Cargo.toml", $new, $utf8)

$cargo = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'
if (-not (Test-Path $cargo)) { $cargo = 'cargo' }
& $cargo test --quiet
if ($LASTEXITCODE -ne 0) { git checkout -- Cargo.toml Cargo.lock; throw "Los tests fallan: no se publica." }
& $cargo build --release --quiet
if ($LASTEXITCODE -ne 0) { git checkout -- Cargo.toml Cargo.lock; throw "No compila en release: no se publica." }

# Binario para quien no tiene git ni cargo: dist\streamingo-X.Y.Z.exe y dist\latest.json (con su
# SHA-256). Si STREAMINGO_DIST_BASE dice dónde se van a subir (p. ej. la URL de una release de
# GitHub), latest.json ya apunta allí; si no, la url queda por rellenar. Subirlo es cosa tuya.
$dist = Join-Path $PWD 'dist'
New-Item -ItemType Directory -Force $dist | Out-Null
$bin = Join-Path $dist "streamingo-$Version.exe"
Copy-Item "$PWD\target\release\streamingo.exe" $bin -Force
$sha = (Get-FileHash $bin -Algorithm SHA256).Hash.ToLower()
# Por defecto, la propia release de GitHub de esta versión (los Streamingo instalados miran
# releases/latest/download/latest.json, ver update.rs).
$base = if ($env:STREAMINGO_DIST_BASE) { $env:STREAMINGO_DIST_BASE.TrimEnd('/') } else { "https://github.com/sbitasdev/streamingo/releases/download/v$Version" }
$manifest = [ordered]@{ version = $Version; url = "$base/streamingo-$Version.exe"; sha256 = $sha } | ConvertTo-Json
$latest = Join-Path $dist 'latest.json'
[IO.File]::WriteAllText($latest, $manifest, $utf8)
# Lo firma el exe recién compilado, que comprueba el resultado con las claves públicas que lleva.
# (Con la tubería, PowerShell espera a que acabe: es un programa de ventana.)
& "$PWD\target\release\streamingo.exe" firma manifiesto $latest $bin | Out-Host
if ($LASTEXITCODE -ne 0) { git checkout -- Cargo.toml Cargo.lock; throw 'No se pudo firmar latest.json: no se publica.' }
# Y el zip portable (streamingo.exe + LEEME.txt + textos legales) y el instalador.
& (Join-Path $PSScriptRoot 'empaquetar.ps1') $Version
& (Join-Path $PSScriptRoot 'instalador.ps1') $Version

git add Cargo.toml Cargo.lock
git commit -q -m "versión $Version"
git tag -a "v$Version" -m "Streamingo $Version"
git push -q origin HEAD --follow-tags

# Release en GitHub con el zip: los testers (con acceso al repositorio) la descargan de ahí.
# gh guarda la sesión donde diga GH_CONFIG_DIR (variable de usuario).
$gh = Join-Path $env:ProgramFiles 'GitHub CLI\gh.exe'
if (-not (Test-Path $gh)) { $gh = (Get-Command gh -ErrorAction SilentlyContinue).Source }
$zip = Join-Path $dist "Streamingo-$Version.zip"
$setup = Join-Path $dist "Streamingo-$Version-instalador.exe"
if ($gh) {
  $notes = "Instalador (Streamingo-$Version-instalador.exe): se instala para tu usuario, sin pedir administrador. Zip portable: descomprímelo y abre streamingo.exe (ver LEEME.txt); para actualizar, sustituye streamingo.exe. La configuración se conserva en los dos casos."
  & $gh release create "v$Version" $setup $zip $bin (Join-Path $dist 'latest.json') --title "Streamingo $Version" --notes $notes
  if ($LASTEXITCODE -ne 0) { Write-Warning "No se pudo crear la release en GitHub; sube $zip a mano." }
} else {
  Write-Warning "No está gh (GitHub CLI): sube $zip a una release de GitHub a mano."
}
Write-Host "Publicada v$Version. Los Streamingo instalados la verán en unos minutos (o con: streamingo update)."
Write-Host "En la release v${Version}: instalador, zip, $bin (SHA-256 $sha) y latest.json, que es lo que miran los Streamingo instalados."
