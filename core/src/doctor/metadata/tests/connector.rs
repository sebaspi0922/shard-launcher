//! Sinytra Connector, which makes Forge and NeoForge load Fabric mods. Its jar has no `mods.toml`:
//! the loader starts it as a service, and it is the one that hands over the mod it carries.

use super::*;

const FORGE: Target = Target {
    mc: "1.20.1",
    loader: LoaderKind::Forge,
    loader_version: Some("47.4.0"),
};

const NEOFORGE: Target = Target {
    mc: "1.21.1",
    loader: LoaderKind::NeoForge,
    loader_version: Some("21.1.200"),
};

const FORGE_LOCATOR: &str = "META-INF/services/net.minecraftforge.forgespi.locating.IModLocator";
const NEOFORGE_LOCATOR: &str =
    "META-INF/services/net.neoforged.neoforgespi.locating.IDependencyLocator";

/// `Connector-1.0.0-beta.46+1.20.1.jar`: the manifest says where the mod is, with the path cut
/// at 72 bytes, as every manifest does.
fn connector_1(service: &str) -> Vec<u8> {
    let toml = "[[mods]]\nmodId=\"connectormod\"\nversion=\"${file.jarVersion}\"\n\
        displayName=\"Connector\"\n\
        [[dependencies.connectormod]]\nmodId=\"minecraft\"\nmandatory=true\n\
        versionRange=\"[1.20.1,1.21)\"\n";
    let inner = jar(&[
        (
            "META-INF/MANIFEST.MF",
            b"Implementation-Version: 1.0.0-beta.46+1.20.1\r\n",
        ),
        ("META-INF/mods.toml", toml.as_bytes()),
    ]);
    jar(&[
        (
            "META-INF/MANIFEST.MF",
            b"Manifest-Version: 1.0\r\n\
            Embedded-Dependencies-Mod: META-INF/jarjar/Connector-1.0.0-beta.46+1.20.\r\n \
            1-mod.jar\r\n\
            Implementation-Version: 1.0.0-beta.46+1.20.1\r\n\
            Automatic-Module-Name: org.sinytra.connector\r\n\r\n",
        ),
        (
            service,
            b"org.sinytra.connector.locator.ConnectorEarlyLocator\n",
        ),
        (
            "META-INF/jarjar/Connector-1.0.0-beta.46+1.20.1-mod.jar",
            &inner,
        ),
    ])
}

/// `connector-2.0.0-beta.8+1.21.1-full.jar`: the mod is in the list of jarjar.
fn connector_2(service: &str) -> Vec<u8> {
    let inner = jar(&[(
        "META-INF/neoforge.mods.toml",
        b"[[mods]]\nmodId=\"connector\"\nversion=\"2.0.0-beta.8+1.21.1\"\n\
        displayName=\"Sinytra Connector\"\n",
    )]);
    jar(&[
        (
            "META-INF/MANIFEST.MF",
            b"Automatic-Module-Name: org.sinytra.connector\r\n",
        ),
        (service, b"org.sinytra.connector.locator.ConnectorLocator\n"),
        (
            "META-INF/jarjar/metadata.json",
            b"{\"jars\": [{\"path\": \"META-INF/jarjar/connector-mod.jar\"}]}",
        ),
        ("META-INF/jarjar/connector-mod.jar", &inner),
    ])
}

fn on_forge() -> JarMeta {
    read(
        "Connector-1.0.0-beta.46+1.20.1.jar",
        connector_1(FORGE_LOCATOR),
    )
}

fn toml_mod(file: &str, toml: &str) -> JarMeta {
    read(file, jar(&[("META-INF/mods.toml", toml.as_bytes())]))
}

/// Forgified Fabric API: Connector reads `provides` in its `mods.toml`.
fn forgified_fabric_api() -> JarMeta {
    toml_mod(
        "fabric-api-0.92.2+1.11.12+1.20.1.jar",
        "[[mods]]\nmodId = \"fabric_api\"\nversion = \"0.92.2+1.11.12+1.20.1\"\n\
        provides = [\"fabric\", \"fabric-api\"]\n",
    )
}

/// ConnectorExtras asks for Connector from its nested mods, and does not carry it.
fn needs_connector() -> JarMeta {
    toml_mod(
        "ConnectorExtras-1.11.2+1.20.1.jar",
        "[[mods]]\nmodId=\"connectorextras\"\nversion=\"1.11.2\"\n\
        [[dependencies.connectorextras]]\nmodId=\"connectormod\"\nmandatory=true\n\
        versionRange=\"[1.0.0-beta.36,)\"\n",
    )
}

fn lithium() -> JarMeta {
    fabric("lithium.jar", json!({"id": "lithium", "version": "0.11.2"}))
}

#[test]
fn connector_is_seen_and_its_fabric_mods_load() {
    let ds = check(&[on_forge(), needs_connector(), lithium()], &FORGE, &[]);
    assert_eq!(kinds(&ds), [""; 0], "{ds:?}");

    let connector = read("connector-full.jar", connector_2(NEOFORGE_LOCATOR));
    let needs = read(
        "needs.jar",
        jar(&[(
            "META-INF/neoforge.mods.toml",
            b"[[mods]]\nmodId=\"needs\"\nversion=\"1\"\n\
            [[dependencies.needs]]\nmodId=\"connector\"\nversionRange=\"[2.0.0-beta.1,)\"\n",
        )]),
    );
    let ds = check(&[connector, needs, lithium()], &NEOFORGE, &[]);
    assert_eq!(kinds(&ds), [""; 0], "{ds:?}");
}

/// Better MC BMC4: the pack brings ConnectorExtras but not Connector.
#[test]
fn without_connector_everything_is_still_warned_about() {
    let missing = ["wrong_loader_mod", "missing_dependency"];
    let ds = check(&[needs_connector(), lithium()], &FORGE, &[]);
    assert_eq!(kinds(&ds), missing);
    assert_eq!(ds[1].culprit.as_deref(), Some("connectormod"));

    let off = read_archive(
        Cursor::new(connector_1(FORGE_LOCATOR)),
        "Connector.jar.disabled",
        false,
    );
    let ds = check(&[off, needs_connector(), lithium()], &FORGE, &[]);
    assert_eq!(kinds(&ds), missing);

    // The one for Forge does nothing on NeoForge 1.21.1.
    let ds = check(&[on_forge(), lithium()], &NEOFORGE, &[]);
    assert_eq!(kinds(&ds), ["wrong_loader_mod"; 2]);
}

/// Without a service that locates mods, nobody reads what the jar carries.
#[test]
fn a_jar_without_mods_that_no_loader_reads_is_still_ignored() {
    for service in [
        "META-INF/services/java.sql.Driver",
        "META-INF/services/cpw.mods.modlauncher.api.ITransformationService",
    ] {
        for bytes in [connector_1(service), connector_2(service)] {
            assert!(mods(&read("some.jar", bytes)).is_empty(), "{service}");
        }
    }
    // Nor does a locator make a mod out of a jar that carries none; its classes are its own.
    let alone = jar(&[
        (FORGE_LOCATOR, b"some.mod.loader.Locator\n"),
        ("some/mod/loader/Locator.class", b""),
    ]);
    let JarMeta::Mods { mods, packages } = read("locator.jar", alone) else {
        panic!("not read");
    };
    assert!(mods.is_empty(), "{mods:?}");
    assert_eq!(packages, ["some.mod.loader"]);
}

#[test]
fn fabric_dependencies_are_covered_as_connector_covers_them() {
    let addon = fabric(
        "addon.jar",
        json!({"id": "addon", "version": "1.0.0", "depends": {
            // Connector brings it and drops the version asked for.
            "fabricloader": ">=0.99.0",
            "fabric-api": ">=0.90.0",
            "fabric": "*",
            "minecraft": "~1.20.1",
            "java": ">=17",
            // Forge mods: `-` is written `_`, and these two have another name.
            "some-lib": ">=2.0.0",
            "cloth-config2": ">=99",
            "player-animator": "*",
        }}),
    );
    let forge_mod = |id: &str, version: &str| {
        toml_mod(
            &format!("{id}.jar"),
            &format!("[[mods]]\nmodId=\"{id}\"\nversion=\"{version}\"\n"),
        )
    };
    let mut jars = vec![
        on_forge(),
        forgified_fabric_api(),
        forge_mod("some_lib", "2.1.0"),
        forge_mod("cloth_config", "11.1.118"),
        forge_mod("playeranimator", "1.0.2"),
        addon,
    ];
    let ds = check(&jars, &FORGE, &[]);
    assert_eq!(kinds(&ds), [""; 0], "{ds:?}");

    // What is really missing or old is still said.
    jars[2] = forge_mod("some_lib", "1.0.0");
    let ds = check(&jars, &FORGE, &[]);
    assert_eq!(kinds(&ds), ["dependency_version_mismatch"]);
    jars.remove(1);
    let ds = check(&jars, &FORGE, &[]);
    let missing: Vec<_> = ds
        .iter()
        .filter(|d| d.kind == "missing_dependency")
        .filter_map(|d| d.culprit.as_deref())
        .collect();
    assert_eq!(missing, ["fabric", "fabric-api"]);

    // Connector never loads the original Fabric API.
    let original = fabric(
        "fabric-api-0.92.2+1.20.1.jar",
        json!({"id": "fabric-api", "version": "0.92.2+1.20.1", "provides": ["fabric"]}),
    );
    let needs = json!({"id": "a", "version": "1", "depends": {"fabric-api": "*"}});
    let needs = fabric("a.jar", needs);
    let ds = check(&[on_forge(), original.clone(), needs.clone()], &FORGE, &[]);
    assert_eq!(kinds(&ds), ["missing_dependency"]);
    let ds = check(
        &[on_forge(), original, needs, forgified_fabric_api()],
        &FORGE,
        &[],
    );
    assert_eq!(kinds(&ds), [""; 0], "{ds:?}");

    // The version of the mods with another name does not count either if a Fabric one has it.
    let cloth = json!({"id": "cloth-config", "version": "11.0.0", "provides": ["cloth-config2"]});
    let needs = json!({"id": "a", "version": "1", "depends": {"cloth-config2": ">=99"}});
    let jars = [
        on_forge(),
        fabric("cloth.jar", cloth),
        fabric("a.jar", needs),
    ];
    assert_eq!(kinds(&check(&jars, &FORGE, &[])), [""; 0]);
}

/// Connector only takes jars with `fabric.mod.json` and without a `mods.toml` for the loader, and
/// leaves out a Fabric mod that Forge already has.
#[test]
fn connector_does_not_load_what_the_loader_already_has() {
    let needs_absent = json!({"id": "both", "version": "1.0", "depends": {"absent": "*"}});
    let both = read(
        "both.jar",
        jar(&[
            ("fabric.mod.json", needs_absent.to_string().as_bytes()),
            (
                "META-INF/mods.toml",
                b"[[mods]]\nmodId=\"both\"\nversion=\"1.0\"\n",
            ),
        ]),
    );
    let copy = fabric("both-fabric.jar", needs_absent);
    let ds = check(&[on_forge(), both, copy], &FORGE, &[]);
    assert_eq!(kinds(&ds), [""; 0], "{ds:?}");

    // Two copies of a Fabric mod do not stop the game: Connector keeps one.
    let copies = [
        on_forge(),
        lithium(),
        fabric("old.jar", json!({"id": "lithium", "version": "0.11.1"})),
    ];
    let ds = check(&copies, &FORGE, &[]);
    assert_eq!(kinds(&ds), ["duplicate_mods"]);
    assert_eq!(ds[0].severity, Severity::Warning);

    let quilt = read(
        "quilt.jar",
        jar(&[(
            "quilt.mod.json",
            json!({"schema_version": 1, "quilt_loader": {"id": "q", "version": "1.0.0"}})
                .to_string()
                .as_bytes(),
        )]),
    );
    let ds = check(&[on_forge(), quilt], &FORGE, &[]);
    assert_eq!(kinds(&ds), ["wrong_loader_mod"]);
}
