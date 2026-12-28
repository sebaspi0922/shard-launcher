//! Sample plans of «Actualizar a la nueva versión» (Upgrade): Fabulously Optimized, and four mods that
//! the person added, from Minecraft 1.21.4 to 1.21.8.

use lcore::content::{
    ContentKind, PackState, PackUpgrade, Source, UpgradeAction, UpgradeItem, UpgradeReason,
};
use lcore::instance::{GameVersion, LoaderKind};

use crate::upgrade::Preview;

const PACK_MODS: [&str; 30] = [
    "Animatica",
    "BadOptimizations",
    "Capes",
    "Chat Reporting Helper",
    "Continuity",
    "Custom Skin Loader",
    "Debugify",
    "Dynamic FPS",
    "Entity Culling",
    "Entity Model Features",
    "Entity Texture Features",
    "Fabric API",
    "FerriteCore",
    "ImmediatelyFast",
    "Iris Shaders",
    "LambDynamicLights",
    "Language Reload",
    "Lithium",
    "Mod Menu",
    "ModernFix",
    "More Culling",
    "Morechathistory",
    "OptiGUI",
    "Paginated Advancements",
    "Polytone",
    "Puzzle",
    "Reese's Sodium Options",
    "Sodium",
    "Sodium Extra",
    "Zoomify",
];

fn game(mc: &str, loader_version: &str) -> GameVersion {
    GameVersion {
        mc: mc.into(),
        loader: LoaderKind::Fabric,
        loader_version: Some(loader_version.into()),
        extra: Default::default(),
    }
}

fn item(name: &str, from_pack: bool, action: UpgradeAction) -> UpgradeItem {
    let updated = action == UpgradeAction::Update;
    UpgradeItem {
        kind: ContentKind::Mod,
        file: format!("{name}.jar"),
        name: name.into(),
        from_pack,
        action,
        enabled: !matches!(action, UpgradeAction::TurnOff | UpgradeAction::Remove),
        from_version: Some("2.4.0".into()),
        to_version: updated.then(|| "2.6.1".into()),
        new_file: None,
        reason: None,
    }
}

fn because(mut item: UpgradeItem, reason: UpgradeReason) -> UpgradeItem {
    item.reason = Some(reason);
    item
}

/// Everything has a version.
pub fn ready() -> Preview {
    use UpgradeAction::*;
    let mut items: Vec<UpgradeItem> = (PACK_MODS.iter())
        .map(|name| item(name, true, Update))
        .collect();
    items.push(because(
        item("Cubes Without Borders", true, Add),
        UpgradeReason::DependencyOf {
            name: "Puzzle".into(),
        },
    ));
    items.push(because(
        item("Fast IP Ping", true, Remove),
        UpgradeReason::NotInPack,
    ));
    items.extend(["Xaero's Minimap", "AppleSkin", "Mouse Tweaks"].map(|n| item(n, false, Update)));
    items.push(because(
        item("Dynamic Crosshair", false, Remove),
        UpgradeReason::InPack {
            name: "Fabulously Optimized".into(),
        },
    ));
    Preview {
        from: game("1.21.4", "0.16.10"),
        to: game("1.21.8", "0.17.2"),
        pack: Some(PackUpgrade {
            name: "Fabulously Optimized".into(),
            source: Some(Source::Modrinth),
            from_version: Some("7.1.2".into()),
            to_version: Some("10.0.0".into()),
            state: PackState::Ready,
            detected: false,
            newest_mc: None,
        }),
        items,
        kept: 2,
        warnings: Vec::new(),
        nothing: false,
    }
}

/// Two mods of the person have no version.
pub fn missing() -> Preview {
    let mut p = ready();
    turn_off(&mut p, "Xaero's Minimap", UpgradeReason::NoVersion);
    turn_off(
        &mut p,
        "AppleSkin",
        UpgradeReason::Needs {
            name: "Xaero's Minimap".into(),
        },
    );
    p
}

/// The pack has no version for that Minecraft, and neither do three of its mods.
pub fn pack_late() -> Preview {
    let mut p = ready();
    p.items.retain(|i| i.reason.is_none());
    for name in ["Continuity", "ModernFix", "Polytone"] {
        turn_off(&mut p, name, UpgradeReason::NoVersion);
    }
    turn_off(&mut p, "Xaero's Minimap", UpgradeReason::OnlyBeta);
    if let Some(pack) = &mut p.pack {
        pack.state = PackState::NotYet;
        pack.to_version = None;
        pack.newest_mc = Some("1.21.6".into());
    }
    p.kept = 0;
    p
}

fn turn_off(p: &mut Preview, name: &str, reason: UpgradeReason) {
    if let Some(i) = p.items.iter_mut().find(|i| i.name == name) {
        i.action = UpgradeAction::TurnOff;
        i.enabled = false;
        i.to_version = None;
        i.reason = Some(reason);
    }
}
