//! Las peticiones a Modrinth de la pestaña Contenido (iconos y versiones
//! nuevas) salen a la vez, con tope, y dan lo mismo que si fueran una tras
//! otra. Se mide cuándo llega cada petición al servidor (no cuándo termina):
//! en serie, la siguiente llega una latencia después de la anterior.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use super::*;

/// Latencia de cada respuesta: mucho mayor que lo que tarda en salir una petición.
const RETARDO: Duration = Duration::from_millis(400);
/// Peticiones a la vez que se permiten por pestaña.
const TOPE: usize = 4;

type Llegadas = Arc<Mutex<Vec<Instant>>>;

/// `n` mods registrados de Modrinth con proyectos `P0000`, `P0001`…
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

/// `GET /v2/projects` con un proyecto con icono por id. Anota cada llegada y
/// los ids de cada petición; las que traen `fallo` responden 404 sin esperar.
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

/// Comprueba que las llegadas salen juntas y que nunca hay más de `TOPE` a la vez
/// (una petición no termina antes de `RETARDO`, así que cuenta como en curso
/// hasta entonces).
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
    // 300 proyectos = 6 trozos de 50, más de los que caben a la vez.
    mods_de_modrinth(&env, &inst, 300).await;
    let llegadas = Llegadas::default();
    let pedidos = Arc::default();
    montar_proyectos(&env, &llegadas, &pedidos, None).await;

    let icons = env.content.icons(&inst.id).await.unwrap();

    // Mismas peticiones que en serie: los ids ordenados, de 50 en 50.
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
    // Con 120 mods y un jar suelto que Modrinth conoce como `PZ`, los ids
    // ordenados son 121: trozos de 50, 50 y 21 (`PZ` va en el último).
    for (fallo, sin_icono) in [
        ("P0075", 50..100),
        // El último trozo: también se pierde el icono del suelto.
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
        // Con un trozo caído no se da por buena la respuesta de los SHA-1:
        // se volverá a preguntar la próxima vez.
        assert!(!env.dir.path().join("cache/content-icons.json").exists());
    }
}

/// Mods y paquetes de recursos de Modrinth, con una versión nueva de cada uno
/// según `POST /v2/version_files/update`. Devuelve las llegadas de las peticiones
/// de cada grupo (mods, resto) y cuántas fueron; `falla` es el `loaders[0]`
/// de la petición que responde 404.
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

/// Lo que hace la interfaz: iconos y versiones nuevas por dos `core.content()`
/// distintos, lanzados a la vez. El tope vale para los dos juntos, no por asa.
#[tokio::test]
async fn iconos_y_versiones_nuevas_por_asas_distintas_comparten_el_tope() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    // 298 mods y 2 paquetes = 300 proyectos, 6 trozos de iconos, más 2 grupos
    // de versiones nuevas.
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
