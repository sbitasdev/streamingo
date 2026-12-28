**Español** · [English](SECURITY_AUDIT.md)

# Auditoría de seguridad de Streamingo

Código revisado: versión 1.8.0 (`a6da3f0`), diciembre de 2026. Las líneas citadas son de esa
versión; los arreglos están en los commits que se indican.

| Gravedad | Hallazgos | Arreglados |
|---|---|---|
| Crítica | 0 | – |
| Alta | 2 | 2 |
| Media | 3 | 3 |
| Baja | 9 | 8 |

## Cómo se ha hecho y qué falta

- Esta auditoría es una **revisión a mano** de la 1.8.0. Después, un **escaneo independiente** con
  Claude Security revisó la 1.9.0 entera sin haberla leído: ver «Segunda revisión», más abajo.
- **Cómo:** siguiendo cada dato no confiable desde donde entra hasta donde se usa. Los hallazgos salen
  de leer el código.
- **Qué se ha probado:** casi todos los arreglos tienen tests (los que no: 9, 14 y el tope exacto de
  cada descarga del 11). Además, con la app compilada, en un escritorio oculto y con una
  configuración de prueba: chat y alertas en el lienzo, una web de fuera rechazada en
  obs-websocket y en `/api`, un cliente de Node que sí conecta, exportar un perfil, importar uno
  manipulado y el aviso de `rtmp://`.
- **Qué no se ha probado:** una emisión real, el inicio de sesión de Kick de verdad y el deck
  del móvil. La CI con las acciones fijadas ya pasa.
- **Sin revisar a fondo:** los bloques `unsafe` de Direct3D, WASAPI y Media Foundation, los
  descodificadores de Windows ante archivos de vídeo o imagen maliciosos, y qué hace WebView2 con
  ventanas emergentes o permisos que pida una fuente web.

## Quién puede atacar

| Atacante | Por dónde entra |
|---|---|
| Una web abierta en el navegador del streamer | Servidores de `127.0.0.1`: obs-websocket (4455), chat y alertas (4466), vuelta de Kick (4467) |
| Quien controle las releases de GitHub | Actualización automática |
| Quien pase un perfil «para importar» | `profiles.rs` |
| Un espectador | Nombres, mensajes y emotes del chat y las alertas |
| Un servidor RTMP malicioso, o alguien en la red con `rtmp://` | Respuestas RTMP/AMF, clave de emisión |

Un programa que ya se ejecuta con el usuario de Windows queda fuera: puede leer las claves (DPAPI
las abre para ese usuario) y cambiar el exe sin ayuda de Streamingo.

## Alta

### 1. Cualquier web podía controlar Streamingo por obs-websocket — ARREGLADO (`5f51746`)

- **Dónde:** `src/obsws.rs:107` (no se mira el `Origin`), `src/obsws.rs:45` (la contraseña solo sale
  de la configuración de OBS) y `src/ui/mod.rs:1027` (arranca siempre).
- **Ataque:** quien nunca ha usado OBS tiene el servidor sin contraseña. Los navegadores permiten
  que cualquier página abra un WebSocket a `127.0.0.1`, así que una web abierta mientras Streamingo
  funciona puede:
  - llevarse una imagen de lo que hay en programa (`GetSourceScreenshot`, línea 589);
  - si hay una fuente de texto en escena, hacer que muestre un archivo del disco
    (`SetInputSettings`, línea 229) y leerlo en la captura;
  - sobrescribir archivos del usuario con un PNG (`SaveSourceScreenshot`, línea 594);
  - empezar a emitir con las claves guardadas (`StartStream`, línea 512).
- **Arreglo:** sin contraseña se rechaza todo `Origin` que no sea de este PC. Los programas no lo
  mandan (comprobado con Node 24, el del deck) y siguen igual. Con contraseña decide la
  contraseña, para no romper los mandos web. **Cambia una cosa:** un mando web alojado en internet
  ya no entra si no hay contraseña.
- **Después de la 1.9.0:** siempre hay contraseña, y un interruptor en Ajustes (E en «Segunda
  revisión»).

### 2. Las actualizaciones no iban firmadas — ARREGLADO (`3030fdb`)

- **Dónde:** `src/update.rs:148-169` y `scripts/publicar.ps1:39-44`.
- **Qué había:** se comprobaba el SHA-256 antes de instalar, por HTTPS con certificados validados, y el
  usuario confirma. Pero el hash está en `latest.json`, en la misma release que el exe: detecta una
  descarga rota, no una maliciosa.
- **Ataque:** quien consiga la cuenta de GitHub o un token con permiso para publicar sube un exe y
  su hash, y ejecuta código en todos los PC que acepten la actualización.
- **Arreglo** (`src/firma.rs`): `publicar.ps1` firma la versión y el SHA-256 con una clave Ed25519 que
  nunca está en GitHub. Streamingo lleva dentro las claves públicas (`src/claves_firma.txt`) y no
  ofrece ni instala nada sin una firma válida. Probado con el exe real y un servidor local: sin firma
  se niega y con firma se instala.
- **Claves:** creadas por el dueño el 22 de diciembre de 2026 (principal en su PC, reserva fuera). Una copia
  compilada sin claves públicas no acepta actualizaciones, y `publicar.ps1` se niega a publicar sin ellas.
- **Límites:**
  - La 1.8.0 no comprueba firmas: la primera versión que lo incluya aún se instala sin esa protección.
  - Si se pierden las dos claves, las copias instaladas no se podrán actualizar solas nunca más.
  - Quien controle la release no puede colar un exe, pero sí impedir que se vean versiones nuevas.
  - Las copias que se ejecutan desde un clon de git (`update.rs:125`) siguen confiando en la etiqueta.
- Sigue haciendo falta el segundo factor en GitHub: el instalador y el zip que se descargan a mano no
  llevan esta firma (hallazgo 13).

## Media

### 3. Un perfil importado podía llevarse las claves de emisión — ARREGLADO (`5a1915a`)

- **Dónde:** `src/ui/barra.rs:737` y `src/engine.rs:854` (la clave se busca solo por el nombre del
  destino).
- **Ataque:** alguien comparte «mi perfil para 1440p» con un destino llamado `Twitch` que apunta a
  su servidor. La víctima lo importa, emite, y su clave de Twitch llega al atacante. Un destino
  llamado `chat.kick.secret` se llevaba igual la clave secreta de Kick.
- **Arreglo:** si el nombre ya tiene clave y la dirección no es la que tenías, el destino importado
  cambia de nombre («Twitch (importado)») y pide la suya.
- **No bastaba:** quedaban otros caminos (A en «Segunda revisión»). Cerrados después de la 1.9.0.

### 4. Un perfil importado podía mandar la identificación de Windows a otro servidor — ARREGLADO (`5a1915a`)

- **Dónde:** `src/overlay.rs:263` y `src/alerts.rs:415`; también el vídeo de la transición y la carpeta
  de grabación.
- **Ataque:** el perfil pone como imagen de alerta `\\servidor\x.png`. Al salir la alerta, Windows se
  conecta e intenta identificarse, y el atacante recibe el hash NTLM del usuario. Con la carpeta de
  grabación, recibiría además los vídeos.
- **Arreglo:** al importar solo se aceptan rutas de un disco local, la carpeta `alertas` y, en las
  alertas, direcciones web. **Cambia una cosa:** una carpeta de grabación en un NAS (`\\nas\…`) no se
  importa; se queda la que haya.

### 5. Una web podía leer el chat y las alertas — ARREGLADO (`6ba39fb`)

- **Dónde:** `src/overlay.rs:320-392`: no se miraban `Host` ni `Origin`.
- **Ataque:** una web abre `ws://127.0.0.1:4466/api`, o usa DNS rebinding para leer `/events` y
  `/alertas/media/…`. Sabe así qué canal lleva el visitante y lee su chat, sus alertas y los
  archivos de estas.
- **Arreglo:** todas las rutas exigen que `Host` sea este PC, y `/api` también un `Origin` local.
  Las páginas del kit abiertas como archivo o desde `127.0.0.1` siguen funcionando.

## Baja

| N.º | Hallazgo | Dónde | Escenario | Estado |
|---|---|---|---|---|
| 6 | El perfil exportado llevaba la carpeta de grabación | `src/profiles.rs:162` | Al compartirlo se ve el nombre de usuario de Windows (`C:\Users\…`) | Arreglado en `5a1915a` |
| 7 | El perfil exportado puede llevar otras rutas completas | `src/profiles.rs:162` | Lo mismo, con el vídeo de la transición o una imagen de alerta escrita a mano | Arreglado en `4b97d4c`; una dirección escrita a mano aún puede llevar datos tuyos |
| 8 | Un mensaje RTMP que encoge a medias hacía crecer la memoria | `src/rtmp.rs:212` | Un servidor RTMP malicioso agota la memoria en pleno directo | Arreglado en `b14beb5` |
| 9 | Fragmentos WebSocket sin límite | `src/ws.rs:113` y `238` | Un programa local agota la memoria antes de identificarse | Arreglado en `b14beb5` |
| 10 | Con `rtmp://` la clave viaja sin cifrar | `src/ui/emision.rs:675` | Alguien en la misma wifi la lee. «Nuevo destino» propone `rtmp://` | Arreglado en `ff45f73`; ver la nota |
| 11 | Respuestas HTTP sin límite de tamaño | `src/update.rs:189`, `src/chat.rs:382` | Un servicio de emotes comprometido agota la memoria | Arreglado en `3394770` |
| 12 | Una web puede cortar el inicio de sesión de Kick | `src/chat_send.rs:323` | Llama a `localhost:4467/callback` en esos minutos. No puede robar la sesión: hay `state` y PKCE | Arreglado en `93d702c` |
| 13 | El exe y el instalador no llevan firma de Windows | `scripts/publicar.ps1`, `installer/streamingo.iss` | SmartScreen avisa y nadie puede distinguir una copia falsa | Pendiente: necesita un certificado Authenticode; lo decide el dueño |
| 14 | La CI usa acciones de terceros por etiqueta y sin `permissions` | `.github/workflows/ci.yml` | Una acción comprometida corre con el token de la CI | Arreglado en `899c48d` |

**Nota al 10:** en la 1.9.0 las direcciones de serie de Twitch y YouTube seguían siendo `rtmp://`. Ver
B en «Segunda revisión».

**Nota al 14:** las acciones fijadas no se actualizan solas. Dependabot puede proponer los cambios.

## Segunda revisión: escaneo independiente de la 1.9.0

Diciembre de 2026, sobre `3693d67`. Leyó todo el código sin ejecutarlo: nada crítico ni alto. Estos
diez temas están arreglados en la 1.9.1:

| | Qué pasaba | Arreglo |
|---|---|---|
| A | La clave de emisión se buscaba solo por el nombre del destino. Un perfil o una colección ajenos podían llevársela si se ponía después de importar, con «Probar conexión» o con la ventana de claves abierta al cambiar de perfil | Cada clave se guarda con el servidor para el que se escribió y solo se manda a ese (`Secrets::stream_key`). Un destino «Twitch» que no es de Twitch cambia de nombre al importarlo, y se avisa al pegar una clave de Twitch en otro servidor |
| B | Twitch y YouTube iban por `rtmp://` de serie, con la clave sin cifrar | Van por `rtmps://`, también los destinos ya guardados, los de los perfiles y los que vienen de OBS |
| C | Un espectador podía cortar el chat y las alertas escribiendo una orden del servidor en su mensaje | Se mira el comando, no el texto del mensaje, en Twitch y en Kick |
| D | Un perfil ajeno traía atajos globales sin avisar: Ctrl+C podía empezar un directo | Se enseñan y se pregunta. Por defecto se quedan los tuyos |
| E | Sin una contraseña en OBS, obs-websocket escuchaba sin ella y aceptaba páginas abiertas desde un archivo. Y quien entraba podía hacer que Windows se identificara ante otro equipo | Siempre hay contraseña: la de OBS o una al azar, cifrada, que se ve y se cambia en Ajustes, donde también se apaga el servidor. No entran páginas de un archivo, los intentos fallidos se frenan y solo valen rutas de los discos de este PC |
| F | Una colección de OBS ajena podía hacer que Windows se identificara ante otro equipo, y un disco de red que no contesta congelaba el vídeo | Las rutas de red se quitan antes de abrir nada y se pregunta, con el nombre de los equipos. Los archivos se abren en hilos aparte |
| G | Con retardo, lo dicho en silencio o lo que mostraba una fuente ya oculta podía salir después. Y un elemento ocultado sin su escena en pantalla aparecía un instante al volver a ella | Se borra lo guardado, y no hay fundido de lo que cambió con la escena sin dibujar |
| H | La captura de «juego.exe» también se buscaba en los títulos: podía salir en directo una web con ese texto en el título | Un nombre acabado en `.exe` es ese programa, entero |
| I | Un SVG de alerta, abierto como página, podía ejecutar código en el origen del chat | Se sirve con `Content-Security-Policy: sandbox` y `nosniff` |
| J | Tamaños enormes en una imagen, un texto o una colección desbordaban las cuentas: cierre del programa o lectura fuera de la memoria | Cuentas en 64 bits y un máximo común de 16384 por lado y 128 megapíxeles |

- **Claves de antes:** la primera vez que se abre la versión nueva, cada clave queda atada al servidor
  que tiene su destino en ese momento. Si se cambia un destino de servidor, hay que volver a escribirla.
- **Carpetas de red propias (E y F):** quien tenga sus archivos en un NAS dice que sí al importar la
  colección, o los pone a mano o en una unidad con letra. Desde obs-websocket, solo con letra.
- **Sin probar:** una emisión real por `rtmps://` a Twitch y a YouTube, el deck del móvil con la
  contraseña obligatoria y un NAS de verdad que deje de contestar (se ha simulado).
- **Pendiente:** quedan otros hallazgos de gravedad media y baja. Se describirán aquí al arreglarlos.

## Lo que está bien

- **Claves:** cifradas con DPAPI en `secrets.bin`. No van a `config.json`, y no se ha encontrado
  ningún registro ni informe que las escriba. Si un servidor RTMP repite la clave en su texto de
  error, se tapa (`3661d20`).
- **TLS:** RTMPS y HTTPS usan rustls con las raíces de Mozilla; nada desactiva la validación.
- **Chat y alertas:** nombres y mensajes se ponen con `textContent`, y los identificadores de emotes
  se filtran antes de formar la dirección. Un espectador no puede meter HTML ni código. `/api`
  manda escapados el mensaje y, desde `8e83f23`, también el nombre.
- **Archivos de alertas:** se piden por número, nunca por ruta, y al copiarlos se limpia el nombre.
- **AMF0:** límites de longitud y de anidamiento.
- **Importar de OBS:** lee la configuración de OBS del propio usuario. Una colección hecha por otra
  persona sí puede traer fuentes web, igual que en OBS; las rutas de red, solo si se acepta (F).
- **CSS de las fuentes web:** se inserta como texto escapado, no como código.
- **Instalador:** sin permisos de administrador. Al desinstalar pregunta (por defecto, No) y solo
  borra las dos carpetas de Streamingo.
- **Migración desde NoOBS:** copia sin borrar y no toca una configuración que ya exista.
- **Dependencias:** `cargo audit` (112 dependencias) y `cargo deny check`, sin avisos.

## Antes de hacer público el repositorio

**Secretos:** ninguno en todo el historial de git (todas las ramas y etiquetas). Se han buscado
claves de Twitch, Kick, Google, AWS, Slack, GitHub y Anthropic, claves privadas, tokens OAuth y
contraseñas escritas en el código. Lo único que coincide son claves inventadas de los tests.

**Datos personales:** los correos de los commits son direcciones `noreply`, no hay rutas
`C:\Users\…` y las tres capturas usan datos de ejemplo. Quedan, por si se prefieren quitar:

- el canal `sbitas` en `docs/HOJA_DE_RUTA.md:99` y en los tests de `src/chat.rs` y `src/ui/chat.rs`;
- nombres que parecen de espectadores: ya no están en el código (`c52921d`), pero sí en el historial;
- las rutas `D:\Stream` (`docs/`) y `D:\Herramientas\InnoSetup` (`scripts/instalador.ps1`).

Borrarlos ahora no los quita del historial.

**Conclusión:** nada en el historial impide publicarlo. Conviene sacar antes una versión con estos
arreglos, porque este informe explica cómo atacar la 1.8.0. La actualización automática puede
seguir: es lo que hará llegar los arreglos. La próxima versión ya lleva las claves de firma
(hallazgo 2).

## Avisar de una vulnerabilidad

Si encuentras una, no la describas en una incidencia pública: usa **Security → Report a vulnerability** en este
repositorio si está disponible, o abre una incidencia que solo pida un contacto privado.
