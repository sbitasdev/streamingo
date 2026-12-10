# NoOBS

App de directo nativa para Windows, en Rust: captura, composición y multistream en la GPU, sin OBS.
Diseño y hitos en [docs/ARQUITECTURA.md](docs/ARQUITECTURA.md).

## Estado

- [x] H0. Base: proyecto, registro (`%LOCALAPPDATA%\NoOBS\logs\noobs.log`), CLI.
- [~] H1. Emite algo: captura del monitor (WGC) → NV12 en la GPU → H.264 por hardware (NVENC vía Media Foundation)
  → FLV/RTMP. Probado a archivo; falta probarlo contra Twitch.
- [x] H2. Audio: micro, escritorio y **audio por aplicación** (loopback por proceso, con su árbol de procesos),
  mezclador a 48 kHz estéreo con corrección de deriva, AAC-LC con Media Foundation, mismo reloj que el vídeo.
  Verificado con un tono de 440 Hz decodificado de vuelta. Falta: retardo ajustable por fuente.
- [ ] H3. Escenas · H4. Multistream y grabación · H5. Interfaz · H6. Integraciones · H7. Extras

## Compilar y probar

```powershell
cargo test                                   # núcleo RTMP/FLV/AMF0
cargo run -- selftest --secs 10 --flv prueba.flv --mic --app Discord.exe --app "YouTube Music.exe"
```

Audio: `--mic` (entrada por defecto), `--desktop` (todo lo que suena) y `--app <ejecutable>` (solo ese programa;
se puede repetir). Si el programa no está abierto, se reintenta cada 2 s.

Emitir a Twitch en **modo prueba** (no sale en el canal ni avisa a nadie; se ve en Twitch Inspector):

```powershell
$env:NOOBS_STREAM_KEY = "<tu clave>?bandwidthtest=true"
cargo run -- selftest --secs 60 --rtmp rtmp://live.twitch.tv/app
```

La clave se lee de la variable de entorno y nunca se escribe en el registro.
