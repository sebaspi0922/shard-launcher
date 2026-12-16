//! La lista de una instancia con muchos mods: orden, duplicados y tamaños.

use super::*;

#[tokio::test]
async fn lista_de_300_mods_con_desactivados_y_duplicados() {
    let env = env().await;
    let inst = instance(&env, "1.21.1", LoaderKind::Fabric).await;
    let game = game_dir(&env, &inst);
    let mods = game.join("mods");
    std::fs::create_dir_all(&mods).unwrap();
    for i in 0..300 {
        let datos = vec![b'x'; i + 1];
        match i % 10 {
            // Desactivado.
            3 => std::fs::write(mods.join(format!("m{i:03}.jar.disabled")), &datos).unwrap(),
            // Duplicado: gana el activo, con su tamaño, sea cual sea el orden en disco.
            7 => {
                std::fs::write(mods.join(format!("m{i:03}.jar.disabled")), b"viejo").unwrap();
                std::fs::write(mods.join(format!("m{i:03}.jar")), &datos).unwrap();
            }
            _ => std::fs::write(mods.join(format!("m{i:03}.jar")), &datos).unwrap(),
        }
    }
    std::fs::write(mods.join("leeme.txt"), b"no es un mod").unwrap();
    std::fs::create_dir(mods.join("carpeta.jar")).unwrap();
    // Dos entradas del registro para el mismo archivo: vale la primera.
    let mut index = ContentIndex::default();
    for (proyecto, nombre) in [("P1", "m000.jar"), ("P2", "m000.jar"), ("P3", "m003.jar")] {
        index.files.push(ContentFile {
            kind: "mod".into(),
            file: nombre.into(),
            enabled: true,
            source: "modrinth".into(),
            project_id: Some(proyecto.into()),
            project_name: None,
            version_id: None,
            version_number: None,
            sha1: None,
            url: None,
            category: None,
        });
    }
    std::fs::write(
        env.core
            .instance_dir(&inst.id)
            .unwrap()
            .join("content.json"),
        serde_json::to_vec(&index).unwrap(),
    )
    .unwrap();

    let list = env.content.list(&inst.id).await.unwrap();
    assert_eq!(list.len(), 300, "un elemento por mod; ni .txt ni carpetas");
    for (i, c) in list.iter().enumerate() {
        assert_eq!(c.file, format!("m{i:03}.jar"), "orden por nombre");
        assert_eq!(c.enabled, i % 10 != 3, "{}", c.file);
        assert_eq!(c.size, i as u64 + 1, "{}", c.file);
        assert!(!c.is_dir);
    }
    assert_eq!(list[0].project_id.as_deref(), Some("P1"));
    assert_eq!(list[3].project_id.as_deref(), Some("P3"));
    assert!(list[3].tracked && !list[3].enabled);
    assert!(!list[1].tracked && list[1].source == "unknown");
}
