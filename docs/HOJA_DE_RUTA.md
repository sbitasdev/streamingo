# Streamingo — Hoja de ruta hacia un producto real

**Español** · [English summary](ROADMAP.md)

> **Diario de trabajo.** Cada apartado cuenta cómo estaban las cosas en su fecha y no se reescribe: lo de «Dónde
> estamos» es del 16 de diciembre. Desde entonces Streamingo ha emitido a Twitch de verdad, es GPL v3 y se distribuye
> con instalador y actualizaciones firmadas. Lo que hace hoy está en la [documentación técnica](../README_TECNICO.md).

Redactada el 2026-12-16, con Streamingo en la v1.6.0 (84 commits, 126 tests, unas 21 000 líneas de Rust).

## Dónde estamos

**El planteamiento original** (docs/ARQUITECTURA.md): una app de directo nativa para Windows, escrita de cero,
que sustituya a OBS, Aitum Multistream y Social Stream Ninja en el montaje de `D:\Stream`.
Tenía que gastar menos y necesitar menos parches. Los hitos H0–H7 están cubiertos y hay muchos extras.

**Lo que va bien:**
- La arquitectura se ha mantenido: todo el vídeo en la GPU, se codifica una vez para todos los destinos, sin ffmpeg ni CEF.
- Gasta poco: se midió en torno al 3 % de un núcleo emitiendo y grabando 1080p60.
- El trabajo es ordenado: tests, clippy a cero, versiones etiquetadas y un script de publicación.

**El problema principal: Streamingo nunca ha emitido a Twitch ni a Kick.** Todas las emisiones que constan en el registro
fueron a receptores locales (`127.0.0.1`). Tampoco se ha probado el inicio de sesión del chat con cuentas reales. En
5 días han salido 13 versiones con funciones nuevas, pero ningún directo real. Hasta que eso cambie, Streamingo es un
prototipo muy completo, no un producto.

**Otros riesgos detectados:**
| Riesgo | Detalle |
|---|---|
| ~~Sin integración continua~~ | Hecho: `.github/workflows/ci.yml` (formato, clippy sin avisos y tests en Windows). |
| Medidas poco fiables en `streamingo run` | El nivel de audio era el del último paquete y escondía los sonidos cortos (ya corregido). Hace falta un pico real por entrada. |
| ~~`src/ui.rs` tiene 4851 líneas~~ | Hecho: partido en 11 módulos en `src/ui/` (el mayor, `mod.rs`, con 1092 líneas). |
| ~~285 `unwrap()`~~ | Revisado: casi todos son de tests. En los hilos críticos hay 31 y todos están protegidos (el valor se acaba de rellenar o la llamada de D3D/WIC acaba de salir bien). |
| ~~Elección del codificador~~ | Ya estaba resuelto desde el 10-12 (se prueba primero el de la gráfica del lienzo); los 58 avisos eran anteriores. Ahora el registro dice qué gráfica dibuja. |
| La distribución depende de git y cargo | La autoactualización hace `git fetch` y compila. Solo funciona en el PC de quien desarrolla. |
| Un único equipo de pruebas | Se ha probado con RTX 3080, Windows 11 y un solo usuario. |

## Principios para el equipo

1. **Congelar funciones hasta superar la Fase 1.** No se añade nada nuevo hasta que Streamingo haya hecho directos reales.
2. **Una sesión, una rama, un objetivo.** Cada línea de trabajo va en su propio worktree (`claude/...`). Solo pasa a
   `main` con los tests en verde y la revisión del jefe de proyecto.
3. **Solo el usuario publica.** Las versiones salen con `scripts/publicar.ps1` después de su «sí» y nunca en medio de un directo.
4. **Lo que no está medido no está hecho.** Cada cambio en el motor viene con números: frames perdidos, desfase entre
   audio y vídeo, CPU, GPU y memoria.
5. **No tocar el PC mientras se juega.** Nada de inyectar teclas ni robar el foco; se prueba con `streamingo run` y tests.

## Fases

### Fase 1 — Prueba de fuego (esta semana) · *bloquea todo lo demás*
Objetivo: un directo real en Twitch y Kick hecho solo con Streamingo, con OBS abierto como respaldo.

| # | Tarea | Quién |
|---|---|---|
| 1.1 | Emitir a Twitch con `?bandwidthtest=true` durante 10 min. Anotar frames perdidos y bitrate. | Usuario (clave) + equipo (análisis del registro) |
| 1.2 | Emitir a Kick (RTMPS) en un directo privado o de prueba. | Usuario + equipo |
| 1.3 | Multistream Twitch + Kick + grabación durante 1 hora, comprobando la sincronía en el VOD. | Usuario |
| 1.4 | Iniciar sesión en el chat de Twitch y de Kick y escribir un mensaje. | Usuario |
| 1.5 ✅ | Añadir un **informe de sesión**: al parar, Streamingo escribe un resumen (duración, frames perdidos por destino, reconexiones, desfase entre audio y vídeo, picos de CPU, GPU y memoria). | Equipo — *motor* |
| 1.6 ✅ | **Prueba de aguante** automática: `streamingo run` contra un receptor local durante 4 h. Se comprueba que la memoria se mantiene estable y que el desfase no crece. | Equipo — *calidad* |

**1.5 hecho (2026-12-16):** al parar el directo, Streamingo guarda un informe en `%LOCALAPPDATA%\Streamingo\informes`
y lo copia al registro: duración; por destino, MB enviados, kbps de media, frames descartados, reconexiones y estado
final; fps de media y mínimo (sin los 5 s de arranque) y segundos por debajo del 95 %; pico de tiempo por frame;
frames perdidos en el codificador; bitrate mínimo del adaptativo; procesador medio y de pico; memoria privada al
empezar, al acabar y de pico. Termina con «sin problemas» o la lista de avisos. Desde la tarde del 16-12 también mide el
desfase entre vídeo y audio de lo que sale (diferencia entre las últimas marcas de tiempo de cada uno en el reparto):
en una prueba de 30 s, 56 ms fijos con ±10 ms de vaivén. Avisa si se mueve más de 100 ms, que es lo que haría que el
VOD acabe desincronizado. Ojo: detecta que un reloj deriva, no la sincronía percibida (labios y voz), que solo se ve
en un VOD. Y el uso de la gráfica por Streamingo (contadores «GPU Engine» de Windows, como el Administrador de tareas):
en 20 s a 1080p60, 3D 0,8 % y codificador de vídeo 20 % de media. Con esto el 1.5 está completo.

**1.6 hecha (2026-12-16, 17:11–21:11):** `streamingo run` 4 h contra `streamingo sink --descartar` (receptor local que no
guarda nada), con la escena de prueba (web animada con sonido + tono). Resultado: 11 025 MB enviados a 6125 kbps de
media, **0 frames descartados, 0 reconexiones**, 60,0 fps de media, procesador 0,3 % de media. **Memoria estable**:
entre 195 y 217 MB durante las 4 h, sin tendencia a subir (sin fugas). Hubo 3 tirones de vídeo sin explicar: 20 frames
perdidos en el codificador, 7 s por debajo de los fps pedidos y un frame de 506 ms. Durante la prueba se compiló unas
15 veces y se abrieron otros Streamingo con NVENC, pero al repetirlo (emitir mientras se compila) no salió ningún tirón,
así que la causa queda abierta. Desde ahora cada tirón queda en el registro con su hora («tirón de vídeo: …») para
poder cruzarlo. El desfase audio/vídeo y el uso de la gráfica se añadieron al informe después de lanzar esta prueba.

**Corte de conexión (2026-12-16):** con `streamingo run` contra un receptor local que se cae 10 s a mitad de emisión,
Streamingo volvió a publicar 1 s después de que el receptor reapareciera, sin parar la emisión. El informe lo recogió: 1
reconexión, 53 frames descartados durante el corte y el bitrate adaptativo bajando a 4200 kbps.

**Se pasa de fase cuando:** hay 3 directos reales completos sin caídas atribuibles a Streamingo.

**Primera prueba (2026-12-16):** `streamingo run --destino Twitch --bandwidthtest` con una escena de prueba.
- **Twitch rechaza la emisión.** Acepta `connect` y `createStream` y cierra la conexión en `publish`. La clave
  guardada en «Claves y destinos» (importada de OBS) no tiene la forma de una clave de emisión de Twitch (`live_…`).
  Hay que poner la clave actual a mano. Ahora el error lo dice claramente, en vez de «failed to fill whole buffer».
  El importador lee el campo correcto (`settings.key` del perfil activo), así que la clave mala venía de OBS o de otro
  perfil. Streamingo avisa ahora al importar, al guardar y en `streamingo run` si una clave de Twitch no empieza por `live_`.
- ~~El audio de las fuentes web no se captura~~ **Falsa alarma:** el audio web funciona. `streamingo run` medía el nivel
  mirando solo el último paquete cada 250 ms, y con pitidos cortos casi nunca los veía. Ahora mira cada 10 ms. Lección
  para el equipo: antes de declarar un fallo, comprobar que la medida es fiable.
- El vídeo (60 fps, sin frames perdidos en el codificador) y el audio de las fuentes multimedia funcionan.
- **Descubrimiento importante para el equipo:** la app de Claude en Windows tiene una copia privada de `%APPDATA%`
  (`%LOCALAPPDATA%\Packages\Claude_…\LocalCache\Roaming\Streamingo`). Todo lo que Streamingo escribió cuando lo lanzaron las
  sesiones de Claude (configuración, claves y el chat con el aspecto de SSN del 14-12) se quedó en esa copia. **El
  Streamingo que abre el usuario no lo tiene.** La clave que rechazó Twitch era la de esa copia, no la del usuario.
  Regla: para probar con la configuración o las claves reales, lanzar Streamingo desde la terminal del usuario
  (`run_in_terminal`), no con Bash ni PowerShell de la sesión. Comparadas las dos configuraciones: la real tenía los 3
  chats en pantalla aún en Social Stream Ninja (ya retirado) y los canales de chat vacíos. Se pasaron el chat propio de
  Streamingo (`127.0.0.1:4466/chat`, con su CSS) y los canales `sbitas`, con copia en `config.json.antes-chat-streamingo-20261216`.
  En lo demás (atajos, transición) la real ya estaba más al día y no se tocó.

**Prueba 1.1 superada (2026-12-16, 14:34–14:44):** con la clave real del usuario, lanzada desde su terminal, Twitch
aceptó la emisión (`NetStream.Publish.Start`, NVENC a 1920x1080, 60 fps y 6000 kbps). Fueron 10 minutos sin ningún
aviso ni error en el registro: ni reconexiones, ni frames descartados por congestión, ni bajadas del bitrate
adaptativo. Es la primera emisión real de Streamingo a una plataforma. Siguiente paso: 1.2 (Kick) y 1.3 (una hora de
multistream con grabación).
Pendiente de la prueba: `streamingo run` ya escribe sus medidas cada 30 s en el registro. En esta prueba no quedaron
porque, lanzado desde PowerShell, la salida de una app de ventana se pierde.

### Fase 2 — Robustez (semanas 2–3)
- ✅ **CI en GitHub Actions** (runner de Windows): `cargo fmt --check`, `clippy --all-targets -D warnings` y tests.
  Los tests de GPU se saltan solos si el runner no tiene. Pasa en GitHub (2026-12-17, 2–8 min por ejecución).
- ✅ Revisar los `unwrap()` de los hilos críticos: 31 en código que no es de tests, ninguno arriesgado. El riesgo real
  que quedaba (un hilo de destino o de grabación que cae por un fallo inesperado se paraba en silencio) ya está
  resuelto: ver la recuperación de dispositivos más abajo. Falta enseñarlo en la interfaz.
- ✅ **Elegir el codificador por adaptador:** ya se usa primero el MFT del mismo fabricante que la gráfica del lienzo.
  Pendiente solo si aparece un equipo con dos gráficas del mismo fabricante (habría que comparar el LUID).
- ✅ **Recuperarse sin cortar la emisión cuando falla un dispositivo** (2026-12-16, rama `claude/recuperar-dispositivos-7e6a14`).
  No se pueden desenchufar cosas de verdad, así que los fallos se simulan con `STREAMINGO_SIMULAR_FALLOS` (ver `fault.rs`;
  por ejemplo `micro@10+2,salida@20,camara@30+4,gpu@40,destino@50,grabacion@60`). Cada caso se midió con `streamingo run`
  contra `streamingo sink`, contando los paquetes del FLV recibido (el analizador se comprobó quitando a propósito 1 s de
  audio: lo detecta).
  - **Micro o entrada que se desconecta:** da silencio, el medidor baja a 0 y se reabre sola (cada 0,5 s los primeros
    intentos, luego cada 2 s, o al momento si Windows avisa de un dispositivo nuevo). Un micro que pasa 3 s sin
    entregar datos sin dar error también se reabre. *Medido:* micro invalidado a los 10 s, de vuelta a los 2,0 s;
    ausente 12 s, de vuelta a los 12,1 s; FLV con 2343/2343 paquetes de audio y 3002/3002 de vídeo, 0 reconexiones.
  - **Cambio de la salida o la entrada predeterminada:** un vigilante `IMMNotificationClient` avisa y el escritorio,
    el micro sin elegir y la escucha se reabren en el nuevo; la escucha vuelve a la salida elegida si reaparece, y el
    motor recalcula si la escucha va aparte. *Medido (simulado):* escritorio en la nueva salida en 6 ms, sin huecos.
    El aviso real de Windows no se ha visto disparar (no se pueden cambiar los dispositivos del usuario): conviene
    probarlo una vez a mano cambiando de cascos a altavoces con Streamingo abierto.
  - **Cámara que deja de entregar frames:** la lectura ahora es asíncrona con tiempo límite (antes un `ReadSample`
    síncrono colgado bloqueaba el hilo para siempre, y cerrar la fuente con él pendiente también se bloqueaba: se vio al
    probar). 3 s sin frames (10 s hasta el primero) → se cierra y se reabre, con el último frame en pantalla. *Medido con
    la webcam real:* detectado a los 3,4 s, imagen de vuelta 2,8 s después, lienzo a 60,0 fps de mínimo, cierre limpio.
  - **TDR / DXGI_ERROR_DEVICE_REMOVED:** se mira `GetDeviceRemovedReason` cada segundo y tras cada error de dibujo; se
    registra una vez «GRÁFICA PERDIDA» con el motivo y qué hacer, se deja de dibujar y los fps bajan a 0 (el informe
    avisa). Audio, emisión y grabación siguen con la imagen congelada. *Medido (simulado):* audio entero (1875/1875
    paquetes en 40 s), vídeo hasta los 15,1 s, 0 reconexiones, sin colgarse. Los errores de dibujo repetidos ya no
    escriben 60 líneas por segundo.
  - **Hilo de destino o de grabación que cae por un panic:** queda en `DestStatus::failure` (estado Parado), en el
    registro y como aviso del informe; el resto de destinos sigue. La grabación lo registra al momento y lo expone
    `Engine::recording_failure()`; el MP4 vale hasta el último fragmento. *Medido:* un destino cae a los 10 s y el otro
    sigue entero (2102/2102 frames); la grabación cae a los 20 s con 10 fragmentos completos.
  - ✅ **En la interfaz (2026-12-16):** los avisos graves salen primero en la barra de estado como etiqueta roja
    («⚠ IMAGEN CONGELADA: reinicia Streamingo», «⚠ Kick CAÍDO», «⚠ GRABACIÓN PARADA»), con el porqué detrás. Un micro o una
    salida sin señal sale en amarillo en la barra y en su nombre del mezclador («· sin señal»), y desaparece al
    volver. Los programas y las fuentes web que no están abiertos no cuentan como fallo. Sin ventanas emergentes, para
    no robar el foco en partida. *Probado* en la app (minimizada) con `STREAMINGO_SIMULAR_FALLOS="micro@3+5,gpu@11"`,
    leyendo la barra desde fuera: el aviso del micro sale a los 4 s y se va a los 10 s, y el de la imagen congelada sale
    a los 12 s. La grabación y el destino caídos solo están cubiertos por tests: arrancarlos desde fuera necesita la
    contraseña de obs-websocket.
  - ✅ **Parar nunca se cuelga (2026-12-16):** las esperas a los hilos de destino, mezclador, codificador y reparto
    tienen límite (`threads::join_timeout`, de 3 a 5 s); si uno se atasca, se suelta y queda en el registro. *Probado*
    contra `streamingo sink --kbps 10`, un servidor que apenas lee: el hilo del destino seguía bloqueado escribiendo, y la
    parada terminó a los 5 s en vez de quedarse esperando para siempre.
  - **Lo que expone el motor** (para otras vistas): `Engine::audio_input_status()` (entrada que falla y por qué, y cuántas
    veces se reabrió), `Engine::gpu_lost()` (cartel bien visible), `Engine::recording_failure()` (la grabación sigue
    «encendida» pero ya no crece) y `DestStatus::failure` (hoy la interfaz enseña «parado»; debería decir «caído» y
    por qué).
  - ✅ **Recuperar la gráfica en caliente tras un TDR (2026-12-17):** el dispositivo va detrás de un cerrojo con un
    número de generación. Al perderlo se intenta uno nuevo cada 2 s; con él se rehacen lienzos (principal, estudio y
    vertical), cachés de máscaras y LUT, la transición, convertidor, anillo NV12 y codificador de cada sesión (que
    siguen mandando al mismo reparto y con el mismo reloj) y se reabren todas las fuentes. La vista previa y los
    proyectores ven la generación nueva y rehacen su swapchain (antes de crearlo hay que limpiar el contexto del
    dispositivo viejo: si no, Windows deniega el acceso porque la ventana sigue teniendo el swapchain viejo).
    *Medido* con `gpu@10+3` (los dispositivos nuevos fallan 3 s) contra `streamingo sink`: imagen parada de 10,1 a
    14,3 s y de vuelta con un keyframe, marcas siempre crecientes, audio entero (1418/1418 paquetes en 30 s), 0
    reconexiones; el codificador nuevo da la misma cabecera H.264, así que no se reenvía. Grabando a la vez: el MP4
    sigue (953 frames de vídeo = 20 s menos los 4 parados, audio entero) y el lienzo final se ve bien con la fuente
    web reabierta. En la app: el aviso «⚠ IMAGEN CONGELADA: recuperando la gráfica» sale y se va solo, y la vista
    previa se rehace sin errores. No se ha visto un TDR de verdad (no se puede provocar sin riesgo).
  - **Queda:** ~~recrear la GPU en caliente tras un TDR~~ (hecho, arriba); ~~una ventana capturada que se cierra se queda con
    el último frame~~ (hecho: cada 2 s se mira si la ventana sigue existiendo; si no, la fuente se cierra y se busca de
    nuevo. *Probado* con una ventana que se cierra y vuelve 5 s después: detectado en el mismo segundo y capturada otra
    vez 1 s después de reaparecer. El aviso `Closed` de la captura de Windows no llegaba); ~~el informe de sesión podría contar las reaperturas~~ (hecho: el informe dice qué entrada de audio se reabrió y
    cuántas veces durante la sesión; probado con `micro@8+2`: «Micro se reabrió 1 vez»).
    También: **dos Streamingo a la vez comparten la carpeta de WebView2** (`%LOCALAPPDATA%\Streamingo\WebView2`) y WebView2
    reutiliza el navegador del primero, así que el segundo no tiene proceso hijo y su «Sonido web» queda en silencio
    (pasa con o sin esta rama: medido −inf con la versión anterior mientras corría la prueba de aguante, y −12,0 dBFS
    en los dos casos con una carpeta aparte). Afecta a las pruebas con `streamingo run` junto a otra instancia; arreglo
    posible en `web.rs`: una carpeta por proceso si la principal está en uso. ✅ Hecho: cada Streamingo coge un hueco
    (`WebView2`, `WebView2-2`…); probado con dos `streamingo run` a la vez, el segundo midió el pitido a −12,0 dBFS.
  - **Corregido tras unirla:** la parada se colgaba por un interbloqueo que metió el commit del informe (se tomaba
    dos veces el mismo cerrojo). Lección: repetir la prueba de parada tras cada cambio en `stop_stream`.
  - **Diseño de la recuperación completa del TDR:** lo que no depende de la GPU ya sobrevive (mezclador, `Outputs` con
    destinos, grabación y repetición, y el reparto). Habría que (1) guardar `Gpu` detrás de un `RwLock` con un número
    de generación, (2) al perderla, quitar el codificador de la sesión y cerrar todas las fuentes, (3) crear un `Gpu`
    nuevo y con él compositores (principal, estudio, vertical), cachés de máscaras y LUT, texturas de la transición, el
    `Converter`, el anillo NV12 y un `VideoEncoder` nuevo que mande al mismo canal del reparto, con el reloj
    `started` de la sesión para que las marcas sigan creciendo (y un keyframe con cabeceras al empezar), y (4) volver
    a abrir las fuentes con `open_missing_sources`. Lo difícil es la vista previa de la interfaz, que guarda su propio
    `Gpu` y su swapchain: necesita escuchar la generación y recrearlos, así que hay que hacerlo junto con *interfaz*.
    Hecho así (ver arriba).
- ✅ Partir `ui.rs` en módulos, sin cambiar el comportamiento: `mod.rs` (ventana y estado), `fuentes`, `emision`,
  `vista_previa`, `paneles`, `mezclador`, `chat`, `dialogos`, `escenas`, `atajos` y `actualizacion`.

### Fase 3 — Producto distribuible (semanas 4–6)
- **Distribución sin git ni cargo:** binario firmado en GitHub Releases, con instalador (MSIX o Inno Setup) y
  autoactualización que descarga el binario y comprueba su firma o hash.
  - ✅ **Autoactualización por binario (2026-12-16):** si Streamingo no está en su repositorio y conoce `STREAMINGO_UPDATE_URL`
    (al compilar o en el entorno), lee un `latest.json` (`version`, `url`, `sha256`), descarga el .exe (https, sigue
    redirecciones; http solo a 127.0.0.1), comprueba el SHA-256 y lo cambia por el actual. `publicar.ps1` deja
    `dist\streamingo-X.Y.Z.exe` y `dist\latest.json` (con `STREAMINGO_DIST_BASE` como base de la url). *Probado* de punta a
    punta con un servidor local: con el hash mal se niega y no toca nada; con el bueno, el actual pasa a
    `streamingo.old.exe` y el nuevo ocupa su sitio.
  - ✅ **Zip portable para la beta (2026-12-17):** `scripts\empaquetar.ps1 X.Y.Z` (lo llama `publicar.ps1`) deja
    `dist\Streamingo-X.Y.Z.zip` con una carpeta `Streamingo` que lleva `streamingo.exe` (2,5 MB comprimido; WebView2 va incrustado,
    sin DLL) y `LEEME.txt` para los testers: cómo abrirlo pese a SmartScreen, requisitos, dónde están sus datos y
    qué mandarnos si falla (el informe de sesión y el registro). Avisa si se compiló sin `STREAMINGO_UPDATE_URL` (ese zip
    no se actualizaría solo). *Probado* descomprimido fuera del repositorio con una configuración nueva: arranca,
    dibuja el lienzo y `update --check` dice que no sabe de dónde actualizarse, como debe.
  - **Decidido por el dueño (2026-12-17):** la beta va **sin firmar** (se decide antes de abrirla al público) y se
    entrega como **zip portable**, sin instalador.
  - **Decidido por el dueño (2026-12-17): de momento, los testers son de confianza y tienen acceso al repositorio
    privado.** `publicar.ps1` crea con `gh` una release `vX.Y.Z` en el propio repositorio con el zip (y el .exe y
    `latest.json`), y los testers la descargan con su cuenta; actualizar es sustituir `streamingo.exe` (lo explica el
    LEEME). La autoactualización por binario no puede bajar de un repositorio privado: queda para cuando se abra la
    beta (ver abajo). Hay que darles acceso de lectura al repositorio en GitHub (Settings → Collaborators).
  - **Pendiente para abrir la beta más allá:** dónde se alojan los binarios (el repositorio es privado: una release de
    GitHub privada no se descarga sin cuenta; opciones: repositorio público solo para releases, o cualquier
    alojamiento estático), si se firma el ejecutable (un certificado de firma de código cuesta dinero al año; sin él,
    SmartScreen avisa al abrirlo) y el instalador (un .zip portable basta para la beta).
- **Más equipos:** codificadores de AMD (AMF) e Intel (QSV) y codificación por software como último recurso. Probar al
  menos en un equipo que no tenga NVIDIA.
  - Los de AMD e Intel por hardware ya entran solos: la búsqueda de codificadores es de Media Foundation y prueba
    primero el de la gráfica del lienzo. Falta probarlo en un equipo así.
  - Software como último recurso: **aparcado**. El codificador H.264 por software de Windows es síncrono (todo el
    bucle actual es para los asíncronos de hardware) y difícilmente aguanta 1080p60 con calidad. Casi todas las
    gráficas desde 2012, también las integradas, traen uno por hardware. Si un tester lo necesita, se retoma.
- **Asistente del primer arranque:** ✅ ventana «Primeros pasos» antes de arrancar el motor (el lienzo nace con la
  resolución elegida, sin reiniciar): plataforma (Twitch, Kick, YouTube u otro servidor) y su clave, dónde sacarla,
  micro, sonido del PC, pantalla (encajada sin deformar) y calidad propuesta según la pantalla. Si hay OBS, un botón
  trae sus escenas.
  - ✅ Prueba de conexión: «Claves y destinos» → «Probar conexión» (y se ofrece al acabar «Primeros pasos» si hay
    clave de Twitch). Emite 15 s a Twitch con `bandwidthtest` (no sale en directo), rellenando cada frame con NAL de
    relleno hasta el bitrate en uso para que la imagen quieta no engañe, y propone un bitrate a partir de lo que de
    verdad pasó por la conexión. Probado contra el receptor local: con subida de sobra «aguanta 6000», con
    `sink --kbps 3000` propone 2000. **Falta probarlo contra Twitch de verdad** (necesita la clave del dueño).
- **Decisiones del dueño:** licencia, nombre (marca), si el repositorio será público y política de privacidad del chat y las alertas.
- **Beta cerrada** con 2 o 3 streamers de confianza y un formulario para enviar el informe de sesión.

### Fase 4 — Diferenciarse (cuando Streamingo ya se use a diario)
Twitch Enhanced Broadcasting (varias calidades), un panel web o móvil propio en lugar del deck, escenas automáticas
según el juego, clips automáticos de los momentos con más chat y la API de complementos. Se priorizan según lo que pidan
los testers de la beta.

**Pedido por el dueño y hecho (2026-12-17):**
- ✅ **Escenas automáticas** (menú de escenas → «Escenas automáticas»): «al abrir este programa, pon esta escena» y una
  escena de vuelta al cerrarlos. Si coinciden varias gana el programa abierto más tarde (el juego, que arranca después
  de su lanzador), y solo se cambia cuando cambia lo abierto: un cambio a mano se respeta. Renombrar o borrar escenas
  actualiza las reglas. *Probado* con `streamingo run` y un `ping` oculto como «juego»: a la escena B al abrirse y de vuelta
  6 s después, al cerrarse. Falta verlo con el LoL de verdad.
- ✅ **Música fuera del VOD de Twitch**: cada entrada de audio puede ir «Solo en directo». El mezclador hace dos mezclas;
  la que no la lleva se codifica aparte y va a Twitch como pista 1 de Enhanced RTMP (lo mismo que la «pista VOD de
  Twitch» de OBS: `ExHeader|Multitrack`, `mp4a`, pista 1), solo a destinos de Twitch; la grabación y la repetición
  usan esa mezcla (opción en Ajustes, activada de serie). *Probado:* el receptor local recibe las dos pistas (572
  frames cada una, la cabecera del VOD antes que la del vídeo) y un destino que no es Twitch no recibe la segunda; la
  grabación sin la música da −12,0 dBFS (solo el sonido web) frente a −8,4 dBFS con el tono. **Falta comprobar en
  Twitch** que el VOD sale sin la música (necesita un directo real con los VOD activados).
- ✅ **La misma escena en horizontal y vertical**: «Crear su versión vertical (9:16)» en el menú de una escena crea una
  vertical con la horizontal dentro y emparejada: al poner la horizontal (a mano, con atajo, deck o escena automática)
  sale también su versión vertical en los destinos «9:16». Una vertical se puede emparejar con cualquier horizontal.
  Y **grabar también en vertical** (Ajustes): a la vez, en «… (vertical).mp4». *Probado:* grabación horizontal y
  vertical a la vez, emitiendo en vertical, 720 frames en 12 s en cada una (1920×1080 y 1080×1920), audio entero.
  Arreglado de paso: el nombre con «:» creaba un archivo vacío en Windows, y `config.json` con BOM se rechazaba.

**Lo que faltaba de OBS (2026-12-17), por orden de interés y dificultad:**
- ✅ Retardo de la emisión (Ajustes): los destinos esperan N s y no conectan hasta que sale lo primero; la grabación
  no se retrasa. *Probado:* con 5 s conecta a los 5,0 s y recibe desde el principio, sin huecos.
- ✅ Captura del lienzo a PNG (clic derecho en la vista previa, o atajo; se importa el de OBS).
- ✅ Retraso de la imagen por fuente (hasta 2 s), sin reabrirla. *Probado:* 1500 ms → el reloj de la página va 1,51 s
  por detrás.
- ✅ Fundido al mostrar u ocultar una fuente. *Probado:* a mitad del fundido, 51 % de opacidad.
- ✅ Ecualizador de 3 bandas, expansor y limitador por entrada (y se importan de OBS). *Probado:* limitador a −20 dB
  → la grabación da −19,8 dBFS.
- ✅ Cada entrada de audio en su pista del MP4 (hasta 5 + la mezcla), con su nombre.
- ✅ Grupos de fuentes (Ctrl + clic → Agrupar; Desagrupar; Editar el grupo sin que salga).
- ✅ Transición con vídeo (stinger), con su sonido y punto de corte; se importa de OBS.
- ✅ Ventana de estadísticas. ✅ Colecciones de escenas. ✅ Multiview con clic para cambiar de escena.
- `streamingo run` gana `--ocultar`, `--captura` y `--multiview` para probar todo esto sin ventanas.

- ✅ **HEVC y AV1 (2026-12-19):** Ajustes → «Códec de la emisión» y «Códec de la grabación» (solo salen los que la
  gráfica codifica: `streamingo devices` los lista). La emisión en HEVC/AV1 va por Enhanced RTMP (`hvc1`/`av01`, cabecera
  `hvcC`/`av1C`, `fourCcList` en el connect y `videocodecid` = FourCC); Twitch y Kick no la aceptan y Streamingo se niega a
  empezar con un aviso. La grabación (y la repetición) puede ir en otro códec que la emisión: un segundo codificador
  solo mientras se graba, con el mismo lienzo y reloj (lo típico: H.264 a Twitch y HEVC al disco). La vertical sigue
  en H.264. *Probado* en la RTX 3080 (HEVC sí, AV1 no): emitir H.264 al receptor local grabando y con repetición en
  HEVC → el receptor recibe H.264 y los dos MP4 son `hvc1` y se descodifican enteros con Media Foundation (484 frames
  en 8 s, sin huecos; nuevo `streamingo probe archivo.mp4`); emitir en HEVC → llegan la cabecera `0x90 hvc1` y 508
  frames, con keyframe cada 2 s. AV1 solo con tests (no hay gráfica que lo codifique aquí). **Falta probar HEVC
  contra YouTube de verdad.**
- ✅ **Bitrate propio de la grabación (2026-12-19):** Ajustes → «Bitrate de la grabación» (vacío = el de la emisión);
  vale también para la repetición y no baja con el adaptativo. La vertical sigue con el suyo. *Probado* emitiendo
  H.264 a 6000 al receptor local con la repetición puesta y cuatro grabaciones seguidas cambiando códec y bitrate
  (`streamingo run --record-cycles 4 --record-video ":20000,hevc:3000,hevc:3000,:"`): todas se descodifican sin huecos, la
  emisión no pierde frames y cada una empieza en menos de 80 ms. Cambiar estos ajustes vacía la repetición.

- ✅ **Licencia y nombre (2026-12-21):** GPL v3 o posterior, términos de uso, privacidad y avisos de terceros.
  La app pasa a llamarse **Streamingo** (antes NoOBS, que chocaba con la marca OBS), con logo de flamenco. Al
  abrirse copia sola `%APPDATA%\NoOBS` y `%LOCALAPPDATA%\NoOBS` a las carpetas nuevas (las viejas se quedan).
  *Probado* con la configuración real: config.json, secrets.bin e interfaz.json idénticos tras la copia.
  **Riesgo de marca aceptado por el dueño:** «Streamingo» está registrada en Alemania (DPMA 3020222211827, clases
  35/38/41) y en India (Streamingo Solutions, clases 9/35/38/42). Antes de registrarla o de promocionarla fuerte en
  Alemania, que lo mire un abogado de marcas.

- ✅ **Instalador (2026-12-21):** `installer\streamingo.iss` + `scripts\instalador.ps1`, que `publicar.ps1` sube a la
  release junto al zip. *Probado:* instalación silenciosa en una carpeta de pruebas y en la de por defecto
  (`%LOCALAPPDATA%\Programs\Streamingo`), el exe instalado arranca y el desinstalador lo borra todo; los datos se
  quedan al desinstalar en silencio y se borran con `/BORRARDATOS=si` (probado con carpetas de prueba, compilando con
  `/DPruebaDatos`). La pregunta con ventana no se ha visto en pantalla. Inno Setup es
  gratis para uso no comercial: si Streamingo pasara a venderse, habría que comprar su licencia.

**Queda (cada uno, una sesión propia):**
- **Cámara virtual:** Windows 11 tiene `MFCreateVirtualCamera`, pero pide una DLL COM (un `IMFMediaSource`) registrada
  en el sistema, que carga el servicio Frame Server en otro proceso; los frames le llegarían por memoria compartida.
  Hay que registrar la DLL (toca el registro: pedir permiso al dueño) y probar con Discord y la cámara de Windows.
  Estimado: 3–4 días.
- **SRT y WHIP:** SRT necesita libsrt (C, con su compilación en Windows) o un crate maduro; WHIP es WebRTC (mucho
  más). Solo merece la pena si un destino lo pide.
- **Plugins y scripts:** cuando haya testers que los pidan.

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

Las pruebas reales que te tocan (1.2 a 1.4) están paso a paso en `docs/PRUEBAS_EN_DIRECTO.md`.

**El papel del usuario (dueño del producto):** hacer los directos de prueba y pasar el registro
(`%LOCALAPPDATA%\Streamingo\logs\streamingo.log`) y el informe de sesión; decidir prioridades, licencia y beta; y dar el «sí»
a cada versión.
