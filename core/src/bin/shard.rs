//! Core CLI (docs/arquitectura.md §3.7).

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::error::ErrorKind;
use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
use lcore::auth::mc::{Profile, SkinVariant};
use lcore::auth::{Account, AccountKind};
use lcore::backup::{BackupEntry, BackupRequest, RestoreMode};
use lcore::bedrock::curseforge::{BedrockClass, BedrockInstall, BedrockQuery};
use lcore::content::{
    ContentKind, ContentQuery, ContentVersion, InstallOutcome, InstalledContent, PackState,
    ProjectHit, SortOrder, Source, UpdateAvailable, UpgradeAction, UpgradePlan, UpgradeReason,
};
use lcore::download::Verify;
use lcore::events::Event;
use lcore::import::minecraft::find_source_root as default_dot_minecraft;
use lcore::import::{
    DotMinecraftImport, DotMinecraftReport, ImportReport, PrismImport, PrismReport,
    RoxyImportOptions, Section,
};
use lcore::instance::{Edition, GameVersion, Instance, LoaderKind, NewInstance};
use lcore::java::JavaInstall;
use lcore::lan::InviteError;
use lcore::launch::LaunchOptions;
use lcore::logs::{LogSource, texto_seguro};
use lcore::servers::{NewServer, Server, ServerStatus};
use lcore::settings::{CloseBehavior, Settings};
use lcore::update::UpdateChannel;
use lcore::world::{Difficulty, GameMode, WorldInfo, WorldPatch};
use lcore::{Core, Error, Options, Result, languages};
use serde::Serialize;

// The ones of `std` panic when the reader of the output is gone (`shard … | head`); these end
// quietly. Restoring SIGPIPE instead would also kill the process on a connection that is reset.
// A notice that nobody reads does not cut the command: its result is in stdout.
//
// What is printed goes through `para_terminal`, so a name shows only its text. Only what uses `\r`
// on purpose writes with `progress!`.
macro_rules! print {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        crate::printed(write!(std::io::stdout(), "{}", para_terminal(&format!($($arg)*))))
    }};
}
macro_rules! println {
    () => { println!("") };
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        crate::printed(writeln!(std::io::stdout(), "{}", para_terminal(&format!($($arg)*))))
    }};
}
macro_rules! eprint {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = write!(std::io::stderr(), "{}", para_terminal(&format!($($arg)*)));
    }};
}
macro_rules! eprintln {
    () => { eprintln!("") };
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), "{}", para_terminal(&format!($($arg)*)));
    }};
}

/// What uses `\r` on purpose: the progress that is written over itself.
macro_rules! progress {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = write!(std::io::stderr(), $($arg)*);
    }};
}

fn printed(result: std::io::Result<()>) {
    match result {
        Ok(()) => {}
        // The code that shells give to a program ended by SIGPIPE.
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => std::process::exit(141),
        Err(e) => panic!("failed printing: {e}"),
    }
}

/// A row of a list: it stays on one line.
macro_rules! fila {
    ($($arg:tt)*) => { println!("{}", format!($($arg)*).replace('\n', " ")) };
}

/// `texto_seguro` with its tabs: the lines of a log or of a crash report have them.
fn para_terminal(text: &str) -> String {
    let parts: Vec<_> = text.split('\t').map(texto_seguro).collect();
    parts.join("\t")
}

#[path = "shard/catalog.rs"]
mod catalog;
#[path = "shard/mcp.rs"]
mod mcp;

#[derive(Parser)]
#[command(name = "shard", version, about = "Shard: Minecraft launcher (CLI)")]
struct Cli {
    /// Data directory (defaults to the OS one or SHARD_DATA_DIR).
    #[arg(long, global = true)]
    data_dir: Option<PathBuf>,
    /// Do not use the network: only what is in the cache.
    #[arg(long, global = true)]
    offline: bool,
    /// JSON output.
    #[arg(long, global = true)]
    json: bool,
    /// More log detail (-v, -vv).
    #[arg(short, long, global = true, action = clap::ArgAction::Count)]
    verbose: u8,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Show the directories in use.
    Paths,
    /// Global settings.
    #[command(subcommand)]
    Settings(SettingsCmd),
    /// Microsoft and offline accounts.
    #[command(subcommand)]
    Account(AccountCmd),
    /// Skin of the account (active one or --account).
    #[command(subcommand)]
    Skin(SkinCmd),
    /// Cape of the account (active one or --account).
    #[command(subcommand)]
    Cape(CapeCmd),
    /// Minecraft versions.
    #[command(subcommand)]
    Version(VersionCmd),
    /// Loader versions.
    #[command(subcommand)]
    Loader(LoaderCmd),
    /// Instances.
    #[command(subcommand)]
    Instance(InstanceCmd),
    /// Launch an instance and show its log until it closes.
    Launch(LaunchArgs),
    /// Installed and managed Java.
    #[command(subcommand)]
    Java(JavaCmd),
    /// Import from other launchers.
    #[command(subcommand)]
    Import(ImportCmd),
    /// Backups of an instance.
    #[command(subcommand)]
    Backup(BackupCmd),
    /// Worlds of an instance.
    #[command(subcommand)]
    World(WorldCmd),
    /// Datapacks of a world.
    #[command(subcommand)]
    Datapack(DatapackCmd),
    /// Screenshots of an instance.
    #[command(subcommand)]
    Screenshot(ScreenshotCmd),
    /// Mods, resource packs, shaders and datapacks (Modrinth and CurseForge).
    #[command(subcommand)]
    Content(ContentCmd),
    /// Modpacks from Modrinth (.mrpack) and CurseForge (zip).
    #[command(subcommand)]
    Modpack(ModpackCmd),
    /// Quick-access servers.
    #[command(subcommand)]
    Servers(ServersCmd),
    /// Show the end of the log of the last game or the latest crash report.
    Logs {
        /// Id, name or id prefix of the instance.
        instance: String,
        /// Lines from the end to show (0 = the whole file, up to 4 MiB).
        #[arg(long, default_value_t = 200)]
        tail: usize,
        /// The most recent crash report instead of `latest.log`.
        #[arg(long)]
        crash: bool,
    },
    /// Diagnose an instance (crash reports, logs, mods, memory).
    Doctor {
        /// Id, name or id prefix of the instance.
        instance: String,
        /// Apply the fix of the diagnosis with that id.
        #[arg(long, value_name = "ID")]
        fix: Option<String>,
        /// Identify mods, resource packs and shaders by hash (Modrinth and, with a key,
        /// CurseForge). Offline it uses the cache.
        #[arg(long, conflicts_with = "fix")]
        identify: bool,
        /// Find the culprit mod by launching the game with half of the mods until it is isolated.
        /// Restores mods and settings when done.
        #[arg(long, conflicts_with_all = ["fix", "identify"])]
        bisect: bool,
        /// "Identify and fix": identify, diagnose and apply all the fixes after a backup (undo with
        /// --undo).
        #[arg(long, conflicts_with_all = ["fix", "identify", "bisect", "undo"])]
        auto: bool,
        /// With --auto, only show what it would do.
        // clap lets `requires` pass when what it asks for conflicts with an argument that is there.
        #[arg(long, requires = "auto", conflicts_with_all = ["fix", "identify", "bisect", "undo"])]
        dry_run: bool,
        /// Undo the last --auto (puts back the mods and settings from its backup; worlds are
        /// untouched).
        #[arg(long, conflicts_with_all = ["fix", "identify", "bisect"])]
        undo: bool,
        /// Maximum seconds per bisection test.
        #[arg(long, default_value_t = 240, requires = "bisect")]
        timeout: u64,
    },
    /// MCP server over stdio for agents (tools over the core and the skill as a resource).
    Mcp,
    /// The `shard` skill for agents (Claude Code, Codex...).
    #[command(subcommand)]
    Skill(SkillCmd),
    /// Horizon, the Minecraft client in Rust: builds and instances (docs/horizon.md).
    #[command(subcommand)]
    Horizon(HorizonCmd),
    /// Minecraft Bedrock: external engines that open it (docs/bedrock.md).
    #[command(subcommand)]
    Bedrock(BedrockCmd),
    /// Bedrock and Horizon engines in a single list: status and installation.
    #[command(subcommand)]
    Engines(EnginesCmd),
    /// Play with friends over e4mc: open the world to LAN in the game and share the link.
    #[command(subcommand)]
    Lan(LanCmd),
    /// Experimental: your own Minecraft server for friends, made from an instance (Java:
    /// Vanilla or Fabric). It runs on its own and keeps running after Shard closes. Its
    /// commands, output and files can change between versions.
    #[command(subcommand)]
    Host(HostCmd),
    /// Check the release manifest for a new version of the app.
    Update {
        /// Version to compare against (defaults to the core's). One lower than the core's does not
        /// count: a downgrade is never offered or installed.
        #[arg(long)]
        current: Option<String>,
        /// stable: only the latest stable release. beta: also pre-releases. Defaults to the
        /// `update-channel` setting.
        #[arg(long, value_parser = ["stable", "beta"])]
        channel: Option<String>,
        /// With an AppImage (variable `APPIMAGE`), download, verify and install it.
        #[arg(long)]
        install: bool,
    },
}

#[derive(Subcommand)]
enum SkillCmd {
    /// Copy the skill to `<target>/shard/SKILL.md` (if it changed, the previous one is kept as
    /// `SKILL.md.bak`).
    Install {
        /// `claude` (~/.claude/skills), `codex` (~/.codex/skills) or any skills folder.
        #[arg(default_value = "claude")]
        dest: String,
    },
    /// Print the skill.
    Show,
}

/// The skill that gets installed (skills/shard/SKILL.md in the repo).
const SKILL_MD: &str = include_str!("../../../skills/shard/SKILL.md");

#[derive(Subcommand)]
enum ContentCmd {
    /// Search for projects.
    Search {
        /// Words to search for, e.g. "minimap"; "" lists everything.
        text: String,
        /// Content type. Java: mod (default), resourcepack, shader, datapack or modpack.
        /// Bedrock: addon (default), texture or world.
        #[arg(long = "type", value_enum)]
        kind: Option<TypeArg>,
        #[arg(long)]
        mc: Option<String>,
        #[arg(long)]
        loader: Option<String>,
        /// Take the Minecraft version and the loader from this instance.
        #[arg(long)]
        instance: Option<String>,
        /// java (default) or bedrock. Bedrock searches CurseForge with your key. With a
        /// Bedrock --instance, bedrock is the default.
        #[arg(long)]
        edition: Option<String>,
        /// Where to look: modrinth, curseforge or horizon (the Horizon mod registry).
        /// Default: horizon with a Horizon --instance, else modrinth. Bedrock: curseforge only.
        #[arg(long, value_enum)]
        source: Option<SourceArg>,
        /// Result order.
        #[arg(long, value_enum, default_value = "relevance")]
        sort: SortArg,
        /// Maximum number of results.
        #[arg(long, default_value_t = 20)]
        limit: u32,
        /// Results to skip, for the next page.
        #[arg(long, default_value_t = 0)]
        offset: u32,
    },
    /// Compatible versions of a project.
    Versions {
        project: String,
        #[arg(long)]
        instance: Option<String>,
        #[arg(long)]
        mc: Option<String>,
        #[arg(long)]
        loader: Option<String>,
        /// java (default) or bedrock: the installable CurseForge files of a Bedrock project.
        /// With a Bedrock --instance, bedrock is the default.
        #[arg(long)]
        edition: Option<String>,
        /// Where to look: modrinth, curseforge or horizon (the Horizon mod registry).
        /// Default: horizon with a Horizon --instance, else modrinth. Bedrock: curseforge only.
        #[arg(long, value_enum)]
        source: Option<SourceArg>,
    },
    /// Install one or more projects and their required dependencies. Anything already installed is
    /// skipped, so repeating the command changes nothing. With a Bedrock instance, installs
    /// CurseForge projects (close the game first).
    Install {
        instance: String,
        /// Project slugs or ids from `content search`, e.g. "sodium" "fabric-api".
        #[arg(required = true, num_args = 1..)]
        projects: Vec<String>,
        /// A specific version id (defaults to the newest compatible; only with one project).
        #[arg(long)]
        version: Option<String>,
        /// Show what would be installed without downloading or writing anything.
        #[arg(long)]
        dry_run: bool,
        /// Target world (required for datapacks; of a project that is also a mod, it installs the
        /// datapack). Bedrock: world (folder or name) where the installed packs are turned on.
        #[arg(long)]
        world: Option<String>,
        /// Where to install from: modrinth, curseforge or horizon (the Horizon mod
        /// registry). Default: horizon in a Horizon instance, else modrinth. Bedrock:
        /// curseforge only.
        #[arg(long, value_enum)]
        source: Option<SourceArg>,
    },
    /// Install a local file. On Java and Horizon, a `.zip` or `.hshader`; on Bedrock, a `.mcpack`,
    /// `.mcaddon`, `.mcworld`, `.mctemplate` or `.zip` (close the game first).
    Import {
        instance: String,
        /// Path of the local file.
        file: PathBuf,
        /// Bedrock: world (folder or name) in which to leave the packs enabled.
        #[arg(long)]
        world: Option<String>,
    },
    /// Content of the instance (disk + provenance). On Bedrock, packs, worlds and templates.
    List { instance: String },
    /// Enable a file. On Bedrock, a pack in a world (`--world`; close the game first).
    Enable {
        instance: String,
        file: String,
        /// Bedrock: world (folder or name).
        #[arg(long)]
        world: Option<String>,
    },
    /// Disable a file (`.disabled`). On Bedrock, a pack in a world (`--world`; close the game
    /// first).
    Disable {
        instance: String,
        file: String,
        /// Bedrock: world (folder or name).
        #[arg(long)]
        world: Option<String>,
    },
    /// Delete a file. On Bedrock, a pack or a template (worlds are deleted from the game; close the
    /// game first).
    Remove { instance: String, file: String },
    /// Look for updates on Modrinth. With --apply it first makes a backup of the instance and then
    /// installs them, with the required dependencies that are missing.
    Updates {
        instance: String,
        /// Install the updates (after a backup); without it, only list them.
        #[arg(long)]
        apply: bool,
        /// With --apply: show what would be updated without a backup or changes.
        #[arg(long, requires = "apply")]
        dry_run: bool,
    },
    /// Recognise by SHA-1 the files of unknown origin.
    Identify { instance: String },
}

#[derive(Subcommand)]
enum ModpackCmd {
    /// Install a .mrpack or a CurseForge zip (path or URL) into a new instance.
    Install {
        /// Local path or https URL of the .mrpack or zip.
        source: String,
        /// Name of the new instance (defaults to the pack's).
        #[arg(long)]
        name: Option<String>,
        /// Read the modpack and show what it would install, without creating the instance.
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum SourceArg {
    Modrinth,
    Curseforge,
    Horizon,
}

impl From<SourceArg> for Source {
    fn from(s: SourceArg) -> Self {
        match s {
            SourceArg::Modrinth => Source::Modrinth,
            SourceArg::Curseforge => Source::CurseForge,
            SourceArg::Horizon => Source::Horizon,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum TypeArg {
    Mod,
    Resourcepack,
    Shader,
    Datapack,
    Modpack,
    /// Bedrock.
    Addon,
    /// Bedrock.
    Texture,
    /// Bedrock.
    World,
}

impl TypeArg {
    fn name(self) -> String {
        self.to_possible_value()
            .map(|v| v.get_name().to_owned())
            .unwrap_or_default()
    }

    /// The Java type; mod if not given.
    fn java(t: Option<Self>) -> Result<ContentKind> {
        Ok(match t.unwrap_or(TypeArg::Mod) {
            TypeArg::Mod => ContentKind::Mod,
            TypeArg::Resourcepack => ContentKind::ResourcePack,
            TypeArg::Shader => ContentKind::Shader,
            TypeArg::Datapack => ContentKind::Datapack,
            TypeArg::Modpack => ContentKind::Modpack,
            t @ (TypeArg::Addon | TypeArg::Texture | TypeArg::World) => {
                return Err(Error::InvalidInput(format!(
                    "--type {} is Bedrock content: add --edition bedrock or use a Bedrock \
                     --instance.",
                    t.name()
                )));
            }
        })
    }

    /// The Bedrock class; addon if not given.
    fn bedrock(t: Option<Self>) -> Result<BedrockClass> {
        Ok(match t.unwrap_or(TypeArg::Addon) {
            TypeArg::Addon => BedrockClass::Addon,
            TypeArg::Texture => BedrockClass::Texture,
            TypeArg::World => BedrockClass::World,
            t => {
                return Err(Error::InvalidInput(format!(
                    "--type {} is Java content. For Bedrock use addon, texture or world.",
                    t.name()
                )));
            }
        })
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum SortArg {
    Relevance,
    Downloads,
    Follows,
    Newest,
    Updated,
}

impl From<SortArg> for SortOrder {
    fn from(s: SortArg) -> Self {
        match s {
            SortArg::Relevance => SortOrder::Relevance,
            SortArg::Downloads => SortOrder::Downloads,
            SortArg::Follows => SortOrder::Follows,
            SortArg::Newest => SortOrder::Newest,
            SortArg::Updated => SortOrder::Updated,
        }
    }
}

#[derive(Subcommand)]
enum JavaCmd {
    /// Managed, hand-picked and system Java.
    List,
    /// Find a Java for that major version.
    Find {
        /// Java major version, e.g. 21.
        major: u32,
    },
    /// Install a Java (JRE) in the data directory.
    Install {
        /// Java major version, e.g. 21.
        major: u32,
    },
}

#[derive(Subcommand)]
enum ServersCmd {
    /// List the saved servers.
    List,
    /// Add a server (host or host:port).
    Add {
        address: String,
        /// Name; defaults to the address.
        #[arg(long)]
        name: Option<String>,
        /// Instance to join with (id, name or id prefix).
        #[arg(long)]
        instance: Option<String>,
    },
    /// Remove a server (id, id prefix or name).
    Remove { server: String },
    /// Move a server to a position (starts at 0).
    Move {
        server: String,
        /// New position in the list, starting at 0.
        index: usize,
    },
    /// Query the status of an address or, with no address, of the whole list.
    Ping {
        /// host or host:port, e.g. "play.example.org".
        address: Option<String>,
    },
    /// Add the servers from the servers.dat of an instance.
    Import { instance: String },
}

#[derive(Subcommand)]
enum ImportCmd {
    /// Import a .minecraft directory as an instance (copy): the official launcher's, or
    /// TLauncher's or SKlauncher's, which use the same one (`launcher` in the plan says whose).
    /// Their accounts are never opened or copied.
    DotMinecraft {
        /// .minecraft folder (defaults to the first with a game: the system one, on Linux the
        /// official launcher's Flatpak one, then the folder TLauncher's settings point to).
        path: Option<PathBuf>,
        /// Name of the instance (defaults to "Minecraft <version>").
        #[arg(long)]
        name: Option<String>,
        /// Installed version, profile or Minecraft version (defaults to the last used profile).
        #[arg(long, value_name = "ID")]
        version: Option<String>,
        /// Force the loader (vanilla, fabric, quilt, forge, neoforge).
        #[arg(long)]
        loader: Option<String>,
        /// What to copy, comma-separated: saves, mods, config, resourcepacks, shaderpacks,
        /// screenshots, options, servers (defaults to everything).
        #[arg(long, value_delimiter = ',', value_name = "LIST")]
        sections: Vec<String>,
        /// Show what would be imported without writing anything.
        #[arg(long)]
        dry_run: bool,
    },
    /// Import instances from Prism Launcher, PolyMC or MultiMC (an instance folder or the root).
    Prism {
        /// Prism, PolyMC or MultiMC data folder, or one instance folder inside it (defaults to
        /// the one found on this machine, Flatpak included).
        path: Option<PathBuf>,
        /// Only this instance (name or folder); can be repeated.
        #[arg(long, value_name = "NAME")]
        instance: Vec<String>,
        /// Show what would be imported without writing anything.
        #[arg(long)]
        dry_run: bool,
        /// Re-import instances that were already imported (with a new id).
        #[arg(long)]
        force: bool,
    },
    /// Import instances from ATLauncher (an instance folder or its data folder).
    Atlauncher {
        /// ATLauncher data folder, or one instance folder inside it (defaults to the Flatpak
        /// one if it is there; the native launcher keeps its data next to its jar).
        path: Option<PathBuf>,
        /// Only this instance (name or folder); can be repeated.
        #[arg(long, value_name = "NAME")]
        instance: Vec<String>,
        /// Show what would be imported without writing anything.
        #[arg(long)]
        dry_run: bool,
        /// Re-import instances that were already imported (with a new id).
        #[arg(long)]
        force: bool,
    },
    /// Import instances from the CurseForge app (an instance folder or the app's folder). It needs no
    /// CurseForge key.
    Curseforge {
        /// Folder of the app with `Instances`, or one instance folder inside it (defaults to the
        /// one found on this machine, the one chosen in the app's settings included).
        path: Option<PathBuf>,
        /// Only this instance (name or folder); can be repeated.
        #[arg(long, value_name = "NAME")]
        instance: Vec<String>,
        /// Show what would be imported without writing anything.
        #[arg(long)]
        dry_run: bool,
        /// Re-import instances that were already imported (with a new id).
        #[arg(long)]
        force: bool,
    },
    /// Import instances from Modrinth App (its data folder or an instance folder). Its accounts are
    /// never read or copied.
    ModrinthApp {
        /// Data folder of the app (the one with `app.db`), the one its instances were moved to, or
        /// one instance folder (defaults to the one found on this machine, Flatpak included).
        path: Option<PathBuf>,
        /// Only this instance (name or folder); can be repeated.
        #[arg(long, value_name = "NAME")]
        instance: Vec<String>,
        /// Show what would be imported without writing anything.
        #[arg(long)]
        dry_run: bool,
        /// Re-import instances that were already imported (with a new id).
        #[arg(long)]
        force: bool,
    },
    /// Import instances and content from Roxy Launcher (read-only on the source).
    Roxy {
        /// Roxy data root (defaults to ~/.local/share/.roxy).
        #[arg(long)]
        source: Option<PathBuf>,
        /// Show what would be imported without writing anything.
        #[arg(long)]
        dry_run: bool,
        /// Include the instances in the Roxy trash.
        #[arg(long)]
        include_trash: bool,
        /// Do not import the backups.
        #[arg(long)]
        skip_backups: bool,
        /// Do not copy logs/ or crash-reports/.
        #[arg(long)]
        skip_logs: bool,
        /// Re-import instances that were already imported (with a new id).
        #[arg(long)]
        force: bool,
        /// Do not import libraries, assets, jars or Java (they will be downloaded again).
        #[arg(long)]
        no_link: bool,
    },
}

#[derive(Subcommand)]
enum BackupCmd {
    /// Create a backup now (the game must be closed).
    Create {
        instance: String,
        #[arg(long)]
        label: Option<String>,
        /// Pin it: it is never deleted automatically.
        #[arg(long)]
        pin: bool,
    },
    /// Backups of the instance, newest first.
    List { instance: String },
    /// Restore a backup (replaces game/, or only saves/ with --worlds-only).
    Restore {
        instance: String,
        backup_id: String,
        /// Restore only the worlds (saves/) and keep the rest.
        #[arg(long)]
        worlds_only: bool,
    },
    /// Delete a backup permanently.
    Delete { instance: String, backup_id: String },
    /// Pin a backup so the automatic pruning does not delete it.
    Pin { instance: String, backup_id: String },
    /// Unpin a backup: the automatic pruning may delete it again.
    Unpin { instance: String, backup_id: String },
    /// Configure the automatic backups of the instance. They are made while the app is open and
    /// the game is closed, or by `backup run-scheduler`.
    Auto {
        instance: String,
        /// Turn the automatic backups on.
        #[arg(long, conflicts_with = "disable")]
        enable: bool,
        /// Turn the automatic backups off.
        #[arg(long)]
        disable: bool,
        /// Hours between backups (24 if unset).
        #[arg(long)]
        interval_hours: Option<u32>,
        /// Automatic backups to keep (5 if unset).
        #[arg(long)]
        max: Option<u32>,
    },
    /// One pass of the scheduler: create the automatic backups that are due.
    RunScheduler,
}

#[derive(Subcommand)]
enum WorldCmd {
    /// Worlds of the instance (folder, name, mode, size, last played).
    List { instance: String },
    /// Change the name shown in the game (the folder is not renamed).
    Rename {
        instance: String,
        folder: String,
        /// New name shown in the game.
        name: String,
    },
    /// Change world settings (with the game closed).
    Set {
        instance: String,
        folder: String,
        /// New game mode of the world.
        #[arg(long)]
        mode: Option<ModeArg>,
        /// New difficulty of the world.
        #[arg(long)]
        difficulty: Option<DifficultyArg>,
        /// true | false
        #[arg(long)]
        hardcore: Option<String>,
        /// true | false (allow commands)
        #[arg(long)]
        cheats: Option<String>,
    },
    /// Delete the world permanently.
    Delete {
        instance: String,
        folder: String,
        /// Confirm the permanent deletion.
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum ModeArg {
    Survival,
    Creative,
    Adventure,
    Spectator,
}

#[derive(Clone, Copy, ValueEnum)]
enum DifficultyArg {
    Peaceful,
    Easy,
    Normal,
    Hard,
}

#[derive(Subcommand)]
enum DatapackCmd {
    /// Datapacks of a world, enabled and disabled.
    List { instance: String, world: String },
    /// Enable a datapack of the world.
    Enable {
        instance: String,
        world: String,
        /// Datapack as `datapack list` shows it, e.g. "terralith.zip".
        name: String,
    },
    /// Disable a datapack of the world (it stays on disk).
    Disable {
        instance: String,
        world: String,
        /// Datapack as `datapack list` shows it, e.g. "terralith.zip".
        name: String,
    },
    /// Delete a datapack from the world permanently.
    Remove {
        instance: String,
        world: String,
        /// Datapack as `datapack list` shows it, e.g. "terralith.zip".
        name: String,
    },
}

#[derive(Subcommand)]
enum ScreenshotCmd {
    /// Screenshots of the instance, newest first.
    List { instance: String },
}

#[derive(Subcommand)]
enum VersionCmd {
    /// List the versions (only releases unless --snapshots or --all).
    List {
        /// Include snapshots.
        #[arg(long)]
        snapshots: bool,
        /// Include every type (snapshots, betas and alphas).
        #[arg(long)]
        all: bool,
    },
    /// Download a version (with its loader if it is an installed profile).
    Install {
        /// Minecraft version or installed profile, e.g. "1.21.1".
        id: String,
        /// Check the hash of every file.
        #[arg(long)]
        verify: bool,
    },
}

#[derive(Subcommand)]
enum HorizonCmd {
    /// Installed builds.
    Builds,
    /// Download a build (`latest` or a tag) and verify its signature.
    Install {
        /// `latest` or the tag of a build.
        #[arg(default_value = "latest")]
        build: String,
        #[arg(long)]
        dry_run: bool,
    },
    /// Import a local build (folder, .tar.gz or .zip). Signature not verified.
    Import {
        /// Build folder, .tar.gz or .zip.
        path: PathBuf,
        /// Tag of the build (defaults to the folder name).
        #[arg(long)]
        tag: Option<String>,
        #[arg(long)]
        dry_run: bool,
    },
    /// Create a Horizon instance; download the build if it is missing.
    Create {
        /// Name of the new instance.
        name: String,
        /// `latest` or the tag of a build.
        #[arg(long, default_value = "latest")]
        build: String,
        #[arg(long)]
        dry_run: bool,
    },
    /// Prepare the resources of the build of an instance (Microsoft account).
    Prepare {
        instance: String,
        #[arg(long)]
        account: Option<String>,
        #[arg(long)]
        dry_run: bool,
    },
    /// Move the instance to the newest build (with a backup first); the previous one is kept.
    Update {
        instance: String,
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Subcommand)]
enum EnginesCmd {
    /// Engines and builds of each edition and whether they are installed.
    Status {
        /// Only `bedrock` or `horizon`.
        #[arg(long)]
        edition: Option<String>,
    },
    /// Download and verify an engine: `bedrock_on_linux`, `blockintosh` or `horizon`.
    Install {
        engine: String,
        /// Horizon only: `latest` (default) or the tag of a build.
        #[arg(long)]
        build: Option<String>,
        /// Horizon only: check what would be downloaded without installing anything.
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum HostGameArg {
    /// The instance's game: Fabric with its mods, or Vanilla.
    Same,
    Vanilla,
}

#[derive(Subcommand)]
enum HostCmd {
    /// Make a server from an instance. The person accepts the Minecraft EULA afterwards
    /// with `shard host eula`; until then it does not start.
    Create {
        /// Id, name or id prefix of the instance.
        instance: String,
        /// `same` (Fabric with the instance's mods, or Vanilla) or `vanilla`. Instances
        /// with other loaders only get `vanilla`.
        #[arg(long, value_enum, default_value = "same")]
        game: HostGameArg,
        /// A world of the instance to copy (its folder in saves/). Without it the server
        /// makes a new one.
        #[arg(long)]
        world: Option<String>,
        /// Name of the server (default: the instance's).
        #[arg(long)]
        name: Option<String>,
        /// Only show the server it would make.
        #[arg(long)]
        dry_run: bool,
    },
    /// The servers, with whether each is on and its EULA accepted.
    List,
    /// State of a server and, while it runs, who is connected.
    Status {
        /// Id of the server.
        server: String,
    },
    /// Show the Minecraft EULA link and ask the person to type `yes`. Only in an
    /// interactive terminal: the person has to accept it.
    Eula {
        /// Id of the server.
        server: String,
    },
    /// Start the server (it downloads the server and Java the first time). It keeps
    /// running until `shard host stop`.
    Start {
        /// Id of the server.
        server: String,
    },
    /// Stop the server: `stop` by its console, and closed by force after 60 s.
    Stop {
        /// Id of the server.
        server: String,
    },
    /// Add a player to the running server's allowlist. For now only this computer can reach the
    /// server (127.0.0.1).
    Invite {
        /// Id of the server.
        server: String,
        /// Minecraft name of the player.
        player: String,
    },
    /// The end of the server's console.
    Logs {
        /// Id of the server.
        server: String,
        /// How many lines.
        #[arg(long, default_value_t = 100)]
        tail: usize,
    },
    /// Copy the instance's mods to the server again, replacing its mods (Fabric).
    UpdateMods {
        /// Id of the server.
        server: String,
    },
    /// Move the server to the trash (`hosting/.trash`): nothing is deleted.
    Remove {
        /// Id of the server.
        server: String,
    },
}

#[derive(Subcommand)]
enum LanCmd {
    /// Install or re-enable e4mc in a Java instance (Fabric, Quilt, Forge or NeoForge), with
    /// the build for its loader and Minecraft version, plus Fabric API where e4mc needs it.
    /// Running it again on a ready instance changes nothing.
    Setup {
        /// Id, name or id prefix of the instance.
        instance: String,
        /// A Vanilla instance moves to Fabric first, after a backup. Without this, Vanilla
        /// fails with invalid_input.
        #[arg(long)]
        switch_to_fabric: bool,
        /// Only show what it would do: nothing is downloaded, backed up or changed.
        #[arg(long)]
        dry_run: bool,
    },
    /// Whether e4mc is installed, enabled and for the loader and Minecraft version of the
    /// instance. Offline it only reads the disk.
    Status {
        /// Id, name or id prefix of the instance.
        instance: String,
    },
    /// The e4mc link of the running game, read from its log, and the code for friends: the same
    /// domain and, if the world has mods that they need too, those mods. Empty until the world is
    /// opened to LAN.
    Link {
        /// Id, name or id prefix of the instance.
        instance: String,
        /// Seconds to keep waiting for the link while the game runs (0 = answer now).
        #[arg(long, default_value_t = 0)]
        wait: u64,
    },
    /// Join a friend's world with the code they sent: ask the world for its version, choose the
    /// instance that fits and open the game in that world. If something is missing it only says
    /// what. Only e4mc addresses are accepted, and no mod is ever installed.
    Join {
        /// What the friend sent, in quotes: "word-word.cl.e4mc.link", or the same with the mods
        /// that the world needs behind it.
        code: String,
        /// If no instance fits, create one with the version and loader of the world.
        #[arg(long)]
        prepare: bool,
        /// Open the game even if mods are missing or there is no Microsoft account.
        #[arg(long)]
        anyway: bool,
        /// Only show what it would do: nothing is created or opened.
        #[arg(long)]
        dry_run: bool,
    },
    /// Disable e4mc in the instance (`.disabled`, nothing deleted). An open game keeps e4mc and
    /// its link until it is closed.
    Off {
        /// Id, name or id prefix of the instance.
        instance: String,
    },
}

#[derive(Subcommand)]
enum BedrockCmd {
    /// Bedrock engines: which ones work on this system and which are installed.
    Engines,
    /// Game versions an engine lets you pick (empty if it does not).
    Versions {
        /// `windows_store`, `bedrock_on_linux`, `blockintosh` or `mcpelauncher`.
        engine: String,
    },
    /// Install an engine that Shard downloads and verifies (BedrockOnLinux, Blockintosh).
    Install { engine: String },
    /// Sign BedrockOnLinux in to Xbox Live (Realms, servers, friends, Marketplace). It opens
    /// BedrockOnLinux's own Microsoft window and waits until you finish or close it.
    Login,
}

#[derive(Subcommand)]
enum LoaderCmd {
    /// Versions of a loader for a Minecraft version.
    Versions { loader: String, mc: String },
}

#[derive(Subcommand)]
enum InstanceCmd {
    /// Instances, most recently played first.
    List {
        /// Only the instances of this edition: java, bedrock or horizon.
        #[arg(long)]
        edition: Option<String>,
    },
    /// Create an instance (Java, Bedrock or Horizon).
    Create {
        /// Name of the new instance; its id comes from it.
        name: String,
        /// java (default), bedrock or horizon.
        #[arg(long)]
        edition: Option<String>,
        /// Minecraft version (Java).
        #[arg(long)]
        mc: Option<String>,
        /// Java loader (defaults to vanilla).
        #[arg(long)]
        loader: Option<String>,
        /// Java loader version, e.g. "0.16.9" (defaults to the newest stable).
        #[arg(long)]
        loader_version: Option<String>,
        /// Bedrock engine (`shard engines status`); defaults to the system one.
        #[arg(long)]
        engine: Option<String>,
        /// Alias of `--edition bedrock --engine <engine>`.
        #[arg(long, conflicts_with_all = ["mc", "loader", "loader_version", "engine"])]
        bedrock: Option<String>,
        /// Bedrock: the game build (defaults to whatever the engine has). Horizon: `latest` or a
        /// tag.
        #[arg(long)]
        build: Option<String>,
        /// Horizon: show what would be downloaded, without creating anything.
        #[arg(long)]
        dry_run: bool,
    },
    /// One instance with its settings.
    Show { instance: String },
    /// Change one of the instance settings: name, memory, JVM args, window size, full screen,
    /// Java, dev console, Minecraft version or loader (`default` goes back to the global value).
    Set {
        instance: String,
        /// Setting to change.
        key: InstanceKey,
        /// New value, or `default`. memory-mb: MB, at least 512, e.g. 4096. jvm-args:
        /// space-separated, e.g. "-XX:+UseG1GC". width, height: pixels. fullscreen,
        /// dev-console: true or false. java-path: path of the java binary. mc: Minecraft
        /// version. loader: vanilla, fabric, quilt, forge or neoforge (resets loader-version).
        // Only for `jvm-args`: see `flag_as_setting`.
        #[arg(allow_hyphen_values = true)]
        value: String,
    },
    /// Move the loader to the latest stable (with a backup first). The loader version is pinned
    /// from the first launch: a new stable only arrives this way.
    UpdateLoader {
        instance: String,
        /// Show which version it would move to, without a backup or changes.
        #[arg(long)]
        dry_run: bool,
    },
    /// Move the instance to a newer Minecraft with everything in it: its modpack, the mods you
    /// added and the settings nobody changed (with a backup first). Mods without a version for it
    /// stop the upgrade, unless you turn them off.
    Upgrade {
        instance: String,
        /// Minecraft version to move to (defaults to the newest one its loader has).
        #[arg(long)]
        mc: Option<String>,
        /// Show what would happen to each file, without changing the instance.
        #[arg(long)]
        dry_run: bool,
        /// Go on without the mods that have no version: they stay, turned off, and the next
        /// upgrade turns them on again when there is one.
        #[arg(long)]
        turn_off_missing: bool,
        /// Only if the plan is still this one: the `id` that `--dry-run` gave.
        #[arg(long)]
        plan: Option<String>,
    },
    /// Send the instance to the trash (30 days).
    Delete { instance: String },
    /// Instances in the trash.
    Trash,
    /// Bring an instance back from the trash (with a new id if its old one is taken).
    Restore { trash_id: String },
    /// Permanently delete an instance from the trash.
    Purge { trash_id: String },
    /// Close the running game of an instance, also one opened by another Shard process (the
    /// app, `launch --detach`). Asks it to save and close, which can take a minute, and
    /// force-closes it if it is still open after 60 s. It does not see Bedrock games: only the
    /// Shard process that opened one with BedrockOnLinux (the app, an MCP server) can stop it.
    Stop { instance: String },
    /// Copy an instance into a new one with its own id: game folder (worlds, mods, config),
    /// content and settings, without its backups or play time. The game must be closed.
    Duplicate {
        instance: String,
        /// Name of the copy (defaults to "<name> (copia)"); its id comes from it, with -2, -3...
        /// if taken.
        #[arg(long)]
        name: Option<String>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum InstanceKey {
    Name,
    MemoryMb,
    JvmArgs,
    Width,
    Height,
    Fullscreen,
    JavaPath,
    DevConsole,
    Mc,
    Loader,
    LoaderVersion,
}

#[derive(clap::Args)]
struct LaunchArgs {
    /// Without an instance, `--edition` opens the most recently played one of that edition.
    #[arg(required_unless_present = "edition")]
    instance: Option<String>,
    /// java, bedrock or horizon.
    #[arg(long)]
    edition: Option<String>,
    /// Account to play with instead of the usual one (not with Bedrock).
    #[arg(long)]
    account: Option<String>,
    /// Join a server directly (host[:port]; not with Bedrock).
    #[arg(long)]
    server: Option<String>,
    /// Check the hash of every file before launching.
    #[arg(long)]
    verify: bool,
    /// Only install and show the command (with the token hidden).
    #[arg(long)]
    print: bool,
    /// Return as soon as the game starts.
    #[arg(long)]
    detach: bool,
}

#[derive(Subcommand)]
enum SettingsCmd {
    /// Global settings of the launcher.
    Show,
    /// Change a setting.
    Set {
        /// Setting to change.
        key: SettingKey,
        /// New value. language: de, en, es, fr, it, pl, pt, ru or none (the one of the system).
        /// close-behavior: ask, tray or quit. allow-multiple-games, check-updates: true or false.
        /// default-memory-mb: at least 512. max-concurrent-downloads: 1 to 64. update-channel:
        /// stable or beta (beta also offers pre-releases).
        value: String,
    },
    /// Save the CurseForge API key in the keyring (read from stdin).
    SetCurseforgeKey,
    /// Delete the CurseForge API key from the keyring.
    ClearCurseforgeKey,
}

#[derive(Clone, Copy, ValueEnum)]
enum SettingKey {
    /// Obsolete: accepted so scripts do not break; the SISU sign-in does not use it.
    MsaClientId,
    Language,
    CloseBehavior,
    AllowMultipleGames,
    DefaultMemoryMb,
    MaxConcurrentDownloads,
    CheckUpdates,
    UpdateChannel,
}

#[derive(Subcommand)]
enum AccountCmd {
    List,
    /// Sign in with Microsoft (device code).
    Login,
    /// Add an offline account.
    AddOffline {
        name: String,
    },
    /// Add a Shard account (community Yggdrasil); the password goes in SHARD_TEST_PASSWORD.
    AddShard {
        username: String,
    },
    /// Change the active account.
    Use {
        account: String,
    },
    Remove {
        account: String,
    },
    /// Renew the session of a Microsoft account.
    Refresh {
        account: Option<String>,
    },
    /// Profile, skins and capes.
    Profile {
        account: Option<String>,
    },
}

#[derive(Subcommand)]
enum SkinCmd {
    /// Use a skin from a public URL.
    SetUrl {
        url: String,
        #[arg(long)]
        slim: bool,
        #[arg(long)]
        account: Option<String>,
    },
    /// Upload a PNG skin.
    Upload {
        file: PathBuf,
        #[arg(long)]
        slim: bool,
        #[arg(long)]
        account: Option<String>,
    },
    /// Reset to the default skin.
    Reset {
        #[arg(long)]
        account: Option<String>,
    },
}

#[derive(Subcommand)]
enum CapeCmd {
    Use {
        cape_id: String,
        #[arg(long)]
        account: Option<String>,
    },
    Hide {
        #[arg(long)]
        account: Option<String>,
    },
}

/// The commands run on a thread of their own: Windows gives the main one 1 MB, and the deepest
/// commands of a debug build do not fit there. 8 MB is what Linux and macOS give.
fn main() -> ExitCode {
    std::thread::Builder::new()
        .name("shard".into())
        .stack_size(8 * 1024 * 1024)
        .spawn(start)
        .expect("a thread for the command")
        .join()
        // The panic is already on stderr.
        .unwrap_or(ExitCode::from(101))
}

#[tokio::main]
async fn start() -> ExitCode {
    // Hidden modes that the core itself starts: the log relay of `launch --detach`
    // and the supervisor of an own server.
    let mut argv = std::env::args_os().skip(1);
    match argv.next() {
        Some(a) if a == lcore::launch::LOG_RELAY_ARG => {
            let Some(log) = argv.next() else {
                return ExitCode::FAILURE;
            };
            return match lcore::launch::run_log_relay(std::path::Path::new(&log)) {
                Ok(()) => ExitCode::SUCCESS,
                Err(_) => ExitCode::FAILURE,
            };
        }
        Some(a) if a == lcore::hosting::HOST_RUN_ARG => {
            let code = lcore::hosting::run_host_supervisor(argv).await;
            return ExitCode::from(u8::try_from(code).unwrap_or(1));
        }
        _ => {}
    }
    let cli = Cli::parse();
    if let Some(flag) = flag_as_setting(&cli.command) {
        let message = format!(
            "unexpected argument '{flag}' found; to use it as the value, put `--` before it"
        );
        Cli::command()
            .error(ErrorKind::UnknownArgument, message)
            .exit();
    }
    // An MCP client that closes its pipes does not cut the tools that are still running.
    #[cfg(unix)]
    if let Command::Mcp = cli.command {
        // SAFETY: ignoring a signal installs no handler.
        unsafe {
            libc::signal(libc::SIGPIPE, libc::SIG_IGN);
        }
    }
    init_tracing(cli.verbose);
    let verbose = cli.verbose > 0;
    let out = Out::new(cli.json);
    // An output that could not be serialized is also a failure of the command.
    let result = run(cli, &out)
        .await
        .and_then(|()| out.take_failure().map_or(Ok(()), Err));
    out.esperar_avisos().await;
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            let code = exit_code(&e);
            if out.json {
                println!("{}", error_json(&e, &out));
            } else {
                eprintln!("error: {e}");
                if verbose {
                    eprintln!("detail: {}", e.detail());
                }
            }
            ExitCode::from(code)
        }
    }
}

/// The value of `instance set` that is a mistyped flag: JVM arguments start with a hyphen, but in
/// the other settings (`name --dry-run`) that is a mistake unless it goes after `--` or is a
/// hyphen alone, as clap does with the rest.
fn flag_as_setting(command: &Command) -> Option<&str> {
    match command {
        Command::Instance(InstanceCmd::Set { key, value, .. })
            if value.len() > 1
                && value.starts_with('-')
                && !matches!(key, InstanceKey::JvmArgs)
                && !std::env::args_os()
                    .skip_while(|a| a != "--")
                    .skip(1)
                    .any(|a| a == value.as_str()) =>
        {
            Some(value)
        }
        _ => None,
    }
}

/// What the CLI error and the MCP error have in common (docs/cli-json.md).
fn error_body(e: &Error) -> serde_json::Value {
    let mut body = serde_json::json!({
        "error": e.kind(),
        "message": e.to_string(),
        "detail": e.detail(),
    });
    if let Some(cause) = e.cause() {
        body["cause"] = serde_json::json!(cause);
    }
    if let Error::AmbiguousInstance { candidates, .. } = e {
        body["candidates"] = serde_json::json!(candidates);
    }
    if let Error::InstanceIdCaseConflict { existing, .. } = e {
        body["existing"] = serde_json::json!(existing);
    }
    body
}

/// The error of a command run with `--json` (docs/cli-json.md).
fn error_json(e: &Error, out: &Out) -> serde_json::Value {
    let mut body = error_body(e);
    body["exit_code"] = serde_json::json!(exit_code(e));
    if let Some(backup) = out.take_backup() {
        body["backup"] = serde_json::json!(backup);
    }
    let warnings = out.take_warnings();
    if !warnings.is_empty() {
        body["warnings"] = serde_json::json!(warnings);
    }
    body
}

/// Exit code by error class (docs/cli-json.md). The `match` is exhaustive on purpose:
/// a new error forces you to choose its class.
fn exit_code(e: &Error) -> u8 {
    match e {
        Error::Io { .. } | Error::Json { .. } | Error::UpdateRejected(_) => 1,
        Error::InvalidInput(_) | Error::AlreadyExists(_) | Error::InvalidPath(_) => 2,
        Error::InstanceNotFound(_)
        | Error::NoInstanceOfEdition(_)
        | Error::AccountNotFound(_)
        | Error::VersionNotFound(_)
        | Error::ServerNotFound(_) => 3,
        Error::AmbiguousInstance { .. } => 4,
        Error::HorizonPrepareFailed(_) => 1,
        Error::Network(_)
        | Error::ProgramNetwork(_)
        | Error::HttpStatus { .. }
        | Error::Offline { .. }
        | Error::HashMismatch { .. }
        | Error::JavaDownloadFailed { .. }
        | Error::SignatureInvalid { .. } => 5,
        Error::Invite(e) => match e {
            InviteError::Damaged | InviteError::NotE4mc(_) => 2,
            InviteError::Unreachable(_) => 5,
            InviteError::WorldClosed | InviteError::UnknownVersion(_) => 7,
        },
        Error::Auth(_) | Error::CurseForgeKeyMissing | Error::Secrets(_) => 6,
        Error::GameAlreadyRunning
        | Error::InstanceRunning(_)
        | Error::JavaRequired { .. }
        | Error::HorizonIncompatible(_)
        | Error::InstanceIdCaseConflict { .. }
        | Error::ImportRunning
        | Error::UpgradeChanged(_)
        | Error::LanUnsupported { .. }
        | Error::ConsentRequired(_)
        | Error::ServerRunning(_)
        | Error::ServerNotRunning(_) => 7,
    }
}

fn init_tracing(verbose: u8) {
    let level = match verbose {
        0 => "warn",
        1 => "info,lcore=debug",
        _ => "debug",
    };
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(level));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        // With stderr closed, saying there that the log cannot be written would be a panic.
        .log_internal_errors(false)
        .init();
}

async fn run(cli: Cli, out: &Out) -> Result<()> {
    // It does not need the data directory.
    if let Command::Skill(cmd) = &cli.command {
        return skill(out, cmd);
    }
    let core = Core::open(Options {
        data_dir: cli.data_dir,
        offline: cli.offline,
        ..Options::default()
    })
    .await?;
    // The MCP uses stdout and has nowhere to print task warnings.
    if let Command::Mcp = cli.command {
        return mcp::serve(core).await;
    }
    out.vigilar_avisos(&core);
    // On Windows the main thread has 1 MB of stack: installing content nearly filled it.
    Box::pin(execute(&core, out, cli.command)).await
}

/// What the commands and the MCP tools say with a damaged `settings.json`. A server that was
/// already open keeps the settings it had, so it does not say which ones are in use.
async fn damaged_settings_warning(core: &Core) -> Option<String> {
    let e = core.damaged_settings().await?;
    Some(format!(
        "settings.json cannot be read, so what it says is not in use and no setting can be \
         changed until you fix or delete that file: {e}"
    ))
}

/// Runs a command with the core already open. The CLI calls it from `run` and the MCP from
/// `run_command` (with `Out::capturing`), so both do exactly the same thing.
async fn execute(core: &Core, out: &Out, command: Command) -> Result<()> {
    if let Some(w) = damaged_settings_warning(core).await {
        out.warn(w);
    }
    match command {
        Command::Paths => {
            let p = core.paths();
            out.value(
                &serde_json::json!({
                    "root": p.root(),
                    "settings": p.settings_file(),
                    "accounts": p.accounts_file(),
                    "instances": p.instances_dir(),
                }),
                || println!("{}", p.root().display()),
            );
        }
        Command::Settings(SettingsCmd::Show) => {
            let s = core.settings().await;
            out.value(&s, || print_settings(&s));
        }
        Command::Settings(SettingsCmd::Set { key, value }) => {
            let parsed = parse_setting(key, &value)?;
            let s = core.update_settings(|s| parsed(s)).await?;
            out.value(&s, || println!("Saved."));
        }
        Command::Settings(SettingsCmd::SetCurseforgeKey) => {
            // The key is read only from stdin: never from argv, and it is never shown.
            if std::io::IsTerminal::is_terminal(&std::io::stdin()) {
                eprint!("Paste the CurseForge API key and press Enter: ");
            }
            let mut key = String::new();
            std::io::stdin()
                .read_line(&mut key)
                .map_err(|e| Error::InvalidInput(format!("could not read stdin: {e}")))?;
            core.set_curseforge_key(&key).await?;
            out.value(&serde_json::json!({ "saved": true }), || {
                println!("CurseForge key saved.")
            });
        }
        Command::Settings(SettingsCmd::ClearCurseforgeKey) => {
            core.clear_curseforge_key().await?;
            out.value(&serde_json::json!({ "cleared": true }), || {
                println!("CurseForge key deleted.")
            });
        }
        Command::Skill(cmd) => skill(out, &cmd)?,
        Command::Mcp => {
            return Err(Error::InvalidInput(
                "the MCP server cannot be started from a command".into(),
            ));
        }
        Command::Account(cmd) => account(core, out, cmd).await?,
        Command::Skin(cmd) => {
            let profile = match cmd {
                SkinCmd::SetUrl { url, slim, account } => {
                    core.set_skin_url(account.as_deref(), &url, variant(slim))
                        .await?
                }
                SkinCmd::Upload {
                    file,
                    slim,
                    account,
                } => {
                    core.upload_skin(account.as_deref(), &file, variant(slim))
                        .await?
                }
                SkinCmd::Reset { account } => core.reset_skin(account.as_deref()).await?,
            };
            out.value(&profile, || print_profile(&profile));
        }
        Command::Cape(cmd) => {
            let profile = match cmd {
                CapeCmd::Use { cape_id, account } => {
                    core.show_cape(account.as_deref(), &cape_id).await?
                }
                CapeCmd::Hide { account } => core.hide_cape(account.as_deref()).await?,
            };
            out.value(&profile, || print_profile(&profile));
        }
        Command::Version(cmd) => version(core, out, cmd).await?,
        Command::Loader(LoaderCmd::Versions { loader, mc }) => {
            let kind = LoaderKind::parse_or_err(&loader)?;
            let list = core.loader_versions(kind, &mc).await?;
            out.value(&list, || {
                for v in &list {
                    let mark = if v.stable { "" } else { " (unstable)" };
                    println!("{}{mark}", v.version);
                }
            });
        }
        Command::Instance(cmd) => instance(core, out, cmd).await?,
        Command::Launch(args) => launch(core, out, args).await?,
        Command::Horizon(cmd) => horizon(core, out, cmd).await?,
        Command::Bedrock(cmd) => bedrock(core, out, cmd).await?,
        Command::Engines(cmd) => engines(core, out, cmd).await?,
        Command::Lan(cmd) => lan(core, out, cmd).await?,
        Command::Host(cmd) => host(core, out, cmd).await?,
        Command::Update {
            current,
            channel,
            install,
        } => {
            let current = current.unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned());
            let package = lcore::update::Package::detect();
            let channel = match channel.as_deref() {
                Some(c) => UpdateChannel::parse(c)
                    .ok_or_else(|| Error::InvalidInput(format!("unknown channel: {c}")))?,
                None => core.settings().await.update_channel,
            };
            let info = core.check_update_on(channel, &current, &package).await?;
            if install && let Some(i) = &info {
                let progress = spawn_progress(core, out.json);
                let result = core.install_update(i).await;
                progress.abort();
                let path = result?;
                out.value(
                    &serde_json::json!({ "installed": i.version, "path": path }),
                    || {
                        eprintln!();
                        println!("Installed {} at {}.", i.version, path.display());
                    },
                );
                return Ok(());
            }
            out.value(&info, || match &info {
                None => println!("Shard {current} is the latest version."),
                Some(i) => {
                    println!(
                        "A new version is available: {} (you have {current}).",
                        texto_seguro(&i.version)
                    );
                    if let Some(notes) = &i.notes {
                        println!("{}", texto_seguro(notes));
                    }
                    println!("Download: {}", texto_seguro(i.download_url()));
                    if let Some(command) = i.install_command() {
                        println!("Then, in the folder where it is: {command}");
                    }
                }
            });
        }
        Command::Content(cmd) => content(core, out, cmd).await?,
        Command::Modpack(ModpackCmd::Install {
            source,
            name,
            dry_run: true,
        }) => {
            let p = core.content().preview_modpack(&source, name).await?;
            out.value(&p, || {
                println!(
                    "Would create '{}' ({} {} {}) with {} files:",
                    p.name,
                    p.game.mc,
                    p.game.loader.as_str(),
                    p.game.loader_version.as_deref().unwrap_or(""),
                    p.files_total
                );
                for f in &p.files {
                    println!("  {f}");
                }
                for w in &p.warnings {
                    eprintln!("warning: {w}");
                }
            });
        }
        Command::Modpack(ModpackCmd::Install {
            source,
            name,
            dry_run: false,
        }) => {
            let progress = spawn_progress(core, out.json);
            let result = core.install_modpack(&source, name).await;
            progress.abort();
            let result = result?;
            out.value(&result, || {
                eprintln!();
                let i = &result.instance;
                println!(
                    "Instance {} created ({} {} {}): {} files downloaded, {} from overrides.",
                    i.id,
                    i.game.mc,
                    i.game.loader.as_str(),
                    i.game.loader_version.as_deref().unwrap_or(""),
                    result.files_downloaded,
                    result.overrides_extracted
                );
                for w in &result.warnings {
                    eprintln!("warning: {w}");
                }
                println!(
                    "Install the game and the loader with `shard launch {} --print`.",
                    i.id
                );
            });
        }
        Command::Java(cmd) => java(core, out, cmd).await?,
        Command::Backup(cmd) => backup(core, out, cmd).await?,
        Command::World(cmd) => world(core, out, cmd).await?,
        Command::Datapack(cmd) => datapack(core, out, cmd).await?,
        Command::Screenshot(ScreenshotCmd::List { instance }) => {
            let id = core.find_instance(&instance).await?.id;
            let list = core.list_screenshots(&id).await?;
            out.value(&list, || {
                if list.is_empty() {
                    println!("No screenshots.");
                }
                for s in &list {
                    fila!(
                        "{}  {:>9}  {}",
                        s.modified
                            .map_or_else(|| "-".into(), |t| format!("{} UTC", fmt_utc(t))),
                        fmt_bytes(s.size),
                        s.file
                    );
                }
            });
        }
        Command::Logs {
            instance,
            tail,
            crash,
        } => {
            let id = core.find_instance(&instance).await?.id;
            let source = if crash {
                LogSource::Crash
            } else {
                LogSource::Latest
            };
            let log = core.read_log(&id, source, tail).await?;
            if log.path.is_none() {
                out.warn(if crash {
                    "the instance has no crash reports".to_owned()
                } else {
                    "the instance has no log yet (has it ever been launched?)".to_owned()
                });
            }
            out.value(&log, || {
                for line in &log.lines {
                    println!("{line}");
                }
            });
        }
        Command::Doctor {
            instance,
            auto: true,
            dry_run,
            ..
        } => doctor_auto(core, out, &instance, dry_run).await?,
        Command::Doctor {
            instance,
            undo: true,
            ..
        } => {
            let inst = core.find_instance(&instance).await?;
            let report = core.undo_doctor_fix(&inst.id).await?;
            out.value(&report, || {
                println!(
                    "Restored backup {} of '{}': the mods and settings are back to how they were before the fix; the worlds are untouched.",
                    report.backup_id, inst.name
                )
            });
        }
        Command::Doctor {
            instance,
            bisect: true,
            timeout,
            ..
        } => doctor_bisect(core, out, &instance, timeout).await?,
        Command::Doctor {
            instance,
            identify: true,
            ..
        } => doctor_identify(core, out, &instance).await?,
        Command::Doctor { instance, fix, .. } => {
            doctor(core, out, &instance, fix.as_deref()).await?
        }
        Command::Servers(cmd) => servers(core, out, cmd, core.http().is_offline()).await?,
        Command::Import(ImportCmd::DotMinecraft {
            path,
            name,
            version,
            loader,
            sections,
            dry_run,
        }) => {
            let sections = sections
                .iter()
                .map(|s| {
                    Section::parse(s)
                        .ok_or_else(|| Error::InvalidInput(format!("unknown section: {s}")))
                })
                .collect::<Result<Vec<_>>>()?;
            let opts = DotMinecraftImport {
                source: path.unwrap_or_else(default_dot_minecraft),
                name,
                mc_version: version,
                loader: loader
                    .as_deref()
                    .map(LoaderKind::parse_or_err)
                    .transpose()?,
                sections,
                once: false,
                dry_run,
            };
            let progress = (!out.json && !dry_run).then(|| spawn_progress(core, false));
            let report = core.import_dot_minecraft(&opts).await;
            if let Some(task) = progress {
                task.abort();
                eprintln!();
            }
            let report = report?;
            out.value(&report, || print_dot_minecraft(&report, dry_run));
        }
        Command::Import(ImportCmd::Prism {
            path,
            instance,
            dry_run,
            force,
        }) => {
            let source = match path {
                Some(path) => path,
                None => only_root(
                    lcore::import::prism::detect_roots(),
                    "Prism Launcher, PolyMC or MultiMC",
                )?,
            };
            let opts = PrismImport {
                source,
                instances: instance,
                dry_run,
                force,
            };
            finish_import(core, out, dry_run, core.import_prism(&opts)).await?;
        }
        Command::Import(ImportCmd::Atlauncher {
            path,
            instance,
            dry_run,
            force,
        }) => {
            let source = match path {
                Some(path) => path,
                None => only_root(lcore::import::atlauncher::detect_roots(), "ATLauncher")?,
            };
            let opts = PrismImport {
                source,
                instances: instance,
                dry_run,
                force,
            };
            finish_import(core, out, dry_run, core.import_atlauncher(&opts)).await?;
        }
        Command::Import(ImportCmd::Curseforge {
            path,
            instance,
            dry_run,
            force,
        }) => {
            let source = match path {
                Some(path) => path,
                None => only_root(lcore::import::curseforge::detect_roots(), "CurseForge")?,
            };
            let opts = PrismImport {
                source,
                instances: instance,
                dry_run,
                force,
            };
            finish_import(core, out, dry_run, core.import_curseforge(&opts)).await?;
        }
        Command::Import(ImportCmd::ModrinthApp {
            path,
            instance,
            dry_run,
            force,
        }) => {
            let source = match path {
                Some(path) => path,
                None => only_root(lcore::import::modrinth::detect_roots(), "Modrinth App")?,
            };
            let opts = PrismImport {
                source,
                instances: instance,
                dry_run,
                force,
            };
            finish_import(core, out, dry_run, core.import_modrinth_app(&opts)).await?;
        }
        Command::Import(ImportCmd::Roxy {
            source,
            dry_run,
            include_trash,
            skip_backups,
            skip_logs,
            force,
            no_link,
        }) => {
            let mut opts = RoxyImportOptions {
                dry_run,
                include_trash,
                skip_backups,
                skip_logs,
                force,
                link_shared: !no_link,
                ..RoxyImportOptions::default()
            };
            if let Some(source) = source {
                opts.source_root = source;
            }
            let progress = (!out.json && !dry_run).then(|| spawn_progress(core, false));
            let report = core.import_roxy(&opts).await;
            if let Some(task) = progress {
                task.abort();
                eprintln!();
            }
            let mut report = report?;
            let Some(e) = report.failed.take() else {
                out.value(&report, || print_import(&report, dry_run));
                return Ok(());
            };
            // What did come in, and what was left out of it, is only said now: the next import
            // skips it.
            if out.json {
                warn_import(&report, out);
            } else {
                print_import(&report, dry_run);
            }
            return Err(e);
        }
    }
    Ok(())
}

/// An explicit `--mc` / `--loader` takes priority over those of the instance.
async fn mc_and_loader(
    core: &Core,
    instance: Option<&str>,
    mc: Option<String>,
    loader: Option<&str>,
) -> Result<(Option<String>, Option<LoaderKind>)> {
    let mut mc_out = mc;
    let mut loader_out = loader.map(LoaderKind::parse_or_err).transpose()?;
    if let Some(q) = instance {
        let inst = core.find_instance(q).await?;
        mc_out = mc_out.or(Some(inst.game.mc));
        loader_out = loader_out.or(Some(inst.game.loader));
    }
    Ok((mc_out, loader_out))
}

/// `--source`, o la de la instancia (`Source::default_for`), o Modrinth.
async fn content_source(
    core: &Core,
    source: Option<SourceArg>,
    instance: Option<&str>,
) -> Result<Source> {
    Ok(match (source, instance) {
        (Some(s), _) => s.into(),
        (None, Some(q)) => Source::default_for(core.find_instance(q).await?.game.loader),
        (None, None) => Source::Modrinth,
    })
}

async fn content(core: &Core, out: &Out, cmd: ContentCmd) -> Result<()> {
    match cmd {
        ContentCmd::Search {
            text,
            kind,
            mc,
            loader,
            instance,
            edition,
            source,
            sort,
            limit,
            offset,
        } => {
            if content_edition(core, edition.as_deref(), instance.as_deref(), source).await?
                == Edition::Bedrock
            {
                bedrock_only_curseforge(mc.is_some() || loader.is_some(), source)?;
                let page = core
                    .bedrock_search_content(&BedrockQuery {
                        class: TypeArg::bedrock(kind)?,
                        text,
                        sort: sort.into(),
                        offset,
                        limit,
                    })
                    .await?;
                out.value(&page, || {
                    let hits: Vec<&ProjectHit> = page.items.iter().map(|p| &p.project).collect();
                    print_hits(&hits, page.total, page.offset);
                });
                return Ok(());
            }
            let kind = TypeArg::java(kind)?;
            let source = content_source(core, source, instance.as_deref()).await?;
            let (mc, loader) =
                mc_and_loader(core, instance.as_deref(), mc, loader.as_deref()).await?;
            let query = ContentQuery {
                source,
                kind,
                text,
                mc,
                loader: loader.filter(|_| kind.uses_loader()),
                offset,
                limit,
                sort: sort.into(),
            };
            // The Horizon registry filters by the instance's build.
            let page = if source == Source::Horizon {
                core.content()
                    .search_horizon(&query, instance.as_deref())
                    .await?
            } else {
                core.search_content(&query).await?
            };
            out.value(&page, || {
                let hits: Vec<&ProjectHit> = page.items.iter().collect();
                print_hits(&hits, page.total, page.offset);
            });
        }
        ContentCmd::Versions {
            project,
            instance,
            mc,
            loader,
            edition,
            source,
        } => {
            let versions = if content_edition(core, edition.as_deref(), instance.as_deref(), source)
                .await?
                == Edition::Bedrock
            {
                bedrock_only_curseforge(mc.is_some() || loader.is_some(), source)?;
                core.bedrock_content_versions(&project).await?
            } else {
                let source = content_source(core, source, instance.as_deref()).await?;
                if source == Source::Horizon {
                    core.content()
                        .versions_horizon(&project, instance.as_deref(), mc.as_deref())
                        .await?
                } else {
                    let (mc, loader) =
                        mc_and_loader(core, instance.as_deref(), mc, loader.as_deref()).await?;
                    // The loader only filters mods and modpacks.
                    let loader = match loader {
                        Some(l) => {
                            let p = core.content().project(source, &project).await?;
                            p.kind.is_none_or(|k| k.uses_loader()).then_some(l)
                        }
                        None => None,
                    };
                    core.content_versions(source, &project, mc.as_deref(), loader)
                        .await?
                }
            };
            out.value(&versions, || {
                if versions.is_empty() {
                    println!("No compatible versions.");
                }
                for v in &versions {
                    print_version(v);
                }
            });
        }
        ContentCmd::Install {
            instance,
            projects,
            version,
            dry_run,
            world,
            source,
        } => {
            let projects: Vec<&str> = projects.iter().map(String::as_str).collect();
            if let Some(inst) = bedrock_instance(core, &instance).await? {
                bedrock_only_curseforge(false, source)?;
                let r = core
                    .bedrock_install_content(
                        &inst,
                        &projects,
                        version.as_deref(),
                        world.as_deref(),
                        dry_run,
                    )
                    .await?;
                out.value(&r, || print_bedrock_install(&r));
                return Ok(());
            }
            let source = content_source(core, source, Some(&instance)).await?;
            let progress = spawn_progress(core, out.json || dry_run);
            let result = core
                .content()
                .install_many(
                    &instance,
                    source,
                    &projects,
                    version.as_deref(),
                    world.as_deref(),
                    dry_run,
                )
                .await;
            progress.abort();
            let outcome = result?;
            out.value(&outcome, || print_outcome(&outcome));
        }
        ContentCmd::Import {
            instance,
            file,
            world,
        } => {
            if let Some(inst) = bedrock_instance(core, &instance).await? {
                let report = core
                    .bedrock_import_content(&inst, &file, world.as_deref())
                    .await?;
                out.value(&report, || print_bedrock_import(&report));
            } else {
                if world.is_some() {
                    return Err(Error::InvalidInput(
                        "--world only works with a Bedrock instance".into(),
                    ));
                }
                let item = core.content().add_file(&instance, &file, None).await?;
                out.value(&item, || println!("Imported: {}", item.file));
            }
        }
        ContentCmd::List { instance } => {
            if let Some(inst) = bedrock_instance(core, &instance).await? {
                let list = core.bedrock_list_content(&inst).await?;
                out.value(&list, || {
                    if list.is_empty() {
                        println!("The instance has no content.");
                    }
                    for c in &list {
                        print_bedrock_content(c, &list);
                    }
                });
                return Ok(());
            }
            let list = core.list_content(&instance).await?;
            out.value(&list, || {
                if list.is_empty() {
                    println!("The instance has no content.");
                }
                for c in &list {
                    print_installed(c);
                }
            });
        }
        ContentCmd::Enable {
            instance,
            file,
            world,
        } => {
            if let Some(item) =
                bedrock_set_enabled(core, &instance, &file, world.as_deref(), true).await?
            {
                out.value(&item, || println!("Enabled: {}", item.file));
            } else {
                let item = core.set_content_enabled(&instance, &file, true).await?;
                out.value(&item, || println!("Enabled: {}", item.file));
            }
        }
        ContentCmd::Disable {
            instance,
            file,
            world,
        } => {
            if let Some(item) =
                bedrock_set_enabled(core, &instance, &file, world.as_deref(), false).await?
            {
                out.value(&item, || println!("Disabled: {}", item.file));
            } else {
                let item = core.set_content_enabled(&instance, &file, false).await?;
                out.value(&item, || println!("Disabled: {}", item.file));
            }
        }
        ContentCmd::Remove { instance, file } => {
            if let Some(inst) = bedrock_instance(core, &instance).await? {
                let item = core.bedrock_remove_content(&inst, &file).await?;
                out.value(&item, || println!("Deleted: {}", item.file));
                return Ok(());
            }
            let item = core.remove_content(&instance, &file).await?;
            out.value(&item, || println!("Deleted: {}", item.file));
        }
        ContentCmd::Updates {
            instance,
            apply,
            dry_run,
        } => {
            let inst = core.find_instance(&instance).await?;
            if !apply {
                let updates = core.check_content_updates(&inst.id).await?;
                let none = nothing_to_update(core, &inst, updates.is_empty()).await?;
                out.value(&updates, || {
                    if let Some(text) = none {
                        println!("{text}");
                    }
                    for u in &updates {
                        print_update(u);
                    }
                });
                return Ok(());
            }
            let mut backup = None;
            let report = match core
                .content()
                .apply_updates(&inst.id, dry_run, &mut backup)
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    anotar_actualizacion_a_medias(out, &inst.id, backup);
                    return Err(e);
                }
            };
            let r = &report;
            let none = nothing_to_update(core, &inst, r.updates.is_empty()).await?;
            out.value(r, || {
                if let Some(text) = none {
                    println!("{text}");
                }
                if r.dry_run && !r.updates.is_empty() {
                    println!("Would update (with a backup first):");
                    for u in &r.updates {
                        print_update(u);
                    }
                }
                if let Some(b) = &r.backup {
                    println!("Previous backup: {}", b.id);
                }
                for d in &r.applied {
                    println!(
                        "Updated: {} ({} -> {})",
                        texto_seguro(&d.file),
                        texto_seguro(d.from_version.as_deref().unwrap_or("?")),
                        texto_seguro(&d.to_version)
                    );
                }
                for i in &r.dependencies {
                    println!("Installed: {} (dependency)", texto_seguro(&i.file));
                }
                for w in &r.warnings {
                    eprintln!("warning: {}", texto_seguro(w));
                }
            });
        }
        ContentCmd::Identify { instance } => {
            let report = core.identify_content(&instance).await?;
            out.value(&report, || {
                for i in &report.identified {
                    fila!(
                        "{:<40} {} {}",
                        texto_seguro(&i.file),
                        texto_seguro(&i.project_name),
                        texto_seguro(&i.version_number)
                    );
                }
                println!(
                    "{} identified, {} unidentified.",
                    report.identified.len(),
                    report.unmatched.len()
                );
            });
        }
    }
    Ok(())
}

/// What `content updates` says if there is nothing to update: like the app, it does not vouch for
/// the files that `check_content_updates` does not look at.
async fn nothing_to_update(
    core: &Core,
    inst: &Instance,
    none: bool,
) -> Result<Option<&'static str>> {
    if !none {
        return Ok(None);
    }
    if inst.game.loader == LoaderKind::Bedrock {
        return Ok(Some("Bedrock content is not checked for updates."));
    }
    let list = core.list_content(&inst.id).await?;
    let any = |s: Source| list.iter().any(|c| c.source == s.as_str() && !c.is_dir);
    Ok(Some(if list.is_empty() {
        "The instance has no content."
    } else if !any(Source::Modrinth) && !any(Source::Horizon) {
        "These files are not checked for updates."
    } else if any(Source::CurseForge) {
        "No updates on Modrinth."
    } else {
        "No updates."
    }))
}

/// Edition of `content search|versions`: `--edition`, or that of `--instance`; Java if there
/// is none. If the two disagree on whether it is Bedrock, `invalid_input`. Horizon also needs
/// its registry or one of its instances: without them the search would go to Modrinth.
async fn content_edition(
    core: &Core,
    edition: Option<&str>,
    instance: Option<&str>,
    source: Option<SourceArg>,
) -> Result<Edition> {
    let explicit = edition.map(parse_edition).transpose()?;
    let of_instance = match instance {
        Some(q) => Some(core.find_instance(q).await?.game.loader.edition()),
        None => None,
    };
    match (explicit, of_instance) {
        (Some(e), Some(i)) if (e == Edition::Bedrock) != (i == Edition::Bedrock) => {
            Err(Error::InvalidInput(format!(
                "--edition {} does not match the instance, which is {}.",
                e.as_str(),
                i.as_str()
            )))
        }
        (Some(Edition::Horizon), i)
            if i != Some(Edition::Horizon) && !matches!(source, Some(SourceArg::Horizon)) =>
        {
            Err(Error::InvalidInput(
                "--edition horizon needs --source horizon or the --instance of a Horizon instance."
                    .into(),
            ))
        }
        (Some(e), _) | (None, Some(e)) => Ok(e),
        (None, None) => Ok(Edition::Java),
    }
}

/// Bedrock content comes only from CurseForge, with no Minecraft version or loader.
fn bedrock_only_curseforge(mc_or_loader: bool, source: Option<SourceArg>) -> Result<()> {
    if mc_or_loader {
        return Err(Error::InvalidInput(
            "--mc and --loader do not apply to Bedrock content.".into(),
        ));
    }
    let otra = match source {
        Some(SourceArg::Modrinth) => "modrinth",
        Some(SourceArg::Horizon) => "horizon",
        Some(SourceArg::Curseforge) | None => return Ok(()),
    };
    Err(Error::InvalidInput(format!(
        "Bedrock content comes only from CurseForge: drop --source {otra}."
    )))
}

fn print_hits(hits: &[&ProjectHit], total: u32, offset: u32) {
    if hits.is_empty() {
        println!("No results.");
    }
    for h in hits {
        fila!(
            "{:<10} {:<28} {:>10} downloads  {} — {}",
            texto_seguro(&h.id),
            texto_seguro(&h.slug),
            h.downloads,
            texto_seguro(&h.title),
            truncate(&texto_seguro(&h.description), 70)
        );
    }
    println!("{} of {} (from {})", hits.len(), total, offset);
}

fn print_bedrock_install(r: &BedrockInstall) {
    for p in &r.projects {
        let verb = if r.dry_run {
            "Would install"
        } else {
            "Downloaded"
        };
        println!(
            "{verb}: {} {} ({})",
            texto_seguro(&p.project_name),
            texto_seguro(&p.version_number),
            texto_seguro(&p.filename)
        );
        print_bedrock_import(&p.report);
    }
    for w in &r.warnings {
        eprintln!("Warning: {}", texto_seguro(w));
    }
}

/// The instance, if it is a Bedrock one: its content goes by a different path than Java's.
async fn bedrock_instance(core: &Core, query: &str) -> Result<Option<Instance>> {
    let inst = core.find_instance(query).await?;
    Ok((inst.game.loader == LoaderKind::Bedrock).then_some(inst))
}

/// The instance, for the commands that only look at its `game/` folder: Bedrock does not use it, so
/// there they would find nothing and say that all is well. `why` completes the error.
async fn not_bedrock(core: &Core, query: &str, why: &str) -> Result<Instance> {
    let inst = core.find_instance(query).await?;
    if inst.game.loader == LoaderKind::Bedrock {
        return Err(Error::InvalidInput(format!(
            "{} is a Bedrock instance: {why}",
            inst.id
        )));
    }
    Ok(inst)
}

const NO_BEDROCK_BACKUPS: &str = "its worlds and packs live in the engine's folder, which Shard \
                                  does not back up";
const NO_BEDROCK_WORLDS: &str = "these commands only know Java worlds; `shard content list` shows \
                                 the Bedrock ones";
const NO_BEDROCK_DOCTOR: &str = "the Doctor does not check Bedrock";

/// `content enable|disable` of a Bedrock instance (`None` if it is not one).
async fn bedrock_set_enabled(
    core: &Core,
    instance: &str,
    file: &str,
    world: Option<&str>,
    enabled: bool,
) -> Result<Option<lcore::bedrock::content::BedrockContent>> {
    let Some(inst) = bedrock_instance(core, instance).await? else {
        if world.is_some() {
            return Err(Error::InvalidInput(
                "--world only works with a Bedrock instance".into(),
            ));
        }
        return Ok(None);
    };
    let Some(world) = world else {
        return Err(Error::InvalidInput(
            "On Bedrock packs are enabled per world: pass one with --world.".into(),
        ));
    };
    core.bedrock_set_content_enabled(&inst, file, world, enabled)
        .await
        .map(Some)
}

fn print_bedrock_import(r: &lcore::bedrock::content::ImportReport) {
    for i in &r.installed {
        let version = i
            .version
            .as_deref()
            .map(|v| format!(" {}", texto_seguro(v)))
            .unwrap_or_default();
        println!(
            "Installed: {}{version} -> {}",
            texto_seguro(&i.name),
            texto_seguro(&i.file)
        );
    }
    for s in &r.skipped {
        println!(
            "Skipped: {} ({})",
            texto_seguro(&s.name),
            texto_seguro(&s.reason)
        );
    }
    if let Some(w) = &r.world {
        for a in &r.activated {
            println!("Enabled in {}: {}", texto_seguro(w), texto_seguro(a));
        }
    }
}

fn print_bedrock_content(
    c: &lcore::bedrock::content::BedrockContent,
    all: &[lcore::bedrock::content::BedrockContent],
) {
    let kind = serde_json::to_value(c.kind)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default();
    let mut extra = String::new();
    if c.marketplace {
        extra.push_str("  (Marketplace)");
    }
    if let Some(worlds) = c.worlds.as_ref().filter(|w| !w.is_empty()) {
        let names: Vec<&str> = worlds
            .iter()
            .map(|id| {
                all.iter()
                    .find(|w| &w.file == id)
                    .map_or(id.as_str(), |w| w.name.as_str())
            })
            .collect();
        extra.push_str(&format!(
            "  enabled in: {}",
            texto_seguro(&names.join(", "))
        ));
    }
    let version = c
        .version
        .as_deref()
        .map(|v| format!(" {}", texto_seguro(v)))
        .unwrap_or_default();
    fila!(
        "{kind:<14} {}  {}{version}{extra}",
        texto_seguro(&c.file),
        texto_seguro(&c.name)
    );
}

fn truncate(s: &str, max: usize) -> String {
    let line = s.lines().next().unwrap_or("");
    if line.chars().count() <= max {
        line.to_owned()
    } else {
        let cut: String = line.chars().take(max.saturating_sub(1)).collect();
        format!("{cut}…")
    }
}

fn print_version(v: &ContentVersion) {
    let mc = v
        .mc_versions
        .iter()
        .take(3)
        .cloned()
        .collect::<Vec<_>>()
        .join(",");
    println!(
        "{:<12} {:<22} {:?} {} [{}]",
        texto_seguro(&v.id),
        texto_seguro(&v.version_number),
        v.release,
        texto_seguro(&mc),
        texto_seguro(&v.loaders.join(","))
    );
}

fn print_outcome(o: &InstallOutcome) {
    eprintln!();
    let verb = if o.dry_run {
        "Would install"
    } else {
        "Installed"
    };
    for i in &o.installed {
        let how = if i.dependency { " (dependency)" } else { "" };
        let present = if i.already_present {
            " (already there)"
        } else {
            ""
        };
        println!(
            "{verb}: {} {} -> {}{how}{present}",
            texto_seguro(&i.project_name),
            texto_seguro(&i.version_number),
            texto_seguro(&i.file)
        );
    }
    for s in &o.skipped {
        println!(
            "Skipped: {} ({})",
            texto_seguro(s.project_name.as_deref().unwrap_or(&s.project_id)),
            texto_seguro(&s.reason)
        );
    }
    for w in &o.warnings {
        eprintln!("warning: {}", texto_seguro(w));
    }
}

fn print_installed(c: &InstalledContent) {
    let state = if c.enabled { "on " } else { "off" };
    fila!(
        "{:<12} {state} {:<10} {}  {} {}",
        c.kind.as_str(),
        c.source,
        texto_seguro(&c.file),
        texto_seguro(c.project_name.as_deref().unwrap_or("")),
        texto_seguro(c.version_number.as_deref().unwrap_or(""))
    );
}

fn print_update(u: &UpdateAvailable) {
    fila!(
        "{:<12} {}  {} -> {}",
        u.kind.as_str(),
        texto_seguro(&u.file),
        texto_seguro(u.current_version.as_deref().unwrap_or("?")),
        texto_seguro(&u.latest.version_number)
    );
}

async fn version(core: &Core, out: &Out, cmd: VersionCmd) -> Result<()> {
    match cmd {
        VersionCmd::List { snapshots, all } => {
            let m = core.version_manifest().await?;
            let list: Vec<_> = m
                .versions
                .iter()
                .filter(|v| all || v.kind == "release" || (snapshots && v.kind == "snapshot"))
                .collect();
            out.value(&list, || {
                println!(
                    "Latest: {} (snapshot {})",
                    m.latest.release, m.latest.snapshot
                );
                for v in &list {
                    println!("{:<24} {}", v.id, v.kind);
                }
            });
        }
        VersionCmd::Install { id, verify } => {
            let progress = spawn_progress(core, out.json);
            let verify = if verify { Verify::Full } else { Verify::Size };
            let installed = core.install_version(&id, verify).await;
            progress.abort();
            let installed = installed?;
            let summary = serde_json::json!({
                "id": installed.version.id,
                "java": installed.version.java_major(),
                "libraries": installed.classpath.len(),
            });
            out.value(&summary, || {
                eprintln!();
                println!(
                    "{} installed ({} libraries, Java {}).",
                    installed.version.id,
                    installed.classpath.len(),
                    installed.version.java_major()
                )
            });
        }
    }
    Ok(())
}

/// The edition from `--edition`; `invalid_input` if it is not one of the three.
fn parse_edition(s: &str) -> Result<Edition> {
    Edition::parse(s).ok_or_else(|| {
        Error::InvalidInput(format!(
            "unknown edition: '{s}' (valid: java, bedrock, horizon)"
        ))
    })
}

/// A value as JSON, to add fields to it before printing.
fn to_json(value: impl Serialize, context: &str) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|e| Error::Json {
        context: context.into(),
        source: e,
    })
}

/// The instance as the CLI and the MCP print it: its JSON plus the edition, which is derived
/// from the loader and is not stored in `instance.json`.
fn instance_json(i: &Instance) -> Result<serde_json::Value> {
    let mut v = serde_json::to_value(i).map_err(|e| Error::Json {
        context: "instance".into(),
        source: e,
    })?;
    v["edition"] = i.game.loader.edition().as_str().into();
    Ok(v)
}

/// Adds up the play time of sessions that ended while the launcher was closed.
async fn count_ended_games(core: &Core, out: &Out) {
    if let Err(e) = core.reconcile_sessions().await {
        out.warn(format!("could not check the running games: {e}"));
    }
}

async fn instance(core: &Core, out: &Out, cmd: InstanceCmd) -> Result<()> {
    match cmd {
        InstanceCmd::List { edition } => {
            let edition = edition.as_deref().map(parse_edition).transpose()?;
            count_ended_games(core, out).await;
            let mut list = core.list_instances().await?;
            for ids in lcore::instance::case_conflicts(&list) {
                out.warn(lcore::instance::case_conflict_warning(&ids));
            }
            for e in core.unreadable_instances().await? {
                out.warn(e.to_string());
            }
            if let Some(e) = edition {
                list.retain(|i| i.game.loader.edition() == e);
            }
            let json = list.iter().map(instance_json).collect::<Result<Vec<_>>>()?;
            out.value(&json, || {
                if list.is_empty() {
                    println!("No instances. Create one with `shard instance create`.");
                }
                for i in &list {
                    fila!(
                        "{:<28} {:<24} {} {} {}",
                        i.id,
                        i.name,
                        i.game.mc,
                        i.game.loader.as_str(),
                        i.game.loader_version.as_deref().unwrap_or("")
                    );
                }
            });
        }
        InstanceCmd::Create {
            name,
            edition,
            mc,
            loader,
            loader_version,
            engine,
            bedrock,
            build,
            dry_run,
        } => {
            let explicit = edition.as_deref().map(parse_edition).transpose()?;
            let loader_edition = loader
                .as_deref()
                .map(LoaderKind::parse_or_err)
                .transpose()?
                .map(|l| l.edition());
            // `--bedrock <motor>` es `--edition bedrock --engine <motor>`.
            let edition = match (explicit, &bedrock) {
                (None, Some(_)) => Edition::Bedrock,
                (Some(e), _) => e,
                // Without `--edition`, `--loader horizon|bedrock` works as always (the Java path).
                (None, None) => Edition::Java,
            };
            if bedrock.is_some() && edition != Edition::Bedrock {
                return Err(Error::InvalidInput(
                    "--bedrock only goes with --edition bedrock".into(),
                ));
            }
            let engine = bedrock.or(engine);
            let other = |what: &str| {
                Error::InvalidInput(format!(
                    "{what} does not go with --edition {}",
                    edition.as_str()
                ))
            };
            match edition {
                Edition::Java => {
                    if explicit.is_some() && loader_edition.is_some_and(|e| e != Edition::Java) {
                        return Err(Error::InvalidInput(format!(
                            "--loader {} is not a Java loader: use --edition {}",
                            loader.as_deref().unwrap_or_default(),
                            loader_edition.map_or("java", Edition::as_str)
                        )));
                    }
                    if engine.is_some() {
                        return Err(other("--engine"));
                    }
                    if build.is_some() {
                        return Err(other("--build"));
                    }
                    if dry_run {
                        return Err(other("--dry-run"));
                    }
                    let mc = mc.ok_or_else(|| Error::InvalidInput("--mc is missing".into()))?;
                    let loader = LoaderKind::parse_or_err(loader.as_deref().unwrap_or("vanilla"))?;
                    check_mc_version(core, out, &mc).await?;
                    let game = GameVersion {
                        mc,
                        loader,
                        loader_version,
                        extra: Default::default(),
                    };
                    let i = core.create_instance(NewInstance { name, game }).await?;
                    out.value(&instance_json(&i)?, || {
                        println!("Instance {} created.", i.id)
                    });
                }
                Edition::Bedrock => {
                    if mc.is_some() {
                        return Err(other("--mc"));
                    }
                    if loader.is_some() || loader_version.is_some() {
                        return Err(other("--loader"));
                    }
                    if dry_run {
                        return Err(other("--dry-run"));
                    }
                    let engine = match engine {
                        Some(e) => lcore::bedrock::EngineId::parse_or_err(&e)?,
                        None => lcore::bedrock::default_engine(lcore::bedrock::Os::current())
                            .ok_or_else(|| {
                                Error::InvalidInput(
                                    "Bedrock has no engine for this system: pick one with --engine (`shard engines status`)".into(),
                                )
                            })?,
                    };
                    let i = core
                        .create_bedrock_instance(&name, engine, build.as_deref())
                        .await?;
                    out.value(&instance_json(&i)?, || {
                        println!("Instance {} created (Bedrock with {engine}).", i.id)
                    });
                }
                Edition::Horizon => {
                    if mc.is_some() {
                        return Err(other("--mc"));
                    }
                    if loader.is_some() || loader_version.is_some() {
                        return Err(other("--loader"));
                    }
                    if engine.is_some() {
                        return Err(other("--engine"));
                    }
                    let build = build.as_deref().unwrap_or("latest");
                    horizon_create(core, out, &name, build, dry_run).await?;
                }
            }
        }
        InstanceCmd::Show { instance } => {
            count_ended_games(core, out).await;
            let i = core.find_instance(&instance).await?;
            out.value(&instance_json(&i)?, || {
                println!("{} ({})", i.name, i.id);
                println!(
                    "  version:   {} {} {}",
                    i.game.mc,
                    i.game.loader.as_str(),
                    i.game.loader_version.as_deref().unwrap_or("")
                );
                println!(
                    "  memory:    {}",
                    i.java
                        .memory_mb
                        .map_or("global".into(), |m| format!("{m} MB"))
                );
                println!(
                    "  jvm:       {}",
                    i.java
                        .jvm_args
                        .as_ref()
                        .map_or("global".into(), |a| a.join(" "))
                );
                if let Some(java) = &i.java.path {
                    println!("  java:      {}", java.display());
                }
                let mut window = Vec::new();
                if i.window.width.is_some() || i.window.height.is_some() {
                    let size = |n: Option<u32>| n.map_or("default".into(), |n| n.to_string());
                    let (width, height) = (size(i.window.width), size(i.window.height));
                    window.push(format!("{width} x {height}"));
                }
                if i.window.fullscreen {
                    window.push("fullscreen".into());
                }
                if !window.is_empty() {
                    println!("  window:    {}", window.join(", "));
                }
                if i.dev_console {
                    println!("  console:   on");
                }
                println!("  played:    {} min", i.playtime_seconds / 60);
                if let Ok(dir) = core.instance_game_dir(&i.id) {
                    println!("  folder:    {}", dir.display());
                }
            });
        }
        InstanceCmd::Set {
            instance,
            key,
            value,
        } => {
            let i = core.find_instance(&instance).await?;
            let bedrock = i.game.loader == LoaderKind::Bedrock;
            if bedrock && matches!(key, InstanceKey::Loader) {
                return Err(Error::InvalidInput(format!(
                    "{} is a Bedrock instance and has no loader to change: create another one \
                     with `shard instance create`",
                    i.id
                )));
            }

            let apply = parse_instance_setting(key, &value)?;
            let mc = value.trim();
            let other_mc = matches!(key, InstanceKey::Mc) && mc != i.game.mc;
            if other_mc && i.game.loader.edition() == Edition::Java {
                check_mc_version(core, out, mc).await?;
            }
            let i = if matches!(key, InstanceKey::LoaderVersion)
                && i.game.loader == LoaderKind::Horizon
            {
                // The build brings its Minecraft, as in `horizon update`. If it is another one, a
                // backup goes first.
                let mut changed = i.clone();
                apply(&mut changed);
                let mut game = changed.game;
                if let Some(tag) = &game.loader_version {
                    game.mc = core.horizon_build(tag).await?.info.minecraft;
                }
                let label = (game.mc != i.game.mc).then(|| {
                    format!(
                        "antes de cambiar Horizon desde {}",
                        i.game.loader_version.as_deref().unwrap_or("?")
                    )
                });
                core.change_instance_version(&i.id, game, label).await?.0
            } else {
                core.update_instance(&i.id, apply).await?
            };
            out.value(&i, || println!("Saved."));
        }
        InstanceCmd::UpdateLoader { instance, dry_run } => {
            let i = core.find_instance(&instance).await?;
            let r = core.update_loader(&i.id, dry_run, None).await?;
            out.value(&r, || {
                let from = r.from.as_deref().unwrap_or("the latest");
                match (r.updated, r.dry_run) {
                    (false, _) => println!(
                        "{} is already up to date ({from}; the latest stable is {}).",
                        r.instance_id, r.to
                    ),
                    (true, true) => {
                        println!("{} would move from {from} to {}.", r.instance_id, r.to)
                    }
                    (true, false) => {
                        println!("{} now uses {} (was {from}).", r.instance_id, r.to)
                    }
                }
            });
        }
        InstanceCmd::Upgrade {
            instance,
            mc,
            dry_run,
            turn_off_missing,
            plan: shown,
        } => {
            let plan = upgrade_plan(core, &instance, mc.as_deref(), shown.as_deref()).await?;
            if dry_run || plan.is_empty() {
                out.value(&plan, || print_upgrade(&plan));
                return Ok(());
            }
            let r = core.apply_upgrade(&plan, turn_off_missing, None).await?;
            out.value(&r, || {
                print_upgrade(&r.plan);
                println!("Done. Previous backup: {}", r.backup.id);
            });
        }
        InstanceCmd::Delete { instance } => {
            let i = core.find_instance(&instance).await?;
            let t = core.delete_instance(&i.id).await?;
            out.value(&t, || {
                println!("{} sent to the trash ({}).", i.name, t.trash_id)
            });
        }
        InstanceCmd::Trash => {
            let list = core.list_trash().await?;
            out.value(&list, || {
                for t in &list {
                    fila!("{:<40} {}", t.trash_id, t.instance.name);
                }
            });
        }
        InstanceCmd::Restore { trash_id } => {
            let i = core.restore_instance(&trash_id).await?;
            out.value(&i, || println!("Instance {} restored.", i.id));
        }
        InstanceCmd::Purge { trash_id } => {
            core.purge_instance(&trash_id).await?;
            out.value(&serde_json::json!({ "purged": trash_id }), || {
                println!("Deleted.")
            });
        }
        InstanceCmd::Stop { instance } => {
            let i = core.find_instance(&instance).await?;
            let r = core.stop_instance(&i.id).await?;
            if !r.stopped {
                out.warn(format!("{} is not running: nothing to stop", i.id));
            }
            out.value(&r, || {
                if r.stopped {
                    println!("Game of {} closed.", i.name)
                }
            });
        }
        InstanceCmd::Duplicate { instance, name } => {
            let i = core.find_instance(&instance).await?;
            let copy = core.duplicate_instance(&i.id, name.as_deref()).await?;
            out.value(&instance_json(&copy)?, || {
                println!("Instance {} created (copy of {}).", copy.id, i.id)
            });
        }
    }
    Ok(())
}

/// `shard horizon create` y `shard instance create --edition horizon`.
async fn horizon_create(
    core: &Core,
    out: &Out,
    name: &str,
    build: &str,
    dry_run: bool,
) -> Result<()> {
    let progress = spawn_progress(core, out.json);
    let result = core.create_horizon_instance(name, build, dry_run).await;
    progress.abort();
    let (instance, install) = result?;
    let instance_value = instance.as_ref().map(instance_json).transpose()?;
    out.value(
        &serde_json::json!({ "dry_run": dry_run, "instance": instance_value, "build": install }),
        || {
            eprintln!();
            match &instance {
                Some(i) => println!("Instance {} created with Horizon {}.", i.id, install.tag),
                None => println!("Would create '{name}' with Horizon {}.", install.tag),
            }
        },
    );
    Ok(())
}

async fn horizon(core: &Core, out: &Out, cmd: HorizonCmd) -> Result<()> {
    match cmd {
        HorizonCmd::Builds => {
            let builds = core.horizon_builds().await?;
            out.value(&builds, || {
                if builds.is_empty() {
                    println!("No Horizon builds. Install one with `shard horizon install`.");
                }
                for b in &builds {
                    println!(
                        "{}  Minecraft {}  Launch API {}  ({})",
                        b.tag,
                        b.info.minecraft,
                        b.info.launch_api,
                        match b.source {
                            lcore::horizon::BuildSource::Release => "signed release",
                            lcore::horizon::BuildSource::Import => "imported, unsigned",
                        }
                    );
                }
            });
        }
        HorizonCmd::Install { build, dry_run } => {
            let progress = spawn_progress(core, out.json);
            let result = core.install_horizon_build(&build, dry_run).await;
            progress.abort();
            let r = result?;
            out.value(&r, || {
                eprintln!();
                if r.already_installed {
                    println!("Horizon {} was already installed.", r.tag);
                } else if r.dry_run {
                    println!(
                        "Would download Horizon {} ({} bytes, sha256 {}).",
                        r.tag,
                        r.size.unwrap_or(0),
                        r.sha256.as_deref().unwrap_or("?")
                    );
                } else {
                    println!("Horizon {} installed (signature verified).", r.tag);
                }
            });
        }
        HorizonCmd::Import { path, tag, dry_run } => {
            let b = core.import_horizon_build(&path, tag, dry_run).await?;
            out.warn(format!(
                "build {} is local: Shard could not verify the Horizon signature",
                b.tag
            ));
            out.value(
                &serde_json::json!({ "dry_run": dry_run, "build": b }),
                || {
                    if dry_run {
                        println!("Would import {} as Horizon {}.", path.display(), b.tag);
                    } else {
                        println!(
                            "Horizon {} imported (Minecraft {}).",
                            b.tag, b.info.minecraft
                        );
                    }
                },
            );
        }
        HorizonCmd::Create {
            name,
            build,
            dry_run,
        } => horizon_create(core, out, &name, &build, dry_run).await?,
        HorizonCmd::Prepare {
            instance,
            account,
            dry_run,
        } => {
            let i = core.find_instance(&instance).await?;
            let tag = horizon_tag(&i)?;
            let progress = spawn_progress(core, out.json);
            let result = core
                .prepare_horizon(&tag, account.as_deref(), dry_run)
                .await;
            progress.abort();
            let r = result?;
            out.value(&r, || {
                eprintln!();
                for m in &r.messages {
                    println!("  {m}");
                }
                if r.up_to_date {
                    println!("The Horizon {} resources are already up to date.", r.tag);
                } else if r.dry_run {
                    println!(
                        "Would prepare the Horizon {} resources in {}.",
                        r.tag,
                        r.output.display()
                    );
                } else {
                    println!(
                        "Horizon {} resources prepared in {}.",
                        r.tag,
                        r.output.display()
                    );
                }
            });
        }
        HorizonCmd::Update { instance, dry_run } => {
            let i = core.find_instance(&instance).await?;
            let progress = spawn_progress(core, out.json);
            let result = core.update_horizon_instance(&i.id, dry_run).await;
            progress.abort();
            let r = result?;
            out.value(&r, || {
                eprintln!();
                match (r.updated, r.dry_run) {
                    (false, _) => {
                        println!(
                            "{} already uses the latest build ({}).",
                            r.instance_id, r.to
                        )
                    }
                    (true, true) => println!(
                        "{} would move from {} to {}.",
                        r.instance_id,
                        r.from.as_deref().unwrap_or("?"),
                        r.to
                    ),
                    (true, false) => println!(
                        "{} now uses {} (build {} stays on disk).",
                        r.instance_id,
                        r.to,
                        r.from.as_deref().unwrap_or("?")
                    ),
                }
                if let Some(mc) = r.mc_to.as_ref().filter(|mc| **mc != r.mc_from) {
                    println!("Minecraft: {} -> {mc}.", r.mc_from);
                }
                if let Some(b) = &r.backup {
                    println!("Backup made before: {}.", b.id);
                }
            });
        }
    }
    Ok(())
}

/// Line of `bedrock engines` and `engines status` for a BedrockOnLinux whose last `play` said
/// Xbox Live is signed out.
const XBOX_SIGNED_OUT: &str = "Xbox Live signed out: run `shard bedrock login`";
/// What `launch` says (stderr, text mode) when BedrockOnLinux's `play` reports it.
const XBOX_SIGNED_OUT_NOTE: &str = "BedrockOnLinux is signed out of Xbox Live, so the game \
     plays offline (no Realms, servers, friends or Marketplace). Sign in with: shard bedrock login";

async fn bedrock(core: &Core, out: &Out, cmd: BedrockCmd) -> Result<()> {
    use lcore::bedrock::{EngineId, InstallHint};
    match cmd {
        BedrockCmd::Engines => {
            let list = core.bedrock_engines().await;
            out.value(&list, || {
                for e in &list {
                    let estado = match (&e.detected, e.available) {
                        (_, false) => "not available on this system".to_owned(),
                        (Some(d), _) => format!(
                            "installed{} ({})",
                            d.version
                                .as_deref()
                                .map(|v| format!(" {v}"))
                                .unwrap_or_default(),
                            d.path.display()
                        ),
                        (None, _) => match &e.install {
                            InstallHint::Verified { .. } => {
                                format!("not installed: `shard bedrock install {}`", e.id.as_str())
                            }
                            InstallHint::Store { uri } => format!("not installed: {uri}"),
                            InstallHint::Page { url } => format!("not installed: {url}"),
                        },
                    };
                    fila!("{:<18} {:<16} {estado}", e.id.as_str(), e.name);
                    for aviso in e
                        .warning
                        .iter()
                        .copied()
                        .chain(e.version_warning.as_deref())
                    {
                        println!("{:<18} warning: {aviso}", "");
                    }
                    if e.sign_in_needed == Some(true) {
                        println!("{:<18} {XBOX_SIGNED_OUT}", "");
                    }
                }
            });
        }
        BedrockCmd::Install { engine } => {
            let engine = EngineId::parse_or_err(&engine)?;
            let progress = spawn_progress(core, out.json);
            let r = core.install_bedrock_engine(engine).await;
            progress.abort();
            let d = r?;
            out.value(&d, || {
                eprintln!();
                println!(
                    "{engine} {} installed and verified in {}.",
                    d.version.as_deref().unwrap_or(""),
                    d.path.display()
                )
            });
        }
        BedrockCmd::Login => {
            // BoL's own lines (the window opening, why it failed) as they arrive: on stderr in
            // text mode, only in the log with `--json`, where stdout carries the result.
            let json = out.json;
            let login = core.bedrock_login(move |line| {
                if json {
                    tracing::info!(target: "bedrock_on_linux", "{line}");
                } else {
                    eprintln!("{}", texto_seguro(line));
                }
            });
            // Ctrl+C reaches BoL too (same process group); the window has its own session and
            // can stay open.
            let r = tokio::select! {
                r = login => r?,
                _ = tokio::signal::ctrl_c() => {
                    return Err(Error::InvalidInput(
                        "sign-in cancelled; close the Microsoft window if it is still open".into(),
                    ));
                }
            };
            out.value(&r, || {
                if r.already_linked {
                    println!("BedrockOnLinux already has a Microsoft account linked.");
                } else {
                    println!("Signed in to Xbox Live. Open Minecraft again to play online.");
                }
            });
        }
        BedrockCmd::Versions { engine } => {
            let engine = EngineId::parse_or_err(&engine)?;
            let list = core.bedrock_versions(engine).await?;
            out.value(&list, || {
                if list.is_empty() {
                    println!(
                        "{engine} does not let you pick the version: it opens whatever it has."
                    );
                }
                for b in &list {
                    let canal = match b.channel {
                        lcore::bedrock::Channel::Release => "",
                        lcore::bedrock::Channel::Preview => " (preview)",
                    };
                    let mark = if b.installed { " · installed" } else { "" };
                    println!("{}{canal}{mark}", b.id);
                }
            });
        }
    }
    Ok(())
}

async fn lan(core: &Core, out: &Out, cmd: LanCmd) -> Result<()> {
    match cmd {
        LanCmd::Setup {
            instance,
            switch_to_fabric,
            dry_run,
        } => {
            let id = core.find_instance(&instance).await?.id;
            let opts = lcore::lan::LanSetupOptions {
                switch_to_fabric,
                dry_run,
                backup_label: None,
            };
            let r = core.lan_setup(&id, opts).await?;
            out.value(&r, || {
                let say = |would, did| if r.dry_run { would } else { did };
                if r.switched_to_fabric {
                    let moved = say("would move", "moved");
                    println!("{id} {moved} from Vanilla to Fabric.");
                    if r.dry_run {
                        println!("A backup would be made first.");
                    }
                }
                if let Some(b) = &r.backup {
                    println!("Backup {} made first.", b.id);
                }
                for f in &r.removed {
                    let removed = say("would be removed", "removed");
                    println!("{f}: {removed} (not for this loader or version).");
                }
                if r.reenabled {
                    let enabled = say("would be enabled", "is enabled");
                    println!("e4mc {enabled} again.");
                }
                if let Some(o) = &r.install {
                    print_outcome(o);
                } else if r.dry_run && (r.switched_to_fabric || !r.removed.is_empty()) {
                    // Here the core gives no plan of the install (see `LanSetup::install`).
                    println!("e4mc and the mods it needs would be installed, if they are missing.");
                }
                if !r.changed {
                    println!("e4mc is already ready in {id}.");
                } else if !r.dry_run {
                    println!(
                        "e4mc is ready in {id}. If the game is open, close it and open it again. \
                         Open the world to LAN in the game, then `shard lan link {id}` gives the \
                         address for friends."
                    );
                }
            });
        }
        LanCmd::Status { instance } => {
            let id = core.find_instance(&instance).await?.id;
            let st = core.lan_status(&id).await?;
            out.value(&st, || match (&st.file, st.enabled) {
                (Some(f), true) => println!("e4mc is enabled ({f})."),
                (Some(f), false) if st.compatible == Some(false) => println!(
                    "e4mc is installed ({f}), but it is not for this loader and Minecraft \
                     version: `shard lan setup {id}` installs the right build, if there is one."
                ),
                (Some(f), false) if st.compatible == Some(true) => println!(
                    "e4mc is installed ({f}), but a mod it needs is missing, off or for another \
                     version: `shard lan setup {id}` puts it right, if there is a build for it."
                ),
                (Some(f), false) => println!(
                    "e4mc is installed ({f}), but it is off or cannot work in this instance: \
                     `shard lan setup {id}` puts it right, if there is a build for it."
                ),
                (None, _) => println!("e4mc is not installed: `shard lan setup {id}`."),
            });
        }
        LanCmd::Link { instance, wait } => {
            let id = core.find_instance(&instance).await?.id;
            let limit = std::time::Instant::now() + std::time::Duration::from_secs(wait);
            let link = loop {
                let link = core.lan_link(&id).await?;
                if link.domain.is_some() || !link.running || std::time::Instant::now() >= limit {
                    break link;
                }
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            };
            // Without e4mc, opening the world to LAN gives no link.
            let no_e4mc = !out.json
                && link.invite.is_none()
                && link.running
                && core.lan_status(&id).await.is_ok_and(|st| !st.enabled);
            out.value(&link, || match (&link.invite, link.running) {
                (Some(code), _) => println!("{code}"),
                (None, true) if no_e4mc => println!(
                    "No link: e4mc, which makes it, is not installed, is off or is not for this \
                     version of the game: `shard lan setup {id}`, then close the game and open \
                     it again."
                ),
                (None, true) => {
                    println!("No link yet: open the world to LAN in the game (Esc → Open to LAN).")
                }
                (None, false) => println!("{id} is not running: no link."),
            });
        }
        LanCmd::Join {
            code,
            prepare,
            anyway,
            dry_run,
        } => {
            let mut plan = core.join_plan(&code).await?;
            if plan.instance.is_none() && prepare && !dry_run {
                let made = core
                    .join_prepare(&plan, &format!("Friends {}", plan.mc))
                    .await?;
                plan.instance = Some(lcore::lan::JoinInstance {
                    id: made.id,
                    name: made.name,
                });
            }
            let game = match &plan.instance {
                Some(i) if !dry_run && (plan.ready() || anyway) => {
                    let opts = LaunchOptions {
                        account: plan.account.clone(),
                        server: Some(plan.address.clone()),
                        verify_files: false,
                        detached: true,
                    };
                    let progress = spawn_progress(core, out.json);
                    let started = core.launch(&i.id, opts).await;
                    progress.abort();
                    Some(started?)
                }
                _ => None,
            };
            let mut v = serde_json::to_value(&plan).map_err(|e| Error::Json {
                context: "plan".into(),
                source: e,
            })?;
            v["dry_run"] = dry_run.into();
            v["ready"] = plan.ready().into();
            v["game"] = serde_json::json!(game);
            out.value(&v, || {
                println!(
                    "The world runs Minecraft {} ({}).",
                    plan.mc,
                    plan.loader.as_str()
                );
                match &plan.instance {
                    Some(i) => println!("Instance: {}.", i.id),
                    None => println!("No instance fits: --prepare creates one."),
                }
                if plan.lacks_mods() {
                    let mut missing = plan.missing_mods.clone();
                    if plan.unnamed_mods > 0 {
                        missing.push(format!("at least {} more", plan.unnamed_mods));
                    }
                    println!(
                        "Mods of that world that you do not have: {}. Shard does not install \
                         them; ask your friend where to get them.",
                        missing.join(", ")
                    );
                }
                if plan.account.is_none() {
                    println!(
                        "There is no Microsoft account: the world checks that you bought the game."
                    );
                }
                if game.is_some() {
                    println!("The game is opening in {}.", plan.address);
                }
            });
        }
        LanCmd::Off { instance } => {
            let id = core.find_instance(&instance).await?.id;
            let st = core.lan_off(&id).await?;
            let running = core.is_instance_running(&id).await;
            out.value(&st, || {
                if st.installed {
                    println!("e4mc disabled in {id}.");
                    if running {
                        println!(
                            "The game is open: if it loaded e4mc, the link still works until you \
                             close it."
                        );
                    }
                } else {
                    println!("e4mc is not installed in {id}: nothing to do.");
                }
            });
        }
    }
    Ok(())
}

async fn host(core: &Core, out: &Out, cmd: HostCmd) -> Result<()> {
    use lcore::hosting::{
        ConsentVia, DEFAULT_STOP_TIMEOUT, HostState, MINECRAFT_EULA_URL, ServerGame,
    };
    match cmd {
        HostCmd::Create {
            instance,
            game,
            world,
            name,
            dry_run,
        } => {
            let id = core.find_instance(&instance).await?.id;
            let game = match game {
                HostGameArg::Same => ServerGame::Same,
                HostGameArg::Vanilla => ServerGame::Vanilla,
            };
            let plan = core
                .plan_server(&id, game, world.as_deref(), name.as_deref())
                .await?;
            if dry_run {
                let mut v = to_json(&plan, "plan")?;
                v["dry_run"] = true.into();
                out.value(&v, || {
                    println!(
                        "Would make {:?}: {:?} {} from {}, {}.",
                        plan.name,
                        plan.kind,
                        plan.mc,
                        plan.instance_id,
                        plan.world
                            .as_deref()
                            .map_or("new world".to_owned(), |w| format!("copying world {w:?}"))
                    );
                });
                return Ok(());
            }
            let made = core.create_server(plan).await?;
            out.value(&made, || {
                println!(
                    "Server {} made ({:?} {}, port {}).",
                    made.server.id, made.server.kind, made.server.mc, made.server.port
                );
                if !made.mods.copied.is_empty() {
                    println!("{} mods copied.", made.mods.copied.len());
                }
                for m in &made.mods.left_out {
                    println!("{}: left out ({:?}).", m.file, m.reason);
                }
                println!(
                    "Next: `shard host eula {}` (the person accepts the Minecraft EULA), then \
                     `shard host start {}`.",
                    made.server.id, made.server.id
                );
            });
        }
        HostCmd::List => {
            let mut list = Vec::new();
            for s in core.hosted_servers().await? {
                let state = core.hosted_server_status(&s.id).await?.state;
                let mut v = to_json(&s, "server")?;
                v["state"] = to_json(state, "state")?;
                list.push(v);
            }
            out.value(&list, || {
                if list.is_empty() {
                    println!("No servers: `shard host create <instance>` makes one.");
                }
                for v in &list {
                    fila!(
                        "{}  {} {}  port {}  {}{}",
                        v["id"].as_str().unwrap_or_default(),
                        v["kind"].as_str().unwrap_or_default(),
                        v["mc"].as_str().unwrap_or_default(),
                        v["port"],
                        v["state"].as_str().unwrap_or_default(),
                        if v["eula"].is_null() {
                            "  (EULA not accepted)"
                        } else {
                            ""
                        }
                    );
                }
            });
        }
        HostCmd::Status { server } => {
            let st = core.hosted_server_status(&server).await?;
            let players = if st.state == HostState::Running && st.ready {
                core.hosted_server_players(&st.server_id).await.ok()
            } else {
                None
            };
            let mut v = to_json(&st, "status")?;
            v["players"] = to_json(&players, "players")?;
            out.value(&v, || {
                let ready = if st.ready { "ready" } else { "starting" };
                match st.state {
                    HostState::Stopped if st.ended_at.is_some() => {
                        let code = st.exit_code.map(|c| format!(" (code {c})"));
                        println!(
                            "{id} closed by itself{}: `shard host logs {id}` shows why.",
                            code.unwrap_or_default(),
                            id = st.server_id,
                        );
                    }
                    HostState::Stopped => println!("{} is off.", st.server_id),
                    HostState::Stopping => println!("{} is stopping.", st.server_id),
                    HostState::Running => println!("{} is on ({ready}).", st.server_id),
                }
                if let Some(p) = &players {
                    println!("Online: {} of {}: {}", p.online, p.max, p.names.join(", "));
                }
            });
        }
        HostCmd::Eula { server } => {
            let s = core.hosted_server(&server).await?;
            if s.eula.is_none() {
                use std::io::IsTerminal;
                if !std::io::stdin().is_terminal() || !std::io::stderr().is_terminal() {
                    return Err(Error::ConsentRequired(s.id));
                }
                eprintln!("Minecraft EULA: {MINECRAFT_EULA_URL}");
                eprint!("Type yes to accept it for the server {}: ", s.id);
                let mut answer = String::new();
                std::io::stdin()
                    .read_line(&mut answer)
                    .map_err(|source| Error::Io {
                        path: "stdin".into(),
                        source,
                    })?;
                if answer.trim() != "yes" {
                    return Err(Error::ConsentRequired(s.id));
                }
            }
            let s = match s.eula {
                Some(_) => s,
                None => core.accept_server_eula(&s.id, ConsentVia::Cli).await?,
            };
            out.value(&s, || println!("EULA accepted for {}.", s.id));
        }
        HostCmd::Start { server } => {
            let st = core.start_server(&server).await?;
            let port = core.hosted_server(&st.server_id).await?.port;
            out.value(&st, || {
                println!(
                    "{} is starting on 127.0.0.1:{port}. `shard host status {}` says when it is \
                     ready.",
                    st.server_id, st.server_id
                )
            });
        }
        HostCmd::Stop { server } => {
            let r = core
                .stop_hosted_server(&server, DEFAULT_STOP_TIMEOUT)
                .await?;
            out.value(&r, || {
                if r.forced {
                    println!("{} did not stop in time: closed by force.", r.server_id);
                } else {
                    println!("{} stopped.", r.server_id);
                }
            });
        }
        HostCmd::Invite { server, player } => {
            let r = core.invite_to_server(&server, &player).await?;
            out.value(&r, || match &r.address {
                Some(a) => {
                    if r.added {
                        println!("{} can join {}.", r.player, r.server_id);
                    } else {
                        println!("{} could already join {}.", r.player, r.server_id);
                    }
                    println!("Address: {a}");
                }
                None => {
                    let is = if r.added { "is" } else { "was already" };
                    println!("{} {is} on the allowlist of {}.", r.player, r.server_id);
                    println!("For now only this computer can reach the server (127.0.0.1).");
                }
            });
        }
        HostCmd::Logs { server, tail } => {
            let log = core.hosted_server_log(&server, tail).await?;
            out.value(&log, || {
                if log.path.is_none() {
                    println!("{} has not started yet: no console.", log.server_id);
                }
                for l in &log.lines {
                    println!("{l}");
                }
            });
        }
        HostCmd::UpdateMods { server } => {
            let r = core.sync_server_mods(&server).await?;
            out.value(&r, || {
                println!("{} mods copied to {}.", r.copied.len(), r.server_id);
                for m in &r.left_out {
                    println!("{}: left out ({:?}).", m.file, m.reason);
                }
            });
        }
        HostCmd::Remove { server } => {
            let r = core.remove_hosted_server(&server).await?;
            out.value(&r, || {
                println!("{} moved to {}.", r.server_id, r.trash_path.display())
            });
        }
    }
    Ok(())
}

async fn engines(core: &Core, out: &Out, cmd: EnginesCmd) -> Result<()> {
    use lcore::bedrock::InstallHint;
    match cmd {
        EnginesCmd::Status { edition } => {
            let edition = edition.as_deref().map(parse_edition).transpose()?;
            let list = core.engines_status(edition).await?;
            out.value(&list, || {
                for e in &list {
                    let estado = match (&e.detected, e.available) {
                        (_, false) => "not available on this system".to_owned(),
                        (Some(d), _) => format!(
                            "installed{} ({})",
                            d.version
                                .as_deref()
                                .map(|v| format!(" {v}"))
                                .unwrap_or_default(),
                            d.path.display()
                        ),
                        (None, _) => match &e.install {
                            InstallHint::Verified { .. } => {
                                format!("not installed: `shard engines install {}`", e.id)
                            }
                            InstallHint::Store { uri } => format!("not installed: {uri}"),
                            InstallHint::Page { url } => format!("not installed: {url}"),
                        },
                    };
                    fila!(
                        "{:<8} {:<18} {:<16} {estado}",
                        e.edition.as_str(),
                        e.id,
                        e.name
                    );
                    for aviso in e
                        .warning
                        .iter()
                        .copied()
                        .chain(e.version_warning.as_deref())
                    {
                        println!("{:<8} {:<18} warning: {aviso}", "", "");
                    }
                    if e.sign_in_needed == Some(true) {
                        println!("{:<8} {:<18} {XBOX_SIGNED_OUT}", "", "");
                    }
                }
            });
        }
        EnginesCmd::Install {
            engine,
            build,
            dry_run,
        } => {
            let progress = spawn_progress(core, out.json);
            let r = core
                .install_engine(&engine, build.as_deref(), dry_run)
                .await;
            progress.abort();
            let r = r?;
            out.value(&r, || {
                eprintln!();
                match &r {
                    lcore::engines::EngineInstall::Bedrock(d) => println!(
                        "{engine} {} installed and verified in {}.",
                        d.version.as_deref().unwrap_or(""),
                        d.path.display()
                    ),
                    lcore::engines::EngineInstall::Horizon(h) if h.already_installed => {
                        println!("Horizon {} was already installed.", h.tag)
                    }
                    lcore::engines::EngineInstall::Horizon(h) if h.dry_run => println!(
                        "Would download Horizon {} ({} bytes, sha256 {}).",
                        h.tag,
                        h.size.unwrap_or(0),
                        h.sha256.as_deref().unwrap_or("?")
                    ),
                    lcore::engines::EngineInstall::Horizon(h) => {
                        println!("Horizon {} installed (signature verified).", h.tag)
                    }
                }
            });
        }
    }
    Ok(())
}

fn horizon_tag(i: &Instance) -> Result<String> {
    match (i.game.loader, &i.game.loader_version) {
        (LoaderKind::Horizon, Some(tag)) => Ok(tag.clone()),
        _ => Err(Error::InvalidInput(format!(
            "{} is not a Horizon instance",
            i.id
        ))),
    }
}

/// `option` does not reach a Bedrock game: it is an error and not something ignored.
fn not_on_bedrock(instance: &Instance, option: &str) -> Result<()> {
    if instance.game.loader == LoaderKind::Bedrock {
        return Err(Error::InvalidInput(format!(
            "{} is a Bedrock instance: {option} does not work with it",
            instance.id
        )));
    }
    Ok(())
}

async fn launch(core: &Core, out: &Out, args: LaunchArgs) -> Result<()> {
    let edition = args.edition.as_deref().map(parse_edition).transpose()?;
    let instance = match (&args.instance, edition) {
        (Some(name), edition) => {
            let i = core.find_instance(name).await?;
            if let Some(e) = edition
                && i.game.loader.edition() != e
            {
                return Err(Error::InvalidInput(format!(
                    "{} is an instance of {}, not {}",
                    i.id,
                    i.game.loader.edition().as_str(),
                    e.as_str()
                )));
            }
            i
        }
        (None, Some(e)) => {
            count_ended_games(core, out).await;
            core.latest_instance_of(e).await?
        }
        // clap requires one of the two.
        (None, None) => return Err(Error::InvalidInput("the instance is missing".into())),
    };
    for (option, given) in [("--server", &args.server), ("--account", &args.account)] {
        if given.is_some() {
            not_on_bedrock(&instance, option)?;
        }
    }
    let opts = LaunchOptions {
        account: args.account,
        server: args.server,
        verify_files: args.verify,
        detached: args.detach,
    };
    let progress = spawn_progress(core, out.json);
    if args.print {
        let result = core.prepare_launch(&instance.id, &opts).await;
        progress.abort();
        let (_, cmd) = result?;
        out.value(
            &serde_json::json!({
                "java": cmd.program,
                "program": cmd.program,
                "args": cmd.masked_args(),
                "cwd": cmd.cwd,
                "session_stdin": cmd.session_on_stdin(),
                "setup": cmd.setup,
            }),
            || {
                eprintln!();
                if let Some(setup) = &cmd.setup {
                    println!("{} {}", cmd.program.display(), setup.join(" "));
                }
                println!("{} {}", cmd.program.display(), cmd.masked_args().join(" "));
                if cmd.session_on_stdin() {
                    println!("(the session goes through standard input)");
                }
            },
        );
        return Ok(());
    }
    let mut events = spawn_event_queue(core);
    let started = core.launch(&instance.id, opts).await;
    progress.abort();
    let info = started?;
    if !out.json {
        eprintln!();
        eprintln!(
            "Game started (pid {}).",
            info.pid.map_or("?".into(), |p| p.to_string())
        );
    }
    if args.detach {
        out.value(&info, || {});
        return Ok(());
    }
    loop {
        tokio::select! {
            ev = events.recv() => match ev {
                Some(Event::GameLog { game_id, line, .. }) if game_id == info.game_id => {
                    if !out.json { println!("{line}"); }
                }
                Some(Event::BedrockSignIn { game_id, needed: true, .. }) if game_id == info.game_id => {
                    if !out.json {
                        eprintln!("note: {XBOX_SIGNED_OUT_NOTE}");
                    }
                }
                Some(Event::GameExited { game_id, code, seconds_played, .. }) if game_id == info.game_id => {
                    let summary = serde_json::json!({ "code": code, "seconds_played": seconds_played });
                    out.value(&summary, || {
                        eprintln!("Game closed (code {}, {} min).", code.map_or("?".into(), |c| c.to_string()), seconds_played / 60)
                    });
                    return Ok(());
                }
                Some(_) => {}
                // Unreachable: the Core keeps the emitter for as long as the command runs.
                None => return Ok(()),
            },
            _ = tokio::signal::ctrl_c() => {
                eprintln!("The CLI is closing; the game stays open.");
                out.value(&info, || {});
                return Ok(());
            }
        }
    }
}

/// The events from now on, in a queue without a limit. The Core drops the oldest ones for whoever
/// falls behind, and printing the game's log waits for its reader (`| less`).
fn spawn_event_queue(core: &Core) -> tokio::sync::mpsc::UnboundedReceiver<Event> {
    use tokio::sync::broadcast::error::RecvError;
    let mut events = core.subscribe();
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        loop {
            match events.recv().await {
                Ok(event) => {
                    if tx.send(event).is_err() {
                        break;
                    }
                }
                Err(RecvError::Lagged(n)) => tracing::debug!(n, "events skipped"),
                Err(RecvError::Closed) => break,
            }
        }
    });
    rx
}

/// The stderr line of an `Event::Notice` (other events have none): with `--json`, the event
/// as is, on one line; otherwise `warning: …`.
fn linea_aviso(json: bool, event: &Event) -> Option<String> {
    let Event::Notice { kind, target, .. } = event else {
        return None;
    };
    if json {
        return serde_json::to_string(event).ok().map(json_seguro);
    }
    Some(format!("warning: {}", texto_seguro(&kind.message(target))))
}

/// Prints download progress on stderr.
fn spawn_progress(core: &Core, quiet: bool) -> tokio::task::JoinHandle<()> {
    let mut rx = core.subscribe();
    tokio::spawn(async move {
        while let Ok(ev) = rx.recv().await {
            if let Event::Progress {
                stage, done, total, ..
            } = ev
                && !quiet
            {
                progress!("\r{}: {done}/{total}      ", texto_seguro(&stage));
            }
        }
    })
}

fn skill(out: &Out, cmd: &SkillCmd) -> Result<()> {
    match cmd {
        SkillCmd::Show => {
            out.value(&serde_json::json!({ "skill": SKILL_MD }), || {
                print!("{SKILL_MD}")
            });
        }
        SkillCmd::Install { dest } => {
            let dir = skill_dir(dest, |k| std::env::var_os(k), home_dir())?;
            let file = dir.join("shard").join("SKILL.md");
            let changed = std::fs::read_to_string(&file).ok().as_deref() != Some(SKILL_MD);
            let io = |path: &Path| {
                let path = path.to_path_buf();
                move |e| Error::Io { path, source: e }
            };
            let mut backup = None;
            if changed {
                let parent = file.parent().expect("has a folder");
                std::fs::create_dir_all(parent).map_err(io(parent))?;
                // The one that was there (hand-edited or a link) is moved aside whole: the rename
                // moves the link, it does not write through it.
                if std::fs::symlink_metadata(&file).is_ok() {
                    let bak = file.with_extension("md.bak");
                    let _ = std::fs::remove_file(&bak);
                    std::fs::rename(&file, &bak).map_err(io(&file))?;
                    backup = Some(bak);
                }
                std::fs::write(&file, SKILL_MD).map_err(io(&file))?;
            }
            out.value(
                &serde_json::json!({ "path": file, "changed": changed, "backup": backup }),
                || {
                    if let Some(b) = &backup {
                        println!("The previous skill was kept at {}.", b.display());
                    }
                    if changed {
                        println!("Skill installed at {}.", file.display());
                    } else {
                        println!("The skill was already up to date at {}.", file.display());
                    }
                },
            );
        }
    }
    Ok(())
}

fn home_dir() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf())
}

/// Skills folder of the target: `claude` respects `CLAUDE_CONFIG_DIR` and `codex` respects
/// `CODEX_HOME`; anything else is a path.
fn skill_dir(
    dest: &str,
    env: impl Fn(&str) -> Option<std::ffi::OsString>,
    home: Option<PathBuf>,
) -> Result<PathBuf> {
    let (var, default) = match dest {
        "claude" => ("CLAUDE_CONFIG_DIR", ".claude"),
        "codex" => ("CODEX_HOME", ".codex"),
        path => return Ok(PathBuf::from(path)),
    };
    let base = match env(var).filter(|v| !v.is_empty()) {
        Some(v) => PathBuf::from(v),
        None => home
            .ok_or_else(|| Error::InvalidInput("home directory not found".into()))?
            .join(default),
    };
    Ok(base.join("skills"))
}

/// Rejects Minecraft versions that are not in Mojang's manifest. If the manifest cannot be
/// read (no network and no cache), it goes on with a warning.
async fn check_mc_version(core: &Core, out: &Out, mc: &str) -> Result<()> {
    if let Some(w) = mc_version_unchecked(core, mc).await? {
        out.warn(w.en(mc));
    }
    Ok(())
}

/// Why it could not be checked that a Minecraft version exists. The CLI and the MCP report
/// it in English (`en`).
enum McUnchecked {
    /// No network, and the version is later than the latest one in the saved manifest.
    NewerThanCache { latest: String },
    /// The manifest could not be read.
    NoManifest(Error),
}

impl McUnchecked {
    fn en(&self, mc: &str) -> String {
        match self {
            McUnchecked::NewerThanCache { latest } => format!(
                "Minecraft {mc} is not in the saved version manifest (it ends at {latest}) and \
                 it cannot be checked offline"
            ),
            McUnchecked::NoManifest(e) => {
                format!("could not check that Minecraft {mc} exists: {e}")
            }
        }
    }
}

/// `Err` if the version does not exist; `Ok(Some(reason))` if it could not be checked.
async fn mc_version_unchecked(core: &Core, mc: &str) -> Result<Option<McUnchecked>> {
    match core.version_manifest().await {
        Ok(m) if m.find(mc).is_some() => Ok(None),
        // Without network the manifest is the cached one, maybe old: a version later than the last
        // one it knows may have been released afterwards.
        Ok(m) if core.http().is_offline() && newer_than(mc, &m.latest.release) => {
            Ok(Some(McUnchecked::NewerThanCache {
                latest: m.latest.release.clone(),
            }))
        }
        Ok(_) => Err(Error::VersionNotFound(mc.to_owned())),
        Err(e) => Ok(Some(McUnchecked::NoManifest(e))),
    }
}

/// `true` if `mc` is a version later than `latest` (non-numeric ones, like the
/// snapshots `24w10a`, do not count).
fn newer_than(mc: &str, latest: &str) -> bool {
    use lcore::doctor::version::Version;
    Version::parse(mc)
        .zip(Version::parse(latest))
        .is_some_and(|(a, b)| a > b)
}

fn parse_instance_setting(key: InstanceKey, value: &str) -> Result<InstanceApply> {
    let v = value.trim().to_owned();
    let default = v == "default" || v.is_empty();
    let bad = |what: &str| Error::InvalidInput(format!("invalid value for {what}: {v:?}"));
    let num = |what: &str| -> Result<Option<u32>> {
        if default {
            Ok(None)
        } else {
            v.parse().map(Some).map_err(|_| bad(what))
        }
    };
    let yes_or_no = |what: &str| -> Result<bool> {
        if default {
            Ok(false)
        } else {
            parse_bool(&v).ok_or_else(|| bad(what))
        }
    };
    Ok(match key {
        InstanceKey::Name => {
            if default {
                return Err(bad("name"));
            }
            Box::new(move |i| i.name = v)
        }
        InstanceKey::MemoryMb => {
            let n = num("memory-mb")?;
            if n.is_some_and(|n| n < 512) {
                return Err(bad("memory-mb"));
            }
            Box::new(move |i| i.java.memory_mb = n)
        }
        InstanceKey::JvmArgs => {
            let args = (!default).then(|| v.split_whitespace().map(str::to_owned).collect());
            Box::new(move |i| i.java.jvm_args = args)
        }
        InstanceKey::Width => {
            let n = num("width")?;
            Box::new(move |i| i.window.width = n)
        }
        InstanceKey::Height => {
            let n = num("height")?;
            Box::new(move |i| i.window.height = n)
        }
        InstanceKey::Fullscreen => {
            let b = yes_or_no("fullscreen (true|false)")?;
            Box::new(move |i| i.window.fullscreen = b)
        }
        InstanceKey::JavaPath => {
            // From the current folder, not from the game's, where it runs. A bare name is looked for
            // in the PATH.
            let p = match PathBuf::from(&v) {
                _ if default => None,
                p if p.components().count() > 1 => {
                    Some(std::path::absolute(&p).map_err(|_| bad("java-path"))?)
                }
                p => Some(p),
            };
            Box::new(move |i| i.java.path = p)
        }
        InstanceKey::DevConsole => {
            let b = yes_or_no("dev-console (true|false)")?;
            Box::new(move |i| i.dev_console = b)
        }
        InstanceKey::Mc => {
            if default {
                return Err(bad("mc"));
            }
            // Another Minecraft drops the loader version (at launch the most recent one is
            // used), as the app's version change does, unless fixed with `loader-version`.
            // Forge and NeoForge versions belong to one Minecraft version; the Fabric or Quilt
            // one is usually what the first launch pinned, and an old one may not run a newer
            // Minecraft.
            Box::new(move |i| {
                if i.game.mc != v
                    && matches!(
                        i.game.loader,
                        LoaderKind::Fabric
                            | LoaderKind::Quilt
                            | LoaderKind::Forge
                            | LoaderKind::NeoForge
                    )
                {
                    i.game.loader_version = None;
                }
                i.game.mc = v;
            })
        }
        InstanceKey::Loader => {
            let l = LoaderKind::parse_or_err(&v)?;
            Box::new(move |i| {
                i.game.loader = l;
                i.game.loader_version = None;
            })
        }
        InstanceKey::LoaderVersion => {
            let lv = (!default).then_some(v);
            Box::new(move |i| i.game.loader_version = lv)
        }
    })
}

async fn java(core: &Core, out: &Out, cmd: JavaCmd) -> Result<()> {
    match cmd {
        JavaCmd::List => {
            let list = core.list_java().await?;
            out.value(&list, || {
                if list.is_empty() {
                    println!("No Java found. Use `shard java install <version>`.");
                }
                for j in &list {
                    print_java(j);
                }
            });
        }
        JavaCmd::Find { major } => {
            let found = core.find_java(major).await?;
            out.value(&found, || match &found {
                Some(j) => print_java(j),
                None => println!("No suitable Java for version {major}."),
            });
        }
        JavaCmd::Install { major } => {
            let show = !out.json && std::io::IsTerminal::is_terminal(&std::io::stderr());
            let progress = show.then(|| {
                let mut events = core.subscribe();
                tokio::spawn(async move {
                    let mut last = u64::MAX;
                    while let Ok(event) = events.recv().await {
                        if let Event::Progress { done, total, .. } = event
                            && total > 0
                        {
                            let pct = done * 100 / total;
                            if pct != last {
                                last = pct;
                                progress!("\rDownloading Java {major}... {pct}%");
                            }
                        }
                    }
                })
            });
            let result = core.install_java(major).await;
            if let Some(task) = progress {
                task.abort();
                eprintln!();
            }
            let install = result?;
            out.value(&install, || {
                println!("Java {major} installed at {}.", install.path.display())
            });
        }
    }
    Ok(())
}

fn print_java(j: &JavaInstall) {
    println!(
        "{:<4} {:<14} {:<9} {}",
        j.major,
        j.version,
        format!("{:?}", j.source).to_lowercase(),
        j.path.display()
    );
}

async fn doctor(core: &Core, out: &Out, query: &str, fix: Option<&str>) -> Result<()> {
    let instance = not_bedrock(core, query, NO_BEDROCK_DOCTOR).await?;
    let report = core.diagnose(&instance.id).await?;
    let Some(fix_id) = fix else {
        out.value(&report, || {
            print_report(&instance.name, &instance.id, &report)
        });
        return Ok(());
    };
    let diagnosis = report
        .diagnoses
        .iter()
        .find(|d| d.id == fix_id)
        .ok_or_else(|| Error::InvalidInput(format!("no diagnosis with id {fix_id:?}")))?;
    let action = diagnosis
        .fix
        .as_ref()
        .ok_or_else(|| Error::InvalidInput(format!("diagnosis {fix_id:?} has no automatic fix")))?;
    let mut backup = None;
    let message = match core
        .apply_fix_with_backup(&instance.id, action, &mut backup)
        .await
    {
        Ok(m) => m,
        Err(e) => {
            if let Some(b) = backup {
                out.warn(format!(
                    "half-applied fix; to roll back: \
                     `shard backup restore {} {}`",
                    instance.id, b.id
                ));
                out.set_backup(b);
            }
            return Err(e);
        }
    };
    out.value(
        &serde_json::json!({ "applied": fix_id, "fix": action, "message": message }),
        || println!("{message}"),
    );
    Ok(())
}

async fn doctor_auto(core: &Core, out: &Out, query: &str, dry_run: bool) -> Result<()> {
    let instance = not_bedrock(core, query, NO_BEDROCK_DOCTOR).await?;
    let plan = core.identify_and_fix(&instance.id, dry_run).await?;
    out.value(&plan, || {
        if plan.offline {
            println!("Offline: only what was already in the cache was identified.");
        }
        if plan.actions.is_empty() {
            println!("{}: nothing to fix automatically.", instance.name);
            return;
        }
        println!(
            "{}: {}",
            instance.name,
            if dry_run {
                "this is what would be done"
            } else {
                "fixes"
            }
        );
        for a in &plan.actions {
            let result = plan
                .results
                .iter()
                .find(|r| r.diagnosis_id == a.diagnosis_id);
            let mark = match (result, &a.error) {
                (_, Some(_)) => "[CANNOT]",
                (Some(r), _) if r.ok => "[DONE]",
                (Some(_), _) => "[FAILED]",
                (None, _) => "[PROPOSED]",
            };
            println!("\n{mark} {}\n    {}", a.title, a.description);
            if let Some(e) = &a.error {
                println!("    {e}");
            }
            if let Some(r) = result {
                println!("    {}", r.message);
            }
        }
        if let Some(b) = &plan.backup {
            println!(
                "\nPrevious backup: {}. To roll back: shard doctor {} --undo",
                b.id, instance.id
            );
        } else if dry_run {
            println!("\nTo apply it: shard doctor {} --auto", instance.id);
        }
    });
    Ok(())
}

async fn doctor_bisect(core: &Core, out: &Out, query: &str, timeout: u64) -> Result<()> {
    use lcore::doctor::BisectOutcome;
    let instance = not_bedrock(core, query, NO_BEDROCK_DOCTOR).await?;
    if !out.json {
        eprintln!(
            "Bisection of '{}': the game will be launched several times (up to {timeout} s each). Mods and settings are restored when done.",
            instance.name
        );
    }
    let report = tokio::select! {
        r = core.bisect_mods(&instance.id, std::time::Duration::from_secs(timeout)) => r?,
        _ = tokio::signal::ctrl_c() => {
            // Without this, half of the mods stayed disabled and the game stayed open.
            core.abort_bisect(&instance.id).await?;
            return Err(Error::InvalidInput(
                "bisection cancelled; mods and settings restored".into(),
            ));
        }
    };
    out.value(&report, || {
        for (i, s) in report.steps.iter().enumerate() {
            println!(
                "Test {}: {} enabled mods -> {}",
                i + 1,
                s.enabled,
                if s.started {
                    "reached the menu"
                } else {
                    "failed"
                }
            );
        }
        match &report.outcome {
            BisectOutcome::Culprits { files } => println!("Culprit: {}", files.join(" + ")),
            BisectOutcome::NotReproduced => {
                println!("With all mods the game reaches the menu: the failure does not reproduce.")
            }
            BisectOutcome::FailsWithoutMods => {
                println!(
                    "It also fails without mods: not a mod problem (Java, driver or environment)."
                )
            }
            BisectOutcome::Inconclusive { suspects } => {
                println!("Could not narrow it down further: {}", suspects.join(", "))
            }
        }
        if let Some(f) = report.diagnosis.as_ref().and_then(|d| d.fix.as_ref()) {
            println!("Proposed fix: {}", f.describe());
        }
    });
    Ok(())
}

async fn doctor_identify(core: &Core, out: &Out, query: &str) -> Result<()> {
    let instance = not_bedrock(core, query, NO_BEDROCK_DOCTOR).await?;
    let ident = core.content().identify_files(&instance.id, true).await?;
    out.value(&ident, || {
        if ident.offline {
            println!("Offline: only what was already in the cache is shown.");
        }
        for w in &ident.warnings {
            println!("Warning: {w}");
        }
        for f in &ident.files {
            let state = if f.enabled { "" } else { " (disabled)" };
            match &f.origin {
                Some(o) => println!(
                    "{:<12} {}{state}\n             {} {} · {} · {}",
                    f.kind.as_str(),
                    texto_seguro(&f.file),
                    o.source.as_str(),
                    texto_seguro(o.project_name.as_deref().unwrap_or(&o.project_id)),
                    texto_seguro(&o.version_number),
                    if o.mc_versions.is_empty() {
                        "MC ?".to_owned()
                    } else {
                        format!("MC {}", texto_seguro(&o.mc_versions.join(", ")))
                    }
                ),
                None => println!(
                    "{:<12} {}{state}\n             unidentified",
                    f.kind.as_str(),
                    f.file
                ),
            }
        }
    });
    Ok(())
}

fn print_report(name: &str, id: &str, report: &lcore::doctor::DoctorReport) {
    use lcore::doctor::Severity;
    if let Some(path) = &report.crash_report_path {
        println!("Latest crash report: {}", path.display());
    }
    if let Some(excerpt) = &report.crash_excerpt {
        println!("Excerpt: {excerpt}");
    }
    if report.diagnoses.is_empty() {
        println!("{name}: no problems. Java, memory, mods and settings look right.");
        return;
    }
    println!(
        "{name}: {}",
        if report.healthy {
            "no serious problems"
        } else {
            "problems found"
        }
    );
    for d in &report.diagnoses {
        let mark = match d.severity {
            Severity::Critical => "[CRITICAL]",
            Severity::Warning => "[WARNING] ",
            Severity::Info => "[INFO]    ",
        };
        println!("\n{mark} {} ({}%)  id: {}", d.title, d.confidence, d.id);
        println!("    {}", d.explanation);
        if let Some(c) = &d.culprit {
            println!("    Culprit: {c}");
        }
        if let Some(f) = &d.fix {
            println!(
                "    Fix: {}  ->  shard doctor {id} --fix {}",
                f.describe(),
                d.id
            );
        }
    }
}

/// Says where to enter the sign-in code. With `--json` it goes to stderr as a JSON line (like
/// the list warnings): stdout keeps a single document, the account or the error.
fn announce_device_code(
    out: &Out,
    verification_uri: &str,
    user_code: &str,
    stdout: &mut impl std::io::Write,
    stderr: &mut impl std::io::Write,
) {
    if out.json {
        let line =
            serde_json::json!({ "verification_uri": verification_uri, "user_code": user_code });
        let _ = writeln!(stderr, "{line}");
    } else {
        let _ = writeln!(
            stdout,
            "Open {} and enter the code {}",
            texto_seguro(verification_uri),
            texto_seguro(user_code)
        );
        let _ = writeln!(stdout, "Waiting (Ctrl+C to cancel)...");
    }
}

async fn account(core: &Core, out: &Out, cmd: AccountCmd) -> Result<()> {
    match cmd {
        AccountCmd::List => {
            let file = core.accounts().await?;
            out.value(&file, || {
                if file.accounts.is_empty() {
                    println!("No accounts. Use `shard account login` or `shard account add-offline <name>`.");
                }
                for a in &file.accounts {
                    let mark = if file.active.as_deref() == Some(&a.id) { "*" } else { " " };
                    fila!("{mark} {:<16} {:<8} {}", a.name, kind(a), a.id);
                }
            });
        }
        AccountCmd::Login => {
            let code = core.begin_msa_login().await?;
            announce_device_code(
                out,
                &code.verification_uri,
                &code.user_code,
                &mut std::io::stdout(),
                &mut std::io::stderr(),
            );
            let account = tokio::select! {
                r = core.complete_msa_login(&code) => r?,
                _ = tokio::signal::ctrl_c() => {
                    return Err(Error::InvalidInput("sign-in cancelled".into()));
                }
            };
            out.value(&account, || println!("Signed in as {}.", account.name));
        }
        AccountCmd::AddOffline { name } => {
            let a = core.add_offline_account(&name).await?;
            out.value(&a, || {
                println!("Offline account {} added ({}).", a.name, a.id)
            });
        }
        AccountCmd::AddShard { username } => {
            let password = std::env::var("SHARD_TEST_PASSWORD").map_err(|_| {
                Error::InvalidInput("set SHARD_TEST_PASSWORD in the environment".into())
            })?;
            let a = core.add_shard_account(&username, &password).await?;
            out.value(&a, || {
                println!("Shard account {} added ({}).", a.name, a.id)
            });
        }
        AccountCmd::Use { account } => {
            let a = core.find_account(&account).await?;
            core.set_active_account(&a.id).await?;
            out.value(&a, || println!("Active account: {}.", a.name));
        }
        AccountCmd::Remove { account } => {
            let a = core.find_account(&account).await?;
            let a = core.remove_account(&a.id).await?;
            out.value(&a, || println!("Account {} removed.", a.name));
        }
        AccountCmd::Refresh { account } => {
            let id = match account {
                Some(q) => core.find_account(&q).await?.id,
                None => core
                    .accounts()
                    .await?
                    .active
                    .ok_or_else(|| Error::AccountNotFound(String::new()))?,
            };
            let a = core.refresh_account(&id).await?;
            out.value(&a, || println!("Session of {} renewed.", a.name));
        }
        AccountCmd::Profile { account } => {
            let p = core.profile(account.as_deref()).await?;
            out.value(&p, || print_profile(&p));
        }
    }
    Ok(())
}

fn mb(bytes: u64) -> f64 {
    bytes as f64 / 1_048_576.0
}

async fn servers(core: &Core, out: &Out, cmd: ServersCmd, offline: bool) -> Result<()> {
    match cmd {
        ServersCmd::List => {
            let list = core.list_servers().await?;
            out.value(&list, || {
                if list.is_empty() {
                    println!("No servers. Use `shard servers add <address>`.");
                }
                for (i, s) in list.iter().enumerate() {
                    let via = s.instance_id.as_deref().unwrap_or("-");
                    fila!(
                        "{i:>2}  {:.8}  {:<24} {:<32} {via}",
                        s.id,
                        s.name,
                        s.address
                    );
                }
            });
        }
        ServersCmd::Add {
            address,
            name,
            instance,
        } => {
            let instance_id = match instance {
                Some(q) => Some(core.find_instance(&q).await?.id),
                None => None,
            };
            let server = core
                .add_server(NewServer {
                    name: name.unwrap_or_default(),
                    address,
                    instance_id,
                    account_id: None,
                })
                .await?;
            out.value(&server, || {
                println!("Server {} added ({:.8}).", server.name, server.id)
            });
        }
        ServersCmd::Remove { server } => {
            let all = core.list_servers().await?;
            let found = find_server(&all, &server)?;
            let removed = core.remove_server(&found.id).await?;
            out.value(&removed, || println!("Server {} removed.", removed.name));
        }
        ServersCmd::Move { server, index } => {
            let all = core.list_servers().await?;
            let found = find_server(&all, &server)?;
            let list = core.move_server(&found.id, index).await?;
            out.value(&list, || {
                for (i, s) in list.iter().enumerate() {
                    println!("{i:>2}  {}", s.name);
                }
            });
        }
        ServersCmd::Ping { address } => {
            if offline {
                return Err(Error::InvalidInput(
                    "servers cannot be queried with --offline".into(),
                ));
            }
            let (labels, addresses): (Vec<String>, Vec<String>) = match address {
                Some(a) => (vec![a.clone()], vec![a]),
                None => core
                    .list_servers()
                    .await?
                    .into_iter()
                    .map(|s| (s.name, s.address))
                    .unzip(),
            };
            let statuses = core.ping_servers(&addresses).await?;
            out.value(&statuses, || {
                if statuses.is_empty() {
                    println!("No servers. Use `shard servers add <address>`.");
                }
                for (label, st) in labels.iter().zip(&statuses) {
                    print_status(label, st);
                }
            });
        }
        ServersCmd::Import { instance } => {
            let inst = core.find_instance(&instance).await?;
            let added = core.import_servers_dat(&inst.id).await?;
            out.value(&serde_json::json!({ "added": added }), || {
                println!("Servers added from servers.dat: {added}.")
            });
        }
    }
    Ok(())
}

/// Exact id, unique name (case-insensitive) or unique id prefix.
fn find_server<'a>(list: &'a [Server], query: &str) -> Result<&'a Server> {
    // With an empty query every id is a "prefix": the only server would be picked by itself.
    if query.trim().is_empty() {
        return Err(Error::InvalidInput(format!(
            "server {query} does not exist"
        )));
    }
    if let Some(s) = list.iter().find(|s| s.id == query) {
        return Ok(s);
    }
    let mut found: Vec<_> = list
        .iter()
        .filter(|s| s.name.to_lowercase() == query.to_lowercase())
        .collect();
    if found.is_empty() {
        found = list.iter().filter(|s| s.id.starts_with(query)).collect();
    }
    match found.as_slice() {
        [one] => Ok(one),
        [] => Err(Error::InvalidInput(format!(
            "server {query} does not exist"
        ))),
        _ => Err(Error::InvalidInput(format!(
            "{query:?} is ambiguous: use the full id"
        ))),
    }
}

fn print_status(label: &str, st: &ServerStatus) {
    let label = &*texto_seguro(label);
    if !st.online {
        println!(
            "{label}: no response ({})",
            texto_seguro(st.error.as_deref().unwrap_or("unknown error"))
        );
        return;
    }
    let motd = texto_seguro(&st.motd_plain).replace('\n', " | ");
    println!(
        "{label}: online, {} ms, {}/{} players, {} ({})",
        st.latency_ms,
        st.players_online,
        st.players_max,
        texto_seguro(&st.version_name),
        texto_seguro(&st.resolved)
    );
    if !motd.is_empty() {
        println!("  {motd}");
    }
    if !st.sample.is_empty() {
        println!("  players: {}", texto_seguro(&st.sample.join(", ")));
    }
}

fn print_dot_minecraft(report: &DotMinecraftReport, dry_run: bool) {
    let plan = &report.plan;
    println!("Source: {}", plan.source.display());
    println!(
        "Instance: {} ({}) — Minecraft {}, {}{}",
        plan.name,
        plan.new_id,
        plan.game.mc,
        plan.game.loader.as_str(),
        plan.game
            .loader_version
            .as_deref()
            .map(|v| format!(" {v}"))
            .unwrap_or_default()
    );
    println!("{:<14} {:>9} {:>10}", "section", "files", "MB");
    for s in &plan.sections {
        if s.present {
            println!(
                "{:<14} {:>9} {:>10.1}",
                s.section.as_str(),
                s.files,
                mb(s.bytes)
            );
        } else {
            println!("{:<14} {:>9}", s.section.as_str(), "missing");
        }
    }
    println!("Total: {} files, {:.1} MB", plan.files, mb(plan.bytes));
    if plan.copies_version_dir {
        println!(
            "The installed version {:?} will also be copied.",
            plan.game.loader_version
        );
    }
    for w in &plan.warnings {
        eprintln!("warning: {w}");
    }
    if dry_run {
        println!("Dry run: nothing was written.");
    } else if let Some(id) = &report.imported {
        println!("Imported as {id} ({} files copied).", report.copied_files);
    }
}

/// The launcher folder to import from when no path is given: the only one found.
fn only_root(found: Vec<PathBuf>, launcher: &str) -> Result<PathBuf> {
    match <[PathBuf; 1]>::try_from(found) {
        Ok([root]) => Ok(root),
        Err(found) if found.is_empty() => Err(Error::InvalidInput(format!(
            "no {launcher} data folder found; give its path"
        ))),
        Err(found) => Err(Error::InvalidInput(format!(
            "several launcher folders found, give one of them: {}",
            found
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

fn print_prism(report: &PrismReport, dry_run: bool) {
    println!(
        "{:<22} {:<24} {:<8} {:<16} {:>8} {:>10}",
        "new id", "name", "MC", "loader", "files", "MB"
    );
    for i in &report.instances {
        match &i.skipped_reason {
            Some(reason) => fila!("{:<22} {:<24} skipped: {reason}", i.new_id, i.name),
            None => {
                let (mc, loader) = i.game.as_ref().map_or((String::new(), String::new()), |g| {
                    (
                        g.mc.clone(),
                        format!(
                            "{} {}",
                            g.loader.as_str(),
                            g.loader_version.as_deref().unwrap_or("")
                        ),
                    )
                });
                fila!(
                    "{:<22} {:<24} {:<8} {:<16} {:>8} {:>10.1}",
                    i.new_id,
                    i.name,
                    mc,
                    loader.trim(),
                    i.files,
                    mb(i.bytes)
                );
            }
        }
    }
    for w in &report.warnings {
        eprintln!("warning: {w}");
    }
    if dry_run {
        println!("Dry run: nothing was written.");
    } else {
        println!(
            "Imported {}: {}. Files copied: {}.",
            report.imported.len(),
            report.imported.join(", "),
            report.copied_files
        );
    }
}

/// Waits for an import from another launcher (`import`) and prints what it did. If something did not
/// come in, that error is the result; what did come in, and why the rest did not, is said before, as
/// with Roxy.
async fn finish_import(
    core: &Core,
    out: &Out,
    dry_run: bool,
    import: impl Future<Output = Result<PrismReport>>,
) -> Result<()> {
    let progress = (!out.json && !dry_run).then(|| spawn_progress(core, false));
    let report = import.await;
    if let Some(task) = progress {
        task.abort();
        eprintln!();
    }
    let mut report = report?;
    let Some(e) = report.failed.take() else {
        out.value(&report, || print_prism(&report, dry_run));
        return Ok(());
    };
    if out.json {
        for i in &report.instances {
            if let Some(reason) = &i.skipped_reason {
                out.warn(format!("{}: {reason}", i.name));
            }
        }
        for w in &report.warnings {
            out.warn(w.to_string());
        }
        if !report.imported.is_empty() {
            out.warn(format!("imported: {}", report.imported.join(", ")));
        }
    } else {
        print_prism(&report, dry_run);
    }
    Err(e)
}

fn print_import(report: &ImportReport, dry_run: bool) {
    let plan = &report.plan;
    println!(
        "{:<22} {:<24} {:<8} {:<16} {:>8} {:>10} {:>8}",
        "new id", "name", "MC", "loader", "files", "MB", "backups"
    );
    let (mut files, mut bytes, mut count) = (0, 0, 0);
    for i in &plan.instances {
        match &i.skipped_reason {
            Some(reason) => fila!("{:<22} {:<24} skipped: {reason}", i.new_id, i.name),
            None => {
                fila!(
                    "{:<22} {:<24} {:<8} {:<16} {:>8} {:>10.1} {:>8}",
                    i.new_id,
                    i.name,
                    i.mc,
                    i.loader,
                    i.files,
                    mb(i.bytes),
                    i.backups
                );
                files += i.files;
                bytes += i.bytes;
                count += 1;
            }
        }
    }
    println!("\nInstances: {count} ({files} files, {:.1} MB)", mb(bytes));
    let s = &plan.shared;
    println!(
        "Shared: libraries {} ({:.1} MB), assets {} ({:.1} MB), version jars {}, Java {:?}",
        s.libraries_files,
        mb(s.libraries_bytes),
        s.assets_files,
        mb(s.assets_bytes),
        s.version_jars,
        s.java_majors
    );
    for w in &plan.warnings {
        eprintln!("warning: {w}");
    }
    if dry_run {
        println!("Dry run: nothing was written.");
    } else {
        println!(
            "Imported {}: {}. Hard links: {}, copies: {}.",
            report.imported.len(),
            report.imported.join(", "),
            report.linked_files,
            report.copied_files
        );
    }
}

/// The warnings of an import that failed and what it brought, for the error JSON.
fn warn_import(report: &ImportReport, out: &Out) {
    for i in &report.plan.instances {
        if let Some(reason) = &i.skipped_reason {
            out.warn(format!("{}: {reason}", i.name));
        }
    }
    for w in &report.plan.warnings {
        out.warn(w.to_string());
    }
    if !report.imported.is_empty() {
        out.warn(format!("imported: {}", report.imported.join(", ")));
    }
}

/// The upgrade of the instance. `shown`: the id of the plan that the person has seen, which has to
/// be this one.
async fn upgrade_plan(
    core: &Core,
    instance: &str,
    mc: Option<&str>,
    shown: Option<&str>,
) -> Result<UpgradePlan> {
    let plan = core.plan_upgrade(instance, mc).await?;
    if shown.is_some_and(|id| id != plan.id) {
        return Err(Error::UpgradeChanged(plan.instance_id));
    }
    Ok(plan)
}

fn print_upgrade(plan: &UpgradePlan) {
    let id = &plan.instance_id;
    if plan.is_empty() {
        println!("{id} is already up to date (Minecraft {}).", plan.to.mc);
        return;
    }
    let loader = |g: &GameVersion| {
        let version = g.loader_version.as_deref().unwrap_or("latest");
        format!("Minecraft {} ({} {version})", g.mc, g.loader.as_str())
    };
    println!("{id}: {} -> {}", loader(&plan.from), loader(&plan.to));
    println!("Plan {}", plan.id);
    if let Some(pack) = &plan.pack {
        let name = texto_seguro(&pack.name);
        let version = |v: &Option<String>| texto_seguro(v.as_deref().unwrap_or("?")).into_owned();
        match pack.state {
            PackState::Ready => println!(
                "Modpack {name}: {} -> {}",
                version(&pack.from_version),
                version(&pack.to_version)
            ),
            PackState::Current => println!("Modpack {name}: already on its newest version"),
            PackState::NotYet | PackState::Unknown => {
                println!(
                    "Modpack {name}: no version for Minecraft {}; its mods go one by one",
                    plan.to.mc
                );
                if let Some(mc) = &pack.newest_mc {
                    println!("  It has one for Minecraft {mc} (--mc {mc})");
                }
            }
        }
    }
    for item in &plan.items {
        let name = texto_seguro(&item.name);
        let from = texto_seguro(item.from_version.as_deref().unwrap_or("?"));
        let to = texto_seguro(item.to_version.as_deref().unwrap_or("?"));
        let whose = if item.from_pack { "pack" } else { "yours" };
        let why = item.reason.as_ref().map(why_upgrade).unwrap_or_default();
        match item.action {
            UpgradeAction::TurnOff => println!("  missing  [{whose}] {name}{why}"),
            UpgradeAction::Update => println!("  update   [{whose}] {name} ({from} -> {to})"),
            UpgradeAction::Add => println!("  add      [{whose}] {name} {to}{why}"),
            UpgradeAction::Remove => println!("  remove   [{whose}] {name}{why}"),
            UpgradeAction::Keep => println!("  keep     [{whose}] {name}"),
        }
    }
    let s = &plan.settings;
    if (s.updated, s.added, s.removed) != (0, 0, 0) || !s.kept.is_empty() {
        println!(
            "Settings of the pack: {} updated, {} added, {} removed, {} of yours kept",
            s.updated,
            s.added,
            s.removed,
            s.kept.len()
        );
    }
    for w in &plan.warnings {
        eprintln!("warning: {}", texto_seguro(&w.message));
    }
}

fn why_upgrade(reason: &UpgradeReason) -> String {
    let named = |text: &str, name: &str| format!(": {text} {}", texto_seguro(name));
    match reason {
        UpgradeReason::NoVersion => ": no version yet".into(),
        UpgradeReason::OnlyBeta => ": only a beta or alpha yet".into(),
        UpgradeReason::OtherMinecraft { asks } => named("it asks for Minecraft", asks),
        UpgradeReason::UndeclaredMinecraft => {
            ": no site knows it and it does not say its Minecraft".into()
        }
        UpgradeReason::OtherLoader => ": it is for another loader".into(),
        UpgradeReason::LoaderTooOld => ": it asks for a newer loader".into(),
        UpgradeReason::Needs { name } => named("it needs", name),
        UpgradeReason::Clash { name } => named("it does not work with", name),
        UpgradeReason::InPack { name } => named("the pack brings", name),
        UpgradeReason::NotInPack => ": the pack no longer has it".into(),
        UpgradeReason::DependencyOf { name } => named("needed by", name),
    }
}

/// `content updates --apply` failed: if there was already a backup, it leaves it in `out`
/// (a warning with the command to go back, and `backup` in the error JSON).
fn anotar_actualizacion_a_medias(out: &Out, instance: &str, backup: Option<BackupEntry>) {
    if let Some(b) = backup {
        out.warn(format!(
            "half-applied update; to roll back: \
             `shard backup restore {instance} {}`",
            b.id
        ));
        out.set_backup(b);
    }
}

/// CLI output. With `--json`, the command's warnings travel inside the result object
/// (`warnings`); see docs/cli-json.md.
struct Out {
    json: bool,
    warnings: std::sync::Mutex<Vec<String>>,
    /// Backup made before a command that failed halfway: it goes in the error JSON.
    backup: std::sync::Mutex<Option<BackupEntry>>,
    /// A result that could not be serialized: `main` turns it into the JSON error.
    failure: std::sync::Mutex<Option<Error>>,
    /// Prints the command's `Event::Notice` events on stderr, with or without `--json`.
    avisos: std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// `Some`: the JSON document is stored here instead of going to stdout (the MCP, whose
    /// stdout is the transport).
    captured: Option<std::sync::Mutex<Option<String>>>,
}

impl Out {
    fn new(json: bool) -> Self {
        Self {
            json,
            warnings: std::sync::Mutex::new(Vec::new()),
            backup: std::sync::Mutex::new(None),
            failure: std::sync::Mutex::new(None),
            avisos: std::sync::Mutex::new(None),
            captured: None,
        }
    }

    /// `--json` output that is not printed: `take_captured` gives the document and
    /// `take_warnings` the warnings that did not fit in it (those of a list).
    fn capturing() -> Self {
        Self {
            captured: Some(std::sync::Mutex::new(None)),
            ..Self::new(true)
        }
    }

    fn take_captured(&self) -> Option<String> {
        self.captured
            .as_ref()
            .and_then(|c| c.lock().unwrap_or_else(|e| e.into_inner()).take())
    }

    /// Prints on stderr the warnings of the command's tasks (`Event::Notice`) as they arrive,
    /// also with `--json` (there as an event, one line per warning).
    fn vigilar_avisos(&self, core: &Core) {
        let mut rx = core.subscribe();
        let json = self.json;
        let tarea = tokio::spawn(async move {
            use tokio::sync::broadcast::error::RecvError;
            loop {
                match rx.recv().await {
                    Ok(e) => {
                        if let Some(linea) = linea_aviso(json, &e) {
                            // `\r`: covers the half-written progress on the current line.
                            if !json {
                                progress!("\r");
                            }
                            eprintln!("{linea}");
                        }
                    }
                    Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => return,
                }
            }
        });
        *self.avisos.lock().unwrap_or_else(|e| e.into_inner()) = Some(tarea);
    }

    /// Before exiting: gives a moment for the warnings left in the channel to be printed
    /// (when the core is dropped, the channel closes after it drains).
    async fn esperar_avisos(&self) {
        let tarea = self.avisos.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(mut tarea) = tarea
            && tokio::time::timeout(std::time::Duration::from_millis(250), &mut tarea)
                .await
                .is_err()
        {
            tarea.abort();
        }
    }

    fn take_failure(&self) -> Option<Error> {
        self.failure
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    fn set_backup(&self, backup: BackupEntry) {
        *self.backup.lock().unwrap_or_else(|e| e.into_inner()) = Some(backup);
    }

    fn take_backup(&self) -> Option<BackupEntry> {
        self.backup.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    /// A warning: to stderr in text mode, into the JSON with `--json`.
    fn warn(&self, msg: String) {
        if self.json {
            self.warnings
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(msg);
        } else {
            eprintln!("warning: {msg}");
        }
    }

    fn take_warnings(&self) -> Vec<String> {
        std::mem::take(&mut *self.warnings.lock().unwrap_or_else(|e| e.into_inner()))
    }

    fn value<T: Serialize>(&self, value: &T, human: impl FnOnce()) {
        if !self.json {
            human();
            return;
        }
        let warnings = self.take_warnings();
        let text = if warnings.is_empty() {
            // Without going through `Value`, which would sort the keys.
            serde_json::to_string_pretty(value)
        } else {
            serde_json::to_value(value).and_then(|v| {
                let (v, rest) = with_warnings(v, warnings);
                if self.captured.is_some() {
                    self.warnings
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .extend(rest);
                } else if !rest.is_empty() {
                    let line = serde_json::json!({ "warnings": rest }).to_string();
                    eprintln!("{}", json_seguro(line));
                }
                serde_json::to_string_pretty(&v)
            })
        };
        match text {
            Ok(s) => match &self.captured {
                Some(c) => *c.lock().unwrap_or_else(|e| e.into_inner()) = Some(s),
                None => println!("{}", json_seguro(s)),
            },
            Err(source) => {
                *self.failure.lock().unwrap_or_else(|e| e.into_inner()) = Some(Error::Json {
                    context: "the command result".into(),
                    source,
                });
            }
        }
    }
}

/// JSON in plain characters: serde leaves DEL and the C1 controls as they are. Escaped, whoever
/// reads the document gets the same text.
fn json_seguro(json: String) -> String {
    let raw = |c: char| c.is_control() && c != '\n';
    if !json.contains(raw) {
        return json;
    }
    let mut out = String::with_capacity(json.len() + 16);
    for c in json.chars() {
        if raw(c) {
            out.push_str(&format!("\\u{:04x}", u32::from(c)));
        } else {
            out.push(c);
        }
    }
    out
}

/// Puts the warnings in `warnings` if the result is an object (next to any it already
/// has). Returns those that do not fit: those of results that are lists.
fn with_warnings(
    mut value: serde_json::Value,
    warnings: Vec<String>,
) -> (serde_json::Value, Vec<String>) {
    if warnings.is_empty() {
        return (value, warnings);
    }
    let Some(obj) = value.as_object_mut() else {
        return (value, warnings);
    };
    let list = obj
        .entry("warnings")
        .or_insert_with(|| serde_json::Value::Array(Vec::new()));
    match list.as_array_mut() {
        Some(arr) => arr.extend(warnings.into_iter().map(serde_json::Value::String)),
        None => return (value, warnings),
    }
    (value, Vec::new())
}

fn kind(a: &Account) -> &'static str {
    match a.kind {
        AccountKind::Msa => "microsoft",
        AccountKind::Offline => "offline",
        AccountKind::Shard => "shard",
    }
}

fn variant(slim: bool) -> SkinVariant {
    if slim {
        SkinVariant::Slim
    } else {
        SkinVariant::Classic
    }
}

fn print_profile(p: &Profile) {
    println!("{} ({})", p.name, p.id);
    if let Some(s) = p.active_skin() {
        println!("  skin: {} [{}]", s.url, s.variant);
    }
    for c in &p.capes {
        let mark = if c.state == "ACTIVE" { "*" } else { " " };
        println!(
            "  {mark} cape {} {}",
            c.id,
            c.alias.as_deref().unwrap_or("")
        );
    }
}

fn print_settings(s: &Settings) {
    println!("msa-client-id:            (obsolete; SISU uses the official app)");
    println!(
        "language:                 {}",
        s.language.as_deref().unwrap_or("(system)")
    );
    println!("close-behavior:           {:?}", s.close_behavior);
    println!("allow-multiple-games:     {}", s.allow_multiple_games);
    println!("default-memory-mb:        {}", s.default_memory_mb);
    println!("max-concurrent-downloads: {}", s.max_concurrent_downloads);
    println!("check-updates:            {}", s.check_updates);
    println!("update-channel:           {}", s.update_channel.as_str());
}

type Apply = Box<dyn FnOnce(&mut Settings) + Send>;
type InstanceApply = Box<dyn FnOnce(&mut Instance) + Send>;

fn parse_setting(key: SettingKey, value: &str) -> Result<Apply> {
    let bad = |what: &str| Error::InvalidInput(format!("invalid value for {what}: {value:?}"));
    let opt = |v: &str| (!v.is_empty() && v != "none").then(|| v.to_owned());
    let v = value.trim().to_owned();
    Ok(match key {
        SettingKey::MsaClientId => {
            let id = opt(&v);
            if let Some(id) = &id {
                uuid::Uuid::parse_str(id).map_err(|_| bad("msa-client-id (must be a UUID)"))?;
            }
            Box::new(move |s| s.msa_client_id = id)
        }
        SettingKey::Language => {
            // Read as the app does: `en-US` or `EN` is `en`. It ignores a language it does not have.
            let lang = match opt(&v) {
                None => None,
                Some(l) => Some(languages::find(&l).ok_or_else(|| {
                    let all: Vec<_> = languages::LANGUAGES.iter().map(|l| l.code).collect();
                    bad(&format!("language ({}|none)", all.join("|")))
                })?),
            };
            let lang = lang.map(|l| l.code.to_owned());
            Box::new(move |s| s.language = lang)
        }
        SettingKey::CloseBehavior => {
            let b = match v.as_str() {
                "ask" => CloseBehavior::Ask,
                "tray" => CloseBehavior::Tray,
                "quit" => CloseBehavior::Quit,
                _ => return Err(bad("close-behavior (ask|tray|quit)")),
            };
            Box::new(move |s| s.close_behavior = b)
        }
        SettingKey::AllowMultipleGames => {
            let b = parse_bool(&v).ok_or_else(|| bad("allow-multiple-games"))?;
            Box::new(move |s| s.allow_multiple_games = b)
        }
        SettingKey::DefaultMemoryMb => {
            let n: u32 = v
                .parse()
                .ok()
                .filter(|n| *n >= 512)
                .ok_or_else(|| bad("default-memory-mb"))?;
            Box::new(move |s| s.default_memory_mb = n)
        }
        SettingKey::MaxConcurrentDownloads => {
            let n: usize = v
                .parse()
                .ok()
                .filter(|n| (1..=64).contains(n))
                .ok_or_else(|| bad("max-concurrent-downloads (1-64)"))?;
            Box::new(move |s| s.max_concurrent_downloads = n)
        }
        SettingKey::CheckUpdates => {
            let b = parse_bool(&v).ok_or_else(|| bad("check-updates"))?;
            Box::new(move |s| s.check_updates = b)
        }
        SettingKey::UpdateChannel => {
            let c = UpdateChannel::parse(&v).ok_or_else(|| bad("update-channel (stable|beta)"))?;
            Box::new(move |s| s.update_channel = c)
        }
    })
}

fn parse_bool(v: &str) -> Option<bool> {
    match v {
        "true" | "on" | "yes" | "1" | "si" | "sí" => Some(true),
        "false" | "off" | "no" | "0" => Some(false),
        _ => None,
    }
}

async fn backup(core: &Core, out: &Out, cmd: BackupCmd) -> Result<()> {
    match cmd {
        BackupCmd::Create {
            instance,
            label,
            pin,
        } => {
            let id = not_bedrock(core, &instance, NO_BEDROCK_BACKUPS).await?.id;
            let progress = (!out.json).then(|| spawn_progress(core, false));
            let entry = core
                .create_backup(
                    &id,
                    BackupRequest {
                        label,
                        pinned: pin,
                        automatic: false,
                    },
                )
                .await;
            if let Some(task) = progress {
                task.abort();
                eprintln!();
            }
            let entry = entry?;
            out.value(&entry, || {
                println!(
                    "Backup {} created ({}).",
                    entry.id,
                    fmt_bytes(entry.size_bytes)
                )
            });
        }
        BackupCmd::List { instance } => {
            let id = core.find_instance(&instance).await?.id;
            let list = core.list_backups(&id).await?;
            out.value(&list, || {
                if list.is_empty() {
                    println!("No backups. Create one with `shard backup create`.");
                }
                for b in &list {
                    print_backup(b);
                }
            });
        }
        BackupCmd::Restore {
            instance,
            backup_id,
            worlds_only,
        } => {
            let id = core.find_instance(&instance).await?.id;
            let mode = if worlds_only {
                RestoreMode::WorldsOnly
            } else {
                RestoreMode::Full
            };
            let progress = (!out.json).then(|| spawn_progress(core, false));
            let report = core.restore_backup(&id, &backup_id, mode).await;
            if let Some(task) = progress {
                task.abort();
                eprintln!();
            }
            let report = report?;
            out.value(&report, || {
                println!(
                    "Backup {} restored ({} files).",
                    report.backup_id, report.files
                );
                for note in &report.notes {
                    println!("  - {note}");
                }
            });
        }
        BackupCmd::Delete {
            instance,
            backup_id,
        } => {
            let id = core.find_instance(&instance).await?.id;
            core.delete_backup(&id, &backup_id).await?;
            out.value(&serde_json::json!({ "deleted": backup_id }), || {
                println!("Backup {backup_id} deleted.")
            });
        }
        BackupCmd::Pin {
            instance,
            backup_id,
        } => set_pinned(core, out, &instance, &backup_id, true).await?,
        BackupCmd::Unpin {
            instance,
            backup_id,
        } => set_pinned(core, out, &instance, &backup_id, false).await?,
        BackupCmd::Auto {
            instance,
            enable,
            disable,
            interval_hours,
            max,
        } => {
            // Those that an earlier version turned on there can still be turned off.
            let inst = if disable {
                core.find_instance(&instance).await?
            } else {
                not_bedrock(core, &instance, NO_BEDROCK_BACKUPS).await?
            };
            let mut settings = inst.backups.clone();
            if enable {
                settings.auto = true;
            }
            if disable {
                settings.auto = false;
            }
            if interval_hours.is_some() {
                settings.interval_hours = interval_hours;
            }
            if max.is_some() {
                settings.max_count = max;
            }
            let settings = core.update_backup_settings(&inst.id, settings).await?;
            out.value(&settings, || {
                println!(
                    "Automatic backups: {} (every {} h, keeps {}).",
                    if settings.auto { "enabled" } else { "disabled" },
                    settings
                        .interval_hours
                        .unwrap_or(lcore::backup::DEFAULT_INTERVAL_HOURS),
                    settings
                        .max_count
                        .unwrap_or(lcore::backup::DEFAULT_MAX_AUTOMATIC)
                );
                if settings.auto {
                    println!(
                        "They are made while the app is open and the game is closed, or by \
                         `shard backup run-scheduler`."
                    );
                }
            });
        }
        BackupCmd::RunScheduler => {
            // The pass only sees the instances that can be read.
            for e in core.unreadable_instances().await? {
                out.warn(e.to_string());
            }
            let results = core.run_backup_scheduler_once().await;
            let failed = results.iter().any(|(_, r)| r.is_err());
            if !out.json {
                if results.is_empty() {
                    println!("Nothing to do: no instance needs a backup now.");
                }
                for (id, r) in &results {
                    match r {
                        Ok(e) => println!("{id}: {} ({})", e.id, fmt_bytes(e.size_bytes)),
                        Err(e) => println!("{id}: error: {e}"),
                    }
                }
            } else if failed {
                // The document is the error: the rest goes in its warnings.
                for (id, r) in &results {
                    out.warn(match r {
                        Ok(e) => format!("{id}: backup {} made", e.id),
                        Err(e) => format!("{id}: {e}"),
                    });
                }
            } else {
                let made: Vec<_> = results
                    .iter()
                    .filter_map(|(id, r)| Some((id, r.as_ref().ok()?)))
                    .map(|(id, e)| serde_json::json!({ "instance": id, "backup": e }))
                    .collect();
                out.value(&made, || {});
            }
            // A system timer only sees the exit code.
            for (_, r) in results {
                r?;
            }
        }
    }
    Ok(())
}

async fn set_pinned(
    core: &Core,
    out: &Out,
    instance: &str,
    backup_id: &str,
    pinned: bool,
) -> Result<()> {
    let id = core.find_instance(instance).await?.id;
    let entry = core.set_backup_pinned(&id, backup_id, pinned).await?;
    out.value(&entry, || {
        println!(
            "Backup {backup_id} {}.",
            if pinned { "pinned" } else { "unpinned" }
        )
    });
    Ok(())
}

async fn set_datapack(
    core: &Core,
    out: &Out,
    instance: &str,
    world: &str,
    name: &str,
    enabled: bool,
) -> Result<()> {
    let id = core.find_instance(instance).await?.id;
    core.set_datapack_enabled(&id, world, name, enabled).await?;
    out.value(
        &serde_json::json!({ "datapack": name, "enabled": enabled }),
        || {
            println!(
                "Datapack {name} {}.",
                if enabled { "enabled" } else { "disabled" }
            )
        },
    );
    Ok(())
}

fn print_backup(b: &BackupEntry) {
    let mut flags = Vec::new();
    if b.pinned {
        flags.push("pinned");
    }
    if b.automatic {
        flags.push("auto");
    }
    fila!(
        "{:<22} {} UTC  {:>9}  {:<11} {}",
        b.id,
        fmt_utc(b.created_at),
        fmt_bytes(b.size_bytes),
        flags.join(","),
        b.label.as_deref().unwrap_or("")
    );
}

async fn world(core: &Core, out: &Out, cmd: WorldCmd) -> Result<()> {
    let (WorldCmd::List { instance }
    | WorldCmd::Rename { instance, .. }
    | WorldCmd::Set { instance, .. }
    | WorldCmd::Delete { instance, .. }) = &cmd;
    not_bedrock(core, instance, NO_BEDROCK_WORLDS).await?;
    match cmd {
        WorldCmd::List { instance } => {
            let id = core.find_instance(&instance).await?.id;
            let list = core.list_worlds(&id).await?;
            out.value(&list, || {
                if list.is_empty() {
                    println!("No worlds.");
                }
                for w in &list {
                    print_world(w);
                }
            });
        }
        WorldCmd::Rename {
            instance,
            folder,
            name,
        } => {
            let id = core.find_instance(&instance).await?.id;
            let info = core.rename_world(&id, &folder, &name).await?;
            out.value(&info, || {
                println!("'{folder}' is now named '{}'.", info.name)
            });
        }
        WorldCmd::Set {
            instance,
            folder,
            mode,
            difficulty,
            hardcore,
            cheats,
        } => {
            let flag = |what: &str, v: Option<String>| -> Result<Option<bool>> {
                v.map(|v| {
                    parse_bool(v.trim()).ok_or_else(|| {
                        Error::InvalidInput(format!("invalid value for {what}: {v:?} (true|false)"))
                    })
                })
                .transpose()
            };
            let patch = WorldPatch {
                game_mode: mode.map(|m| match m {
                    ModeArg::Survival => GameMode::Survival,
                    ModeArg::Creative => GameMode::Creative,
                    ModeArg::Adventure => GameMode::Adventure,
                    ModeArg::Spectator => GameMode::Spectator,
                }),
                difficulty: difficulty.map(|d| match d {
                    DifficultyArg::Peaceful => Difficulty::Peaceful,
                    DifficultyArg::Easy => Difficulty::Easy,
                    DifficultyArg::Normal => Difficulty::Normal,
                    DifficultyArg::Hard => Difficulty::Hard,
                }),
                hardcore: flag("hardcore", hardcore)?,
                allow_commands: flag("cheats", cheats)?,
            };
            if patch.game_mode.is_none()
                && patch.difficulty.is_none()
                && patch.hardcore.is_none()
                && patch.allow_commands.is_none()
            {
                return Err(Error::InvalidInput(
                    "say what to change: --mode, --difficulty, --hardcore or --cheats".into(),
                ));
            }
            let id = core.find_instance(&instance).await?.id;
            let info = core.update_world(&id, &folder, patch).await?;
            out.value(&info, || {
                println!("Saved.");
                print_world(&info);
            });
        }
        WorldCmd::Delete {
            instance,
            folder,
            yes,
        } => {
            if !yes {
                return Err(Error::InvalidInput(format!(
                    "deleting the world '{folder}' is permanent: repeat the command with --yes"
                )));
            }
            let id = core.find_instance(&instance).await?.id;
            core.delete_world(&id, &folder).await?;
            out.value(&serde_json::json!({ "deleted": folder }), || {
                println!("World '{folder}' deleted.")
            });
        }
    }
    Ok(())
}

fn print_world(w: &WorldInfo) {
    let yes_no = |b: Option<bool>| match b {
        Some(true) => "yes",
        Some(false) => "no",
        None => "?",
    };
    fila!(
        "{:<24} {:<24} {:<10} {:<9} hardcore:{:<2} cheats:{:<2} {:>9}  {}",
        w.folder,
        w.name,
        w.game_mode.map_or("?", |m| m.as_str()),
        w.difficulty.map_or("?", |d| d.as_str()),
        yes_no(w.hardcore),
        yes_no(w.cheats),
        fmt_bytes(w.size_bytes),
        w.last_played_ms.map_or_else(
            || "never".into(),
            |ms| format!("{} UTC", fmt_utc(ms / 1000))
        ),
    );
    if let Some(e) = &w.error {
        println!("  warning: {e}");
    }
}

async fn datapack(core: &Core, out: &Out, cmd: DatapackCmd) -> Result<()> {
    match cmd {
        DatapackCmd::List { instance, world } => {
            let id = core.find_instance(&instance).await?.id;
            let list = core.list_datapacks(&id, &world).await?;
            out.value(&list, || {
                if list.is_empty() {
                    println!("The world has no datapacks.");
                }
                for p in &list {
                    fila!(
                        "{:<9} {:<8} {:>9}  {}",
                        if p.enabled { "enabled" } else { "disabled" },
                        if p.is_dir { "folder" } else { "zip" },
                        fmt_bytes(p.size_bytes),
                        p.name
                    );
                }
            });
        }
        DatapackCmd::Enable {
            instance,
            world,
            name,
        } => set_datapack(core, out, &instance, &world, &name, true).await?,
        DatapackCmd::Disable {
            instance,
            world,
            name,
        } => set_datapack(core, out, &instance, &world, &name, false).await?,
        DatapackCmd::Remove {
            instance,
            world,
            name,
        } => {
            let id = core.find_instance(&instance).await?.id;
            core.remove_datapack(&id, &world, &name).await?;
            out.value(&serde_json::json!({ "removed": name }), || {
                println!("Datapack {name} deleted.")
            });
        }
    }
    Ok(())
}

fn fmt_bytes(n: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = n as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{n} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// `YYYY-MM-DD HH:MM` in UTC from Unix seconds. Print it with "UTC": the app shows local time.
fn fmt_utc(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Days since 1970-01-01 → civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}",
        rem / 3_600,
        rem % 3_600 / 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn el_aviso_de_tarea_sale_en_texto_y_como_evento_con_json() {
        use lcore::events::NoticeKind;
        let e = Event::Notice {
            task_id: 4,
            stage: "libraries".into(),
            kind: NoticeKind::UnverifiedDownload,
            target: "https://maven.ejemplo/a/b.jar".into(),
        };
        let texto = linea_aviso(false, &e).unwrap();
        assert!(
            texto.starts_with("warning: https://maven.ejemplo/a/b.jar"),
            "{texto}"
        );
        assert!(texto.contains("could not verify"), "{texto}");
        let json = linea_aviso(true, &e).unwrap();
        assert!(!json.contains('\n'), "una línea: {json}");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&json).unwrap(),
            serde_json::json!({"type": "notice", "task_id": 4, "stage": "libraries",
                "kind": "unverified_download", "target": "https://maven.ejemplo/a/b.jar"})
        );
        // A target with control sequences does not reach the terminal raw.
        let sucio = Event::Notice {
            task_id: 4,
            stage: "libraries".into(),
            kind: NoticeKind::UnverifiedDownload,
            target: "https://m/\u{1b}[31mx.jar".into(),
        };
        assert!(!linea_aviso(false, &sucio).unwrap().contains('\u{1b}'));
        // What is not a warning has no line.
        assert_eq!(linea_aviso(true, &Event::AccountsChanged), None);
    }

    #[test]
    fn avisos_dentro_del_objeto_y_aparte_en_listas() {
        let w = || vec!["uno".to_owned()];
        let (v, rest) = with_warnings(serde_json::json!({"a": 1}), w());
        assert_eq!(v, serde_json::json!({"a": 1, "warnings": ["uno"]}));
        assert!(rest.is_empty());
        // They are added to those the result already has.
        let (v, _) = with_warnings(serde_json::json!({"warnings": ["cero"]}), w());
        assert_eq!(v["warnings"], serde_json::json!(["cero", "uno"]));
        // A list does not change shape: the warnings are kept apart.
        let (v, rest) = with_warnings(serde_json::json!([1, 2]), w());
        assert_eq!(v, serde_json::json!([1, 2]));
        assert_eq!(rest, w());
        // With no warnings the key is not added.
        let (v, _) = with_warnings(serde_json::json!({"a": 1}), Vec::new());
        assert!(v.get("warnings").is_none());
    }

    /// The rows of the "Exit codes" table in docs/cli-json.md: the document acts as the
    /// specification.
    fn codigos_documentados() -> Vec<(u8, Vec<String>)> {
        let doc = include_str!("../../../docs/cli-json.md");
        let tabla = doc.split("## Exit codes").nth(1).expect("tabla");
        tabla
            .lines()
            .filter_map(|l| {
                let celdas: Vec<&str> = l.split('|').map(str::trim).collect();
                let codigo = celdas.get(1)?.parse().ok()?;
                let errores = celdas.get(3)?.split('`').skip(1).step_by(2);
                Some((codigo, errores.map(str::to_owned).collect()))
            })
            .collect()
    }

    #[test]
    fn el_codigo_de_salida_de_cada_error_es_el_documentado() {
        let net = reqwest::Client::new()
            .get("http://[no es una url")
            .build()
            .unwrap_err();
        let io = || std::io::Error::other("x");
        // When you add an `Error` variant, add it here: `exit_code` forces you to classify it,
        // but nothing forces you to test it in this list.
        let errores = vec![
            Error::Io {
                path: "p".into(),
                source: io(),
            },
            Error::Json {
                context: "c".into(),
                source: serde_json::from_str::<u8>("x").unwrap_err(),
            },
            Error::Network(net),
            Error::ProgramNetwork("n".into()),
            Error::HttpStatus {
                status: 500,
                url: "u".into(),
            },
            Error::Offline { url: "u".into() },
            Error::InvalidPath("p".into()),
            Error::Secrets("s".into()),
            Error::Auth(lcore::auth::AuthError::SessionExpired),
            Error::Auth(lcore::auth::AuthError::MicrosoftRequired),
            Error::HashMismatch {
                url: "u".into(),
                expected: "a".into(),
                actual: "b".into(),
            },
            Error::VersionNotFound("v".into()),
            Error::JavaRequired { major: 21 },
            Error::GameAlreadyRunning,
            Error::InstanceRunning("i".into()),
            Error::InstanceNotFound("i".into()),
            Error::NoInstanceOfEdition("java"),
            Error::AmbiguousInstance {
                query: "q".into(),
                candidates: vec!["a".into()],
            },
            Error::ImportRunning,
            Error::UpgradeChanged("x".into()),
            Error::AccountNotFound("a".into()),
            Error::CurseForgeKeyMissing,
            Error::UpdateRejected("r".into()),
            Error::InvalidInput("i".into()),
            Error::AlreadyExists("i".into()),
            Error::SignatureInvalid { what: "w".into() },
            Error::HorizonIncompatible("h".into()),
            Error::HorizonPrepareFailed("h".into()),
            Error::LanUnsupported {
                loader: "forge".into(),
                mc: "1.21.1".into(),
                dependency: None,
            },
            Error::Invite(InviteError::Damaged),
            Error::Invite(InviteError::NotE4mc("a.example".into())),
            Error::Invite(InviteError::WorldClosed),
            Error::Invite(InviteError::Unreachable("x".into())),
            Error::Invite(InviteError::UnknownVersion("x".into())),
            Error::ServerNotFound("s".into()),
            Error::ConsentRequired("s".into()),
            Error::ServerRunning("s".into()),
            Error::ServerNotRunning("s".into()),
        ];
        let tabla = codigos_documentados();
        for e in &errores {
            let code = exit_code(e);
            let (_, kinds) = tabla
                .iter()
                .find(|(c, _)| *c == code)
                .unwrap_or_else(|| panic!("el código {code} de {e} no está en cli-json.md"));
            let kind = e.kind();
            // The table says «errores de `auth`» for all the `auth_*` ones.
            let documentado = kinds.iter().any(|k| k == kind)
                || (kind.starts_with("auth_") && kinds.iter().any(|k| k == "auth"));
            assert!(
                documentado,
                "{kind} sale con {code}, que cli-json.md asigna a {kinds:?}"
            );
            let out = Out::new(true);
            let body = error_json(e, &out);
            assert_eq!(body["exit_code"], code);
            assert_eq!(body["error"], kind);
        }
    }

    #[test]
    fn el_codigo_del_login_no_va_a_stdout_con_json() {
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        announce_device_code(
            &Out::new(true),
            "https://ms/link",
            "AB-CD",
            &mut stdout,
            &mut stderr,
        );
        assert!(stdout.is_empty(), "{}", String::from_utf8_lossy(&stdout));
        let linea: serde_json::Value = serde_json::from_slice(&stderr).unwrap();
        assert_eq!(linea["user_code"], "AB-CD");
        assert_eq!(linea["verification_uri"], "https://ms/link");

        // In text mode it is read on stdout.
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        announce_device_code(
            &Out::new(false),
            "https://ms/link",
            "AB-CD",
            &mut stdout,
            &mut stderr,
        );
        let texto = String::from_utf8(stdout).unwrap();
        assert!(texto.contains("AB-CD") && texto.contains("https://ms/link"));
        assert!(stderr.is_empty());
    }

    #[test]
    fn un_resultado_que_no_se_serializa_es_un_error_y_no_un_exito_vacio() {
        // A map with keys that are not text has no JSON form.
        let malo: std::collections::BTreeMap<(u8, u8), u8> = [((1, 2), 3)].into();
        let out = Out::new(true);
        out.value(&malo, || {});
        let e = out.take_failure().expect("fallo registrado");
        assert_eq!(exit_code(&e), 1);
        assert_eq!(error_json(&e, &out)["error"], "json");
        // A good one leaves no failure.
        out.value(&serde_json::json!({"a": 1}), || {});
        assert!(out.take_failure().is_none());
    }

    #[test]
    fn el_error_lleva_el_backup_previo() {
        let out = Out::new(true);
        let e = Error::Offline { url: "x".into() };
        assert!(error_json(&e, &out).get("backup").is_none());
        out.set_backup(BackupEntry {
            id: "backup-1".into(),
            created_at: 1,
            size_bytes: 0,
            pinned: false,
            label: None,
            automatic: false,
        });
        let body = error_json(&e, &out);
        assert_eq!(body["error"], "offline");
        assert_eq!(body["backup"]["id"], "backup-1");
    }

    #[test]
    fn el_error_lleva_causa_y_detalle() {
        let out = Out::new(true);
        let e = Error::HttpStatus {
            status: 503,
            url: "https://api.modrinth.com/v2/x".into(),
        };
        let body = error_json(&e, &out);
        assert_eq!(body["error"], "http_status");
        assert_eq!(body["exit_code"], 5);
        assert_eq!(body["cause"], "server_error");
        assert_eq!(body["message"], e.to_string());
        assert_eq!(body["detail"], "HTTP 503 at https://api.modrinth.com/v2/x");
        // With no known cause there is no `cause` field, but there is detail.
        let body = error_json(&Error::Offline { url: "x".into() }, &out);
        assert!(body.get("cause").is_none(), "{body}");
        assert_eq!(body["detail"], body["message"]);
    }

    #[test]
    fn destinos_de_la_skill() {
        let home = Some(PathBuf::from("/h"));
        let none = |_: &str| None;
        assert_eq!(
            skill_dir("claude", none, home.clone()).unwrap(),
            PathBuf::from("/h/.claude/skills")
        );
        assert_eq!(
            skill_dir("codex", none, home.clone()).unwrap(),
            PathBuf::from("/h/.codex/skills")
        );
        let codex_home = |k: &str| (k == "CODEX_HOME").then(|| "/c".into());
        assert_eq!(
            skill_dir("codex", codex_home, home.clone()).unwrap(),
            PathBuf::from("/c/skills")
        );
        assert_eq!(
            skill_dir("/tmp/x", none, None).unwrap(),
            PathBuf::from("/tmp/x")
        );
        assert!(skill_dir("claude", none, None).is_err());
        // The bundled skill has the Agent Skills format.
        assert!(SKILL_MD.starts_with("---\nname: shard\ndescription: "));
    }

    #[test]
    fn fechas_y_tamanos() {
        assert_eq!(fmt_utc(0), "1970-01-01 00:00");
        assert_eq!(fmt_utc(1_791_764_045), "2026-10-12 00:14");
        assert_eq!(fmt_utc(951_782_400 + 3_600), "2000-02-29 01:00");
        assert_eq!(fmt_bytes(12), "12 B");
        assert_eq!(fmt_bytes(1536), "1.5 KB");
        assert_eq!(fmt_bytes(5 * 1024 * 1024 * 1024), "5.0 GB");
    }

    /// Fixed seed and no persistence for the properties below.
    fn config() -> proptest::test_runner::Config {
        proptest::test_runner::Config {
            cases: 256,
            rng_seed: proptest::test_runner::RngSeed::Fixed(0x53_4841_5244),
            failure_persistence: None,
            ..proptest::test_runner::Config::default()
        }
    }

    /// If `content updates --apply` fails after the previous backup, the error JSON carries it
    /// (`backup.id`) and warns how to go back.
    mod actualizacion_a_medias_propiedades {
        use super::*;
        use proptest::prelude::*;

        fn backup(id: String, automatic: bool) -> BackupEntry {
            BackupEntry {
                id,
                created_at: 1,
                size_bytes: 0,
                pinned: false,
                label: None,
                automatic,
            }
        }

        /// Errors that `apply_updates` can return halfway (network, disk, hash).
        fn error(n: u8) -> Error {
            match n % 3 {
                0 => Error::Offline { url: "x".into() },
                1 => Error::HttpStatus {
                    status: 503,
                    url: "https://api.modrinth.com/v2/x".into(),
                },
                _ => Error::HashMismatch {
                    url: "x".into(),
                    expected: "a".into(),
                    actual: "b".into(),
                },
            }
        }

        proptest! {
            #![proptest_config(config())]

            #[test]
            fn con_backup_el_error_lo_trae_y_avisa(
                instancia in "[a-z0-9][a-z0-9_.-]{0,15}",
                id in "backup-[0-9]{1,10}",
                automatic in any::<bool>(),
                n in any::<u8>(),
            ) {
                let out = Out::new(true);
                anotar_actualizacion_a_medias(&out, &instancia, Some(backup(id.clone(), automatic)));
                let e = error(n);
                let body = error_json(&e, &out);
                prop_assert_eq!(body["backup"]["id"].as_str(), Some(id.as_str()));
                prop_assert_eq!(body["exit_code"].as_u64(), Some(u64::from(exit_code(&e))));
                let avisos = body["warnings"].as_array().expect("falta warnings");
                prop_assert_eq!(avisos.len(), 1);
                let aviso = avisos[0].as_str().unwrap();
                let orden = format!("shard backup restore {instancia} {id}");
                prop_assert!(aviso.contains(&orden), "{} no contiene {}", aviso, orden);
            }

            #[test]
            fn sin_backup_el_error_no_trae_backup_ni_avisos(
                instancia in "[a-z0-9][a-z0-9_.-]{0,15}",
                n in any::<u8>(),
            ) {
                let out = Out::new(true);
                anotar_actualizacion_a_medias(&out, &instancia, None);
                let body = error_json(&error(n), &out);
                prop_assert!(body.get("backup").is_none());
                prop_assert!(body.get("warnings").is_none());
            }
        }
    }

    /// `newer_than` compares numeric versions as tuples and never gives `true` if one of them
    /// is not a version number (snapshots like `24w10a`).
    mod newer_than_propiedades {
        use super::super::newer_than;
        use super::config;
        use proptest::prelude::*;

        fn texto(t: &(u32, u32, Option<u32>)) -> String {
            match t.2 {
                Some(p) => format!("{}.{}.{p}", t.0, t.1),
                None => format!("{}.{}", t.0, t.1),
            }
        }

        fn tupla(t: &(u32, u32, Option<u32>)) -> (u32, u32, u32) {
            (t.0, t.1, t.2.unwrap_or(0))
        }

        fn numerica() -> impl Strategy<Value = (u32, u32, Option<u32>)> {
            (0u32..3, 0u32..30, prop::option::of(0u32..10))
        }

        proptest! {
            #![proptest_config(config())]

            #[test]
            fn compara_como_tuplas(a in numerica(), b in numerica()) {
                let (ta, tb) = (texto(&a), texto(&b));
                prop_assert_eq!(newer_than(&ta, &tb), tupla(&a) > tupla(&b), "{} vs {}", ta, tb);
                // Antisymmetric, and a version is not later than itself.
                prop_assert!(!(newer_than(&ta, &tb) && newer_than(&tb, &ta)));
                prop_assert!(!newer_than(&ta, &ta));
            }

            /// `1.21-pre1` and `1.21.2-rc1` are real Mojang ids: they go before their version and
            /// after everything earlier than it.
            #[test]
            fn una_prerrelease_va_antes_que_su_version(
                a in numerica(),
                b in numerica(),
                tipo in prop::sample::select(&["pre", "rc"][..]),
                n in 1u32..10,
            ) {
                let (ta, tb) = (texto(&a), texto(&b));
                let previa = format!("{ta}-{tipo}{n}");
                prop_assert!(!newer_than(&previa, &ta), "{} vs {}", previa, ta);
                prop_assert!(newer_than(&ta, &previa), "{} vs {}", ta, previa);
                prop_assert_eq!(newer_than(&previa, &tb), tupla(&a) > tupla(&b), "{} vs {}", previa, tb);
                prop_assert_eq!(newer_than(&tb, &previa), tupla(&b) >= tupla(&a), "{} vs {}", tb, previa);
            }

            #[test]
            fn lo_que_no_es_numero_nunca_es_posterior(
                a in numerica(),
                snapshot in "[0-9]{2}w[0-9]{2}[a-e]",
                palabra in "[a-z]{1,8}",
            ) {
                let t = texto(&a);
                for raro in [&snapshot, &palabra] {
                    prop_assert!(!newer_than(raro, &t), "{} vs {}", raro, t);
                    prop_assert!(!newer_than(&t, raro), "{} vs {}", t, raro);
                }
            }
        }
    }

    /// `find_server` with an empty or whitespace-only query never resolves anything; if it
    /// resolves, it is by exact id, case-insensitive name or a non-empty prefix that fits only
    /// one server.
    mod find_server_propiedades {
        use super::super::find_server;
        use super::config;
        use lcore::Error;
        use lcore::servers::Server;
        use proptest::prelude::*;

        fn servidor(id: &str, name: &str) -> Server {
            Server {
                id: id.to_owned(),
                name: name.to_owned(),
                address: format!("{id}.example.com"),
                instance_id: None,
                account_id: None,
                extra: Default::default(),
            }
        }

        /// 0 to 4 servers with different ids that sometimes share a prefix.
        fn lista() -> impl Strategy<Value = Vec<Server>> {
            prop::collection::vec(
                (
                    prop::sample::select(vec!["srv", "srv-b", "otro", "ñu", "a"]),
                    prop::sample::select(vec!["Survival", "survival", "Otro", "x y", "srv"]),
                ),
                0..5,
            )
            .prop_map(|v| {
                v.iter()
                    .enumerate()
                    .map(|(k, (id, name))| servidor(&format!("{id}-{k}"), name))
                    .collect()
            })
        }

        proptest! {
            #![proptest_config(config())]

            #[test]
            fn consulta_vacia_no_resuelve_nada(
                lista in lista(),
                i in 0usize..6,
                largo in 0usize..8,
                tipo in 0usize..6,
                libre in "\\PC{0,12}",
            ) {
                let elegido = (!lista.is_empty()).then(|| &lista[i % lista.len()]);
                let q = match (tipo, elegido) {
                    (0, _) => String::new(),
                    (1, _) => " \t ".to_owned(),
                    (2, Some(s)) => s.id.clone(),
                    (3, Some(s)) => s.id.chars().take(largo).collect(),
                    (4, Some(s)) => s.name.to_uppercase(),
                    _ => libre,
                };
                let real = find_server(&lista, &q);
                if q.trim().is_empty() {
                    prop_assert!(
                        matches!(real, Err(Error::InvalidInput(_))),
                        "consulta {:?}: {:?}", q, real.map(|s| &s.id)
                    );
                } else if let Ok(s) = real {
                    let prefijos = lista.iter().filter(|x| x.id.starts_with(&q)).count();
                    prop_assert!(
                        q == s.id
                            || s.name.to_lowercase() == q.to_lowercase()
                            || (s.id.starts_with(&q) && prefijos == 1),
                        "consulta {:?} resolvió {:?}", q, s.id
                    );
                }
            }
        }
    }
}

/// The exit codes come from the table in docs/cli-json.md, not from a copy in the test.
#[cfg(test)]
mod codigos_de_salida {
    use std::collections::BTreeMap;

    use lcore::auth::AuthError;

    use super::*;

    /// `error` → code, according to the "Exit codes" table of the documentation.
    fn tabla() -> BTreeMap<String, u8> {
        let doc = include_str!("../../../docs/cli-json.md");
        let seccion = doc
            .split("## Exit codes")
            .nth(1)
            .and_then(|s| s.split("\n## ").next())
            .expect("the \"Exit codes\" section is missing");
        let mut out = BTreeMap::new();
        for fila in seccion.lines().filter(|l| l.starts_with('|')) {
            let celdas: Vec<&str> = fila.split('|').collect();
            let Ok(codigo) = celdas[1].trim().parse::<u8>() else {
                continue;
            };
            // Names go between backticks.
            for (i, nombre) in celdas[3].split('`').enumerate() {
                if i % 2 == 1 {
                    out.insert(nombre.to_owned(), codigo);
                }
            }
        }
        out
    }

    fn un_error_de_red() -> reqwest::Error {
        reqwest::Client::new()
            .get("http://[::1")
            .build()
            .unwrap_err()
    }

    /// One instance of each `Error` variant.
    fn errores() -> Vec<Error> {
        let io = || std::io::Error::other("x");
        vec![
            Error::Io {
                path: PathBuf::from("x"),
                source: io(),
            },
            Error::Json {
                context: "x".into(),
                source: serde_json::from_str::<u8>("x").unwrap_err(),
            },
            Error::Network(un_error_de_red()),
            Error::ProgramNetwork("x".into()),
            Error::HttpStatus {
                status: 500,
                url: "x".into(),
            },
            Error::Offline { url: "x".into() },
            Error::InvalidPath("x".into()),
            Error::Secrets("x".into()),
            Error::HashMismatch {
                url: "x".into(),
                expected: "a".into(),
                actual: "b".into(),
            },
            Error::VersionNotFound("x".into()),
            Error::JavaRequired { major: 21 },
            Error::JavaDownloadFailed {
                major: 21,
                failures: vec![("Adoptium", "HTTP 403".into())],
            },
            Error::GameAlreadyRunning,
            Error::InstanceRunning("x".into()),
            Error::InstanceNotFound("x".into()),
            Error::NoInstanceOfEdition("java"),
            Error::AmbiguousInstance {
                query: "x".into(),
                candidates: vec!["a".into(), "b".into()],
            },
            Error::ImportRunning,
            Error::UpgradeChanged("x".into()),
            Error::AccountNotFound("x".into()),
            Error::CurseForgeKeyMissing,
            Error::UpdateRejected("x".into()),
            Error::InvalidInput("x".into()),
            Error::AlreadyExists("x".into()),
            Error::SignatureInvalid { what: "x".into() },
            Error::HorizonIncompatible("x".into()),
            Error::HorizonPrepareFailed("x".into()),
            Error::InstanceIdCaseConflict {
                id: "a".into(),
                existing: "A".into(),
            },
            Error::LanUnsupported {
                loader: "x".into(),
                mc: "x".into(),
                dependency: None,
            },
            Error::ServerNotFound("x".into()),
            Error::ConsentRequired("x".into()),
            Error::ServerRunning("x".into()),
            Error::ServerNotRunning("x".into()),
            Error::Invite(InviteError::Damaged),
            Error::Invite(InviteError::NotE4mc("x".into())),
            Error::Invite(InviteError::WorldClosed),
            Error::Invite(InviteError::Unreachable("x".into())),
            Error::Invite(InviteError::UnknownVersion("x".into())),
        ]
    }

    /// Number of `Error` variants. No wildcard: a new variant does not compile until it is
    /// added here, and then `VARIANTES` must be raised and the variant put in `errores()` (or
    /// in the `auth` test). Those of `Error::Invite` count one by one.
    const VARIANTES: usize = 39;

    fn numero(e: &Error) -> usize {
        match e {
            Error::Io { .. } => 0,
            Error::Json { .. } => 1,
            Error::Network(_) => 2,
            Error::HttpStatus { .. } => 3,
            Error::Offline { .. } => 4,
            Error::InvalidPath(_) => 5,
            Error::Secrets(_) => 6,
            Error::Auth(_) => 7,
            Error::HashMismatch { .. } => 8,
            Error::VersionNotFound(_) => 9,
            Error::JavaRequired { .. } => 10,
            Error::GameAlreadyRunning => 11,
            Error::InstanceRunning(_) => 12,
            Error::InstanceNotFound(_) => 13,
            Error::AmbiguousInstance { .. } => 14,
            Error::AccountNotFound(_) => 15,
            Error::CurseForgeKeyMissing => 16,
            Error::UpdateRejected(_) => 17,
            Error::InvalidInput(_) => 18,
            Error::SignatureInvalid { .. } => 19,
            Error::HorizonIncompatible(_) => 20,
            Error::HorizonPrepareFailed(_) => 21,
            Error::InstanceIdCaseConflict { .. } => 22,
            Error::NoInstanceOfEdition(_) => 23,
            Error::LanUnsupported { .. } => 24,
            Error::ServerNotFound(_) => 25,
            Error::ConsentRequired(_) => 26,
            Error::ServerRunning(_) => 27,
            Error::ServerNotRunning(_) => 28,
            Error::ImportRunning => 29,
            Error::Invite(InviteError::Damaged) => 30,
            Error::Invite(InviteError::NotE4mc(_)) => 31,
            Error::Invite(InviteError::WorldClosed) => 32,
            Error::Invite(InviteError::Unreachable(_)) => 33,
            Error::Invite(InviteError::UnknownVersion(_)) => 34,
            Error::JavaDownloadFailed { .. } => 35,
            Error::AlreadyExists(_) => 36,
            Error::ProgramNetwork(_) => 37,
            Error::UpgradeChanged(_) => 38,
        }
    }

    #[test]
    fn el_codigo_de_salida_de_cada_error_es_el_de_la_tabla() {
        let tabla = tabla();
        let mut vistos = Vec::new();
        // `Auth` is tested separately, with one instance of each account error.
        let mut numeros =
            std::collections::BTreeSet::from([numero(&Error::Auth(AuthError::MicrosoftRequired))]);
        for e in errores() {
            assert!(
                numeros.insert(numero(&e)),
                "variante repetida: {}",
                e.kind()
            );
            // The `auth` ones go together in one row (with `microsoft_required`).
            let esperado = tabla.get(e.kind()).copied();
            assert_eq!(esperado, Some(exit_code(&e)), "{}: {e}", e.kind());
            vistos.push(e.kind().to_owned());
        }
        assert_eq!(
            numeros,
            (0..VARIANTES).collect(),
            "falta una variante de Error en errores()"
        );
        // The table does not name errors that do not exist (except `auth` and `clap`, which are
        // families).
        for nombre in tabla.keys() {
            let familia = matches!(nombre.as_str(), "auth" | "clap" | "microsoft_required");
            assert!(
                familia || vistos.contains(nombre),
                "la tabla nombra {nombre}, que no es un error"
            );
        }
    }

    /// Number of `AuthError` variants. Same as `VARIANTES`: a new variant does not compile
    /// until it is added to `numero_auth`, and then this must be raised and the variant put in
    /// the test list.
    const VARIANTES_AUTH: usize = 14;

    fn numero_auth(e: &AuthError) -> usize {
        match e {
            AuthError::DeviceCodeExpired => 0,
            AuthError::DeviceCodeDeclined => 1,
            AuthError::Msa { .. } => 2,
            AuthError::SessionExpired => 3,
            AuthError::LegacyMsaSession => 4,
            AuthError::InvalidCredentials => 5,
            AuthError::Xbox { .. } => 6,
            AuthError::NotEntitled => 7,
            AuthError::NoProfile => 8,
            AuthError::RefreshTokenMissing => 9,
            AuthError::InvalidOfflineName(_) => 10,
            AuthError::OfflineAccount => 11,
            AuthError::MicrosoftRequired => 12,
            AuthError::Unexpected { .. } => 13,
        }
    }

    #[test]
    fn los_errores_de_cuenta_salen_con_el_codigo_de_cuentas() {
        let esperado = tabla()["auth"];
        let variantes = [
            AuthError::DeviceCodeExpired,
            AuthError::DeviceCodeDeclined,
            AuthError::Msa {
                code: "x".into(),
                description: "x".into(),
            },
            AuthError::SessionExpired,
            AuthError::LegacyMsaSession,
            AuthError::InvalidCredentials,
            AuthError::Xbox {
                xerr: 1,
                message: "x".into(),
            },
            AuthError::NotEntitled,
            AuthError::NoProfile,
            AuthError::RefreshTokenMissing,
            AuthError::InvalidOfflineName("x".into()),
            AuthError::OfflineAccount,
            AuthError::MicrosoftRequired,
            AuthError::Unexpected {
                service: "x",
                detail: "x".into(),
            },
        ];
        let mut numeros = std::collections::BTreeSet::new();
        for v in variantes {
            assert!(numeros.insert(numero_auth(&v)), "variante repetida: {v}");
            let e = Error::Auth(v);
            assert_eq!(exit_code(&e), esperado, "{}", e.kind());
        }
        assert_eq!(
            numeros,
            (0..VARIANTES_AUTH).collect(),
            "falta una variante de AuthError en la lista"
        );
        assert_eq!(tabla()["microsoft_required"], esperado);
    }
}
