# Política de privacidad de Streamingo

**Español** · [English](PRIVACY.md)

Última actualización: 21 de diciembre de 2026.

**Resumen: Streamingo no recoge datos tuyos.** No hay cuentas, ni telemetría, ni estadísticas de
uso, ni anuncios. Todo lo que guarda se queda en tu equipo, y solo se conecta a los servicios
que tú le pides.

## Qué guarda en tu equipo
| Qué | Dónde |
|---|---|
| Configuración (escenas, fuentes, ajustes) y copias diarias | `%APPDATA%\Streamingo` |
| Claves de emisión y sesiones de Twitch/Kick para el chat, **cifradas con tu usuario de Windows (DPAPI)** | `%APPDATA%\Streamingo\secrets.bin` |
| Registro de la app e informes de cada sesión (fps, cortes, uso de la gráfica) | `%LOCALAPPDATA%\Streamingo` |
| Grabaciones, repeticiones y capturas | la carpeta que elijas |

Los informes y el registro no salen de tu equipo: si nos los mandas para un fallo, lo haces tú.
Para borrarlo todo, borra esas carpetas.

## A qué se conecta, y solo si lo usas
- **Tus destinos de emisión** (Twitch, Kick, YouTube o el servidor que pongas): el vídeo, el
  audio y tu clave de emisión, para emitir.
- **El chat** de los canales que pongas: Twitch (`irc.chat.twitch.tv`, `api.twitch.tv`,
  `eventsub.wss.twitch.tv`) y Kick (`kick.com`, `api.kick.com`, `ws-us2.pusher.com`). Si inicias
  sesión para escribir en el chat, se usa el inicio de sesión oficial de cada plataforma
  (`id.twitch.tv`, `id.kick.com`); Streamingo nunca ve tu contraseña.
- **Emotes** del chat: Twitch, 7TV (`7tv.io`) y BetterTTV (`api.betterttv.net`) y sus CDN.
- **Fuentes web** que añadas (alertas, widgets…): se abren con Microsoft Edge WebView2 como en
  un navegador, con las reglas de privacidad de cada web.
- **Actualizaciones**, si la versión las tiene activadas: consulta en GitHub si hay una versión
  nueva.

Cada uno de esos servicios ve tu dirección IP como cualquier conexión a internet, y trata los
datos según su propia política de privacidad.

## Servidores locales
El chat en pantalla y la compatibilidad con obs-websocket escuchan solo en `127.0.0.1`: no
se puede llegar a ellos desde fuera de tu equipo.

## Menores
Streamingo no recoge datos, tampoco de menores. Cada plataforma tiene su edad mínima para emitir.

## Contacto
<https://github.com/sbitasdev/streamingo/issues>
