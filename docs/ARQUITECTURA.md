**Español** · [English](ARCHITECTURE.md)

# Streamingo — Arquitectura

App de directo nativa para Windows, en Rust, que sustituye a OBS + Aitum Multistream + Social Stream Ninja
en un solo programa. **Escrita de cero.**

## Principios

1. **El vídeo no toca la CPU.** Captura, composición, vista previa y codificación comparten texturas D3D11 en la GPU.
2. **Codificar una vez, enviar a todos.** Un codificador por lienzo; cada destino RTMP tiene su hilo y su cola.
   Un destino lento o caído descarta lo suyo y se reconecta solo.
3. **Sin redibujar lo que no cambia.** El compositor solo vuelve a dibujar un lienzo si una fuente trajo frame nuevo.
4. **Compatible con lo que ya tienes.** Los overlays HTML funcionan como fuentes web, y Streamingo habla un
   subconjunto de **obs-websocket v5**, así que `server.js`, `deck.js` y `herramientas/obs.js` siguen funcionando.
5. **Pocas dependencias.** Sin ffmpeg, sin CEF, sin Electron. Todo con APIs de Windows a través del crate `windows`.

## Piezas

| Pieza | API de Windows | Notas |
|---|---|---|
| Dispositivo GPU | D3D11 (+ DXGI) | Un único `ID3D11Device` multihilo compartido por todo |
| Captura de pantalla y ventana | Windows.Graphics.Capture | Sirve para LoL en ventana sin bordes. Sin borde amarillo (`IsBorderRequired = false`) |
| Cámara | Media Foundation Source Reader | Con `IMFDXGIDeviceManager` para recibir texturas. Vale para NVIDIA Broadcast (cámara virtual) |
| Fuentes web | WebView2 con `CompositionController` → `GraphicsCaptureItem.CreateFromVisual` | Fondo transparente, frames directos a D3D11 |
| Imágenes y texto | WIC / DirectWrite | |
| Compositor | Shaders HLSL propios | Recorte, escala, opacidad y transiciones. Salida NV12 para el codificador |
| Vídeo | Media Foundation por hardware: H.264, HEVC y AV1, según la gráfica (probado con NVENC) | CBR, keyframe cada 2 s; H.264 en perfil High |
| Audio de entrada | WASAPI: micro + **loopback por proceso** (`AUDIOCLIENT_PROCESS_LOOPBACK`) | Audio por aplicación: juego, cliente, Discord, música |
| Mezclador | Propio, f32 a 48 kHz | Volumen, silencio, medidores y pistas (la música, fuera del VOD) |
| AAC | Media Foundation AAC Encoder | 160 kbps estéreo |
| Salida | RTMP/RTMPS propio (handshake, AMF0, chunks, FLV) | RTMPS con `rustls` (Kick lo exige) |
| Grabación | MP4 fragmentado propio, sin recodificar | Se puede reproducir aunque se corte la luz |
| Interfaz | Ventana y paneles Win32 nativos + vista previa (swapchain D3D11) | Dibujada con los colores de la app |
| Chat | Twitch (IRC por WebSocket) + Kick (WebSocket de Pusher) | Sustituye a SSN. Un panel y una fuente de chat en pantalla |
| Control remoto | Servidor obs-websocket v5 (subconjunto) | Escenas, emitir, grabar, captura de fuente, eventos |

## Hilos

```
captura (WGC, por fuente) ──┐
cámara (MF, por fuente) ────┼─> último frame por fuente ─> compositor (60/30 fps) ─> NV12 ─> H.264 ─┐
web (WebView2 → WGC) ───────┘                                    │                                    ├─> reparto ─> destino 1 (hilo, cola)
                                                                 └─> vista previa                    │            destino 2 (hilo, cola)
audio (WASAPI, por entrada) ─> mezclador (10 ms) ─> AAC ─────────────────────────────────────────────┘            grabación
```

## Configuración

`%APPDATA%\Streamingo\config.json`: escenas, fuentes, destinos y ajustes. Las **claves de transmisión** van aparte, cifradas con
DPAPI (`CryptProtectData`) en `%APPDATA%\Streamingo\secrets.bin`. Nunca se escriben en claro ni en el registro.

## Hitos

Estado en la 1.9.2: H0–H7 hechos. El chat se muestra en un panel de la interfaz (Twitch IRC y Kick por Pusher) y en
una fuente propia para el lienzo. Añadidos fuera de plan: editor de escenas, fuentes y
mezclador con clic derecho (`editor.rs`), bitrate adaptativo (`abr.rs`), micro concreto, filtros y croma en el
shader, chat y alertas en pantalla propios (`overlay.rs`, `alerts.rs`, `emotes.rs`), atajos globales (`hotkeys.rs`), repetición instantánea,
fundido entre escenas, limitador y autoactualización firmada (`update.rs`, `firma.rs`, `scripts/publicar.ps1`). Las fuentes web se resolvieron como estaba previsto (Visual de composición + WGC).
Desviaciones: la interfaz es Win32 nativa en vez de paneles WebView2, por ligereza; el importador de OBS se adelantó.

- **H0. Base:** workspace Cargo, registro en `%LOCALAPPDATA%\Streamingo\logs`, configuración, CLI `--selftest`.
- **H1. Emite algo:** capturar el monitor → H.264 por hardware → RTMP a Twitch en modo prueba (`?bandwidthtest=true`). Sin interfaz.
- **H2. Audio:** micro + loopback por proceso, mezclador, AAC y sincronía A/V.
- **H3. Escenas:** compositor con varias fuentes, cámara, imágenes y **spike de fuentes web** con tus overlays de `:8787`.
- **H4. Multistream y grabación:** Twitch + Kick (RTMPS) con reconexión 1-2-4-8-10 s, colas por destino, MP4 fragmentado.
- **H5. Interfaz:** ventana, vista previa, editor de escenas y fuentes (arrastrar y redimensionar), atajos, emitir y grabar.
- **H6. Integraciones:** obs-websocket v5 (para tu `server.js` y el deck del móvil), chat de Twitch y Kick, fuente de chat.
- **H7. Extras:** lienzo vertical 9:16, bitrate adaptativo, recuperación automática de dispositivos, importar escenas de OBS.

## Riesgos y límites

- **Fuentes web sin CEF:** WebView2 no tiene render fuera de pantalla oficial, así que se captura su `Visual` con WGC. Funciona
  bien, pero depende de que Windows y WebView2 lo sigan permitiendo.
- **Las páginas van a los fps del lienzo:** Chromium las dibuja a los Hz del monitor, y con uno de 144 sobraba más de la
  mitad del trabajo. Se limitan con `--fake-vsync-rate` (`source_args` en `web.rs`). No es una opción documentada: si
  desaparece, las páginas funcionan igual, pero gastan como antes.
- **Juegos en pantalla completa exclusiva:** WGC no los captura; OBS usa un *hook*. LoL en "sin bordes" funciona.
- **Twitch Enhanced Broadcasting** (multipista): fuera de alcance por ahora.
