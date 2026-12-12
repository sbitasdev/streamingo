# NoOBS

App de directo nativa para Windows, en Rust: captura, composición, codificación y multistream en la GPU, sin OBS.
Inspirada en la idea de midulive (macOS), escrita de cero. Diseño en [docs/ARQUITECTURA.md](docs/ARQUITECTURA.md).

## Qué hace

- **Multistream**: Twitch y Kick (RTMPS) a la vez desde una sola codificación. Cada destino reconecta solo
  (1, 2, 4, 8 y luego cada 10 s) sin afectar a los demás. Sustituye a Aitum Multistream y a `auto-kick.js`.
- **Escenas** con fuentes de pantalla, ventana o juego (por ejecutable, se engancha sola cuando el programa se abre),
  cámara, imágenes, colores y **páginas web** (tus overlays de `localhost:8787`, el chat de SSN, VDO.Ninja) con fondo
  transparente y su CSS personalizado.
- **Interfaz oscura y ajustable**: tema oscuro con barra de título a juego, botones con iconos, medidores de
  audio por segmentos (verde, amarillo, rojo) y chat con el color de cada usuario. Los paneles se ajustan
  arrastrando el hueco entre ellos (vista previa, columna derecha, mezclador, escenas, fuentes y chat), y el tamaño
  se recuerda en `%APPDATA%\NoOBS\interfaz.json`.
- **Editor en la interfaz**: clic derecho en Escenas o Fuentes para añadir (pantalla, ventana, cámara, imagen, color,
  web o una fuente de otra escena), ordenar, renombrar, ajustar al lienzo, recortar, cambiar propiedades y quitar. En las
  fuentes web, **CSS personalizado…** lo abre en el Bloc de notas y se aplica cada vez que guardas. Las fuentes
  se arrastran y redimensionan en la vista previa (Mayús para deformar) y se recortan con **Alt + arrastrar**
  desde el borde que quieras quitar.
- **Filtros por fuente** (clic derecho → Filtros): brillo, contraste, saturación, gamma y **croma** para fondo verde
  (o del color que elijas), calculados en el mismo paso de la GPU.
- **Audio por aplicación** (juego, cliente, Discord, música, overlays) más micro y escritorio, con volumen y silencio.
  El micro puede ser uno concreto (p. ej. NVIDIA Broadcast). Clic en el nombre de una entrada del mezclador para
  elegir micro, volumen en dB, renombrar, añadir o quitar entradas, ponerles **puerta de ruido** o **compresor** y **retardo** (hasta 2 s, para cuadrar el micro con la cámara), también en pleno directo (las que no
  cambian no se cortan).
- **Bitrate adaptativo**: si tu subida no da abasto, baja la calidad en vez de cortarse y la recupera sola cuando la
  conexión se despeja. Probado contra un receptor limitado a 3000 kbps: de 6000 baja a unos 3000 sin perder frames.
  Afecta también a la grabación mientras dure; se apaga con `"adaptive": false` en `video`.
- **Grabación** a MP4 sin recodificar, que sigue siendo reproducible si se corta la luz.
- **Repetición instantánea**: los últimos 30 s del directo en memoria (se activa sola al emitir) y un atajo para
  guardarlos como clip MP4. Clic derecho en **Grabar** para activarla, guardarla o ponerle atajo.
- **Atajos de teclado globales**, que funcionan con el juego delante: escena, silenciar, emitir, grabar y guardar
  repetición. Clic derecho en la escena, en la entrada del mezclador o en los botones. Terminar el directo con un
  atajo pide pulsarlo dos veces.
- **Fundido entre escenas** (300 ms; se cambia en el menú de escenas) y **limitador** en la mezcla de audio para que
  los picos no distorsionen.
- **Se actualiza solo**: ver más abajo.
- **A prueba de despistes**: abrirlo dos veces trae la ventana que ya estaba (nunca dos emisiones), copia diaria de la
  configuración en `%APPDATA%\NoOBS\copias` (si `config.json` se estropea, se recupera solo) y los fallos inesperados
  quedan en el registro con su traza.
- **Compatible con obs-websocket v5**: el deck del móvil, `server.js` y `herramientas/obs.js` del kit funcionan sin cambios.
- **Importa tu colección de OBS** con escenas, fuentes, audio y destinos.
- **Chat de Twitch y Kick** en un panel, solo lectura y sin cuentas. Se configura en el JSON:
  `"chat": { "twitch": "sbitas", "kick": "sbitas" }`.
- **Chat en pantalla propio** (Añadir → Chat en pantalla): los dos chats juntos en una fuente transparente, sin Social
  Stream Ninja, con los **emotes como imagen**: los de Twitch, los de Kick y los de 7TV y BetterTTV (globales y
  los de tu canal, que se descargan al conectar). Es una página local, `http://127.0.0.1:4466/chat?max=12&fade=60&size=22` (`fade` en segundos, 0 = no
  desaparecen), así que se le puede cambiar el estilo con **CSS personalizado…**. `noobs run --chat-demo` la enseña
  con mensajes de ejemplo.
- Solo vuelve a dibujar el lienzo cuando cambia algo.

## Consumo medido

Escena «Inicio» importada (fondo, 4 overlays web y chat de SSN), emitiendo a 1080p60 6000 kbps a un receptor local
**y grabando a la vez**, RTX 3080:

| | CPU (un núcleo) | Memoria privada | Hilos |
|---|---|---|---|
| NoOBS | **3,1 %** | 225 MB | 91 |
| Sus overlays web (WebView2) | 13,3 % | 487 MB | 339 |

60 fps estables, 0 frames descartados, ejecutable de 3 MB. Con el servidor de overlays apagado la escena estaba casi
quieta; con overlays animados el compositor redibuja más, aunque cada dibujo cuesta centésimas de milisegundo.

## Pasar de OBS a NoOBS

1. Compila: `cargo build --release` (el ejecutable queda en `target\release\noobs.exe`).
2. Importa tu montaje de OBS. Sin `--claves` no se tocan las claves; con `--claves` se copian cifradas con tu usuario de Windows:

   ```powershell
   target\release\noobs.exe import-obs --claves
   ```

3. **Cierra OBS** (comparten el puerto de obs-websocket) y abre `noobs.exe`.
4. Revisa las escenas en la vista previa. El importador trae el mismo micro que usaba OBS.
5. Prueba en Twitch sin publicar: en **Claves y destinos…** añade `?bandwidthtest=true` al final de la clave de Twitch,
   desactiva Kick y emite un minuto. Míralo en Twitch Inspector y quita el `?bandwidthtest=true` después.

La configuración queda en `%APPDATA%\NoOBS\config.json` (botón **Editar escenas (JSON)**) y el registro en
`%LOCALAPPDATA%\NoOBS\logs\noobs.log`.

## Actualizaciones

NoOBS se ejecuta desde este repositorio y se actualiza con git. Al abrirse (y cada 6 horas) mira si en el remoto hay
una etiqueta `vX.Y.Z` más nueva. Si la hay, aparece el botón **Actualizar a vX.Y.Z** al lado de la barra de estado. La
actualización trae el código (`merge --ff-only`), recompila en segundo plano y reinicia NoOBS. Nunca lo hace en
directo ni grabando. Si hay cambios locales sin guardar, o la rama se ha separado, no toca nada y lo dice.

Para publicar una versión, con el árbol limpio:

```powershell
.\scripts\publicar.ps1 0.3.0
```

El script sube el número en `Cargo.toml`, pasa los tests, compila, hace commit, etiqueta `v0.3.0` y lo sube. También
se puede actualizar a mano con `noobs update` (o comprobar con `noobs update --check`).

## Comandos

```powershell
noobs                                         # la aplicación
noobs import-obs [--coleccion X] [--perfil Y] [--salida archivo] [--claves]
noobs run --config escena.json --secs 10 --snapshot lienzo.png --record [--rtmp url] [--ws] [--switch escena] [--replay] [--chat-demo]
noobs selftest --secs 10 --flv prueba.flv --mic --app Discord.exe
noobs sink --port 1935 --dir carpeta [--kbps 3000]   # receptor RTMP local (con subida lenta simulada)
noobs devices                                 # cámaras, monitores y micros
noobs update [--check]                        # trae la última versión publicada y recompila
noobs chat twitch:canal kick:canal            # muestra el chat en la consola
cargo test                                    # 61 tests (RTMP, FLV, MP4, compositor en GPU, mezclador, config…)
```

## Pendiente

- Escribir en el chat desde NoOBS: necesita iniciar sesión (OAuth) en Twitch y en Kick con tu cuenta.
- Lienzo vertical 9:16 para TikTok/Shorts: un segundo lienzo y codificador con sus propios destinos.
- Más filtros de imagen (desenfoque, máscara de imagen).
- Juegos en pantalla completa exclusiva: la captura de Windows no los ve (OBS se inyecta en el juego para eso); LoL en
  «sin bordes» sí.
