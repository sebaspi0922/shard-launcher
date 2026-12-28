//! Games that worked, and errors that are not of OptiFine.
use super::*;

const COMPLAINT: &str = "[20:25:43] [main/ERROR]: The specified mixin 'org.trees.mixin.SeedMixin' was not found\norg.spongepowered.asm.mixin.transformer.throwables.InvalidMixinException: The specified mixin 'org.trees.mixin.SeedMixin' was not found\n";

#[test]
fn a_game_that_opened_a_world_has_nothing_that_stops_it() {
    let ended = |code: i32, text: &str| {
        let mut input = log(text);
        input.ending = Some(crate::sessions::Ending {
            code: Some(code),
            ..Default::default()
        });
        analyze(&input)
    };
    let world = format!("{COMPLAINT}[20:27:10] [Server thread/INFO]: Alex joined the game\n");
    assert_eq!(kinds(&ended(0, &world)), Vec::<&str>::new());
    // It closed badly, or it never got to a world.
    assert_eq!(kinds(&ended(1, &world)), ["mixin_crash_unknown"]);
    assert_eq!(kinds(&ended(0, COMPLAINT)), ["mixin_crash_unknown"]);
}

/// OptiFine is installed, but what is missing is of another mod.
#[test]
fn optifine_answers_only_for_the_classes_of_the_game() {
    let with = |error: &str| {
        let mut input = crash(&format!(
            "---- Minecraft Crash Report ----\nDescription: Initializing game\n\n{error}\n\tat org.trees.Trees.init(Trees.java:9)\n\n-- System Details --\n\tMod List: OptiFine_1.20.1_HD_U_I6.jar, trees-1.0.jar\n"
        ));
        input.mods = files(&["OptiFine_1.20.1_HD_U_I6.jar", "trees-1.0.jar"]);
        analyze(&input)
    };
    let d = with("java.lang.NoSuchMethodError: 'void org.leaves.api.Leaf.grow(int)'");
    assert!(!kinds(&d).contains(&"optifine_incompatibility"));
    let d = with("java.lang.NoSuchMethodError: 'void net.minecraft.client.Options.load()'");
    assert_eq!(d[0].kind, "optifine_incompatibility");
}
