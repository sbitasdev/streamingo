<p align="center"><b>Español</b> · <a href="README.en.md">English</a></p>

<p align="center">
  <img src="res/marca/icono-256.png" width="150" alt="Streamingo">
</p>

<h1 align="center">Streamingo</h1>

<p align="center">
  <b>Emite como un profesional. Sin que tu PC lo note.</b><br>
  La app de directo gratuita para Windows que emite a Twitch, Kick y YouTube a la vez, graba tus mejores
  momentos y trae tu chat y tus alertas de serie. Todo en un solo programa, ligero y en español.
</p>

<p align="center">
  <a href="https://github.com/sbitasdev/streamingo/releases/latest"><img src="https://img.shields.io/badge/Descargar_para_Windows-gratis-ff3d8b?style=for-the-badge&logo=windows&logoColor=white" alt="Descargar para Windows"></a>
</p>

<p align="center">
  Gratis de verdad · Sin anuncios · Sin cuentas · Sin telemetría · Software libre · En español e inglés
</p>

<p align="center">
  <img src="docs/capturas/streamingo.png" alt="Streamingo emitiendo una partida con cámara, chat y alertas" width="900">
</p>

---

## ¿Por qué Streamingo?

### 🪶 Ligero de verdad
Captura, mezcla y codifica en la tarjeta gráfica. Emitiendo a 1080p y 60 fps **mientras graba**, Streamingo
gasta en torno a un **3 % de un núcleo** del procesador y 225 MB de memoria. Los overlays web van aparte, como en
cualquier programa de directo: cuatro sumaron un 13 % de un núcleo y 487 MB. Medido con la versión 1.4 en una
RTX 3080 ([los datos](README_TECNICO.md#consumo-medido)).

### 🧩 Todo en uno, sin plugins
Multistream, chat de Twitch y Kick, alertas, formato vertical para TikTok y Shorts, repetición instantánea… Lo que
antes pedía tres programas y varios plugins viene de serie y funciona a la primera.

### 🛟 Hecho para no fallarte en directo
Si un destino se cae, se reconecta solo sin cortar los demás. Si tu conexión flojea, baja la calidad un momento en
vez de cortarse. Si se va la luz, tu grabación sigue siendo reproducible. Y si algo falla, te lo dice claro.

### 🔁 De OBS a Streamingo en un minuto
Trae tus escenas, fuentes, filtros, audio, atajos y destinos de OBS con un clic. Tus overlays y el deck del móvil
siguen funcionando: Streamingo habla obs-websocket.

---

## Todo lo que necesitas para tu directo

<table>
<tr>
<td width="50%" valign="top">

### 📡 Emite a todas partes
- **Twitch, Kick, YouTube** y cualquier servidor RTMP, **a la vez** y con una sola codificación.
- **Formato vertical 9:16** al mismo tiempo, para TikTok, Shorts y Reels.
- **H.264, HEVC y AV1** con el codificador de tu gráfica (NVIDIA, AMD o Intel).
- **Bitrate adaptativo** y **prueba de conexión** con Twitch que te dice qué calidad aguanta tu subida.
- **Retardo de emisión** contra el *stream sniping*.

</td>
<td width="50%" valign="top">

### 🎬 Graba y saca clips
- **Grabación en MP4** con bitrate y códec propios, que se puede **pausar** sin cortar el archivo.
- **Repetición instantánea**: guarda los últimos segundos con un atajo.
- **Grabación en vertical** a la vez que en horizontal.
- **Cada audio en su pista**, listo para editar.
- **VOD sin música**: graba sin lo que marques como «solo en directo».

</td>
</tr>
<tr>
<td valign="top">

### 🎨 Escenas a tu gusto
- Pantalla, ventana o **juego** (se engancha solo al abrirlo), cámara, imágenes, vídeo, texto y **overlays web**.
- **Filtros en la GPU**: croma, máscaras, desenfoque, corrección de color, LUT…
- **Transiciones** con fundido, deslizamiento, barrido o tu propio vídeo (*stinger*).
- **Escenas automáticas**: cambia sola al abrir o cerrar el juego.
- **Modo estudio**, **multiview**, grupos de fuentes y colecciones de escenas.
- **Perfiles de uso** (como en OBS) que se exportan e importan sin llevar nunca tus claves.
- **Barra de menús** de siempre (Archivo, Edición, Ver, Herramientas y Ayuda), también con Alt.

</td>
<td valign="top">

### 🎧 Audio que suena a estudio
- **Audio por aplicación**: juego, Discord y música, cada uno con su volumen.
- **Supresión de ruido** (RNNoise), puerta, compresor, **ecualizador**, expansor y **limitador**.
- **Escucha por los cascos** la entrada que quieras.
- **Retardo por entrada** para cuadrar el micro con la cámara.

</td>
</tr>
<tr>
<td valign="top">

### 💬 Tu comunidad, en el centro
- **Chat de Twitch y Kick juntos** en un panel, y escribe en los dos a la vez.
- **Chat en pantalla** propio con **emotes** de Twitch, Kick, 7TV y BetterTTV.
- **Alertas propias en pantalla** de seguidores, subs, resubs, subs regaladas, bits, raids y Kicks: bonitas sin
  configurar nada, con tu texto, tu GIF y tu sonido si quieres (con vista previa en su ventana), y en cola para que
  no se pisen. Sin StreamElements, Streamlabs ni Social Stream Ninja (y compatibles con las alertas hechas para SSN).

</td>
<td valign="top">

### ⌨️ Control total
- **Atajos globales** que funcionan con el juego delante.
- Compatible con **obs-websocket**: tus mandos, decks y herramientas de OBS siguen funcionando.
- **Estadísticas** en directo, captura del lienzo en PNG y **proyector** a pantalla completa.
- **Paneles** a tu gusto: en una o varias columnas, a los lados o abajo, y el mezclador en horizontal o en vertical.

</td>
</tr>
</table>

<p align="center">
  <img src="docs/capturas/directo.png" alt="Lo que ve tu audiencia: partida, cámara, chat y alerta" width="640">
  &nbsp;
  <img src="docs/capturas/vertical.png" alt="La misma escena en vertical para TikTok y Shorts" width="203">
</p>
<p align="center"><i>Lo que ve tu audiencia, en horizontal y en vertical a la vez.</i></p>

<p align="center">
  <img src="docs/capturas/paneles.png" alt="Streamingo con los paneles en dos columnas" width="760">
</p>
<p align="center"><i>Los mismos paneles, en dos columnas. Arrástralos por el título y ponlos donde quieras.</i></p>

---

## Empieza en dos minutos

1. **[Descarga Streamingo](https://github.com/sbitasdev/streamingo/releases/latest)**: el **instalador** (no pide
   permisos de administrador) o la versión **portable**, que se descomprime y se abre.
2. **Sigue los «Primeros pasos»**: elige dónde emites, pega tu clave, tu micro, tu pantalla y la calidad. Si vienes de
   OBS, trae tus escenas tal cual.
3. **Prueba tu conexión** (en Twitch, sin salir en directo) y Streamingo te propone la mejor calidad para tu subida.
4. **Pulsa «Iniciar emisión».** Ya estás en directo.

**Qué necesitas:** Windows 10 u 11 de 64 bits y una gráfica con codificador de vídeo (NVIDIA, AMD o Intel de los
últimos años). Los overlays web usan WebView2, que ya viene con Windows.

---

## Preguntas frecuentes

<details>
<summary><b>¿Es gratis de verdad?</b></summary>

Sí. Sin versión de pago, sin anuncios, sin marcas de agua y sin límites. Streamingo es software libre
([GPL v3](LICENSE)).
</details>

<details>
<summary><b>¿Qué hace con mis datos?</b></summary>

Nada. No hay cuentas ni telemetría: todo se guarda en tu PC y tus claves de emisión van cifradas con tu usuario de
Windows. Solo se conecta a lo que tú le pides (tus plataformas, el chat…). Lo tienes todo en la
[política de privacidad](PRIVACIDAD.md).
</details>

<details>
<summary><b>Uso OBS. ¿Pierdo mis escenas?</b></summary>

No. La primera vez que abres Streamingo te ofrece traer tu colección de OBS: escenas, fuentes, filtros, audio,
transiciones, atajos y destinos. Lo poco que no tenga equivalente te lo enseña en una lista.
</details>

<details>
<summary><b>¿Funciona con juegos a pantalla completa?</b></summary>

Con los juegos en **ventana sin bordes**, sí, que es lo que usan hoy la mayoría. La pantalla completa *exclusiva* no
la puede ver la captura de Windows; si tu juego la usa, ponlo en «sin bordes».
</details>

<details>
<summary><b>¿Puedo emitir en HEVC o AV1?</b></summary>

Sí, si tu gráfica los codifica y tu plataforma los acepta (YouTube sí; Twitch y Kick, por ahora, solo H.264).
También puedes emitir en H.264 y **grabar en HEVC** para tener archivos con más calidad.
</details>

<details>
<summary><b>¿Cómo se actualiza?</b></summary>

Streamingo busca versiones nuevas al abrirse y te avisa con un botón junto a la barra de estado; nunca se actualiza en
directo ni grabando. Cada actualización va firmada y se comprueba antes de instalarla. También puedes descargar el
instalador nuevo y ponerlo encima. Tu configuración, escenas y claves se conservan.
</details>

<details>
<summary><b>Windows avisa de un «editor desconocido». ¿Es normal?</b></summary>

Sí. El instalador aún no lleva un certificado de firma de Windows, que es de pago, y SmartScreen avisa. Descárgalo solo
de las [releases de este repositorio](https://github.com/sbitasdev/streamingo/releases/latest); luego, «Más
información» → «Ejecutar de todas formas». Si lo prefieres, puedes
[compilarlo tú](README_TECNICO.md#compilarlo-tú).
</details>

<details>
<summary><b>¿En qué equipos está probado?</b></summary>

Se desarrolla y se prueba en Windows 11 con una NVIDIA RTX 3080. AMD, Intel, Windows 10 y AV1 deberían funcionar, pero
aún no los hemos probado en un equipo real. Antes de un directo importante, haz una prueba, y si algo falla,
[cuéntanoslo](https://github.com/sbitasdev/streamingo/issues): nos ayuda mucho.
</details>

---

## Para curiosos y desarrolladores

¿Quieres saber cómo funciona por dentro, ver el consumo medido o compilarlo tú? Todo está en la
**[documentación técnica](README_TECNICO.md)**.

## Licencia

Streamingo es **software libre** con licencia [GNU GPL v3 o posterior](LICENSE): úsalo, compártelo y modifícalo.
Si repartes tu versión, tiene que decir que viene de Streamingo y publicarse con la misma licencia. Consulta los
[términos de uso](TERMINOS.md) y la [política de privacidad](PRIVACIDAD.md).

<sub>Streamingo no está afiliado al OBS Project, Twitch, Kick ni YouTube. Sus nombres son marcas de sus dueños.</sub>
