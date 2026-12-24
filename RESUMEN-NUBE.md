# Amigos en Shard: prototipo para decidir

Es un laboratorio en la rama `lab/friends-prototype`. No hay PR ni nada fusionado.

**Funciona de punta a punta:** agregar, ver, invitar y aceptar, entre dos Shard con datos, llavero y sesión separados. Son simulados Minecraft, e4mc y las cuentas, y en los videos el relé corre en la misma máquina.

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

- **Minecraft y e4mc.** Un guion escribe la misma línea que e4mc y recibe `--quickPlayMultiplayer` con la dirección. No se probó con un juego ni un mundo de verdad.
- **Las cuentas.** Son inventadas.
- **El relé de los videos.** Corre en la misma máquina. Los relés reales de n0 se usaron en la prueba entre Linux y Windows, que fue con un programa de texto que usa la misma conexión, no con la ventana de Shard.

## Los dos diseños

Están en español e inglés, a 960x600 y 1280x720, en [capturas/pantallas](capturas/pantallas).

- **A, lista (recomendado).** El mundo arriba y un «Invitar» en cada amigo. Es un clic, los botones tienen nombre y se parece al resto de Shard.
- **B, mesa.** Tu mundo a la izquierda y los amigos a la derecha, para marcar a varios e invitarlos juntos. Es mejor para grupos, pero pide un paso más y deja mucho vacío con pocos amigos.

## Números medidos

| Qué | Medida |
| --- | --- |
| Tamaño del programa en Linux | De 68,5 a 80,7 MB: 12,2 MB más. Comprimido, unos 3 MB más |
| Memoria en reposo, sin los amigos en el programa | 46 MB |
| Con amigos en el programa, apagados | 49 MB |
| Con amigos encendidos y uno conectado | 53 MB: unos 7 MB más que sin los amigos |
| Piezas de código nuevas que se compilan | 69 en Linux, 71 en Windows |
| Código nuestro | Unas 2 500 líneas de conexión y 2 100 de pantalla, sin contar pruebas |

Entre dos máquinas de GitHub, con los relés de n0 (tres pruebas):

| Qué | Medida |
| --- | --- |
| De escribir el código a ser amigos | 0,9 a 2,1 s |
| De invitar a saber que aceptó | 0,05 a 0,2 s |
| De abrir Shard a ver a un amigo | 1,1 a 1,5 s |
| De que un amigo se corte a verlo desconectado | 36 a 40 s |

Los tamaños son de un programa compilado como para publicar. La memoria no cuenta entero lo que comparte con otros programas.

No pude medir el tamaño ni la memoria en Windows y macOS, ni las redes de casa.

La comparación con libp2p y Nostr, con lo que ve cada servicio, está en [COMPARACION-RED.md](COMPARACION-RED.md).

## Qué probé

- **La conexión:** 58 pruebas, todas bien, con dos y tres equipos en el mismo proceso. Incluyen mensajes falsos, repetidos, enormes y en avalancha, un equipo que desaparece, relojes distintos y un relé que cae.
- **La ventana:** los dos diseños en los dos idiomas, el recorrido con teclado y todas las pruebas de la ventana de Shard. Todas bien. Las corrí enteras antes de los últimos retoques y después repetí las que tocan esta pantalla. Del núcleo solo corrí las tres de amigos.
- **Dos máquinas reales de GitHub, Linux y Windows,** por los relés de n0: 4 veces, todas bien.
- **Dos rondas de revisión.** Los fallos encontrados se corrigieron o están en la lista de abajo. El más serio: un amigo con un Shard modificado podía averiguar tu IP. Ya no.

Casi todas las correcciones tienen una prueba que vi fallar sin el arreglo. Las excepciones:

- **La fuga de la IP:** la reprodujo la revisión en una copia. La prueba que quedó comprueba que se usan solo los relés de Shard.
- **El aviso «Solicitud enviada» de más y el resultado que caía en otra ventana:** sus pruebas pasan, pero no las vi fallar sin el arreglo.
- **No crear una clave nueva en silencio** si apagaste los amigos y el llavero perdió la tuya: tiene una prueba pequeña que no vi fallar.
- **La despedida al cerrar Shard en macOS:** no la compilé ni la probé.

**No probé:** Minecraft de verdad, macOS, la ventana en Windows, dos casas distintas ni muchas horas encendido. Las comparaciones de imagen del repo no incluyen estas pantallas y no las corrí. El compilador de esta máquina rechaza una línea ajena a este cambio (`ui/tests/contraste/medidor.rs`); corrí las dos pruebas que la usan apagando ese aviso, sin tocar el archivo.

## Riesgos y huecos conocidos

- **n0.** Ve la IP, con qué equipos hablas y cuándo, aunque no el contenido. Si cae, los amigos salen «no conectados»; jugar y e4mc siguen igual.
- **Mantenimiento.** iroh sacó 7 versiones menores en 6 meses y solo corrige la última. Trae unas 70 piezas nuevas y sube `rustls`, que Shard ya usa.
- **Los mods no se copian.** Shard avisa cuántos lleva el mundo, pero cada uno instala los suyos.
- **Avisos solo dentro de Shard.** No hay notificación del sistema, y el link se pega: aún no se abre solo al pulsarlo.
- **Saber si estás conectado.** Una persona bloqueada, una que quitaste o alguien con un link tuyo podría averiguarlo con un Shard modificado. En el Shard normal sales como no conectado.
- **Un aviso puede perderse** si los dos abren Shard a la vez y uno invita o responde en ese mismo instante. Quien invitó ve «Invitación enviada» hasta que caduca. Por esto una prueba falló a veces con la máquina muy cargada (5 de 60 veces).
- **Dos mundos abiertos a la vez:** se invita siempre al mismo, aunque mires la pestaña del otro.
- **Si el llavero pierde la clave,** hay que borrar a mano `friends.json` y agregar otra vez a todos. También se pierde la lista de bloqueados. Shard lo explica, pero no tiene un botón que lo haga.
- **El código corto** se convierte en una clave temporal con un diseño nuestro, hecho con piezas estándar. Debe revisarlo alguien de fuera.

## Un detalle de los commits

No llevan firmas ni enlaces de IA en el texto. Pero esta máquina los guarda con «Claude» como autor, y ya están subidos. No reescribí el historial sin preguntarte. Como nada de esto se fusiona tal cual, solo importa si lo reutilizas.

## Cuánto faltaría para hacerlo de verdad

Lo dividiría en cuatro partes, cada una con su PR:

1. Permiso de n0 u otro relé, y un ajuste para cambiarlo.
2. Probar con Minecraft y e4mc reales, en Windows, Linux y macOS, y en dos casas distintas.
3. Cerrar huecos: notificación del sistema, abrir links al pulsarlos y elegir el mundo.
4. Revisión de seguridad por otra persona, avisos de licencia, documentos y borrar el diseño que no elijas.

Lo primero es lo que decide si las otras valen la pena.

## Para probarlo tú

En Linux, desde `lab/friends-prototype`, con lo necesario para compilar Shard, `dbus-run-session`, `gnome-keyring-daemon` y `xmessage` (para ver el juego simulado). La primera vez compila Shard, así que tarda en abrir.

```sh
tools/lab-friends.sh a     # diseño A; con «b», el otro
```

Abre dos Shard, el de Ana y el de Beto, con datos inventados en una carpeta temporal. No toca tus instancias ni tus cuentas.

NUBE_FIN
