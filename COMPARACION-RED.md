# Cómo se conectan dos Shard: tres vías comparadas

Medido el 24 de diciembre de 2026 en Linux, con programas de prueba sueltos que se mandan un saludo. No son Shard entero. MB de tamaño = 1 000 000 bytes; MB de memoria = 1000 kB.

| | **iroh 1.7.0** (elegida) | libp2p 0.57.1 | Relés Nostr con cifrado nuestro |
|---|---|---|---|
| Licencia | MIT/Apache-2.0, compatible con GPL-3.0. Trae un aviso BSD-3 (de Tailscale) y uno CDLA-Permissive-2.0 (certificados) que habría que incluir | Sin choques en lo declarado | Sin choques en lo declarado |
| Lo que agrega al binario | +10,6 MB | +5,9 MB | +0,9 MB |
| Memoria en reposo (PSS) | +10,9 MB solo por relé; +10,2 MB directo | +6,3 MB | +2,5 MB con un relé |
| Dependencias nuevas frente al `Cargo.lock` de Shard | 65 | 72 | 3 |
| Servicio ajeno que usa | Cuatro relés públicos de n0 | Alguien tiene que mantener un relé y un punto de encuentro, o apoyarse en la red de IPFS | Relés de voluntarios |
| Qué ve ese servicio | Las dos IP, la clave de cada equipo, quién habla con quién, cuándo y cuántos bytes. No el contenido | Lo mismo | Las dos IP, quién habla con quién, cuándo y cuánto. No ve la clave fija de cada equipo, pero distingue un saludo de un mensaje por su forma |
| Qué ve tu amigo | Tu IP solo con conexión directa. El prototipo va siempre por el relé, así que por Shard no la ve | Tu IP, por defecto | No ve tu IP si la lista de relés es fija |
| Si el servicio cae | Los amigos salen «no conectados» y Shard lo dice. La lista no se pierde y vuelve solo. El juego y e4mc siguen igual | Igual | Igual, con más relés para elegir |
| Código que mantenemos | Unas 2 500 líneas en el prototipo: mensajes, lista de amigos, límites y volver a conectar con cada amigo | Lo mismo, más elegir relés y renovarlos | Lo mismo, más el cifrado (necesita revisión externa) y la lista de relés |
| Ritmo | 7 versiones menores en 6 meses; solo se corrige la última | 0.x con cambios que rompen | Piezas pequeñas y estables |

**Al jugar es aparte.** Si los dos tienen una versión reciente de e4mc, el juego puede ir directo y cada uno podría ver la IP del otro. Eso ya pasa hoy y no cambia con ninguna de las tres vías.

## Por qué iroh para el prototipo

- La identidad y el cifrado de los mensajes vienen hechos y mantenidos por una empresa. Sí es diseño nuestro, con piezas estándar, cómo el código de 10 letras y números se convierte en una clave temporal. Eso debe revisarlo alguien de fuera.
- Funciona sin servidor nuestro, y se puede poner otro relé.
- El relé de pruebas corre en el mismo proceso, así que los casos malos se prueban de verdad.

Su precio es el peso. Es la más pesada de las tres.

## Lo que hay que resolver antes de enviarla

La documentación de n0 dice que sus relés públicos son «suitable for development and hobby use only»: para desarrollo y aficionados, sin garantía y con límites que no publican. Para una versión real haría falta su permiso, otro relé o la vía de Nostr.

**Nostr queda como plan B.** Es mucho más ligera, pero falta probar que sus relés acepten nuestros mensajes y que alguien de fuera revise el cifrado. libp2p queda descartada: enseña la IP al amigo por defecto y necesita que alguien mantenga un servidor.

## Lo que no se pudo medir

- Tamaño y memoria en Windows y macOS.
- Routers de casa de verdad. Las dos máquinas de prueba eran de GitHub.
- Memoria tras horas de uso.
- Los términos legales y cuánto guarda sus registros n0: sus páginas estaban bloqueadas desde la nube.
- Relés Nostr públicos: también bloqueados. Lo suyo se midió con un relé local.
