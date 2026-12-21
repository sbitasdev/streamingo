# Pruebas en directo (Fase 1)

Guía para el dueño: las tres pruebas que solo se pueden hacer con tus cuentas reales. Ten **OBS abierto como
respaldo** en todas. Si algo va mal, pasas a OBS y sigues; Streamingo guarda lo necesario para encontrar el fallo.

Antes de empezar, actualiza Streamingo (botón «Actualizar» o `streamingo update`) y comprueba en **Claves y destinos** que
Twitch y Kick tienen su clave. Si Streamingo avisa de que la clave de Twitch no empieza por `live_`, cópiala otra vez desde
dashboard.twitch.tv.

## 1.2 — Kick (RTMPS)

Kick no tiene modo de prueba como Twitch: la emisión sale de verdad. Hazla a una hora tranquila o con el título
«prueba técnica».

1. En **Claves y destinos**, deja activado solo Kick.
2. **Iniciar emisión** y mira la barra de estado: debe decir «Kick: en directo», sin avisos rojos.
3. Abre tu canal de Kick en el móvil y comprueba que se ve y se oye.
4. Déjalo 10 minutos y pulsa **Terminar emisión**.
5. La barra de estado dirá «Informe de la emisión: …». Pásame ese archivo (está en `%LOCALAPPDATA%\Streamingo\informes`).

## 1.3 — Una hora de Twitch + Kick + grabación

1. Activa Twitch y Kick. Pulsa **Grabar** y después **Iniciar emisión**.
2. Juega o haz lo normal durante una hora. No hace falta mirar Streamingo: si algo falla, sale en rojo en la barra.
3. **Terminar emisión** y **Parar grabación**.
4. Comprueba la sincronía: abre la grabación y el VOD de Twitch y busca un momento en que hables y se te vea (o un
   sonido con imagen, como un golpe en la mesa). Dime si audio y vídeo van a la par al principio, a la media hora y al
   final.
5. Pásame el informe de sesión y dime qué viste en el paso 4.

## 1.4 — Chat de Twitch y Kick

1. Clic derecho en el panel de chat → «Iniciar sesión en Twitch para escribir…», y lo mismo con Kick.
2. Escribe un mensaje desde Streamingo en cada plataforma y comprueba en el móvil que llega.
3. Escribe desde el móvil y comprueba que sale en el panel y en el chat en pantalla.
4. Si una alerta llega (follow, sub…), comprueba que sale.

## Qué pasarme siempre

- El **informe de sesión** de cada directo (`%LOCALAPPDATA%\Streamingo\informes\sesión …txt`).
- Si algo falló: la hora aproximada y qué viste. El detalle técnico está en `%LOCALAPPDATA%\Streamingo\logs\streamingo.log`.
- Nunca me pases claves de emisión ni contraseñas: no hacen falta para nada.

**Se pasa de fase cuando** haya 3 directos reales completos sin caídas atribuibles a Streamingo.
