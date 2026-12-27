//! Whose code failed.
use super::*;

fn failed(text: &str, mods: &[(&str, &str, &str)]) -> DoctorInput {
    let mut input = crash(&format!("---- Minecraft Crash Report ----\n{text}"));
    input.loader = LoaderKind::Forge;
    ship(&mut input, mods);
    input
}

/// The mods of the instance: file, id and a package that its jar has.
fn ship(input: &mut DoctorInput, mods: &[(&str, &str, &str)]) {
    input.mods = mods.iter().map(|(file, ..)| m(file)).collect();
    let jars = mods.iter().map(|(file, id, package)| JarMeta::Mods {
        mods: vec![meta(file, id)],
        packages: vec![(*package).into()],
    });
    input.jars = Some(jars.collect());
}

fn blamed(input: &DoctorInput) -> Option<String> {
    let d = analyze(input);
    let first = d.first()?;
    (first.kind == "mod_code_crash").then(|| param(first, "mod_file").to_owned())
}

const NEI: (&str, &str, &str) = ("nei-1.0.jar", "NotEnoughItems", "codechicken.nei");
const TREES: (&str, &str, &str) = ("trees-1.0.jar", "trees", "org.trees");

/// It only shows what the class of another mod gives it.
#[test]
fn an_item_viewer_is_on_the_way() {
    let text = |next: &str| {
        format!(
            "Description: Rendering screen\n\njava.lang.NullPointerException\n\tat codechicken.nei.recipe.GuiRecipe.drawScreen(GuiRecipe.java:489)\n\tat {next}(Trees.java:30)\n"
        )
    };
    let input = failed(
        &text("org.trees.nei.TrunkRecipeHandler.draw"),
        &[NEI, TREES],
    );
    assert_eq!(blamed(&input).as_deref(), Some("trees-1.0.jar"));
    // A mod that only waits for the screen is not on its side.
    let input = failed(&text("org.trees.Ticker.tick"), &[NEI, TREES]);
    assert_eq!(blamed(&input).as_deref(), Some("nei-1.0.jar"));
}

/// Who lacks the method is the one that did not follow the change, not who calls it.
#[test]
fn the_owner_of_an_abstract_method() {
    for error in [
        "java.lang.AbstractMethodError: org.trees.TileTrunk.func_145825_b()Ljava/lang/String;",
        "java.lang.AbstractMethodError: Receiver class org.trees.TileTrunk does not define or inherit an implementation of the resolved method 'abstract void grow()' of interface org.leaves.api.Grows.",
    ] {
        let text = format!(
            "Description: Exception in server tick loop\n\n{error}\n\tat org.leaves.LeafNetwork.tick(LeafNetwork.java:170)\n"
        );
        let input = failed(&text, &[TREES, ("leaves-2.0.jar", "leaves", "org.leaves")]);
        assert_eq!(blamed(&input).as_deref(), Some("trees-1.0.jar"), "{error}");
    }
}

/// The trace is only of the game, and the report says which block it was working on.
#[test]
fn the_block_that_was_in_hand() {
    let input = failed(
        "Description: Ticking block entity\n\njava.lang.ArrayIndexOutOfBoundsException\n\n-- Block entity being ticked --\nDetails:\n\tName: trees:trunk // org.trees.TileTrunk\n\tBlock type: ID #1500 (tile.trunk // org.trees.BlockTrunk)\n",
        &[TREES],
    );
    assert_eq!(blamed(&input).as_deref(), Some("trees-1.0.jar"));
}

#[test]
fn a_native_library_with_the_name_of_its_mod() {
    let hs_err = |frame: &str| DoctorInput {
        hs_err_text: Some(format!(
            "# A fatal error has been detected by the Java Runtime Environment:\n#\n# Problematic frame:\n# {frame}\n#\n\nJava frames: (J=compiled Java code, j=interpreted, Vv=VM code)\nj  java.lang.System.load0(Ljava/lang/Class;Ljava/lang/String;)V+7\nJ 4520 c2 org.trees.Roots.dig(II)V (52 bytes) @ 0x0 [0x0+0x1]\n"
        )),
        ..DoctorInput::default()
    };
    let robots = ("robots-1.0.jar", "robots", "org.robots");
    let mut input = hs_err("C  [robotsmod-native.64.dll+0x30b69]");
    ship(&mut input, &[TREES, robots]);
    assert_eq!(blamed(&input).as_deref(), Some("robots-1.0.jar"));
    // Without a name that helps, the code of a mod that is closest.
    let mut input = hs_err("C  0x00000206ca2df1ae");
    ship(&mut input, &[TREES, robots]);
    assert_eq!(blamed(&input).as_deref(), Some("trees-1.0.jar"));
}

/// A game that failed without a report leaves its error in the log.
#[test]
fn the_last_error_of_the_log() {
    let text = "[13:14:06] [main/ERROR]: Failed to start the minecraft server\njava.lang.RuntimeException: Could not execute entrypoint stage 'server'\n\tat net.fabricmc.loader.impl.FabricLoaderImpl.invokeEntrypoints(FabricLoaderImpl.java:400)\nCaused by: java.lang.NullPointerException\n\tat knot//org.trees.Trees.read(Trees.java:118)\n";
    let mut input = log(text);
    ship(&mut input, &[TREES]);
    input.ending = Some(crate::sessions::Ending {
        code: Some(1),
        ..Default::default()
    });
    assert_eq!(blamed(&input).as_deref(), Some("trees-1.0.jar"));
    // One that closed well has nothing to explain.
    input.ending = Some(crate::sessions::Ending {
        code: Some(0),
        ..Default::default()
    });
    assert!(analyze(&input).is_empty());
}

/// Two mods of the same author: the one with the longer package.
#[test]
fn the_closest_package_wins() {
    let input = failed(
        "Description: Ticking entity\n\njava.lang.NullPointerException\n\tat org.author.roots.Root.tick(Root.java:9)\n",
        &[
            ("author-lib-1.0.jar", "authorlib", "org.author"),
            ("tubers-1.0.jar", "tubers", "org.author.roots"),
        ],
    );
    assert_eq!(blamed(&input).as_deref(), Some("tubers-1.0.jar"));
}

#[test]
fn the_class_that_java_rejects() {
    let input = failed(
        "Description: Initializing game\n\njava.lang.VerifyError: class org.trees.BlockTrunk overrides final method shouldRenderBlock.()Z\n\tat java.lang.ClassLoader.defineClass1(Native Method)\n",
        &[TREES, ("leaves-2.0.jar", "leaves", "org.leaves")],
    );
    let d = analyze(&input);
    assert_eq!(kinds(&d), ["verify_error"]);
    assert_eq!(d[0].culprit.as_deref(), Some("trees-1.0.jar"));
}

/// Code of the game is missing: whoever changed it is to blame, not the block it was working on.
#[test]
fn the_block_in_hand_does_not_answer_for_the_game() {
    let input = failed(
        "Description: Ticking block entity\n\njava.lang.NoSuchMethodError: net.minecraft.world.World.func_1()V\n\n-- Block entity being ticked --\nDetails:\n\tName: trees:trunk // org.trees.TileTrunk\n",
        &[TREES],
    );
    assert_eq!(blamed(&input), None);
}

/// Java failed while it cleaned its memory, whatever was running.
#[test]
fn a_failure_of_java_itself_is_of_no_mod() {
    let mut input = DoctorInput {
        hs_err_text: Some(
            "# A fatal error has been detected by the Java Runtime Environment:\n#\n# Problematic frame:\n# V  [libjvm.so+0x30b69]  G1ParScanThreadState::copy\n#\n\nJ 4520 c2 org.trees.Roots.dig(II)V (52 bytes) @ 0x0 [0x0+0x1]\n"
                .into(),
        ),
        ..DoctorInput::default()
    };
    ship(&mut input, &[TREES]);
    assert_eq!(blamed(&input), None);
}

/// The game wrote an error, went on and closed later, or something else closed it.
#[test]
fn an_error_that_did_not_close_the_game() {
    let error = "[13:14:06] [main/ERROR]: No seeds\njava.lang.NullPointerException\n\tat org.trees.Trees.read(Trees.java:118)\n";
    let blames = |text: &str, code: u32| {
        let mut input = log(text);
        ship(&mut input, &[TREES]);
        input.ending = Some(crate::sessions::Ending {
            code: Some(code as i32),
            ..Default::default()
        });
        blamed(&input).is_some()
    };
    assert!(blames(error, 1));
    let went_on = "[13:15:00] [Render thread/INFO]: Loaded chunks\n".repeat(40);
    assert!(!blames(&format!("{error}{went_on}"), 1));
    assert!(!blames(&error.replace("ERROR]", "WARN]"), 1));
    // Windows closed it because it did not respond; the driver failed.
    assert!(!blames(error, 0xCFFF_FFFF));
    assert!(!blames(error, 0xC000_0005));
    // Shard did, for the same reason: it says that, and does not show the error as its cause.
    let mut input = log(error);
    ship(&mut input, &[TREES]);
    input.ending = Some(crate::sessions::Ending {
        froze: true,
        ..Default::default()
    });
    assert_eq!(kinds(&analyze(&input)), ["closed_while_frozen"]);
    assert_eq!(crash_excerpt(&input), None);
    // Unless it is what killed the main thread: other threads can keep the game open after it.
    let died = "[13:14:06] [main/WARN]: No seeds\nException in thread \"main\" java.lang.IllegalStateException: No soil\n\tat org.trees.Trees.<init>(Trees.java:5)\n";
    input.log_tail = Some(died.into());
    let d = analyze(&input);
    assert_eq!(d[0].culprit.as_deref(), Some("trees"), "{d:?}");
    assert!(kinds(&d).contains(&"closed_while_frozen"));
}

/// Mods write their id in front of the methods that they add to a class of another one.
#[test]
fn a_method_added_to_the_class_of_another_mod() {
    let text = "Description: Ticking entity\n\njava.lang.NullPointerException\n\tat org.trees.Cart.leaves$weigh(Cart.java:1661)\n\tat org.trees.Cart.tick(Cart.java:374)\n";
    let input = failed(text, &[TREES, ("leaves-2.0.jar", "leaves", "org.leaves")]);
    assert_eq!(blamed(&input).as_deref(), Some("leaves-2.0.jar"));
    // What Java itself writes like that is of the class.
    let input = failed(&text.replace("leaves$", "lambda$"), &[TREES]);
    assert_eq!(blamed(&input).as_deref(), Some("trees-1.0.jar"));
}

/// What fails while the game closes, or long before, did not close it.
#[test]
fn an_error_after_the_player_left() {
    let error = "[13:14:06] [main/ERROR]: No seeds\njava.lang.NullPointerException\n\tat org.trees.Trees.read(Trees.java:118)\n";
    let blames = |text: &str| {
        let mut input = log(text);
        ship(&mut input, &[TREES]);
        input.ending = Some(crate::sessions::Ending {
            code: Some(1),
            ..Default::default()
        });
        blamed(&input).is_some()
    };
    let stopping = "[13:14:05] [Render thread/INFO]: Stopping!\n";
    assert!(!blames(&format!("{stopping}{error}")));
    assert!(!blames(&format!("{error}{stopping}")));
    // Two quiet minutes of play.
    assert!(!blames(&format!(
        "{error}[13:16:10] [Render thread/INFO]: Saved\n"
    )));
    assert!(blames(&format!(
        "{error}[13:14:10] [Render thread/INFO]: Saved\n"
    )));
}

/// The entry of the log can have more lines before its trace, and old ones start with the date.
#[test]
fn the_entry_that_an_error_is_in() {
    let blames = |text: &str| {
        let mut input = log(text);
        ship(&mut input, &[TREES]);
        input.ending = Some(crate::sessions::Ending {
            code: Some(1),
            ..Default::default()
        });
        blamed(&input).is_some()
    };
    let trace = "java.lang.NullPointerException\n\tat org.trees.Trees.read(Trees.java:118)\n";
    assert!(!blames(&format!(
        "[13:14:06] [main/WARN]: No seeds\nLooked in two places\n{trace}"
    )));
    assert!(!blames(&format!(
        "2013-08-01 13:14:06 [WARNING] No seeds\n{trace}"
    )));
    assert!(blames(&format!(
        "2013-08-01 13:14:06 [SEVERE] No seeds\n{trace}"
    )));
    // Java writes this one without an entry.
    assert!(blames(&format!(
        "[13:14:06] [main/WARN]: No seeds\nException in thread \"main\" {trace}"
    )));
}

/// Code that no installed mod explains failed: the block in hand did nothing.
#[test]
fn the_block_in_hand_does_not_answer_for_other_code() {
    let input = failed(
        "Description: Ticking block entity\n\njava.lang.NullPointerException\n\tat org.unknown.Hook.tick(Hook.java:9)\n\n-- Block entity being ticked --\nDetails:\n\tName: trees:trunk // org.trees.TileTrunk\n",
        &[TREES],
    );
    assert_eq!(blamed(&input), None);
}

/// Mixin puts the method of a mod in the class of another one, with the id in its name.
#[test]
fn the_method_that_java_rejects() {
    let input = failed(
        "Description: Initializing game\n\njava.lang.VerifyError: Bad type on operand stack\nException Details:\n  Location:\n    org/trees/BlockTrunk.handler$zza000$leaves$grow(I)V @3: invokevirtual\n",
        &[TREES, ("leaves-2.0.jar", "leaves", "org.leaves")],
    );
    let d = analyze(&input);
    assert_eq!(kinds(&d), ["verify_error"]);
    assert_ne!(d[0].culprit.as_deref(), Some("trees-1.0.jar"));
}

/// The game called the native code; the mods below only opened its screen.
#[test]
fn a_native_call_of_the_game_is_of_no_mod() {
    let mut input = DoctorInput {
        hs_err_text: Some("# A fatal error has been detected by the Java Runtime Environment:\n#\n# Problematic frame:\n# C  [ntdll.dll+0x30b69]\n#\n\nJava frames: (J=compiled Java code, j=interpreted, Vv=VM code)\nj  org.lwjgl.glfw.GLFW.glfwSwapBuffers(J)V+7\nj  com.mojang.blaze3d.platform.Window.updateDisplay()V+7\nj  org.trees.Screen.open()V+3\n".into()),
        ..DoctorInput::default()
    };
    ship(&mut input, &[TREES]);
    assert_eq!(blamed(&input), None);
}

/// The game in its obfuscated form has classes without a package.
#[test]
fn a_class_without_a_package_is_of_the_game() {
    let input = failed(
        "Description: Rendering entity in world\n\njava.lang.IllegalStateException: Already tesselating!\n\tat bmh.b(Tessellator.java:374)\n\tat ItemRendererOF.a(ItemRendererOF.java:131)\n\tat org.trees.Trees.draw(Trees.java:9)\n",
        &[TREES],
    );
    assert_eq!(blamed(&input).as_deref(), Some("trees-1.0.jar"));
}

/// Without the jars, two files fit the id: neither of them, nor the owner of the class.
#[test]
fn a_method_added_by_one_of_two() {
    let mut input = failed(
        "Description: Ticking entity\n\njava.lang.NullPointerException\n\tat org.trees.Cart.leaves$weigh(Cart.java:1661)\n",
        &[TREES],
    );
    input.jars = None;
    input.mods = files(&["trees-1.0.jar", "leaves-2.0.jar", "leaves-extra-1.0.jar"]);
    assert_eq!(blamed(&input), None);
}
