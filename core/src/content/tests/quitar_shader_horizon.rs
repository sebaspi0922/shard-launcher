//! Removing or updating a Horizon shader that is not the one chosen in
//! `horizon-graphics.txt` acts on its real file, not on an invented `.disabled`: the
//! list marks every unchosen shader as "not active", but on disk it may have no
//! suffix.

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

/// A Horizon instance without a build: for content only the loader counts.
async fn instancia_horizon(env: &Env) -> Instance {
    let mut inst = instance(env, "1.21.1", LoaderKind::Fabric).await;
    inst.game.loader = LoaderKind::Horizon;
    inst.game.loader_version = None;
    env.core.save_instance(&inst).await.unwrap();
    inst
}

/// Where a file can be on disk: active and disabled.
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

    // The list says "not active" for b.zip, but on disk it has no suffix.
    let lista = env.content.list(&inst.id).await.unwrap();
    let b = lista.iter().find(|c| c.file == "b.zip").unwrap();
    assert!(!b.enabled);

    let quitado = env.content.remove(&inst.id, "b.zip").await.unwrap();
    assert_eq!(quitado.file, "b.zip");
    assert!(!game.join("shaderpacks/b.zip").exists());
    assert!(!game.join("shaderpacks/b.zip.disabled").exists());
    // The chosen one is not touched.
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
// Property: everything listed can be removed, whatever its state on disk
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
enum Forma {
    Activo,
    /// `x.zip.disabled`.
    Sufijo,
    /// `datapacks/.disabled/x.zip` (datapacks only).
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

/// Creates the file and says where it is. The index makes the name unique.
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
        // Only datapacks have `.disabled/`; for the rest it is the suffix.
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
        // Which shader `horizon-graphics.txt` chooses: an index (may not be a shader or
        // may not exist) or none.
        proptest::option::of(0usize..10),
        // Order in which they are removed.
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
                // What is seen: only the chosen shader (and active on disk) counts as active among
                // the shaders.
                for c in lista.iter().filter(|c| c.kind == ContentKind::Shader) {
                    let sitio = sitios
                        .iter()
                        .find(|s| s.consulta == format!("shader/{}", c.file))
                        .unwrap();
                    let elegido = nombre_elegido.as_deref() == Some(c.file.as_str());
                    prop_assert_eq!(c.enabled, elegido && sitio.activo.exists());
                }

                // All are removed, in an order that comes from the seed.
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

/// Two installed Modrinth shaders (`a-1.zip` and `b-1.zip`), each with a new version
/// of another name (`a-2.zip`, `b-2.zip`).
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
    // The unchosen one is updated the same way and does not leave the old one next to
    // the new one.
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

/// #327: removing the chosen shader leaves the instance with no shader, not pointing
/// to a file that is no longer there (which would become chosen again if another one
/// with that name were installed).
#[tokio::test]
async fn quitar_el_shader_elegido_de_horizon_deja_la_instancia_sin_shader() {
    let env = env().await;
    let inst = instancia_horizon(&env).await;
    let game = game_dir(&env, &inst);
    escribe(&game.join("shaderpacks/a.hshader"), "a");
    escribe(&game.join("shaderpacks/b.hshader"), "b");
    elegir(&game, Some("a.hshader"));

    // Removing one that is not the chosen one does not change the choice.
    env.content.remove(&inst.id, "b.hshader").await.unwrap();
    assert_eq!(elegido(&game).as_deref(), Some("a.hshader"));

    env.content.remove(&inst.id, "a.hshader").await.unwrap();
    assert_eq!(elegido(&game), None);
    escribe(&game.join("shaderpacks/a.hshader"), "otro");
    let lista = env.content.list(&inst.id).await.unwrap();
    assert!(!lista[0].enabled, "{lista:?}");
}

/// #327: when updating the chosen shader to a file with another name, the choice
/// moves to the new one (and does not change if the one being updated is another).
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

/// The same with "actualizar todo" (update all).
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
