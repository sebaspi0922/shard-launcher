//! Importers from other launchers: Roxy Launcher 0.6.0 (design in `docs/migracion.md`), the
//! official launcher's `.minecraft`, Prism/PolyMC/MultiMC and ATLauncher.

pub mod atlauncher;
pub(crate) mod common;
pub mod minecraft;
pub mod prism;
pub mod roxy;

pub use minecraft::{
    DotMinecraftImport, DotMinecraftInfo, DotMinecraftPlan, DotMinecraftReport, InstalledVersion,
    LauncherProfile, Section, SectionInfo, inspect_dot_minecraft,
};
pub use prism::{
    PrismImport, PrismInfo, PrismInstanceInfo, PrismPlanned, PrismReport, inspect_prism,
};
pub use roxy::{
    BackupEntry, BackupIndex, ContentFile, ContentIndex, ImportPlan, ImportReport, PlannedInstance,
    RoxyImportOptions, SharedPlan,
};

#[cfg(test)]
mod mayusculas;
