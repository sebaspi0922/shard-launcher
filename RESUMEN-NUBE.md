# Resumen: Shard se actualiza con el sistema en Debian, Ubuntu y Fedora

**PR en borrador:** https://github.com/sebaspi0922/shard-launcher/pull/702 (rama `package/linux-repo`, encima del #643).
No se publicó, fusionó ni etiquetó nada. Todo lo del repositorio está **apagado**.

## Qué quedó

- **Un `.rpm` para Fedora** como el `.deb`: dependencias reales, icono, menú, comando `shard` y licencias. Se arma en `release.yml`. La app no reemplaza sus archivos: avisa y da el comando.
- **Repositorios apt y dnf** hechos por un script desde los paquetes de las últimas cinco versiones estables. Firmados; con los mismos paquetes salen los mismos bytes.
- **Alojamiento: GitHub Pages**, en una dirección tuya, `packages.shardlauncher.com`. Gratis, sin otra cuenta. La dirección queda escrita en cada computadora; si un día cambias de sitio, solo mueves el DNS.
- **El flujo que publica**, `linux-repo.yml`. Corre después de una versión estable, aparte de la publicación normal: si falla, la versión queda igual. Prueba los cinco sistemas antes de publicar.
- **Que los paquetes añadan el repositorio solos**, como Chrome y VS Code: listo y apagado.
- **Instrucciones para la gente** en español e inglés, escondidas en comentarios (`HOLD: Linux repositories`) en los dos README y la guía.
- Todo está explicado en `docs/linux-repo.md`: comparación, firma, qué hacer si la clave se pierde o se filtra.

## Qué probé

| Prueba | Resultado |
|---|---|
| Instalar desde el repositorio en Debian 13, Ubuntu 24.04 y 26.04, Fedora 44 y 45 | Bien en los cinco |
| Actualizar de 0.2.1 a 0.2.2 con `apt upgrade` o `dnf upgrade` y abrir la app | Bien en los cinco |
| Volver a la 0.2.1, quedarse en ella, y quitar Shard | Bien en los cinco |
| Datos de la persona después de cada paso | Idénticos, archivo por archivo |
| Firma ajena, índice alterado o paquete alterado | Rechazados en los cinco |
| Paquetes que añaden el repositorio solos | Bien en los cinco |
| Cambiar de clave sin que la persona haga nada, y repositorio apagado que sigue apagado | Bien en los cinco |
| `release.yml` en mi rama, sin publicar | Linux y Windows bien. macOS lo cancelé para dejarle la máquina a tu 0.2.1-beta.1 |
| Comprobaciones del PR | Todas bien |

Miré las 35 capturas: la app se ve bien en todos. Las corridas: [completa](https://github.com/sebaspi0922/shard-launcher/actions/runs/51731481854) (26 de 27; el fallo era de la prueba y quedó corregido) y [repetida con los scripts finales](https://github.com/sebaspi0922/shard-launcher/actions/runs/51736014992) (19 de 19).

Dos rondas de revisión encontraron fallos reales, ya corregidos. Los más serios: un servidor de Fedora caído podía frenar una versión normal, y si los paquetes añadían el repositorio, este no se habría vuelto a publicar.

## Lo que te toca a ti, en orden

Está con más detalle en `docs/linux-repo.md`, en «Turn them on». Nada se ve hasta el paso 6.

1. Fusiona el #643 y luego este PR. Publica una versión estable que ya traiga el `.deb` y el `.rpm`.
2. En GitHub, **Settings → Environments**: crea `linux-repo` y permite solo la rama `main` y las etiquetas `v*`.
3. **Crea la clave** en tu computadora, en la carpeta del repo:

   ```sh
   export GNUPGHOME="$HOME/shard-linux-repo-key"
   mkdir -m 700 "$GNUPGHOME"
   gpg --batch --passphrase '' --quick-generate-key 'Shard Launcher packages <sebaspi0922@users.noreply.github.com>' rsa4096 sign never
   gpg --armor --export-secret-keys > "$GNUPGHOME/private.asc"
   gpg --armor --export > tools/release/linux-repo.asc
   ```

   Guarda `private.asc` y el archivo de `openpgp-revocs.d/` donde tienes la copia de la clave de minisign: el gestor de contraseñas y un disco desconectado. Nunca en el repo ni en un chat.
4. Sube **solo** `tools/release/linux-repo.asc` (es la pública) a `main`. Pon la privada como secreto y borra la carpeta:

   ```sh
   gh secret set LINUX_REPO_KEY --env linux-repo --repo sebaspi0922/shard-launcher < "$GNUPGHOME/private.asc"
   gpgconf --kill all && rm -r "$GNUPGHOME"; unset GNUPGHOME
   ```
5. **La dirección:**
   - En tu cuenta, **Settings → Pages**: verifica `shardlauncher.com`.
   - En el DNS: `CNAME` de `packages` a `sebaspi0922.github.io` (en Cloudflare, «DNS only»).
   - En el repo, **Settings → Pages**: fuente **GitHub Actions**, dominio `packages.shardlauncher.com` y, cuando deje, **Enforce HTTPS**.
   - En **Settings → Environments → github-pages**: añade la etiqueta `v*`.
6. **Enciéndelo:**

   ```sh
   gh variable set LINUX_REPO --body on
   gh workflow run linux-repo.yml --ref main
   ```
7. Pruébalo en una computadora real con los comandos escondidos en `docs/guide.md`.
8. Quita la primera y la última línea de cada comentario `HOLD` en los dos README y la guía.

Para apagarlo: `gh variable set LINUX_REPO --body off`. Lo publicado se queda.

## Qué debes decidir

1. **¿Los paquetes añaden el repositorio solos?** A favor: la gente se actualiza sin hacer nada. En contra: su computadora confía en tu clave sin que se lo pregunten. Recomiendo encenderlo tras un par de versiones, y decirlo: `gh variable set LINUX_REPO_IN_PACKAGES --body on`. Es casi definitivo: apagarlo después le quitaría el repositorio a la gente de Fedora, sin aviso.
2. **La dirección** `packages.shardlauncher.com`. Cambiarla es fácil antes de encender, y muy molesto después.
3. **La clave sin fecha de caducidad.** Una caducada dejaría a todos sin actualizaciones hasta arreglarlo a mano. A cambio, hay que cuidarla: si se pierde, en Fedora se detiene `dnf upgrade` entero hasta poner la nueva.
4. **Sin betas en el repositorio.** Salen muchas y cada una ocupa 58 MB de 1 GB. Siguen en las versiones de GitHub.

## Qué falta o no probé

- **Borrar las ramas de prueba.** El servidor de Git de esta máquina no deja borrar ramas. No tienen claves ni publican nada:

  ```sh
  git push origin --delete lab/linux-repo-{1,2,3,4,5,6,7,8,9}
  ```
- **Quitar la firma del PR.** La conexión con GitHub añade al final «Generated by Claude Code», y la vuelve a poner si la quito. Bórrala desde la web. Los commits no llevan firmas.
- **Choques con `main`.** El #643 ya choca en `core/src/update.rs`, `docs/releases.md` y `ui/src/autostart_linux.rs`. Este PR, además, en los dos README.
- La publicación real en GitHub Pages, tu dominio y tu clave: usé claves desechables, creadas y borradas en cada prueba.
- `linux-repo.yml` de principio a fin. Probé sus pasos uno por uno: aún no hay una versión publicada con estos paquetes.
- Un escritorio completo (GNOME o KDE), la tienda de programas y Fedora Silverblue.
- Pasar de una Ubuntu a otra con el repositorio puesto. Ubuntu lo apaga al hacerlo; la guía dice cómo volver a encenderlo.
- Los límites de Vercel salen de resultados de búsqueda: su web no abrió desde aquí.
- `sebas-cerebro`: esta sesión solo tiene acceso a `shard-launcher`.

NUBE_FIN
