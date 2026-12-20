//! The Modrinth requests of the Content tab (icons and new versions) go out at the
//! same time, with a limit, and give the same result as if they were one after
//! another. What is measured is when each request reaches the server (not when it
//! finishes): in series, the next one arrives one latency after the previous one.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use super::*;

/// Latency of each response: much greater than the time it takes for a request to go out.
const RETARDO: Duration = Duration::from_millis(400);
/// Simultaneous requests allowed per tab.
const TOPE: usize = 4;

type Llegadas = Arc<Mutex<Vec<Instant>>>;

/// `n` registered Modrinth mods with projects `P0000`, `P0001`…
async fn mods_de_modrinth(env: &Env, inst: &Instance, n: usize) {
    let dir = game_dir(env, inst).join("mods");
    std::fs::create_dir_all(&dir).unwrap();
    let mut files = Vec::new();
    for i in 0..n {
        let nombre = format!("mod-{i:04}.jar");
        let datos = format!("contenido del mod {i}");
        std::fs::write(dir.join(&nombre), &datos).unwrap();
        files.push(ContentFile {
            kind: "mod".into(),
            file: nombre,
            enabled: true,
            source: "modrinth".into(),
            project_id: Some(format!("P{i:04}")),
            project_name: Some(format!("Mod {i}")),
            version_id: None,
            version_number: Some("1.0.0".into()),
            sha1: Some(sha1_hex(datos.as_bytes())),
            url: None,
            category: None,
        });
    }
    update_index(&env.content.index_path(&inst.id).unwrap(), |idx| {
        for f in files {
            idx.upsert(f);
        }
        Ok(())
    })
    .await
    .unwrap();
}

/// `GET /v2/projects` with one project with an icon per id. It records each arrival
/// and the ids of each request; those that carry `fallo` answer 404 without waiting.
async fn montar_proyectos(
    env: &Env,
    llegadas: &Llegadas,
    pedidos: &Arc<Mutex<Vec<Vec<String>>>>,
    fallo: Option<&'static str>,
) {
    let (llegadas, pedidos) = (llegadas.clone(), pedidos.clone());
    Mock::given(method("GET"))
        .and(path("/v2/projects"))
        .respond_with(move |req: &wiremock::Request| {
            llegadas.lock().unwrap().push(Instant::now());
            let ids: Vec<String> = req
                .url
                .query_pairs()
                .find(|(k, _)| k == "ids")
                .map(|(_, v)| serde_json::from_str(&v).unwrap())
                .unwrap();
            pedidos.lock().unwrap().push(ids.clone());
            if fallo.is_some_and(|f| ids.iter().any(|i| i == f)) {
                return ResponseTemplate::new(404);
            }
            let proyectos: Vec<Value> = ids
                .iter()
                .map(|id| {
                    json!({
                        "id": id, "slug": id, "title": id, "description": "",
                        "project_type": "mod", "downloads": 1, "followers": 1,
                        "categories": [],
                        "icon_url": format!("https://cdn.test/{id}.png"),
                    })
                })
                .collect();
            ResponseTemplate::new(200)
                .set_body_json(proyectos)
                .set_delay(RETARDO)
        })
        .mount(&env.server)
        .await;
}

/// Checks that the arrivals go out together and that there are never more than
/// `TOPE` at once (a request does not finish before `RETARDO`, so it counts as in
/// flight until then).
fn a_la_vez_con_tope(llegadas: &Llegadas, total: usize) {
    let mut t = llegadas.lock().unwrap().clone();
    t.sort();
    assert_eq!(t.len(), total);
    let primeras = total.min(TOPE);
    assert!(
        t[primeras - 1] - t[0] < RETARDO,
        "las primeras {primeras} peticiones salieron en serie"
    );
    for (i, a) in t.iter().enumerate() {
        let en_curso = t[i..].iter().filter(|b| **b - *a < RETARDO).count();
        assert!(en_curso <= TOPE, "{en_curso} peticiones a la vez");
    }
}

#[tokio::test]
async fn los_iconos_por_proyecto_se_piden_a_la_vez_y_salen_igual() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    // 300 projects = 6 chunks of 50, more than fit at once.
    mods_de_modrinth(&env, &inst, 300).await;
    let llegadas = Llegadas::default();
    let pedidos = Arc::default();
    montar_proyectos(&env, &llegadas, &pedidos, None).await;

    let icons = env.content.icons(&inst.id).await.unwrap();

    // Same requests as in series: the sorted ids, 50 at a time.
    let mut trozos = pedidos.lock().unwrap().clone();
    trozos.sort();
    let todos: Vec<String> = (0..300).map(|i| format!("P{i:04}")).collect();
    let esperados: Vec<Vec<String>> = todos.chunks(50).map(<[String]>::to_vec).collect();
    assert_eq!(trozos, esperados);
    a_la_vez_con_tope(&llegadas, 6);
    // Mismo resultado: un icono por mod, ordenados por archivo.
    let got: Vec<(String, String)> = icons.into_iter().map(|i| (i.file, i.icon_url)).collect();
    let esperado: Vec<(String, String)> = (0..300)
        .map(|i| {
            (
                format!("mod-{i:04}.jar"),
                format!("https://cdn.test/P{i:04}.png"),
            )
        })
        .collect();
    assert_eq!(got, esperado);
}

#[tokio::test]
async fn un_trozo_de_iconos_que_falla_no_cambia_el_resto() {
    // With 120 mods and a loose jar that Modrinth knows as `PZ`, the sorted ids are
    // 121: chunks of 50, 50 and 21 (`PZ` goes in the last one).
    for (fallo, sin_icono) in [
        ("P0075", 50..100),
        // The last chunk: the loose file's icon is also lost.
        ("PZ", 100..120),
    ] {
        let env = env().await;
        let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
        mods_de_modrinth(&env, &inst, 120).await;
        std::fs::write(game_dir(&env, &inst).join("mods/suelto.jar"), b"suelto").unwrap();
        let h = sha1_hex(b"suelto");
        let v = Ver::new("vz", "PZ", "z.jar", b"suelto");
        Mock::given(method("POST"))
            .and(path("/v2/version_files"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({ h.clone(): v.json(&env.server) })),
            )
            .mount(&env.server)
            .await;
        let llegadas = Llegadas::default();
        let pedidos = Arc::default();
        montar_proyectos(&env, &llegadas, &pedidos, Some(fallo)).await;

        let icons = env.content.icons(&inst.id).await.unwrap();

        let mut esperado: Vec<String> = (0..120)
            .filter(|i| !sin_icono.contains(i))
            .map(|i| format!("mod-{i:04}.jar"))
            .collect();
        if fallo != "PZ" {
            esperado.push("suelto.jar".into());
        }
        esperado.sort();
        let got: Vec<String> = icons.into_iter().map(|i| i.file).collect();
        assert_eq!(got, esperado, "falla el trozo con {fallo}");
        // With a failed chunk, the SHA-1 response is not taken as good:
        // it will be asked again next time.
        assert!(!env.dir.path().join("cache/content-icons.json").exists());
    }
}

/// Modrinth mods and resource packs, with a new version of each according to
/// `POST /v2/version_files/update`. It returns the arrivals of the requests of each
/// group (mods, the rest) and how many there were; `falla` is the `loaders[0]` of
/// the request that answers 404.
async fn montar_actualizaciones(env: &Env, falla: Option<&'static str>) -> Llegadas {
    let llegadas = Llegadas::default();
    let anotadas = llegadas.clone();
    let server_uri = env.server.uri();
    Mock::given(method("POST"))
        .and(path("/v2/version_files/update"))
        .respond_with(move |req: &wiremock::Request| {
            anotadas.lock().unwrap().push(Instant::now());
            let cuerpo: Value = serde_json::from_slice(&req.body).unwrap();
            let grupo = cuerpo["loaders"][0].as_str().unwrap();
            if falla == Some(grupo) {
                return ResponseTemplate::new(404);
            }
            let versiones: serde_json::Map<String, Value> = cuerpo["hashes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|h| {
                    let h = h.as_str().unwrap();
                    let v = json!({
                        "id": format!("n-{}", &h[..8]), "project_id": "P", "name": "2.0.0",
                        "version_number": "2.0.0", "game_versions": ["1.21.1"],
                        "loaders": [grupo], "version_type": "release",
                        "date_published": "2024-06-01T00:00:00Z",
                        "files": [{
                            "hashes": {"sha1": sha1_hex(h.as_bytes())},
                            "url": format!("{server_uri}/files/{}", &h[..8]),
                            "filename": format!("nuevo-{}.jar", &h[..8]), "primary": true, "size": 1,
                        }],
                        "dependencies": [],
                    });
                    (h.to_owned(), v)
                })
                .collect();
            ResponseTemplate::new(200)
                .set_body_json(versiones)
                .set_delay(RETARDO)
        })
        .mount(&env.server)
        .await;
    llegadas
}

/// `mods` mods y 2 paquetes de recursos de Modrinth.
async fn mods_y_paquetes(env: &Env, inst: &Instance, mods: usize) {
    mods_de_modrinth(env, inst, mods).await;
    let dir = game_dir(env, inst).join("resourcepacks");
    std::fs::create_dir_all(&dir).unwrap();
    let mut files = Vec::new();
    for i in 0..2 {
        let nombre = format!("paquete-{i}.zip");
        let datos = format!("contenido del paquete {i}");
        std::fs::write(dir.join(&nombre), &datos).unwrap();
        files.push(ContentFile {
            kind: "resourcepack".into(),
            file: nombre,
            enabled: true,
            source: "modrinth".into(),
            project_id: Some(format!("R{i}")),
            project_name: None,
            version_id: None,
            version_number: Some("1.0.0".into()),
            sha1: Some(sha1_hex(datos.as_bytes())),
            url: None,
            category: None,
        });
    }
    update_index(&env.content.index_path(&inst.id).unwrap(), |idx| {
        for f in files {
            idx.upsert(f);
        }
        Ok(())
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn las_versiones_nuevas_de_mods_y_resto_se_piden_a_la_vez_y_salen_igual() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    mods_y_paquetes(&env, &inst, 3).await;
    let llegadas = montar_actualizaciones(&env, None).await;

    let nuevas = env.content.check_updates(&inst.id).await.unwrap();

    a_la_vez_con_tope(&llegadas, 2);
    let got: Vec<(&str, &str)> = nuevas
        .iter()
        .map(|u| (u.kind.as_str(), u.file.as_str()))
        .collect();
    assert_eq!(
        got,
        [
            ("mod", "mod-0000.jar"),
            ("mod", "mod-0001.jar"),
            ("mod", "mod-0002.jar"),
            ("resourcepack", "paquete-0.zip"),
            ("resourcepack", "paquete-1.zip"),
        ]
    );
    assert!(nuevas.iter().all(|u| u.latest.version_number == "2.0.0"));
}

#[tokio::test]
async fn si_falla_un_grupo_de_versiones_nuevas_falla_todo_como_antes() {
    for falla in ["fabric", "minecraft"] {
        let env = env().await;
        let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
        mods_y_paquetes(&env, &inst, 3).await;
        montar_actualizaciones(&env, Some(falla)).await;
        assert!(
            env.content.check_updates(&inst.id).await.is_err(),
            "con {falla} caído debe fallar"
        );
    }
}

/// What the interface does: icons and new versions through two different
/// `core.content()` instances, launched at the same time. The limit applies to both
/// together, not per handle.
#[tokio::test]
async fn iconos_y_versiones_nuevas_por_asas_distintas_comparten_el_tope() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    // 298 mods and 2 packs = 300 projects, 6 icon chunks, plus 2 groups of new
    // versions.
    mods_y_paquetes(&env, &inst, 298).await;
    let iconos = Llegadas::default();
    montar_proyectos(&env, &iconos, &Arc::default(), None).await;
    let nuevas = montar_actualizaciones(&env, None).await;
    let asa = || {
        env.core.content().with_endpoints(ContentEndpoints {
            modrinth: format!("{}/v2", env.server.uri()),
            curseforge: format!("{}/cf/v1", env.server.uri()),
        })
    };
    let (a, b) = (asa(), asa());

    let (icons, updates) = tokio::join!(a.icons(&inst.id), b.check_updates(&inst.id));

    assert_eq!(icons.unwrap().len(), 300);
    assert_eq!(updates.unwrap().len(), 300);
    let todas = Llegadas::default();
    for l in [&iconos, &nuevas] {
        todas.lock().unwrap().extend(l.lock().unwrap().iter());
    }
    a_la_vez_con_tope(&todas, 8);
}
