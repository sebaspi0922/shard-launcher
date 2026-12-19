//! Quitar o actualizar un shader de Horizon que no es el elegido en
//! `horizon-graphics.txt` actúa sobre su archivo real, no sobre un `.disabled`
//! inventado: la lista marca como «no activo» a todo shader no elegido, pero en
//! disco puede estar sin sufijo.

use std::path::{Path, PathBuf};

use proptest::prelude::*;
use proptest::test_runner::TestRunner;

use super::*;
use crate::proptest_util::config;

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn escribe(path: &Path, datos: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, datos).unwrap();
}

fn elegir(game: &Path, nombre: Option<&str>) {
    let texto = format!("preset:custom\npickedShaderPack:{}\n", nombre.unwrap_or(""));
    std::fs::write(game.join("horizon-graphics.txt"), texto).unwrap();
}

/// Una instancia Horizon sin build: para el contenido solo cuenta el loader.
async fn instancia_horizon(env: &Env) -> Instance {
    let mut inst = instance(env, "1.21.1", LoaderKind::Fabric).await;
    inst.game.loader = LoaderKind::Horizon;
    inst.game.loader_version = None;
    env.core.save_instance(&inst).await.unwrap();
    inst
}

/// Dónde puede estar un archivo en disco: activo y desactivado.
struct Sitio {
    /// Argumento de `remove`.
    consulta: String,
    activo: PathBuf,
    apagados: Vec<PathBuf>,
}

impl Sitio {
    fn existe(&self) -> bool {
        self.activo.exists() || self.apagados.iter().any(|p| p.exists())
    }
}

#[tokio::test]
async fn quitar_un_shader_de_horizon_no_elegido_borra_su_archivo() {
    let env = env().await;
    let inst = instancia_horizon(&env).await;
    let game = game_dir(&env, &inst);
    escribe(&game.join("shaderpacks/a.zip"), "a");
    escribe(&game.join("shaderpacks/b.zip"), "b");
    elegir(&game, Some("a.zip"));

    // La lista dice «no activo» para b.zip, pero en disco está sin sufijo.
    let lista = env.content.list(&inst.id).await.unwrap();
    let b = lista.iter().find(|c| c.file == "b.zip").unwrap();
    assert!(!b.enabled);

    let quitado = env.content.remove(&inst.id, "b.zip").await.unwrap();
    assert_eq!(quitado.file, "b.zip");
    assert!(!game.join("shaderpacks/b.zip").exists());
    assert!(!game.join("shaderpacks/b.zip.disabled").exists());
    // El elegido no se toca.
    assert!(game.join("shaderpacks/a.zip").is_file());
    let lista = env.content.list(&inst.id).await.unwrap();
    assert_eq!(lista.len(), 1);
    assert!(lista[0].enabled);
}

#[tokio::test]
async fn quitar_el_shader_elegido_y_uno_desactivado_de_horizon() {
    let env = env().await;
    let inst = instancia_horizon(&env).await;
    let game = game_dir(&env, &inst);
    escribe(&game.join("shaderpacks/a.zip"), "a");
    escribe(&game.join("shaderpacks/b.zip.disabled"), "b");
    elegir(&game, Some("a.zip"));
    for f in ["a.zip", "b.zip"] {
        env.content.remove(&inst.id, f).await.unwrap();
    }
    assert!(!game.join("shaderpacks/a.zip").exists());
    assert!(!game.join("shaderpacks/b.zip.disabled").exists());
}

// ---------------------------------------------------------------------------
// Propiedad: todo lo listado se puede quitar, sea cual sea su estado en disco
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
enum Forma {
    Activo,
    /// `x.zip.disabled`.
    Sufijo,
    /// `datapacks/.disabled/x.zip` (solo datapacks).
    Carpeta,
}

#[derive(Clone, Copy, Debug)]
enum Tipo {
    Shader,
    Mod,
    Paquete,
    Datapack,
}

fn forma() -> impl Strategy<Value = Forma> {
    prop_oneof![
        Just(Forma::Activo),
        Just(Forma::Sufijo),
        Just(Forma::Carpeta)
    ]
}

fn tipo() -> impl Strategy<Value = Tipo> {
    prop_oneof![
        Just(Tipo::Shader),
        Just(Tipo::Shader),
        Just(Tipo::Mod),
        Just(Tipo::Paquete),
        Just(Tipo::Datapack),
    ]
}

/// Crea el archivo y dice dónde está. El índice hace único el nombre.
fn crear(game: &Path, i: usize, tipo: Tipo, forma: Forma) -> Sitio {
    let (carpeta, ext, prefijo) = match tipo {
        Tipo::Shader if i.is_multiple_of(2) => ("shaderpacks", "zip", "shader"),
        Tipo::Shader => ("shaderpacks", "hshader", "shader"),
        Tipo::Mod => ("mods", "jar", "mod"),
        Tipo::Paquete => ("resourcepacks", "zip", "resourcepack"),
        Tipo::Datapack => ("saves/Mundo/datapacks", "zip", "datapack"),
    };
    let nombre = format!("x{i}.{ext}");
    let dir = game.join(carpeta);
    let activo = dir.join(&nombre);
    let sufijo = dir.join(format!("{nombre}.disabled"));
    let en_carpeta = dir.join(".disabled").join(&nombre);
    let mut apagados = vec![sufijo.clone()];
    if matches!(tipo, Tipo::Datapack) {
        apagados.push(en_carpeta.clone());
    }
    let real = match (tipo, forma) {
        (_, Forma::Activo) => activo.clone(),
        // Solo los datapacks tienen `.disabled/`; en el resto es el sufijo.
        (Tipo::Datapack, Forma::Carpeta) => en_carpeta,
        _ => sufijo,
    };
    escribe(&real, &nombre);
    let archivo = match tipo {
        Tipo::Datapack => format!("Mundo/{nombre}"),
        _ => nombre,
    };
    Sitio {
        consulta: format!("{prefijo}/{archivo}"),
        activo,
        apagados,
    }
}

#[test]
fn todo_lo_listado_en_horizon_se_puede_quitar() {
    let mut runner = TestRunner::new(config(24));
    let estrategia = (
        proptest::collection::vec((tipo(), forma()), 1..8),
        // Qué shader elige `horizon-graphics.txt`: un índice (puede no ser
        // shader ni existir) o ninguno.
        proptest::option::of(0usize..10),
        // Orden en que se quitan.
        any::<u64>(),
    );
    runner
        .run(&estrategia, |(entradas, elegido, semilla)| {
            runtime().block_on(async {
                let env = env().await;
                let inst = instancia_horizon(&env).await;
                let game = game_dir(&env, &inst);
                let sitios: Vec<Sitio> = entradas
                    .iter()
                    .enumerate()
                    .map(|(i, (t, f))| crear(&game, i, *t, *f))
                    .collect();
                let nombre_elegido = elegido.map(|i| {
                    let ext = if i.is_multiple_of(2) {
                        "zip"
                    } else {
                        "hshader"
                    };
                    format!("x{i}.{ext}")
                });
                elegir(&game, nombre_elegido.as_deref());

                let lista = env.content.list(&inst.id).await.unwrap();
                prop_assert_eq!(lista.len(), sitios.len());
                // Lo que se ve: solo el shader elegido (y activo en disco) cuenta
                // como activo entre los shaders.
                for c in lista.iter().filter(|c| c.kind == ContentKind::Shader) {
                    let sitio = sitios
                        .iter()
                        .find(|s| s.consulta == format!("shader/{}", c.file))
                        .unwrap();
                    let elegido = nombre_elegido.as_deref() == Some(c.file.as_str());
                    prop_assert_eq!(c.enabled, elegido && sitio.activo.exists());
                }

                // Se quitan todos, en un orden que sale de la semilla.
                let mut orden: Vec<usize> = (0..sitios.len()).collect();
                let mut s = semilla;
                for i in (1..orden.len()).rev() {
                    s = s
                        .wrapping_mul(6364136223846793005)
                        .wrapping_add(1442695040888963407);
                    orden.swap(i, (s >> 33) as usize % (i + 1));
                }
                let mut quedan: Vec<usize> = (0..sitios.len()).collect();
                for i in orden {
                    let quitado = env.content.remove(&inst.id, &sitios[i].consulta).await;
                    prop_assert!(
                        quitado.is_ok(),
                        "remove({}) falló: {:?}",
                        sitios[i].consulta,
                        quitado.err()
                    );
                    quedan.retain(|&j| j != i);
                    prop_assert!(!sitios[i].existe(), "{} sigue en disco", sitios[i].consulta);
                    for &j in &quedan {
                        prop_assert!(
                            sitios[j].existe(),
                            "{} se borró sin pedirlo",
                            sitios[j].consulta
                        );
                    }
                }
                prop_assert!(env.content.list(&inst.id).await.unwrap().is_empty());
                Ok(())
            })
        })
        .unwrap();
}

/// Dos shaders de Modrinth instalados (`a-1.zip` y `b-1.zip`), cada uno con
/// una versión nueva de otro nombre (`a-2.zip`, `b-2.zip`).
async fn montar_shaders_con_actualizacion(env: &Env, inst: &Instance) {
    let mut respuesta = serde_json::Map::new();
    for (p, viejo, nuevo) in [("A", "a-1.zip", "a-2.zip"), ("B", "b-1.zip", "b-2.zip")] {
        mount_project(&env.server, p, "shader").await;
        let (id1, id2) = (format!("{p}1"), format!("{p}2"));
        let mut v1 = Ver::new(&id1, p, viejo, viejo.as_bytes());
        v1.loader = "iris";
        mount_versions(&env.server, p, vec![v1.json(&env.server)]).await;
        mount_file(&env.server, viejo, viejo.as_bytes()).await;
        env.content
            .install(&inst.id, Source::Modrinth, p, None, None)
            .await
            .unwrap();
        let mut v2 = Ver::new(&id2, p, nuevo, nuevo.as_bytes());
        v2.loader = "iris";
        v2.number = "2.0.0";
        respuesta.insert(sha1_hex(viejo.as_bytes()), v2.json(&env.server));
        mount_file(&env.server, nuevo, nuevo.as_bytes()).await;
    }
    Mock::given(method("POST"))
        .and(path("/v2/version_files/update"))
        .respond_with(ResponseTemplate::new(200).set_body_json(Value::Object(respuesta)))
        .mount(&env.server)
        .await;
}

#[tokio::test]
async fn actualizar_un_shader_de_horizon_no_elegido_sustituye_su_archivo() {
    let env = env().await;
    let inst = instancia_horizon(&env).await;
    let game = game_dir(&env, &inst);
    montar_shaders_con_actualizacion(&env, &inst).await;
    elegir(&game, Some("a-1.zip"));
    let shaders = game.join("shaderpacks");
    assert!(shaders.join("b-1.zip").is_file());

    let hay = env.content.check_updates(&inst.id).await.unwrap();
    assert_eq!(hay.len(), 2);
    // El no elegido se actualiza igual y no deja el viejo junto al nuevo.
    let hecho = env
        .content
        .update(&inst.id, "b-1.zip")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(hecho.file, "b-2.zip");
    assert!(shaders.join("b-2.zip").is_file());
    assert!(!shaders.join("b-1.zip").exists());
    assert!(!shaders.join("b-2.zip.disabled").exists());
    assert!(shaders.join("a-1.zip").is_file());
    let index = index_of(&env, &inst).await;
    assert!(index.find("shader", "b-1.zip").is_none());
    assert!(index.find("shader", "b-2.zip").unwrap().enabled);
}

fn elegido(game: &Path) -> Option<String> {
    let texto = std::fs::read_to_string(game.join("horizon-graphics.txt")).unwrap();
    crate::horizon::graphics::picked_shader(&texto)
}

/// #327: quitar el shader elegido deja la instancia sin shader, no apuntando a
/// un archivo que ya no está (que volvería a quedar elegido si se instala otro
/// con ese nombre).
#[tokio::test]
async fn quitar_el_shader_elegido_de_horizon_deja_la_instancia_sin_shader() {
    let env = env().await;
    let inst = instancia_horizon(&env).await;
    let game = game_dir(&env, &inst);
    escribe(&game.join("shaderpacks/a.hshader"), "a");
    escribe(&game.join("shaderpacks/b.hshader"), "b");
    elegir(&game, Some("a.hshader"));

    // Quitar uno que no es el elegido no cambia la elección.
    env.content.remove(&inst.id, "b.hshader").await.unwrap();
    assert_eq!(elegido(&game).as_deref(), Some("a.hshader"));

    env.content.remove(&inst.id, "a.hshader").await.unwrap();
    assert_eq!(elegido(&game), None);
    escribe(&game.join("shaderpacks/a.hshader"), "otro");
    let lista = env.content.list(&inst.id).await.unwrap();
    assert!(!lista[0].enabled, "{lista:?}");
}

/// #327: al actualizar el shader elegido a un archivo con otro nombre, la
/// elección pasa al nuevo (y no cambia si el que se actualiza es otro).
#[tokio::test]
async fn actualizar_el_shader_elegido_de_horizon_pasa_la_eleccion_al_nuevo() {
    let env = env().await;
    let inst = instancia_horizon(&env).await;
    let game = game_dir(&env, &inst);
    montar_shaders_con_actualizacion(&env, &inst).await;
    elegir(&game, Some("a-1.zip"));

    env.content
        .update(&inst.id, "b-1.zip")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(elegido(&game).as_deref(), Some("a-1.zip"));

    let hecho = env
        .content
        .update(&inst.id, "a-1.zip")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(hecho.file, "a-2.zip");
    assert_eq!(elegido(&game).as_deref(), Some("a-2.zip"));
    let lista = env.content.list(&inst.id).await.unwrap();
    let a = lista.iter().find(|c| c.file == "a-2.zip").unwrap();
    assert!(a.enabled, "{lista:?}");
}

/// Lo mismo con «actualizar todo».
#[tokio::test]
async fn actualizar_todo_en_horizon_deja_elegido_el_shader_nuevo() {
    let env = env().await;
    let inst = instancia_horizon(&env).await;
    let game = game_dir(&env, &inst);
    montar_shaders_con_actualizacion(&env, &inst).await;
    elegir(&game, Some("a-1.zip"));

    let informe = env
        .content
        .apply_updates(&inst.id, false, &mut None)
        .await
        .unwrap();

    assert_eq!(informe.applied.len(), 2);
    assert_eq!(elegido(&game).as_deref(), Some("a-2.zip"));
    assert!(game.join("shaderpacks/b-2.zip").is_file());
}
