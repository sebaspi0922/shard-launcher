//! Settings of old mods: files that Forge cannot read and blocks with the same number.
use super::*;

#[test]
fn two_blocks_with_the_same_number() {
    let mut input = crash(
        "---- Minecraft Crash Report ----\nDescription: Initializing game\n\njava.lang.IllegalArgumentException: Slot 1500 is already occupied by org.trees.BlockTrunk@49fc609f when adding org.leaves.BlockLeaf@5a01ccaa\n\tat net.minecraft.block.Block.<init>(Block.java:324)\n\tat org.leaves.BlockLeaf.<init>(BlockLeaf.java:10)\n",
    );
    input.mods = files(&["trees-1.0.jar", "leaves-2.0.jar"]);
    let d = analyze(&input);
    assert_eq!(kinds(&d), ["block_id_conflict"]);
    assert_eq!(param(&d[0], "number"), "1500");
    assert_eq!(param(&d[0], "mod"), "leaves");
    assert_eq!(param(&d[0], "other"), "trees");
    assert_eq!(d[0].fix, None);
}

#[test]
fn an_empty_jar_is_a_damaged_one() {
    let d = analyze(&crash(
        "java.lang.RuntimeException: Error analyzing [/game/mods/trees-1.0.jar]: java.util.zip.ZipException: zip file is empty\n\tat java.util.zip.ZipFile.open(Native Method)\n",
    ));
    assert_eq!(kinds(&d), ["corrupted_archive"]);
    // The game goes on without a resource pack.
    let d = analyze(&crash(
        "Failed to open pack /game/resourcepacks/Leaves.zip\njava.util.zip.ZipException: zip file is empty\n",
    ));
    assert!(!kinds(&d).contains(&"corrupted_archive"));
}

/// The game puts its own class for the block of a mod.
#[test]
fn a_block_with_a_class_of_the_game() {
    let mut input = crash(
        "---- Minecraft Crash Report ----\nDescription: Initializing game\n\njava.lang.IllegalArgumentException: Slot 200 is already occupied by net.minecraft.block.BlockFlower@49fc609f when adding net.minecraft.block.BlockFence@5a01ccaa\n\tat net.minecraft.block.Block.<init>(Block.java:324)\n\tat org.leaves.Leaves.load(Leaves.java:10)\n",
    );
    input.mods = files(&["trees-1.0.jar", "leaves-2.0.jar"]);
    let d = analyze(&input);
    assert_eq!(d[0].culprit.as_deref(), Some("leaves"));
    assert_eq!(param(&d[0], "other"), "Minecraft");
}

/// Forge up to 1.12 says in which line of which file it stopped.
#[test]
fn a_settings_file_that_an_old_forge_cannot_read() {
    let d = analyze(&crash(
        "---- Minecraft Crash Report ----\nDescription: Initializing game\n\njava.lang.RuntimeException: 'Speed' has no scope in '/game/config/Trees/Big.cfg:36'\n\tat net.minecraftforge.common.Configuration.load(Configuration.java:750)\n",
    ));
    assert_eq!(kinds(&d), ["corrupted_config"]);
    let relative_path = "config/Trees/Big.cfg".into();
    assert_eq!(
        d[0].fix,
        Some(FixAction::DeleteInstanceFile { relative_path })
    );
    // Forge put it aside and went on.
    let d = analyze(&crash(
        "java.lang.RuntimeException: 'Speed' has no scope in '/game/config/trees.cfg:36'\nA new config file will be generated\n",
    ));
    assert!(!kinds(&d).contains(&"corrupted_config"));
}
