//! Updating a library jar (Kotlin for Forge): the mods that need the mod it carries are swapped
//! with it, as with an ordinary mod.

use super::*;
use crate::doctor::metadata::tests::jar;

fn forge_mod(id: &str, version: &str, dep: Option<&str>) -> Vec<u8> {
    let mut toml = format!("[[mods]]\nmodId=\"{id}\"\nversion=\"{version}\"\n");
    if let Some(range) = dep {
        toml += &format!(
            "[[dependencies.{id}]]\nmodId=\"lib\"\nmandatory=true\nversionRange=\"{range}\"\n"
        );
    }
    jar(&[("META-INF/mods.toml", toml.as_bytes())])
}

fn library(version: &str) -> Vec<u8> {
    jar(&[
        (
            "META-INF/MANIFEST.MF",
            b"Automatic-Module-Name: org.example.lib\r\nFMLModType: LIBRARY\r\n",
        ),
        (
            "META-INF/jarjar/metadata.json",
            br#"{"jars": [{"path": "META-INF/jarjar/lib.jar"}]}"#,
        ),
        ("META-INF/jarjar/lib.jar", &forge_mod("lib", version, None)),
    ])
}

#[tokio::test]
async fn a_library_jar_is_swapped_with_the_mods_that_need_it() {
    let env = env().await;
    let inst = instance(&env, "1.20.1", LoaderKind::Forge).await;
    let mods = game_dir(&env, &inst).join("mods");
    std::fs::create_dir_all(&mods).unwrap();
    let cand = |id, project, file, date, jar| Cand {
        id,
        project,
        file,
        date,
        beta: false,
        jar,
    };
    let (old, new) = ("2026-11-01T00:00:00Z", "2026-11-20T00:00:00Z");
    let lib = [
        cand("l-2", "PL", "lib-2.jar", new, library("2.0")),
        cand("l-1", "PL", "lib-1.jar", old, library("1.0")),
    ];
    let user = [
        cand(
            "u-2",
            "PU",
            "user-2.jar",
            new,
            forge_mod("user", "2.0", Some("[2,)")),
        ),
        cand(
            "u-1",
            "PU",
            "user-1.jar",
            old,
            forge_mod("user", "1.0", Some("[1,2)")),
        ),
    ];
    // This one asks for the new library: it is why it has to be updated.
    let other = forge_mod("other", "1.0", Some("[2,)"));
    std::fs::write(mods.join("lib-1.jar"), &lib[1].jar).unwrap();
    std::fs::write(mods.join("user-1.jar"), &user[1].jar).unwrap();
    std::fs::write(mods.join("other.jar"), &other).unwrap();

    Mock::given(method("POST"))
        .and(path("/v2/version_files"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            sha1_hex(&lib[1].jar): lib[1].json(&env.server),
            sha1_hex(&user[1].jar): user[1].json(&env.server),
        })))
        .mount(&env.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v2/projects"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&env.server)
        .await;
    for (project, list) in [("PL", &lib), ("PU", &user)] {
        let body: Vec<Value> = list.iter().map(|c| c.json(&env.server)).collect();
        Mock::given(method("GET"))
            .and(path(format!("/v2/project/{project}/version")))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&env.server)
            .await;
        for c in list {
            mount_file(&env.server, c.file, &c.jar).await;
        }
    }

    let fix = crate::doctor::FixAction::UpdateMod {
        mod_id: "lib".into(),
        file_name: Some("lib-1.jar".into()),
    };
    let plan = env
        .content
        .resolve_content_fix(&inst.id, &fix)
        .await
        .unwrap();
    let got: Vec<(Option<&str>, &str)> = plan
        .iter()
        .map(|c| (c.replaces.as_deref(), c.version_id.as_str()))
        .collect();
    assert_eq!(
        got,
        [(Some("lib-1.jar"), "l-2"), (Some("user-1.jar"), "u-2")]
    );
}
