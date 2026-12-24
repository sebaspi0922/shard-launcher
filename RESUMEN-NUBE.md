# Amigos en Shard: prototipo para decidir

Es un laboratorio en la rama `lab/friends-prototype`. No hay PR ni nada fusionado.

**Funciona de punta a punta:** agregar, ver, invitar y aceptar, entre dos Shard con datos, llavero y sesión separados. Lo único simulado es Minecraft.

Míralo primero: [video del diseño A](capturas/recorrido-a/video.mp4) y [video del diseño B](capturas/recorrido-b/video.mp4). Cada paso está también en imágenes en esas carpetas.

## Qué debes decidir

1. **¿Seguimos con esto?** Si es sí, el paso siguiente es un issue con el enfoque aceptado, como pide AGENTS.md.
2. **¿Qué servidores usamos?** Los dos Shard se encuentran a través de relés públicos de n0, la empresa que hace iroh. n0 dice que son «para desarrollo y aficionados», sin garantía. Mi consejo es escribirles y pedir permiso antes de publicar nada. Sin ese permiso, no lo publicaría con esos relés.
3. **¿Diseño A o B?** Recomiendo el A.
4. **¿Vale lo que pesa?** Ver los números abajo.

## Qué funciona

- **Agregar** con un código de 10 letras y números, que sirve 10 minutos y con la ventana abierta, o con un link que sirve 7 días. Los dos tienen que aceptar. Sin cuenta, correo ni servidor nuestro.
- **Ver** quién tiene Shard abierto y quién tiene un mundo abierto, con su versión y loader.
- **Invitar** desde un mundo abierto con e4mc. Al amigo le sale un aviso. Si acepta, Shard abre su instancia de la misma versión y loader, o la crea, y entra directo.
- **Cuentas sin conexión:** sirven para agregar, ver e invitar. Si el amigo no va a poder entrar, Shard se lo explica antes y apaga el botón. Shard no quita la comprobación de cuentas.
- **Quitar, bloquear y desbloquear.** Una invitación dura 10 minutos, sirve una vez y no abre nada sin que la persona acepte.
- **Apagado de fábrica:** nada se conecta hasta pulsar «Activar amigos», donde se dice qué ve n0. Lo de e4mc de siempre sigue en la pestaña sin activarlo.

## Qué está simulado

- **Minecraft.** Un guion escribe la misma línea que e4mc y recibe `--quickPlayMultiplayer` con la dirección. No se probó con un juego ni un mundo de verdad.
- **Las cuentas.** Son inventadas.
- **El relé de los videos.** Corre en la misma máquina. Los relés reales de n0 se usaron en la prueba entre Linux y Windows.

## Los dos diseños

Están en español e inglés, a 960x600 y 1280x720, en [capturas/pantallas](capturas/pantallas).

- **A, lista (recomendado).** El mundo arriba y un «Invitar» en cada amigo. Es un clic, los botones tienen nombre y se parece al resto de Shard.
- **B, mesa.** Tu mundo a la izquierda y los amigos a la derecha, para marcar a varios e invitarlos juntos. Es mejor para grupos, pero pide un paso más y deja mucho vacío con pocos amigos.

## Números medidos

Se están midiendo.

La comparación con libp2p y Nostr, con lo que ve cada servicio, está en [COMPARACION-RED.md](COMPARACION-RED.md).

## Qué probé

Se está completando.

## Riesgos y huecos conocidos

- **n0.** Ve la IP, con qué equipos hablas y cuándo, aunque no el contenido. Si cae, los amigos salen «no conectados»; jugar y e4mc siguen igual.
- **Mantenimiento.** iroh saca una versión menor casi cada mes y solo corrige la última. Trae unas 70 piezas nuevas y sube `rustls`, que Shard ya usa.
- **Los mods no se copian.** Shard avisa cuántos lleva el mundo, pero cada uno instala los suyos.
- **Avisos solo dentro de Shard.** No hay notificación del sistema, y el link se pega: aún no se abre solo al pulsarlo.
- **Una persona bloqueada con un Shard modificado** podría averiguar si estás conectado. En el Shard normal sales como no conectado.
- **Dos mundos abiertos a la vez:** se invita siempre al mismo, aunque mires la pestaña del otro.
- **Si el llavero pierde la clave,** hay que agregar otra vez a todos. Shard lo dice.

## Cuánto faltaría para hacerlo de verdad

Lo dividiría en cuatro partes, cada una con su PR:

1. Permiso de n0 u otro relé, y un ajuste para cambiarlo.
2. Probar con Minecraft y e4mc reales, en Windows, Linux y macOS, y en dos casas distintas.
3. Cerrar huecos: notificación del sistema, abrir links al pulsarlos y elegir el mundo.
4. Revisión de seguridad por otra persona, avisos de licencia, documentos y borrar el diseño que no elijas.

Lo primero es lo que decide si las otras valen la pena.

## Para probarlo tú

En Linux, desde `lab/friends-prototype`:

```sh
tools/lab-friends.sh a     # diseño A; con «b», el otro
```

Abre dos Shard, el de Ana y el de Beto, con datos inventados en una carpeta temporal. No toca tus instancias ni tus cuentas.
