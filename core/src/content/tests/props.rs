//! Propiedades de la caché de identidad del doctor (`cache/doctor-identity.json`).

use std::collections::BTreeMap;
use std::time::UNIX_EPOCH;

use proptest::prelude::*;
use proptest::test_runner::TestRunner;

use super::*;
use crate::proptest_util::config;

/// Dónde puede haber un archivo en cada instancia: dos mods y un resource pack.
const ARCHIVOS: [(&str, &str); 3] = [
    ("mods", "m0.jar"),
    ("mods", "m1.jar"),
    ("resourcepacks", "p0.zip"),
];
const INSTANCIAS: usize = 2;

#[derive(Debug, Clone)]
enum Op {
    /// `off`: la copia desactivada (`.disabled`); un archivo puede estar en las dos formas.
    Escribir {
        inst: usize,
        archivo: usize,
        off: bool,
        datos: Vec<u8>,
    },
    Borrar {
        inst: usize,
        archivo: usize,
        off: bool,
    },
    BorrarInstancia(usize),
    Identificar(usize),
}

fn op() -> impl Strategy<Value = Op> {
    // Pocos bytes distintos: así hay archivos con el mismo contenido (mismo SHA-1).
    let datos = prop::collection::vec(0u8..3, 0..3);
    prop_oneof![
        6 => (0..INSTANCIAS, 0..ARCHIVOS.len(), prop::bool::weighted(0.3), datos)
            .prop_map(|(inst, archivo, off, datos)| Op::Escribir { inst, archivo, off, datos }),
        2 => (0..INSTANCIAS, 0..ARCHIVOS.len(), prop::bool::weighted(0.3))
            .prop_map(|(inst, archivo, off)| Op::Borrar { inst, archivo, off }),
        1 => (0..INSTANCIAS).prop_map(Op::BorrarInstancia),
        5 => (0..INSTANCIAS).prop_map(Op::Identificar),
    ]
}

fn cache(env: &Env) -> Option<Vec<u8>> {
    std::fs::read(env.dir.path().join("cache/doctor-identity.json")).ok()
}

/// Nombre en disco de un archivo, activo o desactivado.
fn en_disco(nombre: &str, off: bool) -> String {
    if off {
        format!("{nombre}.disabled")
    } else {
        nombre.to_owned()
    }
}

/// Lo que lista el doctor de un archivo: la copia activa si existe y, si no, la desactivada
/// (con las dos a la vez se queda la activa, y la otra sigue en disco sin identificarse).
fn listado(
    modelo: &BTreeMap<(usize, usize, bool), Vec<u8>>,
    inst: usize,
    archivo: usize,
) -> Option<(bool, &Vec<u8>)> {
    [false, true]
        .into_iter()
        .find_map(|off| modelo.get(&(inst, archivo, off)).map(|d| (off, d)))
}

/// Con cualquier secuencia de escribir, borrar archivos, borrar instancias e identificar:
/// la caché solo guarda archivos que existen y se listan (no la copia desactivada de uno que
/// también está activo) y hashes en uso, pero no pierde lo vivo (cada
/// archivo ya identificado y sin tocar conserva su hash y lo que se sabe de él), lo
/// identificado es el contenido real de los archivos y volver a identificar no cambia nada.
#[test]
fn la_cache_de_identidad_solo_guarda_lo_que_existe() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let env = rt.block_on(async {
        let env = env().await;
        Mock::given(method("POST"))
            .and(path("/v2/version_files"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
            .mount(&env.server)
            .await;
        env
    });
    TestRunner::new(config(96))
        .run(&prop::collection::vec(op(), 4..24), |ops| {
            let _ = std::fs::remove_file(env.dir.path().join("cache/doctor-identity.json"));
            let mut insts: Vec<Option<Instance>> = (0..INSTANCIAS)
                .map(|_| Some(rt.block_on(instance(&env, "1.21.1", LoaderKind::Fabric))))
                .collect();
            // Contenido de cada archivo que existe, por (instancia, archivo, desactivado).
            let mut modelo: BTreeMap<(usize, usize, bool), Vec<u8>> = BTreeMap::new();
            // Los que ya se identificaron y no se han tocado desde entonces: la caché los conserva.
            let mut identificados: BTreeMap<(usize, usize), (bool, Vec<u8>)> = BTreeMap::new();
            let mut reloj = 0u64;
            let identificar =
                |i: usize,
                 insts: &[Option<Instance>],
                 modelo: &BTreeMap<(usize, usize, bool), Vec<u8>>| {
                    let id = &insts[i].as_ref().unwrap().id;
                    rt.block_on(env.content.identify_files(id, true))
                        .unwrap()
                        .files
                        .into_iter()
                        .map(|f| (f.file, f.sha1))
                        .collect::<BTreeMap<_, _>>()
                        .eq(&(0..ARCHIVOS.len())
                            .filter_map(|a| {
                                let (_, d) = listado(modelo, i, a)?;
                                Some((ARCHIVOS[a].1.to_owned(), sha1_hex(d)))
                            })
                            .collect::<BTreeMap<_, _>>())
                };
            for o in ops {
                match o {
                    Op::Escribir {
                        inst,
                        archivo,
                        off,
                        datos,
                    } => {
                        let Some(i) = &insts[inst] else { continue };
                        let (dir, nombre) = ARCHIVOS[archivo];
                        let dir = game_dir(&env, i).join(dir);
                        std::fs::create_dir_all(&dir).unwrap();
                        let p = dir.join(en_disco(nombre, off));
                        std::fs::write(&p, &datos).unwrap();
                        // Una fecha distinta en cada escritura: la caché se fía de tamaño y fecha.
                        reloj += 1;
                        std::fs::File::options()
                            .write(true)
                            .open(&p)
                            .unwrap()
                            .set_modified(UNIX_EPOCH + Duration::from_secs(1_000_000 + reloj))
                            .unwrap();
                        identificados.remove(&(inst, archivo));
                        modelo.insert((inst, archivo, off), datos);
                    }
                    Op::Borrar { inst, archivo, off } => {
                        let Some(i) = &insts[inst] else { continue };
                        let (dir, nombre) = ARCHIVOS[archivo];
                        let p = game_dir(&env, i).join(dir).join(en_disco(nombre, off));
                        let _ = std::fs::remove_file(p);
                        identificados.remove(&(inst, archivo));
                        modelo.remove(&(inst, archivo, off));
                    }
                    Op::BorrarInstancia(inst) => {
                        let Some(i) = insts[inst].take() else {
                            continue;
                        };
                        rt.block_on(env.core.delete_instance(&i.id)).unwrap();
                        modelo.retain(|(j, _, _), _| *j != inst);
                        identificados.retain(|(j, _), _| *j != inst);
                    }
                    Op::Identificar(inst) => {
                        if insts[inst].is_none() {
                            continue;
                        }
                        prop_assert!(
                            identificar(inst, &insts, &modelo),
                            "lo identificado no es el contenido real"
                        );
                        let primera = cache(&env).expect("se guardó la caché");
                        let c: Value = serde_json::from_slice(&primera).unwrap();
                        let hashes = c["hashes"].as_object().unwrap();
                        let known = c["known"].as_object().unwrap();
                        for k in hashes.keys() {
                            prop_assert!(
                                std::path::Path::new(k).exists(),
                                "hash de un archivo que no existe: {k}"
                            );
                        }
                        // De esta instancia solo quedan los hashes de lo que se lista ahora.
                        let dir_inst = game_dir(&env, insts[inst].as_ref().unwrap());
                        let listados: Vec<String> = (0..ARCHIVOS.len())
                            .filter_map(|a| {
                                let (off, _) = listado(&modelo, inst, a)?;
                                let (dir, nombre) = ARCHIVOS[a];
                                let ruta = dir_inst.join(dir).join(en_disco(nombre, off));
                                Some(ruta.to_string_lossy().into_owned())
                            })
                            .collect();
                        for k in hashes.keys() {
                            if std::path::Path::new(k).starts_with(&dir_inst) {
                                prop_assert!(
                                    listados.contains(k),
                                    "hash de un archivo que no se lista: {k}"
                                );
                            }
                        }
                        let usados: std::collections::HashSet<&str> = hashes
                            .values()
                            .map(|h| h["sha1"].as_str().unwrap())
                            .collect();
                        for k in known.keys() {
                            prop_assert!(usados.contains(k.as_str()), "conocido sin archivo: {k}");
                        }
                        // Lo vivo se queda: cada archivo identificado y sin tocar sigue con su
                        // hash y con lo que se sabe de él (una caché que lo olvida todo, no).
                        for a in 0..ARCHIVOS.len() {
                            if let Some((off, d)) = listado(&modelo, inst, a) {
                                identificados.insert((inst, a), (off, d.clone()));
                            }
                        }
                        for ((j, a), (off, datos)) in &identificados {
                            let (dir, nombre) = ARCHIVOS[*a];
                            let ruta = game_dir(&env, insts[*j].as_ref().unwrap())
                                .join(dir)
                                .join(en_disco(nombre, *off));
                            let clave = ruta.to_string_lossy().into_owned();
                            let sha1 = sha1_hex(datos);
                            prop_assert_eq!(
                                hashes.get(&clave).map(|h| h["sha1"].as_str().unwrap()),
                                Some(sha1.as_str()),
                                "la caché perdió el hash de {}",
                                clave
                            );
                            prop_assert!(
                                known.contains_key(&sha1),
                                "la caché perdió lo conocido de {sha1}"
                            );
                        }
                        // Identificar otra vez no cambia nada.
                        prop_assert!(identificar(inst, &insts, &modelo));
                        prop_assert_eq!(cache(&env).unwrap(), primera);
                    }
                }
            }
            for i in insts.into_iter().flatten() {
                rt.block_on(env.core.delete_instance(&i.id)).unwrap();
            }
            Ok(())
        })
        .unwrap();
}
