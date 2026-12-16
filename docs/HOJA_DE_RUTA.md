# NoOBS — Hoja de ruta hacia un producto real

Redactada el 2026-12-16, con NoOBS en la v1.6.0 (84 commits, 126 tests, unas 21 000 líneas de Rust).

## Dónde estamos

**El planteamiento original** (docs/ARQUITECTURA.md): una app de directo nativa para Windows, escrita de cero e
inspirada en midulive, que sustituya a OBS, Aitum Multistream y Social Stream Ninja en el montaje de `D:\Stream`.
Tenía que gastar menos y necesitar menos parches. Los hitos H0–H7 están cubiertos y hay muchos extras.

**Lo que va bien:**
- La arquitectura se ha mantenido: todo el vídeo en la GPU, se codifica una vez para todos los destinos, sin ffmpeg ni CEF.
- Gasta poco: se midió en torno al 3 % de un núcleo emitiendo y grabando 1080p60.
- El trabajo es ordenado: tests, clippy a cero, versiones etiquetadas y un script de publicación.

**El problema principal: NoOBS nunca ha emitido a Twitch ni a Kick.** Todas las emisiones que constan en el registro
fueron a receptores locales (`127.0.0.1`). Tampoco se ha probado el inicio de sesión del chat con cuentas reales. En
5 días han salido 13 versiones con funciones nuevas, pero ningún directo real. Hasta que eso cambie, NoOBS es un
prototipo muy completo, no un producto.

**Otros riesgos detectados:**
| Riesgo | Detalle |
|---|---|
| ~~Sin integración continua~~ | Hecho: `.github/workflows/ci.yml` (formato, clippy sin avisos y tests en Windows). |
| Medidas poco fiables en `noobs run` | El nivel de audio era el del último paquete y escondía los sonidos cortos (ya corregido). Hace falta un pico real por entrada. |
| ~~`src/ui.rs` tiene 4851 líneas~~ | Hecho: partido en 11 módulos en `src/ui/` (el mayor, `mod.rs`, con 1092 líneas). |
| ~~285 `unwrap()`~~ | Revisado: casi todos son de tests. En los hilos críticos hay 31 y todos están protegidos (el valor se acaba de rellenar o la llamada de D3D/WIC acaba de salir bien). |
| ~~Elección del codificador~~ | Ya estaba resuelto desde el 10-12 (se prueba primero el de la gráfica del lienzo); los 58 avisos eran anteriores. Ahora el registro dice qué gráfica dibuja. |
| La distribución depende de git y cargo | La autoactualización hace `git fetch` y compila. Solo funciona en el PC de quien desarrolla. |
| Un único equipo de pruebas | Se ha probado con RTX 3080, Windows 11 y un solo usuario. |

## Principios para el equipo

1. **Congelar funciones hasta superar la Fase 1.** No se añade nada nuevo hasta que NoOBS haya hecho directos reales.
2. **Una sesión, una rama, un objetivo.** Cada línea de trabajo va en su propio worktree (`claude/...`). Solo pasa a
   `main` con los tests en verde y la revisión del jefe de proyecto.
3. **Solo el usuario publica.** Las versiones salen con `scripts/publicar.ps1` después de su «sí» y nunca en medio de un directo.
4. **Lo que no está medido no está hecho.** Cada cambio en el motor viene con números: frames perdidos, desfase entre
   audio y vídeo, CPU, GPU y memoria.
5. **No tocar el PC mientras se juega.** Nada de inyectar teclas ni robar el foco; se prueba con `noobs run` y tests.

## Fases

### Fase 1 — Prueba de fuego (esta semana) · *bloquea todo lo demás*
Objetivo: un directo real en Twitch y Kick hecho solo con NoOBS, con OBS abierto como respaldo.

| # | Tarea | Quién |
|---|---|---|
| 1.1 | Emitir a Twitch con `?bandwidthtest=true` durante 10 min. Anotar frames perdidos y bitrate. | Usuario (clave) + equipo (análisis del registro) |
| 1.2 | Emitir a Kick (RTMPS) en un directo privado o de prueba. | Usuario + equipo |
| 1.3 | Multistream Twitch + Kick + grabación durante 1 hora, comprobando la sincronía en el VOD. | Usuario |
| 1.4 | Iniciar sesión en el chat de Twitch y de Kick y escribir un mensaje. | Usuario |
| 1.5 ✅ | Añadir un **informe de sesión**: al parar, NoOBS escribe un resumen (duración, frames perdidos por destino, reconexiones, desfase entre audio y vídeo, picos de CPU, GPU y memoria). | Equipo — *motor* |
| 1.6 | **Prueba de aguante** automática: `noobs run` contra un receptor local durante 4 h. Se comprueba que la memoria se mantiene estable y que el desfase no crece. | Equipo — *calidad* |

**1.5 hecho (2026-12-16):** al parar el directo, NoOBS guarda un informe en `%LOCALAPPDATA%\NoOBS\informes`
y lo copia al registro: duración; por destino, MB enviados, kbps de media, frames descartados, reconexiones y estado
final; fps de media y mínimo (sin los 5 s de arranque) y segundos por debajo del 95 %; pico de tiempo por frame;
frames perdidos en el codificador; bitrate mínimo del adaptativo; procesador medio y de pico; memoria privada al
empezar, al acabar y de pico. Termina con «sin problemas» o la lista de avisos. Falta el desfase entre audio y vídeo y
el uso de la GPU (se añadirán con la prueba de aguante).

**1.6 en marcha (2026-12-16, desde las 17:11):** `noobs run` 4 h contra `noobs sink --descartar` (receptor local que no
guarda nada), con la escena de prueba (web animada con sonido + tono). `noobs run` apunta la memoria cada 30 s.

**Se pasa de fase cuando:** hay 3 directos reales completos sin caídas atribuibles a NoOBS.

**Primera prueba (2026-12-16):** `noobs run --destino Twitch --bandwidthtest` con una escena de prueba.
- **Twitch rechaza la emisión.** Acepta `connect` y `createStream` y cierra la conexión en `publish`. La clave
  guardada en «Claves y destinos» (importada de OBS) no tiene la forma de una clave de emisión de Twitch (`live_…`).
  Hay que poner la clave actual a mano. Ahora el error lo dice claramente, en vez de «failed to fill whole buffer».
  El importador lee el campo correcto (`settings.key` del perfil activo), así que la clave mala venía de OBS o de otro
  perfil. NoOBS avisa ahora al importar, al guardar y en `noobs run` si una clave de Twitch no empieza por `live_`.
- ~~El audio de las fuentes web no se captura~~ **Falsa alarma:** el audio web funciona. `noobs run` medía el nivel
  mirando solo el último paquete cada 250 ms, y con pitidos cortos casi nunca los veía. Ahora mira cada 10 ms. Lección
  para el equipo: antes de declarar un fallo, comprobar que la medida es fiable.
- El vídeo (60 fps, sin frames perdidos en el codificador) y el audio de las fuentes multimedia funcionan.
- **Descubrimiento importante para el equipo:** la app de Claude en Windows tiene una copia privada de `%APPDATA%`
  (`%LOCALAPPDATA%\Packages\Claude_…\LocalCache\Roaming\NoOBS`). Todo lo que NoOBS escribió cuando lo lanzaron las
  sesiones de Claude (configuración, claves y el chat con el aspecto de SSN del 14-12) se quedó en esa copia. **El
  NoOBS que abre el usuario no lo tiene.** La clave que rechazó Twitch era la de esa copia, no la del usuario.
  Regla: para probar con la configuración o las claves reales, lanzar NoOBS desde la terminal del usuario
  (`run_in_terminal`), no con Bash ni PowerShell de la sesión. Comparadas las dos configuraciones: la real tenía los 3
  chats en pantalla aún en Social Stream Ninja (ya retirado) y los canales de chat vacíos. Se pasaron el chat propio de
  NoOBS (`127.0.0.1:4466/chat`, con su CSS) y los canales `sbitas`, con copia en `config.json.antes-chat-noobs-20261216`.
  En lo demás (atajos, transición) la real ya estaba más al día y no se tocó.

**Prueba 1.1 superada (2026-12-16, 14:34–14:44):** con la clave real del usuario, lanzada desde su terminal, Twitch
aceptó la emisión (`NetStream.Publish.Start`, NVENC a 1920x1080, 60 fps y 6000 kbps). Fueron 10 minutos sin ningún
aviso ni error en el registro: ni reconexiones, ni frames descartados por congestión, ni bajadas del bitrate
adaptativo. Es la primera emisión real de NoOBS a una plataforma. Siguiente paso: 1.2 (Kick) y 1.3 (una hora de
multistream con grabación).
Pendiente de la prueba: `noobs run` ya escribe sus medidas cada 30 s en el registro. En esta prueba no quedaron
porque, lanzado desde PowerShell, la salida de una app de ventana se pierde.

### Fase 2 — Robustez (semanas 2–3)
- ✅ **CI en GitHub Actions** (runner de Windows): `cargo fmt --check`, `clippy --all-targets -D warnings` y tests.
  Los tests de GPU se saltan solos si el runner no tiene. Falta verla pasar en GitHub (se activa con el próximo push).
- ✅ Revisar los `unwrap()` de los hilos críticos: 31 en código que no es de tests, ninguno arriesgado. El riesgo real
  que queda es otro: si un hilo de destino o de grabación cae por un fallo inesperado, hoy se para en silencio.
  Hay que vigilarlo y avisar en la interfaz.
- ✅ **Elegir el codificador por adaptador:** ya se usa primero el MFT del mismo fabricante que la gráfica del lienzo.
  Pendiente solo si aparece un equipo con dos gráficas del mismo fabricante (habría que comparar el LUID).
- Recuperarse sin cortar la emisión cuando se desconecta la cámara o el micro, cambia la salida de audio o se
  reinicia el controlador de la GPU (TDR).
- ✅ Partir `ui.rs` en módulos, sin cambiar el comportamiento: `mod.rs` (ventana y estado), `fuentes`, `emision`,
  `vista_previa`, `paneles`, `mezclador`, `chat`, `dialogos`, `escenas`, `atajos` y `actualizacion`.
- **Aviso para quien pruebe:** con dos NoOBS abiertos a la vez (por ejemplo, la prueba de aguante y otra prueba),
  comparten el proceso de WebView2 porque usan la misma carpeta de perfil, y el audio web del segundo no se captura. No
  afecta al uso normal, pero las medidas de audio web se toman con un solo NoOBS abierto.

### Fase 3 — Producto distribuible (semanas 4–6)
- **Distribución sin git ni cargo:** binario firmado en GitHub Releases, con instalador (MSIX o Inno Setup) y
  autoactualización que descarga el binario y comprueba su firma o hash.
- **Más equipos:** codificadores de AMD (AMF) e Intel (QSV) y codificación por software como último recurso. Probar al
  menos en un equipo que no tenga NVIDIA.
- **Asistente del primer arranque:** importar de OBS, elegir micro, configurar destinos y hacer una prueba de
  conexión con `bandwidthtest`.
- **Decisiones del dueño:** licencia, nombre (marca), si el repositorio será público y política de privacidad del chat y las alertas.
- **Beta cerrada** con 2 o 3 streamers de confianza y un formulario para enviar el informe de sesión.

### Fase 4 — Diferenciarse (cuando NoOBS ya se use a diario)
Twitch Enhanced Broadcasting (varias calidades), un panel web o móvil propio en lugar del deck, escenas automáticas
según el juego, clips automáticos de los momentos con más chat y la API de complementos. Se priorizan según lo que pidan
los testers de la beta.

## Cómo se reparte el trabajo

| Línea de trabajo | Sesión | Archivos |
|---|---|---|
| Motor y medidas (1.5, robustez del vídeo y el audio, codificadores) | *motor* | `engine.rs`, `encoder.rs`, `compositor.rs`, `audio*.rs`, `output.rs`, `rtmp.rs`, `recorder.rs` |
| Calidad (prueba de aguante, CI, revisión de `unwrap`) | *calidad* | `selftest.rs`, `headless.rs`, `.github/`, tests |
| Interfaz (partir `ui.rs`, asistente del primer arranque) | *interfaz* | `ui.rs`, `panels.rs`, `editor.rs`, `settings.rs`, `theme.rs` |
| Distribución (instalador, versiones, firma) | *distribución* | `update.rs`, `scripts/`, `build.rs` |
| Jefe de proyecto | esta sesión | Hoja de ruta, revisiones, unir ramas y decidir qué entra |

Como los archivos de cada línea no se pisan, pueden trabajar en paralelo. *Interfaz* no empieza a partir `ui.rs` hasta
que *motor* haya terminado los cambios que tocan la interfaz (el informe de sesión).

**El papel del usuario (dueño del producto):** hacer los directos de prueba y pasar el registro
(`%LOCALAPPDATA%\NoOBS\logs\noobs.log`) y el informe de sesión; decidir prioridades, licencia y beta; y dar el «sí»
a cada versión.
