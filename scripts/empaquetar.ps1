<#
.SYNOPSIS
  Empaqueta Streamingo para la beta: dist\Streamingo-X.Y.Z.zip con una carpeta Streamingo que lleva
  streamingo.exe, LEEME.txt y los textos legales (licencia, términos, privacidad y avisos de
  las bibliotecas, que genera scripts\avisos.py). Portable: se descomprime y se abre, sin instalar nada.
  Lo llama publicar.ps1; también se puede lanzar solo para probarlo.

.EXAMPLE
  .\scripts\empaquetar.ps1 1.7.0
#>
param(
  [Parameter(Mandatory = $true)][string]$Version,
  [string]$Exe = ''
)
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
if (-not $Exe) { $Exe = Join-Path $PWD 'target\release\streamingo.exe' }
if (-not (Test-Path $Exe)) { throw "No está ${Exe}: compila antes (cargo build --release)." }

# Sin STREAMINGO_UPDATE_URL al compilar, el Streamingo del zip no sabrá dónde buscar versiones nuevas.
if (-not $env:STREAMINGO_UPDATE_URL) {
  Write-Warning "STREAMINGO_UPDATE_URL no estaba puesto: este zip no se actualizará solo (habrá que mandar el nuevo a mano)."
}

$dist = Join-Path $PWD 'dist'
New-Item -ItemType Directory -Force $dist | Out-Null
$zip = Join-Path $dist "Streamingo-$Version.zip"
if (Test-Path $zip) { Remove-Item $zip -Force }

# Licencias de las bibliotecas que van dentro del exe (las MIT/Apache/BSD piden acompañarlo).
$avisos = Join-Path $dist 'AVISOS-TERCEROS.txt'
python (Join-Path $PSScriptRoot 'avisos.py') $avisos
if ($LASTEXITCODE -ne 0) { throw 'No se pudieron generar los avisos de terceros (scripts\avisos.py).' }

# Entradas con «/» (Compress-Archive de PowerShell 5 usa «\», que algunos descompresores no entienden).
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
$archive = [IO.Compression.ZipFile]::Open($zip, 'Create')
try {
  $level = [IO.Compression.CompressionLevel]::Optimal
  [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $Exe, 'Streamingo/streamingo.exe', $level)
  [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, (Join-Path $PWD 'res\beta\LEEME.txt'), 'Streamingo/LEEME.txt', $level)
  foreach ($f in 'LICENSE', 'TERMINOS.md', 'PRIVACIDAD.md') {
    [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, (Join-Path $PWD $f), "Streamingo/$f", $level)
  }
  [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $avisos, 'Streamingo/AVISOS-TERCEROS.txt', $level)
} finally {
  $archive.Dispose()
}
$mb = [math]::Round((Get-Item $zip).Length / 1MB, 1)
Write-Host "Zip portable: $zip ($mb MB)"
