//! Jars with bytes that look like the end of a zip after their real end record: in the comment
//! or in what somebody appended. Java, and so the game, goes past them.

use super::*;

/// The mark that starts an end record.
const MARK: &[u8] = b"PK\x05\x06";

/// `n` zero bytes with a mark at `at`: read as an end record, that is an empty zip.
fn zeros_with_mark(n: usize, at: usize) -> Vec<u8> {
    let mut bytes = vec![0; n];
    bytes[at..at + MARK.len()].copy_from_slice(MARK);
    bytes
}

fn with_comment(entries: &[(&str, &[u8])], comment: &[u8]) -> Vec<u8> {
    let zip = Cursor::new(jar(entries));
    let mut w = zip::ZipWriter::new_append(zip).unwrap();
    w.set_raw_comment(comment.into()).unwrap();
    w.finish().unwrap().into_inner()
}

fn fabric_with_comment(id: &str, comment: &[u8]) -> Vec<u8> {
    let meta = json!({"id": id, "version": "1"}).to_string();
    with_comment(&[("fabric.mod.json", meta.as_bytes())], comment)
}

fn ids(bytes: Vec<u8>) -> Vec<String> {
    let j = read("x.jar", bytes);
    mods(&j).iter().map(|m| m.id.clone()).collect()
}

#[test]
fn a_false_end_mark_in_the_comment_does_not_hide_the_mod() {
    // For comparison: without the mark.
    assert_eq!(ids(fabric_with_comment("real", &[b'a'; 1000])), ["real"]);
    assert_eq!(
        ids(fabric_with_comment("real", &zeros_with_mark(1000, 100))),
        ["real"]
    );
}

#[test]
fn a_false_end_mark_in_a_nested_jar_does_not_hide_its_mod() {
    let inner = fabric_with_comment("inside", &zeros_with_mark(1000, 100));
    let meta = json!({"id": "outside", "version": "1", "jars": [{"file": "inner.jar"}]});
    let outer = jar(&[
        ("fabric.mod.json", meta.to_string().as_bytes()),
        ("inner.jar", &inner),
    ]);
    let j = read("x.jar", outer);
    assert_eq!(mods(&j)[0].provides, [("inside".into(), "1".into())]);
}

/// Everything else that opens a jar here sees the same files.
#[test]
fn every_reader_goes_past_a_false_end_mark() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("x.jar");
    let meta = json!({
        "id": "real", "version": "1", "environment": "client", "provides": ["alias"],
    })
    .to_string();
    let entries: [(&str, &[u8]); 3] = [
        ("fabric.mod.json", meta.as_bytes()),
        ("assets/real/blockstates/x.json", b"{}"),
        ("mcmod.info", br#"[{"modid": "old", "version": "1"}]"#),
    ];
    std::fs::write(&path, with_comment(&entries, &zeros_with_mark(1000, 100))).unwrap();

    assert_eq!(fabric_side(&path), Some(FabricSide::Client));
    assert!(adds_blocks_or_items(&path));
    assert_eq!(
        own_provides(&path, MetaFormat::Fabric),
        [("alias".into(), "1".into())]
    );
    assert_eq!(described_mods(&path, "x.jar")[0].id, "old");

    // Its `mcmod.info` says that it may be for old Forge, which ignores what `mods.toml` asks for.
    let toml = br#"
        modLoader = "javafml"
        loaderVersion = "[1,)"
        [[mods]]
        modId = "real"
        version = "1"
        [[dependencies.real]]
        modId = "other"
        mandatory = true
        versionRange = "[1,)"
    "#;
    let entries: [(&str, &[u8]); 2] = [("META-INF/mods.toml", toml), ("mcmod.info", b"[]")];
    std::fs::write(&path, with_comment(&entries, &zeros_with_mark(1000, 100))).unwrap();
    let j = read_jar_for_old_forge(&path, "x.jar", true);
    assert_eq!(mods(&j)[0].id, "real");
    assert!(mods(&j)[0].depends.is_empty());
}

#[test]
fn an_empty_zip_is_a_jar_without_mods() {
    let mut garbage = jar(&[]);
    garbage.extend([b'x'; 500]);
    let mut garbage_with_mark = jar(&[]);
    garbage_with_mark.extend(zeros_with_mark(500, 100));
    for (what, bytes) in [
        ("alone", jar(&[])),
        ("comment", with_comment(&[], &[b'a'; 1000])),
        ("mark in it", with_comment(&[], &zeros_with_mark(1000, 100))),
        ("garbage", garbage),
        ("mark in the garbage", garbage_with_mark),
    ] {
        let j = read("x.jar", bytes);
        let JarMeta::Mods { mods, .. } = &j else {
            panic!("{what}: {j:?}");
        };
        assert!(mods.is_empty(), "{what}");
    }
}

#[test]
fn garbage_after_the_end_is_skipped() {
    for garbage in [vec![b'x'; 500], zeros_with_mark(500, 100)] {
        for comment in [&b""[..], b"a comment"] {
            let mut bytes = fabric_with_comment("real", comment);
            bytes.extend(&garbage);
            assert_eq!(ids(bytes), ["real"]);
        }
    }
}

#[test]
fn data_before_the_jar_is_skipped() {
    for comment in [vec![], zeros_with_mark(1000, 100)] {
        let mut bytes = b"#!/bin/sh\nexec java -jar \"$0\"\n".to_vec();
        bytes.extend(fabric_with_comment("real", &comment));
        assert_eq!(ids(bytes), ["real"]);
    }
}

/// Java takes a mark whose comment ends where the file does without looking further: the game
/// sees an empty jar too.
#[test]
fn a_mark_that_closes_the_file_is_its_end() {
    let comment = zeros_with_mark(1000, 1000 - 22);
    assert!(ids(fabric_with_comment("real", &comment)).is_empty());
}
