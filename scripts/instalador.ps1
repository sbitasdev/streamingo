<#
.SYNOPSIS
  Hace el instalador de Streamingo con Inno Setup: dist\Streamingo-X.Y.Z-instalador.exe.
  Lleva streamingo.exe, la licencia, los términos, la privacidad y los avisos de terceros.
  Lo llama publicar.ps1; también se puede lanzar solo para probarlo.

  Inno Setup (gratis): winget install JRSoftware.InnoSetup. Se busca ISCC.exe en la variable
  ISCC, en el PATH, en D:\Herramientas\InnoSetup y donde lo deja su instalador.

.EXAMPLE
  .\scripts\instalador.ps1 1.7.0
#>
param(
  [Parameter(Mandatory = $true)][string]$Version
)
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
if (-not (Test-Path 'target\release\streamingo.exe')) { throw 'No está target\release\streamingo.exe: compila antes (cargo build --release).' }

$candidatos = @(
  $env:ISCC,
  (Get-Command ISCC.exe -ErrorAction SilentlyContinue).Source,
  'D:\Herramientas\InnoSetup\ISCC.exe',
  (Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 6\ISCC.exe'),
  (Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 6\ISCC.exe'),
  (Join-Path $env:ProgramFiles 'Inno Setup 6\ISCC.exe')
) | Where-Object { $_ -and (Test-Path $_) }
$iscc = $candidatos | Select-Object -First 1
if (-not $iscc) { throw 'No encuentro Inno Setup (ISCC.exe). Instálalo con: winget install JRSoftware.InnoSetup' }

# Los avisos de las bibliotecas, como en el zip.
$dist = Join-Path $PWD 'dist'
New-Item -ItemType Directory -Force $dist | Out-Null
$avisos = Join-Path $dist 'AVISOS-TERCEROS.txt'
python (Join-Path $PSScriptRoot 'avisos.py') $avisos
if ($LASTEXITCODE -ne 0) { throw 'No se pudieron generar los avisos de terceros (scripts\avisos.py).' }

& $iscc /Q "/DVersion=$Version" "/DAvisos=$avisos" (Join-Path $PWD 'installer\streamingo.iss')
if ($LASTEXITCODE -ne 0) { throw "Inno Setup falló ($LASTEXITCODE)." }
$exe = Join-Path $dist "Streamingo-$Version-instalador.exe"
$mb = [math]::Round((Get-Item $exe).Length / 1MB, 1)
Write-Host "Instalador: $exe ($mb MB)"
