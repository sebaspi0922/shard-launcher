//! Java and memory: what they say with other words.
use super::*;

/// More memory for the game does not give more to the graphics card, nor makes a list end.
#[test]
fn it_is_not_the_memory_of_the_game() {
    for message in [
        "Requested array size exceeds VM limit",
        "Out of stack space.",
        "Failed to allocate 695024 bytes",
    ] {
        let d = analyze(&crash(&format!(
            "---- Minecraft Crash Report ----\nDescription: Rendering overlay\n\njava.lang.OutOfMemoryError: {message}\n\tat org.trees.Trees.draw(Trees.java:9)\n"
        )));
        assert!(!kinds(&d).contains(&"out_of_memory"), "{message}");
    }
    let d = analyze(&crash("java.lang.OutOfMemoryError: Java heap space\n"));
    assert_eq!(kinds(&d), ["out_of_memory"]);
}

/// Java 6 and 7 say it with other words, and the mod that asks has a name.
#[test]
fn the_mod_that_asks_for_a_newer_java() {
    let mut input = crash(
        "---- Minecraft Crash Report ----\nDescription: Initializing game\n\njava.lang.UnsupportedClassVersionError: org/trees/Trees : Unsupported major.minor version 52.0\n\tat java.lang.ClassLoader.defineClass1(Native Method)\n",
    );
    input.mods = files(&["trees-1.0.jar"]);
    input.required_java = Some(8);
    let d = analyze(&input);
    assert_eq!(kinds(&d), ["java_version_mismatch"]);
    // The game asks for that Java too: it is the Java that changes.
    assert_eq!(param(&d[0], "required_by"), "trees");
    assert_eq!(d[0].fix, Some(FixAction::InstallJava { major: 8 }));
    // For an older game, the mod.
    input.required_java = Some(7);
    assert_eq!(param(&analyze(&input)[0], "mod_file"), "trees-1.0.jar");
}

/// The system ran out of memory too, and says it in its own report.
#[test]
fn the_memory_of_the_system_counts_first() {
    let mut input = crash("java.lang.OutOfMemoryError: Failed to allocate 695024 bytes\n");
    input.hs_err_text = Some(
        "# There is insufficient memory for the Java Runtime Environment to continue.\n# Native memory allocation (malloc) failed to allocate 32744 bytes\n"
            .into(),
    );
    let d = analyze(&input);
    assert_eq!(kinds(&d), ["out_of_memory"]);
    assert_eq!(param(&d[0], "scope"), "native");
}

/// The graphics card was full; the mod that asked for the last bit is not to blame.
#[test]
fn the_last_one_to_ask_for_graphics_memory() {
    let mut input = crash(
        "---- Minecraft Crash Report ----\nDescription: Rendering\n\njava.lang.OutOfMemoryError: Failed to resize buffer\n\tat org.trees.Trees.draw(Trees.java:9)\n",
    );
    input.mods = files(&["trees-1.0.jar"]);
    assert!(!kinds(&analyze(&input)).contains(&"mod_code_crash"));
}
