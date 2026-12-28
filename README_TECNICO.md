**Español** · [English](README_TECHNICAL.md)

# Streamingo · documentación técnica

> ¿Buscas qué es Streamingo y cómo descargarlo? Está en el [README](README.md). Aquí va el detalle: qué hace cada
> función, consumo medido, comandos, cómo se publica y cómo se compila.

App de directo nativa para Windows, en Rust: captura, composición, codificación y multistream en la GPU.
Diseño en [docs/ARQUITECTURA.md](docs/ARQUITECTURA.md); lo hecho y lo que queda, en
[docs/HOJA_DE_RUTA.md](docs/HOJA_DE_RUTA.md).

## Qué hace

- **Multistream**: Twitch y Kick (RTMPS) a la vez desde una sola codificación. Cada destino reconecta solo
  (1, 2, 4, 8 y luego cada 10 s) sin afectar a los demás. Sustituye a Aitum Multistream y a `auto-kick.js`.
- **Escenas** con fuentes de pantalla, ventana o juego (por ejecutable, se engancha sola cuando el programa se abre),
  cámara, imágenes, colores, **texto** y **páginas web** (tus overlays de `localhost:8787`, VDO.Ninja…) con fondo
  transparente y su CSS personalizado.
- **Texto** con la letra, tamaño, color, contorno y alineación que quieras, escrito o **leído de un archivo** (se
  actualiza solo cuando el archivo cambia: «ahora suena», contadores). Va en una caja fija: si crece no se estira.
- **Escenas dentro de escenas** (Añadir → Escena): la «Cámara» con su marco se monta una vez y se pone en todas las
  escenas que quieras; al cambiarla, cambia en todas. Se puede mover, escalar, girar, voltear y hacer transparente
  como cualquier fuente (el recorte y los filtros del elemento que pone la escena no se aplican). Streamingo no deja meter
  una escena dentro de sí misma.
- **Presentación de imágenes**: todas las de una carpeta, cada los segundos que quieras, en bucle o al azar, encajadas
  sin deformarse.
- **Vídeo o audio de un archivo** (mp4, mkv, mov, webm, mp3…), en bucle o una vez, decodificado en la GPU. Su sonido
  sale en el mezclador como una entrada más (volumen, filtros, cascos). Solo suena mientras se ve y empieza desde el
  principio cada vez que aparece la escena; **Reiniciar** lo vuelve a lanzar (también desde obs-websocket).
- **Interfaz oscura y ajustable**: tema oscuro con barra de título a juego, botones con iconos, medidores de
  audio por segmentos (verde, amarillo, rojo) y chat con el color de cada usuario. Los paneles se ajustan
  arrastrando el hueco entre ellos, y el reparto se recuerda en `%APPDATA%\Streamingo\interfaz.json`, igual que la
  posición y el tamaño de la ventana.
- **Barra de menús** arriba, como en cualquier programa de Windows: **Archivo** (perfiles, colecciones, importar
  de OBS, carpetas de grabaciones y de informes, salir), **Edición** (deshacer, rehacer y lo de la fuente elegida),
  **Ver** (paneles, modo estudio, multiview, proyectores, estadísticas y captura), **Herramientas** (Ajustes, Claves
  y destinos, Alertas en pantalla, atajos, escenas automáticas e idioma) y **Ayuda** (Primeros pasos, buscar
  actualizaciones, informar de un problema y Acerca de). Se dibuja con los colores de la app y abre los mismos menús
  oscuros que los clics derechos, que siguen ahí; Alt o F10 la eligen con el teclado (flechas, Intro, Esc) y
  Alt+letra abre su menú (en inglés, File/Edit/View/Tools/Help). Volver a abrir **Primeros pasos** no pisa nada:
  lo elegido entra como un perfil y una colección nuevos, y antes se guardan los de ahora (más una copia de
  `config.json` en `config.json.antes-de-primeros-pasos`). Está en `ui/barra.rs`.
- **Perfiles de uso** (Archivo → Perfil), como en OBS: cada uno guarda vídeo, bitrate, destinos, grabación, chat,
  atajos y alertas, y se combinan con cualquier colección de escenas. Viven en `%APPDATA%\Streamingo\perfiles` y se
  pueden **exportar e importar** como un archivo `.json` que nunca lleva claves de emisión ni sesiones del chat (están
  cifradas aparte, en `secrets.bin`); las direcciones de los destinos salen sin usuario ni contraseña, y
  tampoco salen la carpeta de grabación ni los archivos con ruta de este PC. Al importar
  uno, Streamingo avisa de qué destinos necesitan su clave. Lógica y tests en `profiles.rs`.
- **Paneles donde quieras**: hay una columna a cada lado de la vista previa y una franja abajo, y cada una tiene
  filas con uno o varios paneles. Arrastra el título de un panel y suéltalo sobre otro: cerca de su borde izquierdo o
  derecho se pone a su lado, y por arriba o por abajo hace una fila nueva (en la franja de abajo, al lado salvo cerca de
  arriba o de abajo). En los bordes de la vista previa crea esa columna o la franja. La raya marca dónde caerá: vertical,
  al lado; horizontal, fila nueva. Los huecos cambian el ancho y el alto. Clic derecho en un título para ocultarlo,
  volver a mostrar los ocultos, cambiar la columna de lado (o intercambiar las dos), **Paneles en dos columnas** o
  **Restablecer paneles** (también en **Ver** de la barra de menús y en **Paneles** del menú de la vista previa). En una
  columna estrecha el mezclador pone cada entrada en dos líneas, y con **Mezclador en vertical** (en **Ver** o en el «⋯»
  del mezclador) los medidores y los deslizadores van de abajo arriba, uno al lado de otro.
- **Ajustes sin JSON**: **Herramientas → Ajustes…** para resolución, fps, bitrate de vídeo, audio y grabación, bitrate adaptativo,
  duración de la transición, carpeta de grabaciones y repetición instantánea. Todo se comprueba antes de guardar.
- **Editor en la interfaz**: clic derecho en Escenas o Fuentes para añadir (pantalla, ventana, cámara, imagen, color,
  web o una fuente de otra escena), ordenar, renombrar, ajustar al lienzo, recortar, cambiar propiedades y quitar. Cada fuente abre el mismo menú con su «⋯». En las
  fuentes, **Girar y voltear** (90°, 180°, ángulo libre y espejo). En las
  fuentes web, **CSS personalizado…** lo abre en el Bloc de notas y se aplica cada vez que guardas. Las fuentes
  se arrastran y redimensionan en la vista previa (Mayús para deformar) y se recortan con **Alt + arrastrar**
  desde el borde que quieras quitar. Un clic sin arrastrar no mueve nada, las flechas mueven 1 px (10 con Mayús) y
  **Ctrl+Z / Ctrl+Y** deshacen y rehacen los cambios de escenas y fuentes.
- **Filtros por fuente** (clic derecho → Filtros): brillo, contraste, saturación, gamma, **croma** para fondo verde
  (o del color que elijas), **máscara de imagen** (cámara redonda, marcos; por transparencia o por brillo),
  **desplazamiento** (rótulos que corren), **desenfoque** (gaussiano, de 1 a 100 px, también para difuminar un
  fondo), **nitidez** y **tabla de color (LUT)** en `.cube` o en PNG de 512×512 como las de OBS, con su intensidad.
  Todo en la GPU.
- **Audio por aplicación** (juego, cliente, Discord, música, overlays) más micro y escritorio, con **deslizador de
  volumen** como en OBS (rueda: 1 dB; doble clic: 0 dB) y silencio. Cualquier entrada se puede
  **escuchar por los cascos**, por la salida que elijas en **Escuchar por**; el mezclador la marca con un icono. El
  sonido del escritorio solo si esa salida no es la predeterminada de Windows (si no, se oiría a sí mismo).
  El micro puede ser uno concreto (p. ej. NVIDIA Broadcast). Clic en el nombre de una entrada del mezclador para
  elegir micro, volumen en dB, renombrar, añadir o quitar entradas, ponerles **supresión de ruido** (RNNoise, la misma
  que el filtro de OBS), **puerta de ruido** o **compresor** y **retardo** (hasta 2 s, para cuadrar el micro con la cámara), también en pleno directo (las que no
  cambian no se cortan).
- **Bitrate adaptativo**: si tu subida no da abasto, baja la calidad en vez de cortarse y la recupera sola cuando la
  conexión se despeja. Probado contra un receptor limitado a 3000 kbps: de 6000 baja a unos 3000 sin perder frames.
  Afecta también a la grabación mientras dure; se apaga en **Ajustes**.
- **Grabación** a MP4 sin recodificar, que sigue siendo reproducible si se corta la luz. Se puede **pausar** (clic
  derecho en **Grabar**, con atajo o desde obs-websocket) sin cortar el archivo ni dejar huecos.
- **Repetición instantánea**: los últimos 30 s del directo en memoria (se activa sola al emitir) y un atajo para
  guardarlos como clip MP4. Clic derecho en **Grabar** para activarla, guardarla o ponerle atajo.
- **Atajos de teclado globales**, que funcionan con el juego delante: escena, silenciar, emitir, grabar y guardar
  repetición. Clic derecho en la escena, en la entrada del mezclador o en los botones. Terminar el directo con un
  atajo pide pulsarlo dos veces.
- **Transiciones entre escenas**: corte, fundido, deslizar y barrido, en cualquier dirección y con la duración que
  quieras (menú de escenas → Transición). También desde obs-websocket. **Limitador** en la mezcla de audio para que
  los picos no distorsionen.
- **Se actualiza solo**: ver más abajo.
- **A prueba de despistes**: abrirlo dos veces trae la ventana que ya estaba (nunca dos emisiones), copia diaria de la
  configuración en `%APPDATA%\Streamingo\copias` (si `config.json` se estropea, se recupera solo) y los fallos inesperados
  quedan en el registro con su traza.
- **Compatible con obs-websocket v5**: el deck del móvil, `server.js` y `herramientas/obs.js` del kit funcionan sin cambios. Siempre pide
  contraseña: la que tenga OBS o, si no hay, una que crea Streamingo. Se ve, se copia, se cambia y se apaga en
  **Ajustes → Mando externo**. Si OBS tiene la autenticación desactivada, actívala: el deck solo manda la contraseña así.
- **Importa tu colección de OBS** con escenas, fuentes (también texto y multimedia), giros y volteos, filtros de audio y
  de vídeo (supresión de ruido, puerta, compresor, ganancia, croma, corrección de color, máscara, desplazamiento,
  nitidez y LUT), audio, supervisión de audio,
  transición, destinos y atajos de teclado (escenas, silenciar, emitir, grabar y repetición). Lo que Streamingo no tiene
  sale en una lista de avisos al terminar. La primera vez que
  se abre Streamingo lo ofrece, y después está en el menú de Escenas (**Importar de OBS…**).
- **Chat de Twitch y Kick** en un panel. Clic derecho en el chat para poner tus canales; se lee sin cuentas.
- **Escribir en el chat** desde la caja de debajo (Intro envía) a Twitch, a Kick o a los dos (**Escribir en**).
  Se inicia sesión con tu cuenta una vez (clic derecho → **Iniciar sesión en Twitch / Kick**) y Streamingo la recuerda,
  cifrada con tu usuario de Windows. Hace falta una aplicación tuya en cada sitio (se registra una vez, gratis):
  - Twitch: dev.twitch.tv/console → Registrar tu aplicación, con URL de redirección `http://localhost`, categoría
    Chat Bot y tipo de cliente **Público**. Streamingo pide su «ID de cliente», abre `twitch.tv/activate` y tú pones el
    código que sale en el chat.
  - Kick: kick.com/settings/developer (pide 2FA), con la dirección de vuelta `http://localhost:4467/callback` y
    permisos de leer usuario, leer canal y escribir en el chat. Streamingo pide su «Client ID» y su «Client Secret» y abre
    el navegador para que aceptes.
- **Modo estudio** (menú de escenas o clic derecho en la vista previa): lo que editas sale a la izquierda y no se ve
  en el directo, que está a la derecha con un marco rojo, hasta que lo pasas con **Pasar a directo** (con la
  transición; también con un atajo o desde obs-websocket). Al quitarlo, se queda en directo lo que estaba.
- **Proyector**: clic derecho en la vista previa para ver el directo a pantalla completa en otro monitor o en una
  ventana aparte (Esc lo cierra).
- **Barra de estado** con fps, CPU de Streamingo y, en directo, el estado de cada destino y el bitrate.
- **Chat en pantalla propio** (Añadir → Chat en pantalla): los dos chats juntos en una fuente transparente, sin Social
  Stream Ninja, con los **emotes como imagen**: los de Twitch, los de Kick y los de 7TV y BetterTTV (globales y
  los de tu canal, que se descargan al conectar). Es una página local, `http://127.0.0.1:4466/chat?max=12&fade=60&size=22` (`fade` en segundos, 0 = no
  desaparecen; `nocolon` quita los dos puntos tras el nombre), así que se le puede cambiar el estilo con **CSS
  personalizado…**. `streamingo run --chat-demo` la enseña con mensajes de ejemplo.
- **Emisión vertical 9:16** (TikTok, Shorts): clic derecho en Escenas → **Nueva escena vertical**, que ya trae
  tu escena horizontal dentro sobre un fondo; se edita como las demás, en un lienzo vertical. En **Claves y
  destinos** se añaden destinos y se marca «9:16» en los que deben recibirla. «Iniciar emisión» manda las dos a
  la vez, con el mismo audio; resolución y bitrate verticales en **Ajustes**.
- **Alertas sin Social Stream Ninja**: Streamingo lee seguidores, suscripciones, resubs, subs regaladas, bits, raids y
  Kicks de Twitch y de Kick, los enseña en el panel de chat y los reparte, junto con el chat, en
  `ws://127.0.0.1:4466/api` con los mismos campos que la API de SSN (`type`, `chatname`, `chatmessage`, `event`,
  `meta`…). Basta cambiar la dirección del WebSocket en alertas, metas o bots de comandos hechos para SSN. Los
  seguidores de Twitch necesitan haber iniciado sesión de Twitch en el chat (permiso `moderator:read:followers`).
- **Alertas propias en pantalla** (Fuentes → Añadir → **Alertas en pantalla**): una fuente web transparente del
  tamaño del lienzo, `http://127.0.0.1:4466/alertas` (`?pos=top|center|bottom&size=46`). Cada alerta entra con una
  animación, se queda su duración y sale; las que llegan a la vez esperan en una **cola** (en `alerts.rs`, en el
  propio Streamingo) con una pausa entre una y otra, así nunca se pisan. De serie llevan un dibujo por tipo, una
  campanita hecha con WebAudio y los colores de la app (rosa `#F8387F` y azul marino `#131F38`), con el texto en el
  idioma de la app. Se cambian sin tocar JSON en la ventana **Alertas en pantalla** (clic derecho en el chat, o
  **Alertas…** en la fuente): a la izquierda el tipo y a la derecha sus ajustes (activada, texto con huecos
  `{usuario}`, `{meses}`, `{cantidad}`, `{espectadores}`, `{mensaje}`, `{plataforma}`, también en inglés `{user}`,
  `{months}`…; imagen o GIF; sonido; volumen; duración y mínimo de bits, Kicks, espectadores o subs regaladas).
  Las imágenes y los sonidos que se eligen con **Elegir…** se copian a `%APPDATA%\Streamingo\alertas\` (se guarda
  la ruta relativa), así la alerta sigue funcionando aunque se borre o se mueva el original; también vale pegar una
  dirección `https://`. Debajo, una **vista previa** con el lienzo en pequeño enseña la alerta del tipo elegido con lo
  que hay escrito, aún sin guardar, y suena por los altavoces (el interruptor **Sonido** la silencia). La vista previa
  tiene su propio navegador WebView2, que la captura de «Sonido web» no coge: no sale en el lienzo ni en el directo
  (aunque, como cualquier sonido de los altavoces, sí entra en «Sonido del escritorio» si lo capturas). **Probar en el
  lienzo** sí la pone en la escena (y en el directo, si estás emitiendo). Se guarda en `config.json`, en `"alerts"`:

  ```json
  "alerts": { "bits": { "min_amount": 100, "text": "¡{usuario} suelta {cantidad} bits!", "image": "C:\\gifs\\bits.gif",
                        "sound": "C:\\sonidos\\caja.mp3", "volume": 60, "duration_ms": 7000 },
              "follow": { "enabled": false }, "gap_ms": 800 }
  ```

  La imagen y el sonido de cada alerta se sirven en `/alertas/media/<n>/<image|sound>` (`n` es el número de la alerta:
  solo los archivos que llevaba, nunca una ruta de la dirección). La vista previa es `/alertas?preview=1`.
  `streamingo run --alertas-demo` lanza una alerta de prueba de cada tipo, seguidas, para verlas en el lienzo.
- Solo vuelve a dibujar el lienzo cuando cambia algo.

## Consumo medido

Escena «Inicio» importada (fondo, 4 overlays web y chat de SSN), emitiendo a 1080p60 6000 kbps a un receptor local
**y grabando a la vez**, RTX 3080:

| | CPU (un núcleo) | Memoria privada | Hilos |
|---|---|---|---|
| Streamingo | **3,1 %** | 225 MB | 91 |
| Sus overlays web (WebView2) | 13,3 % | 487 MB | 339 |

60 fps estables, 0 frames descartados. Medido con la versión 1.4 y sin repetir desde entonces; en la 1.9.2 el
ejecutable ocupa 7,7 MB y el instalador 4,7 MB. Streamingo y sus overlays web se cuentan aparte: el total es la suma. Con el servidor de overlays apagado la escena estaba casi
quieta; con overlays animados el compositor redibuja más, aunque cada dibujo cuesta centésimas de milisegundo.

### Comparado con OBS

La misma escena en los dos, grabando a 1080p60 y 6000 kbps con NVENC, sin emitir, en una RTX 3080 con un monitor de
144 Hz. Se suman todos los procesos de cada programa, también los de las páginas web:

| Escena | | OBS 33.0.3 | Streamingo |
|---|---|---|---|
| 4 páginas web animadas | CPU (un núcleo) | 32,8 % | **20,1 %** |
| | Memoria privada | 928 MB | **556 MB** |
| Un vídeo y una imagen | CPU (un núcleo) | 26,7 % | **8,2 %** |
| | Memoria privada | 1042 MB | **279 MB** |

La primera es la media de 3 medidas de la 1.9.3 y la segunda, de 2 de la 1.9.2. Son pocas y de un solo PC: tómalas como una
orientación. Hasta la 1.9.2, las páginas se dibujaban a los Hz del monitor y ese primer caso costaba un 43 % de un núcleo;
desde la 1.9.3 van a los fps del vídeo.

## Pasar de OBS a Streamingo

1. [Descarga Streamingo](https://github.com/sbitasdev/streamingo/releases/latest) o [compílalo](#compilarlo-tú).
2. **Cierra OBS** (comparten el puerto de obs-websocket) y abre `streamingo.exe`.
3. La primera vez pregunta si traer tu montaje de OBS y, aparte, si copiar las claves de emisión (cifradas con tu
   usuario de Windows, nunca se muestran). También desde la consola: `streamingo import-obs [--claves]`. Si
   la colección usa archivos de otros equipos de la red, pregunta antes de abrirlos (en la consola, `--carpetas-de-red`).
4. Revisa las escenas en la vista previa. El importador trae el mismo micro que usaba OBS.
5. Prueba en Twitch sin publicar: en **Claves y destinos** añade `?bandwidthtest=true` al final de la clave de Twitch,
   desactiva Kick y emite un minuto. Míralo en Twitch Inspector y quita el `?bandwidthtest=true` después.

La configuración queda en `%APPDATA%\Streamingo\config.json` (**Ajustes → Abrir config.json**) y el registro en
`%LOCALAPPDATA%\Streamingo\logs\streamingo.log`.

## Actualizaciones

Al abrirse (y cada 6 horas) Streamingo mira si hay una versión más nueva. Si la hay, aparece el botón **Actualizar a
vX.Y.Z** al lado de la barra de estado. Nunca se actualiza en directo ni grabando. Hay dos caminos:

- **Instalador y portable:** lee el `latest.json` de la última release de GitHub, comprueba su firma, descarga el
  ejecutable, comprueba su SHA-256 y lo cambia por el actual.
- **Desde un clon de este repositorio:** busca una etiqueta `vX.Y.Z` más nueva en el remoto, trae el código
  (`merge --ff-only`), recompila en segundo plano y reinicia Streamingo. Si hay cambios locales sin guardar, o la rama se
  ha separado, no toca nada y lo dice.

Para publicar una versión, con el árbol limpio:

```powershell
.\scripts\publicar.ps1 1.0.1
```

El script sube el número en `Cargo.toml`, pasa los tests, compila, firma, empaqueta, hace commit, etiqueta `v1.0.1`, lo
sube y crea la release en GitHub (necesita `gh`, Inno Setup y Python). También
se puede actualizar a mano con `streamingo update` (o comprobar con `streamingo update --check`).

**Firma.** `latest.json` va firmado (ver `src/firma.rs`) y las copias instaladas no aceptan nada sin esa firma. Las
claves se crean una sola vez, con el exe compilado desde el repositorio:

```powershell
.\target\release\streamingo.exe firma nueva E:\ | Out-Host
```

La principal queda en `%USERPROFILE%\.streamingo-firma\principal.key` (solo la abre tu usuario de Windows). La de
reserva va sin cifrar a la carpeta que digas: guárdala fuera del PC. Las públicas se apuntan en `src/claves_firma.txt`,
que hay que subir. Si se pierde la principal, se publica con la de reserva poniendo su ruta en `STREAMINGO_FIRMA_CLAVE`,
y en esa versión se cambian las claves. **Sin ninguna de las dos, nadie podrá actualizarse solo.**

Cada versión sale de dos formas, en `dist\` y en la release de GitHub:
- **Instalador** (`Streamingo-X.Y.Z-instalador.exe`, con [Inno Setup](https://jrsoftware.org/isinfo.php)): se instala
  solo para el usuario, sin pedir administrador, en `%LOCALAPPDATA%\Programs\Streamingo` (o la carpeta que elijas),
  en español o inglés, con acceso en el menú Inicio y en el escritorio (casilla marcada por defecto) y desinstalador.
  Al desinstalar pregunta si borrar también la configuración (por defecto no; sin ventanas, solo con
  `/BORRARDATOS=si`). Se hace con
  `.\scripts\instalador.ps1 X.Y.Z` (necesita `winget install JRSoftware.InnoSetup`).
- **Zip portable** (`Streamingo-X.Y.Z.zip`): se descomprime y se abre, sin instalar nada.

## Comandos

```powershell
streamingo                                         # la aplicación
streamingo import-obs [--coleccion X] [--perfil Y] [--salida archivo] [--claves] [--carpetas-de-red]
streamingo run --config escena.json --secs 10 --snapshot lienzo.png --record [--rtmp url] [--ws] [--switch escena] [--replay] [--chat-demo] [--alertas-demo]
streamingo selftest --secs 10 --flv prueba.flv --mic --app Discord.exe
streamingo sink --port 1935 --dir carpeta [--kbps 3000]   # receptor RTMP local (con subida lenta simulada)
streamingo devices                                 # cámaras, monitores y micros
streamingo update [--check]                        # trae la última versión publicada y recompila
streamingo chat twitch:canal kick:canal            # muestra el chat en la consola
streamingo probe archivo.mp4                       # descodifica un vídeo entero y cuenta frames y huecos
cargo test                                    # unos 260 tests (RTMP, FLV, MP4, compositor en GPU, mezclador, config…)
```

## Compilarlo tú

Hace falta Windows de 64 bits, [Rust](https://rustup.rs) y las herramientas de C++ de Visual Studio (las pide el
instalador de Rust).

```powershell
git clone https://github.com/sbitasdev/streamingo
cd streamingo
cargo build --release
```

El ejecutable queda en `target\release\streamingo.exe`.

## Pendiente

- Juegos en pantalla completa exclusiva: la captura de Windows no los ve (OBS se inyecta en el juego para eso); LoL en
  «sin bordes» sí.
- Sin probar en equipos reales: gráficas AMD e Intel, Windows 10 y AV1. Se prueba en Windows 11 con una RTX 3080.

## Licencia

GPL v3 o posterior: ver [LICENSE](LICENSE), los [términos de uso](TERMINOS.md) y la [privacidad](PRIVACIDAD.md). Las
bibliotecas que usa conservan sus licencias: `python scripts/avisos.py` genera `AVISOS-TERCEROS.txt`, que va en el zip y
en el instalador, y `cargo deny check` (también en la CI) comprueba que todas sean compatibles.
