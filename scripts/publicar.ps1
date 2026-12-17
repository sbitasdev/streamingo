<#
.SYNOPSIS
  Publica una versión nueva de NoOBS: sube el número, compila, pasa los tests,
  hace commit, etiqueta vX.Y.Z y lo sube al remoto. Los NoOBS instalados desde este
  repositorio verán el botón «Actualizar a vX.Y.Z» (o con: noobs update).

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

# Binario para quien no tiene git ni cargo: dist\noobs-X.Y.Z.exe y dist\latest.json (con su
# SHA-256). Si NOOBS_DIST_BASE dice dónde se van a subir (p. ej. la URL de una release de
# GitHub), latest.json ya apunta allí; si no, la url queda por rellenar. Subirlo es cosa tuya.
$dist = Join-Path $PWD 'dist'
New-Item -ItemType Directory -Force $dist | Out-Null
$bin = Join-Path $dist "noobs-$Version.exe"
Copy-Item "$PWD\target\release\noobs.exe" $bin -Force
$sha = (Get-FileHash $bin -Algorithm SHA256).Hash.ToLower()
$base = if ($env:NOOBS_DIST_BASE) { $env:NOOBS_DIST_BASE.TrimEnd('/') } else { 'RELLENAR' }
$manifest = [ordered]@{ version = $Version; url = "$base/noobs-$Version.exe"; sha256 = $sha } | ConvertTo-Json
[IO.File]::WriteAllText((Join-Path $dist 'latest.json'), $manifest, $utf8)
# Y el zip portable para los testers (noobs.exe + LEEME.txt).
& (Join-Path $PSScriptRoot 'empaquetar.ps1') $Version

git add Cargo.toml Cargo.lock
git commit -q -m "versión $Version"
git tag -a "v$Version" -m "NoOBS $Version"
git push -q origin HEAD --follow-tags

# Release en GitHub con el zip: los testers (con acceso al repositorio) la descargan de ahí.
# gh guarda la sesión donde diga GH_CONFIG_DIR (variable de usuario).
$gh = Join-Path $env:ProgramFiles 'GitHub CLI\gh.exe'
if (-not (Test-Path $gh)) { $gh = (Get-Command gh -ErrorAction SilentlyContinue).Source }
$zip = Join-Path $dist "NoOBS-$Version.zip"
if ($gh) {
  $notes = "Zip portable para la beta: descomprímelo y abre noobs.exe (ver LEEME.txt). Para actualizar, sustituye noobs.exe por el de este zip: la configuración se conserva."
  & $gh release create "v$Version" $zip $bin (Join-Path $dist 'latest.json') --title "NoOBS $Version" --notes $notes
  if ($LASTEXITCODE -ne 0) { Write-Warning "No se pudo crear la release en GitHub; sube $zip a mano." }
} else {
  Write-Warning "No está gh (GitHub CLI): sube $zip a una release de GitHub a mano."
}
Write-Host "Publicada v$Version. Los NoOBS instalados la verán en unos minutos (o con: noobs update)."
Write-Host "Binario en $bin (SHA-256 $sha), dist\latest.json y dist\NoOBS-$Version.zip: súbelos donde apunte NOOBS_UPDATE_URL."
