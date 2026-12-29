//! Catalog of CLI commands for the MCP: `find_command` queries it and `run_command` runs
//! its commands in the same process, with the same function as the CLI (`execute`) and its
//! `--json` output. It comes from the clap tree (`Cli::command()`): each leaf subcommand is
//! a command, with clap's help as its description. Which ones are read-only or destructive,
//! the example and what is left out (with its reason) are declared in `TABLE`, by path; a
//! test fails if a leaf appears that has not been decided. What the AI reads (descriptions,
//! reasons, errors) is in English.

use std::any::TypeId;

use clap::{ArgAction, CommandFactory, Parser};
use lcore::{Error, Result};
use serde_json::{Map, Value, json};

use crate::{Cli, Command};

/// What a command does with the user's data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// Only reads (it may use the network).
    Read,
    /// Writes or downloads without losing anything (or with a backup first).
    Write,
    /// Deletes, overwrites or closes something: `run_command` asks for `confirm: true`.
    Destructive,
}

impl Access {
    fn as_str(self) -> &'static str {
        match self {
            Access::Read => "read",
            Access::Write => "write",
            Access::Destructive => "destructive",
        }
    }
}

/// How a CLI leaf reaches the MCP.
#[derive(Clone, Copy, Debug)]
pub enum Cover {
    /// `run_command` runs it. `example`: example arguments, in JSON; `tool`: the dedicated tool
    /// that does the same with its own schema, if there is one; `confirm`: why it asks for
    /// `confirm: true` even if it is not destructive (except with `dry_run: true`), in English.
    Run {
        access: Access,
        example: &'static str,
        tool: Option<&'static str>,
        confirm: Option<&'static str>,
    },
    /// Only with its dedicated tool.
    Tool(&'static str),
    /// Left out on purpose; the reason, in English.
    Excluded(&'static str),
    /// The task asked for it and the CLI does not do it yet (it is not a leaf); the reason, in
    /// English.
    Pending(&'static str),
}

pub struct Entry {
    pub path: &'static str,
    pub cover: Cover,
}

const fn run(path: &'static str, access: Access, example: &'static str) -> Entry {
    Entry {
        path,
        cover: Cover::Run {
            access,
            example,
            tool: None,
            confirm: None,
        },
    }
}

const fn read(path: &'static str, example: &'static str) -> Entry {
    run(path, Access::Read, example)
}

const fn write(path: &'static str, example: &'static str) -> Entry {
    run(path, Access::Write, example)
}

const fn destructive(path: &'static str, example: &'static str) -> Entry {
    run(path, Access::Destructive, example)
}

const fn tool(path: &'static str, tool: &'static str) -> Entry {
    Entry {
        path,
        cover: Cover::Tool(tool),
    }
}

const fn excluded(path: &'static str, reason: &'static str) -> Entry {
    Entry {
        path,
        cover: Cover::Excluded(reason),
    }
}

impl Entry {
    /// The same command has a dedicated tool.
    const fn or(self, tool: &'static str) -> Entry {
        match self.cover {
            Cover::Run {
                access,
                example,
                confirm,
                ..
            } => Entry {
                path: self.path,
                cover: Cover::Run {
                    access,
                    example,
                    tool: Some(tool),
                    confirm,
                },
            },
            _ => self,
        }
    }

    /// It asks for `confirm: true` whenever it writes (without `dry_run`), because of `reason`.
    const fn confirm(self, reason: &'static str) -> Entry {
        match self.cover {
            Cover::Run {
                access,
                example,
                tool,
                ..
            } => Entry {
                path: self.path,
                cover: Cover::Run {
                    access,
                    example,
                    tool,
                    confirm: Some(reason),
                },
            },
            _ => self,
        }
    }
}

const SECRET: &str = "it stores or deletes the CurseForge API key: agents never read or write \
                      secrets; the user runs it in a terminal";
const ACCOUNTS: &str = "accounts, sign-in and tokens stay with the user: run it in a terminal \
                        or in the app";
const SKIN: &str = "it changes the account's skin or cape on Mojang's servers: left to the user";
const FOREIGN_RUNTIME: &str = "it brings the JVM arguments of the imported instances (they can \
                               load code with -javaagent) from a folder outside Shard";

/// What the MCP does with each CLI leaf (and what is pending). A test compares it with the
/// clap tree: a new leaf not decided here makes it fail.
pub const TABLE: &[Entry] = &[
    read("paths", "{}"),
    read("settings show", "{}"),
    write(
        "settings set",
        r#"{"key": "default-memory-mb", "value": "4096"}"#,
    ),
    excluded("settings set-curseforge-key", SECRET),
    excluded("settings clear-curseforge-key", SECRET),
    excluded("account list", ACCOUNTS),
    excluded("account login", ACCOUNTS),
    excluded("account add-offline", ACCOUNTS),
    excluded("account add-shard", ACCOUNTS),
    excluded("account use", ACCOUNTS),
    excluded("account remove", ACCOUNTS),
    excluded("account refresh", ACCOUNTS),
    excluded("account profile", ACCOUNTS),
    excluded("skin set-url", SKIN),
    excluded("skin upload", SKIN),
    excluded("skin reset", SKIN),
    excluded("cape use", SKIN),
    excluded("cape hide", SKIN),
    read("version list", r#"{"snapshots": true}"#),
    write("version install", r#"{"id": "1.21.1"}"#),
    read("loader versions", r#"{"loader": "fabric", "mc": "1.21.1"}"#),
    read("instance list", r#"{"edition": "java"}"#).or("list_instances"),
    write(
        "instance create",
        r#"{"name": "Survival 1.21", "mc": "1.21.1", "loader": "fabric"}"#,
    )
    .or("create_instance"),
    read("instance show", r#"{"instance": "my-pack"}"#).or("instance_details"),
    write(
        "instance set",
        r#"{"instance": "my-pack", "key": "memory-mb", "value": "4096"}"#,
    ),
    write(
        "instance update-loader",
        r#"{"instance": "my-pack", "dry_run": true}"#,
    ),
    tool("instance upgrade", "upgrade_instance"),
    destructive("instance delete", r#"{"instance": "my-pack"}"#),
    read("instance trash", "{}"),
    write("instance restore", r#"{"trash_id": "my-pack__1734500000"}"#),
    destructive("instance purge", r#"{"trash_id": "my-pack__1734500000"}"#),
    destructive("instance stop", r#"{"instance": "my-pack"}"#).or("stop_instance"),
    write(
        "instance duplicate",
        r#"{"instance": "my-pack", "name": "My pack (test)"}"#,
    ),
    tool("launch", "launch_instance"),
    read("java list", "{}"),
    read("java find", r#"{"major": 21}"#),
    write("java install", r#"{"major": 21}"#),
    write("import dot-minecraft", r#"{"dry_run": true}"#),
    write("import prism", r#"{"dry_run": true}"#).confirm(FOREIGN_RUNTIME),
    write("import atlauncher", r#"{"dry_run": true}"#).confirm(FOREIGN_RUNTIME),
    write("import curseforge", r#"{"dry_run": true}"#).confirm(FOREIGN_RUNTIME),
    write("import modrinth-app", r#"{"dry_run": true}"#).confirm(FOREIGN_RUNTIME),
    write("import roxy", r#"{"dry_run": true}"#).confirm(
        "it brings the JVM arguments of the imported instances (they can load code with \
         -javaagent) and, without no_link, Java runtimes that launch_instance then runs, \
         from a folder outside Shard",
    ),
    write(
        "backup create",
        r#"{"instance": "my-pack", "label": "before updating mods"}"#,
    )
    .or("create_backup"),
    read("backup list", r#"{"instance": "my-pack"}"#),
    destructive(
        "backup restore",
        r#"{"instance": "my-pack", "backup_id": "backup-1734500000"}"#,
    )
    .or("restore_backup"),
    destructive(
        "backup delete",
        r#"{"instance": "my-pack", "backup_id": "backup-1734500000"}"#,
    ),
    write(
        "backup pin",
        r#"{"instance": "my-pack", "backup_id": "backup-1734500000"}"#,
    ),
    write(
        "backup unpin",
        r#"{"instance": "my-pack", "backup_id": "backup-1734500000"}"#,
    ),
    write(
        "backup auto",
        r#"{"instance": "my-pack", "enable": true, "interval_hours": 12}"#,
    ),
    excluded(
        "backup run-scheduler",
        "one pass of the backup scheduler, meant for a system timer and not for an agent; \
         use create_backup for a backup now",
    ),
    read("world list", r#"{"instance": "my-pack"}"#),
    write(
        "world rename",
        r#"{"instance": "my-pack", "folder": "New World", "name": "Island"}"#,
    ),
    write(
        "world set",
        r#"{"instance": "my-pack", "folder": "New World", "difficulty": "hard"}"#,
    ),
    destructive(
        "world delete",
        r#"{"instance": "my-pack", "folder": "New World"}"#,
    ),
    read(
        "datapack list",
        r#"{"instance": "my-pack", "world": "New World"}"#,
    ),
    write(
        "datapack enable",
        r#"{"instance": "my-pack", "world": "New World", "name": "terralith.zip"}"#,
    ),
    write(
        "datapack disable",
        r#"{"instance": "my-pack", "world": "New World", "name": "terralith.zip"}"#,
    ),
    destructive(
        "datapack remove",
        r#"{"instance": "my-pack", "world": "New World", "name": "terralith.zip"}"#,
    ),
    read("screenshot list", r#"{"instance": "my-pack"}"#),
    read(
        "content search",
        r#"{"text": "minimap", "kind": "mod", "mc": "1.21.1", "loader": "fabric"}"#,
    )
    .or("search_content"),
    read(
        "content versions",
        r#"{"project": "sodium", "instance": "my-pack"}"#,
    ),
    destructive(
        "content install",
        r#"{"instance": "my-pack", "projects": ["sodium"], "dry_run": true}"#,
    )
    .or("install_content"),
    destructive(
        "content import",
        r#"{"instance": "my-pack", "file": "/home/me/Downloads/faithful.zip"}"#,
    )
    .or("import_content"),
    read("content list", r#"{"instance": "my-pack"}"#).or("instance_details"),
    write(
        "content enable",
        r#"{"instance": "my-pack", "file": "sodium.jar"}"#,
    )
    .or("set_content_enabled"),
    write(
        "content disable",
        r#"{"instance": "my-pack", "file": "sodium.jar"}"#,
    )
    .or("set_content_enabled"),
    destructive(
        "content remove",
        r#"{"instance": "my-pack", "file": "sodium.jar"}"#,
    )
    .or("remove_content"),
    write("content updates", r#"{"instance": "my-pack"}"#).or("check_updates"),
    write("content identify", r#"{"instance": "my-pack"}"#),
    write(
        "modpack install",
        r#"{"source": "/home/me/Downloads/pack.mrpack", "dry_run": true}"#,
    )
    .or("install_modpack"),
    Entry {
        path: "modpack export",
        cover: Cover::Pending(
            "exporting a Java instance as a .mrpack (Modrinth files by hash and URL in \
             modrinth.index.json, the rest in overrides/) is not built yet",
        ),
    },
    read("servers list", "{}"),
    write(
        "servers add",
        r#"{"address": "play.example.org", "name": "Example"}"#,
    ),
    destructive("servers remove", r#"{"server": "Example"}"#),
    write("servers move", r#"{"server": "Example", "index": 0}"#),
    read("servers ping", r#"{"address": "play.example.org"}"#),
    write("servers import", r#"{"instance": "my-pack"}"#),
    tool("logs", "read_logs"),
    write("doctor", r#"{"instance": "my-pack", "identify": true}"#).or("diagnose"),
    excluded("mcp", "it starts this MCP server"),
    excluded(
        "skill install",
        "it writes into the agent's own folders (~/.claude, ~/.codex): the user installs it",
    ),
    excluded(
        "skill show",
        "the same text is the resource shard://skill/SKILL.md",
    ),
    read("horizon builds", "{}"),
    write("horizon install", r#"{"build": "latest", "dry_run": true}"#),
    excluded(
        "horizon import",
        "a local build is not signature-checked and becomes the program Shard runs to \
         launch Horizon: the user imports it in a terminal; horizon install downloads a \
         signed one",
    ),
    write(
        "horizon create",
        r#"{"name": "Horizon", "build": "latest", "dry_run": true}"#,
    ),
    write(
        "horizon prepare",
        r#"{"instance": "my-horizon", "dry_run": true}"#,
    ),
    write(
        "horizon update",
        r#"{"instance": "my-horizon", "dry_run": true}"#,
    ),
    read("engines status", r#"{"edition": "bedrock"}"#).or("engines_status"),
    write(
        "engines install",
        r#"{"engine": "horizon", "dry_run": true}"#,
    )
    .or("install_engine"),
    read("bedrock engines", "{}").or("engines_status"),
    read("bedrock versions", r#"{"engine": "bedrock_on_linux"}"#).or("engines_status"),
    write("bedrock install", r#"{"engine": "bedrock_on_linux"}"#).or("install_engine"),
    // It opens BedrockOnLinux's Microsoft window: the person signs in, as with `account login`.
    excluded("bedrock login", ACCOUNTS),
    write("lan setup", r#"{"instance": "my-pack", "dry_run": true}"#).or("lan_setup"),
    read("lan status", r#"{"instance": "my-pack"}"#),
    read("lan link", r#"{"instance": "my-pack"}"#).or("lan_link"),
    write(
        "lan join",
        r#"{"code": "word-word.cl.e4mc.link", "dry_run": true}"#,
    )
    .confirm("it opens the game and connects it to the address in the code"),
    write("lan off", r#"{"instance": "my-pack"}"#),
    write("host create", r#"{"instance": "my-pack", "dry_run": true}"#),
    read("host list", "{}"),
    read("host status", r#"{"server": "my-pack"}"#),
    excluded(
        "host eula",
        "the person has to read and accept the Minecraft EULA in a terminal",
    ),
    write("host start", r#"{"server": "my-pack"}"#)
        .confirm("it starts a server that keeps running, also after Shard closes"),
    write("host stop", r#"{"server": "my-pack"}"#)
        .confirm("players on the server are disconnected"),
    write("host invite", r#"{"server": "my-pack", "player": "Steve"}"#)
        .confirm("it lets that person join the server"),
    read("host logs", r#"{"server": "my-pack", "tail": 50}"#),
    write("host update-mods", r#"{"server": "my-pack"}"#)
        .confirm("it replaces the server's mods with the instance's"),
    destructive("host remove", r#"{"server": "my-pack"}"#),
    read("update", "{}"),
];

/// Arguments that `run_command` does not accept even though the command does: (path,
/// argument, reason).
pub const EXCLUDED_ARGS: &[(&str, &str, &str)] = &[
    (
        "update",
        "install",
        "installing a new version replaces the running program; checking is allowed",
    ),
    (
        "doctor",
        "bisect",
        "it launches the game again and again for many minutes: the user runs \
         `shard doctor <instance> --bisect` in a terminal",
    ),
    ("doctor", "timeout", "only used with bisect"),
    (
        "lan link",
        "wait",
        "it can block for as long as it is asked: lan_link has wait_seconds, up to 120",
    ),
];

/// What an argument value changes in what `run_command` allows.
#[derive(Clone, Copy, Debug)]
pub enum Rule {
    /// It asks for `confirm: true` even if the command is not destructive; the reason, in
    /// English.
    Confirm(&'static str),
    /// Not accepted (and it does not appear in the schema's `enum`); the reason, in English.
    Excluded(&'static str),
}

/// A value of an argument that changes what `run_command` allows: `value` is that of the
/// clap `enum`, or `None` for any given value (a flag set to `true`).
pub struct ArgRule {
    pub path: &'static str,
    pub arg: &'static str,
    pub value: Option<&'static str>,
    pub rule: Rule,
}

const fn arg_rule(
    path: &'static str,
    arg: &'static str,
    value: Option<&'static str>,
    rule: Rule,
) -> ArgRule {
    ArgRule {
        path,
        arg,
        value,
        rule,
    }
}

/// Values that raise what a command asks for. The same operations in a dedicated tool ask
/// for the same (`apply_fix`, `update_content`): a test in `mcp.rs` checks it. `dry_run:
/// true` never asks for `confirm`.
pub const ARG_RULES: &[ArgRule] = &[
    arg_rule(
        "instance set",
        "key",
        Some("java-path"),
        Rule::Excluded(
            "it points the instance at a program that launch_instance then runs: the user \
             sets the Java path in a terminal",
        ),
    ),
    arg_rule(
        "instance set",
        "key",
        Some("jvm-args"),
        Rule::Confirm("JVM arguments can load code into the game (-javaagent) or run commands"),
    ),
    arg_rule(
        "doctor",
        "fix",
        None,
        Rule::Confirm("it applies a fix to the instance, like apply_fix"),
    ),
    arg_rule(
        "doctor",
        "auto",
        None,
        Rule::Confirm("it applies every fix to the instance, after a backup"),
    ),
    arg_rule(
        "doctor",
        "undo",
        None,
        Rule::Confirm("it puts back the mods and settings from the backup of the last --auto"),
    ),
    arg_rule(
        "content updates",
        "apply",
        None,
        Rule::Confirm("it replaces content files with new versions, like update_content"),
    ),
    arg_rule(
        "lan setup",
        "switch_to_fabric",
        None,
        Rule::Confirm("it moves a Vanilla instance to Fabric (after a backup), like lan_setup"),
    ),
];

/// Argument that does not appear in the schema: `confirm: true` sets it (`world delete
/// --yes`).
const CONFIRM_ARG: &str = "yes";

/// Description of the arguments that repeat in many commands, when clap does not bring its
/// own.
const ARG_HELP: &[(&str, &str)] = &[
    (
        "instance",
        "Instance id from `instance list`, e.g. \"my-pack\"; a unique name or id prefix \
         also works.",
    ),
    (
        "backup_id",
        "Backup id from `backup list`, e.g. \"backup-1734500000\".",
    ),
    (
        "trash_id",
        "Id of a trashed instance from `instance trash`, e.g. \"my-pack__1734500000\".",
    ),
    (
        "folder",
        "World folder from `world list`, e.g. \"New World\".",
    ),
    (
        "world",
        "World folder from `world list`, e.g. \"New World\".",
    ),
    (
        "file",
        "Content file as `content list` shows it, e.g. \"sodium.jar\".",
    ),
    (
        "dry_run",
        "Only show what would happen, without downloading or writing anything.",
    ),
    ("mc", "Minecraft version, e.g. \"1.21.1\"."),
    (
        "loader",
        "Mod loader: vanilla, fabric, quilt, forge or neoforge.",
    ),
    (
        "engine",
        "Engine id from `engines status`, e.g. \"bedrock_on_linux\".",
    ),
    (
        "server",
        "Server id, id prefix or name from `servers list`.",
    ),
    (
        "address",
        "Server address, host or host:port, e.g. \"play.example.org\".",
    ),
    (
        "label",
        "Short note stored with the backup, e.g. \"before updating mods\".",
    ),
    (
        "account",
        "Account id or name; defaults to the active account.",
    ),
    (
        "project",
        "Project slug or id from `content search`, e.g. \"sodium\".",
    ),
];

/// The clap tree already built (with the globals propagated).
fn root() -> clap::Command {
    let mut c = Cli::command();
    c.build();
    c
}

/// The leaves of the tree with their path (`instance set`), without the `help` ones that
/// clap adds.
fn leaves(cmd: &clap::Command) -> Vec<(String, &clap::Command)> {
    fn collect<'a>(
        cmd: &'a clap::Command,
        prefix: &str,
        out: &mut Vec<(String, &'a clap::Command)>,
    ) {
        for sub in cmd.get_subcommands().filter(|s| s.get_name() != "help") {
            let path = if prefix.is_empty() {
                sub.get_name().to_owned()
            } else {
                format!("{prefix} {}", sub.get_name())
            };
            if sub.has_subcommands() {
                collect(sub, &path, out);
            } else {
                out.push((path, sub));
            }
        }
    }
    let mut out = Vec::new();
    collect(cmd, "", &mut out);
    out
}

fn entry(path: &str) -> Option<&'static Entry> {
    TABLE.iter().find(|e| e.path == path)
}

/// Leaves of `root` that `TABLE` does not decide (or marks as pending: they already exist,
/// they must be decided), and entries of `TABLE` (except the pending ones) that are not a
/// leaf.
#[cfg(test)]
fn undecided(root: &clap::Command) -> (Vec<String>, Vec<String>) {
    let hojas: Vec<String> = leaves(root).into_iter().map(|(p, _)| p).collect();
    let sin_decidir = hojas
        .iter()
        .filter(|p| entry(p).is_none_or(|e| matches!(e.cover, Cover::Pending(_))))
        .cloned()
        .collect();
    let sobran = TABLE
        .iter()
        .filter(|e| !matches!(e.cover, Cover::Pending(_)) && !hojas.iter().any(|h| h == e.path))
        .map(|e| e.path.to_owned())
        .collect();
    (sin_decidir, sobran)
}

fn excluded_arg(path: &str, id: &str) -> Option<&'static str> {
    EXCLUDED_ARGS
        .iter()
        .find(|(p, a, _)| *p == path && *a == id)
        .map(|(_, _, r)| *r)
}

fn rules_for<'a>(path: &'a str, arg: &'a str) -> impl Iterator<Item = &'static ArgRule> + 'a {
    ARG_RULES
        .iter()
        .filter(move |r| r.path == path && r.arg == arg)
}

/// The rule that applies to a command's `args`, if any: the given value of its argument
/// (by the name of the clap `enum`, with aliases and ignoring case) is that of the rule, or
/// the rule holds for any value and one was given.
fn rule_hits(path: &str, leaf: &clap::Command, args: &Map<String, Value>) -> Vec<&'static ArgRule> {
    ARG_RULES
        .iter()
        .filter(|r| r.path == path)
        .filter(|r| {
            let Some(dado) = args
                .get(r.arg)
                .filter(|v| !matches!(v, Value::Null | Value::Bool(false)))
            else {
                return false;
            };
            let Some(valor) = r.value else {
                return true;
            };
            let Value::String(dado) = dado else {
                return false;
            };
            leaf.get_arguments()
                .find(|a| a.get_id().as_str() == r.arg)
                .and_then(|a| {
                    a.get_possible_values()
                        .into_iter()
                        .find(|p| p.matches(dado, true))
                })
                .is_some_and(|p| p.get_name() == valor)
        })
        .collect()
}

/// Why an already admitted command asks for `confirm: true` with these `args`, or `None`.
/// The destructive one and the one that carries `confirm` in `TABLE` always ask for it, and
/// a value in `ARG_RULES` can ask for it; with `dry_run: true` nothing asks for it (it
/// changes nothing).
fn confirm_reason(
    path: &str,
    leaf: &clap::Command,
    access: Access,
    confirm: Option<&str>,
    args: &Map<String, Value>,
) -> Option<String> {
    if args.get("dry_run") == Some(&Value::Bool(true)) {
        return None;
    }
    if access == Access::Destructive {
        return Some(format!("`{path}` is destructive"));
    }
    if let Some(m) = confirm {
        return Some(format!("`{path}`: {m}"));
    }
    rule_hits(path, leaf, args)
        .into_iter()
        .find_map(|r| match r.rule {
            Rule::Confirm(m) => Some(format!(
                "`{path}` with {} {}: {m}",
                r.arg,
                r.value.map_or("given".to_owned(), |v| format!("{v:?}"))
            )),
            Rule::Excluded(_) => None,
        })
}

/// A leaf's own arguments: without the globals (`--json`, `--data-dir`...) and without the
/// `--help`/`--version` that clap adds (by their action: `content install --version` is a
/// real argument).
fn own_args(leaf: &clap::Command) -> impl Iterator<Item = &clap::Arg> {
    leaf.get_arguments().filter(|a| {
        !a.is_global_set()
            && !matches!(
                a.get_action(),
                ArgAction::Help | ArgAction::HelpShort | ArgAction::HelpLong | ArgAction::Version
            )
    })
}

/// The arguments of a leaf that the agent sees: its own, without the hidden ones, the
/// excluded ones, or `yes` (`confirm` sets it).
fn visible_args<'a>(path: &str, leaf: &'a clap::Command) -> Vec<&'a clap::Arg> {
    own_args(leaf)
        .filter(|a| {
            let id = a.get_id().as_str();
            !a.is_hide_set() && id != CONFIRM_ARG && excluded_arg(path, id).is_none()
        })
        .collect()
}

fn is_flag(a: &clap::Arg) -> bool {
    matches!(
        a.get_action(),
        ArgAction::SetTrue | ArgAction::SetFalse | ArgAction::Count
    )
}

fn is_many(a: &clap::Arg) -> bool {
    matches!(a.get_action(), ArgAction::Append)
        || a.get_num_args().is_some_and(|n| n.max_values() > 1)
}

fn is_integer(a: &clap::Arg) -> bool {
    let t = a.get_value_parser().type_id();
    [
        TypeId::of::<u8>(),
        TypeId::of::<u16>(),
        TypeId::of::<u32>(),
        TypeId::of::<u64>(),
        TypeId::of::<usize>(),
    ]
    .iter()
    .any(|i| t == *i)
}

fn arg_help(a: &clap::Arg) -> String {
    a.get_long_help()
        .or(a.get_help())
        .map(|h| h.to_string())
        .or_else(|| {
            ARG_HELP
                .iter()
                .find(|(id, _)| *id == a.get_id().as_str())
                .map(|(_, h)| (*h).to_owned())
        })
        .unwrap_or_default()
}

fn about(cmd: &clap::Command) -> String {
    cmd.get_long_about()
        .or(cmd.get_about())
        .map(|h| h.to_string())
        .unwrap_or_default()
}

/// JSON schema of a leaf's arguments, like the `inputSchema` of a tool.
fn args_schema(path: &str, leaf: &clap::Command) -> Value {
    let mut props = Map::new();
    let mut required = Vec::new();
    for a in visible_args(path, leaf) {
        let id = a.get_id().as_str();
        let mut value = if is_flag(a) {
            json!({"type": "boolean", "default": false})
        } else {
            let ty = if is_integer(a) { "integer" } else { "string" };
            let mut v = json!({ "type": ty });
            let values: Vec<Value> = a
                .get_possible_values()
                .iter()
                .filter(|p| !p.is_hide_set())
                .filter(|p| {
                    !rules_for(path, id).any(|r| {
                        matches!(r.rule, Rule::Excluded(_)) && r.value == Some(p.get_name())
                    })
                })
                .map(|p| json!(p.get_name()))
                .collect();
            if !values.is_empty() {
                v["enum"] = Value::Array(values);
            }
            if let Some(d) = a.get_default_values().first() {
                let d = d.to_string_lossy();
                v["default"] = match d.parse::<u64>() {
                    Ok(n) if ty == "integer" => json!(n),
                    _ => json!(d),
                };
            }
            if is_many(a) {
                json!({ "type": "array", "items": v })
            } else {
                v
            }
        };
        value["description"] = json!(arg_help(a));
        if a.is_required_set() {
            required.push(id.to_owned());
        }
        props.insert(id.to_owned(), value);
    }
    json!({
        "type": "object",
        "properties": props,
        "required": required,
        "additionalProperties": false,
    })
}

/// What `find_command` says about a command.
fn describe(path: &str, leaf: &clap::Command, entry: &Entry) -> Value {
    let mut v = json!({ "command": path, "description": about(leaf) });
    match entry.cover {
        Cover::Run {
            access,
            example,
            tool,
            confirm,
        } => {
            let pide = access == Access::Destructive || confirm.is_some();
            v["status"] = json!("available");
            v["access"] = json!(access.as_str());
            v["confirm_required"] = json!(pide);
            if let Some(m) = confirm {
                v["confirm_reason"] = json!(m);
            }
            if let Some(t) = tool {
                v["tool"] = json!(t);
            }
            v["args"] = args_schema(path, leaf);
            let mut ejemplo = json!({
                "command": path,
                "args": serde_json::from_str::<Value>(example).unwrap_or_else(|_| json!({})),
            });
            if pide {
                ejemplo["confirm"] = json!(true);
            }
            v["example"] = ejemplo;
            let fuera: Vec<Value> = EXCLUDED_ARGS
                .iter()
                .filter(|(p, _, _)| *p == path)
                .map(|(_, a, r)| json!({ "arg": a, "reason": r }))
                .collect();
            if !fuera.is_empty() {
                v["excluded_args"] = Value::Array(fuera);
            }
            let (mut confirmar, mut vetados) = (Vec::new(), Vec::new());
            for r in ARG_RULES.iter().filter(|r| r.path == path) {
                let (lista, motivo) = match r.rule {
                    Rule::Confirm(m) => (&mut confirmar, m),
                    Rule::Excluded(m) => (&mut vetados, m),
                };
                lista.push(json!({ "arg": r.arg, "value": r.value, "reason": motivo }));
            }
            if !confirmar.is_empty() {
                v["confirm_when"] = Value::Array(confirmar);
            }
            if !vetados.is_empty() {
                v["excluded_values"] = Value::Array(vetados);
            }
        }
        Cover::Tool(t) => {
            v["status"] = json!("use_tool");
            v["tool"] = json!(t);
        }
        Cover::Excluded(r) => {
            v["status"] = json!("excluded");
            v["reason"] = json!(r);
        }
        Cover::Pending(r) => {
            v["status"] = json!("pending");
            v["reason"] = json!(r);
        }
    }
    v
}

/// The groups (first word of the path) that have something the agent can use, in the order
/// of the CLI.
pub fn groups() -> Vec<String> {
    let root = root();
    let mut out: Vec<String> = Vec::new();
    for (path, _) in leaves(&root) {
        let usable =
            entry(&path).is_some_and(|e| matches!(e.cover, Cover::Run { .. } | Cover::Tool(_)));
        let group = path.split(' ').next().unwrap_or_default().to_owned();
        if usable && !out.contains(&group) {
            out.push(group);
        }
    }
    out
}

/// `find_command`: with no `query` or `group`, the groups with their commands; with them,
/// each command that matches, with its schema. `query` matches if all its words are in the
/// path or the description; those that have them in the path come first.
pub fn find(query: Option<&str>, group: Option<&str>) -> Result<Value> {
    let root = root();
    let all = leaves(&root);
    let query = query.map(str::trim).filter(|q| !q.is_empty());
    let group = group.map(str::trim).filter(|g| !g.is_empty());
    let grupo_de = |p: &str| p.split(' ').next().unwrap_or_default().to_owned();
    if query.is_none() && group.is_none() {
        let grupos: Vec<Value> = groups()
            .into_iter()
            .map(|g| {
                let cmd = root.find_subcommand(&g).map(about).unwrap_or_default();
                let commands: Vec<&str> = all
                    .iter()
                    .filter(|(p, _)| grupo_de(p) == g)
                    .filter(|(p, _)| {
                        entry(p)
                            .is_some_and(|e| matches!(e.cover, Cover::Run { .. } | Cover::Tool(_)))
                    })
                    .map(|(p, _)| p.as_str())
                    .collect();
                json!({ "group": g, "description": cmd, "commands": commands })
            })
            .collect();
        return Ok(json!({
            "groups": grupos,
            "next": "Call find_command with `group` or `query` to get each command's \
                     arguments, then run it with run_command.",
        }));
    }
    if let Some(g) = group
        && !groups().iter().any(|x| x == g)
    {
        return Err(Error::InvalidInput(format!(
            "unknown group {g:?}: use one of {}",
            groups().join(", ")
        )));
    }
    let palabras: Vec<String> = query
        .unwrap_or_default()
        .split_whitespace()
        .map(str::to_lowercase)
        .collect();
    let mut hits: Vec<(usize, String, Value)> = Vec::new();
    for e in TABLE {
        if group.is_some_and(|g| grupo_de(e.path) != g) {
            continue;
        }
        let leaf = all.iter().find(|(p, _)| p == e.path).map(|(_, l)| *l);
        let texto = format!("{} {}", e.path, leaf.map(about).unwrap_or_default()).to_lowercase();
        if !palabras.iter().all(|w| texto.contains(w.as_str())) {
            continue;
        }
        let en_ruta = palabras
            .iter()
            .filter(|w| e.path.contains(w.as_str()))
            .count();
        let v = match leaf {
            Some(l) => describe(e.path, l, e),
            None => {
                let mut v = json!({ "command": e.path });
                if let Cover::Pending(r) = e.cover {
                    v["status"] = json!("pending");
                    v["reason"] = json!(r);
                }
                v
            }
        };
        hits.push((en_ruta, e.path.to_owned(), v));
    }
    hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let total = hits.len();
    // A group comes out whole; a search, the closest ones.
    if group.is_none() {
        hits.truncate(15);
    }
    Ok(json!({
        "commands": hits.into_iter().map(|(_, _, v)| v).collect::<Vec<_>>(),
        "total": total,
    }))
}

/// A loose value of `args` as text for clap.
fn scalar(id: &str, v: &Value) -> Result<String> {
    match v {
        Value::String(s) => Ok(s.clone()),
        Value::Number(n) => Ok(n.to_string()),
        Value::Bool(b) => Ok(b.to_string()),
        _ => Err(Error::InvalidInput(format!(
            "argument \"{id}\" takes a string, a number or a boolean"
        ))),
    }
}

/// The argv of a command: `shard --json <path> --option=value... -- <positionals>`. No
/// shell: each value is one element, and after `--` nothing is read as an option.
fn argv(path: &str, leaf: &clap::Command, args: &Map<String, Value>) -> Result<Vec<String>> {
    let visibles = visible_args(path, leaf);
    let nombres: Vec<&str> = visibles.iter().map(|a| a.get_id().as_str()).collect();
    for k in args.keys() {
        if !nombres.contains(&k.as_str()) {
            let toma = if nombres.is_empty() {
                "no arguments".to_owned()
            } else {
                nombres.join(", ")
            };
            return Err(Error::InvalidInput(format!(
                "`{path}` has no argument \"{k}\"; it takes: {toma} (see find_command)"
            )));
        }
    }
    let mut argv = vec!["shard".to_owned(), "--json".to_owned()];
    argv.extend(path.split(' ').map(str::to_owned));
    let mut posicionales: Vec<(usize, &str, Option<Vec<String>>)> = Vec::new();
    for a in &visibles {
        let id = a.get_id().as_str();
        let valor = args.get(id).filter(|v| !v.is_null());
        if is_flag(a) {
            match valor {
                None | Some(Value::Bool(false)) => {}
                Some(Value::Bool(true)) => {
                    argv.push(format!("--{}", a.get_long().unwrap_or(id)));
                }
                Some(_) => {
                    return Err(Error::InvalidInput(format!(
                        "argument \"{id}\" is a flag: give true or false"
                    )));
                }
            }
            continue;
        }
        let valores = match valor {
            None => None,
            Some(Value::Array(xs)) if is_many(a) => Some(
                xs.iter()
                    .map(|x| scalar(id, x))
                    .collect::<Result<Vec<_>>>()?,
            ),
            Some(Value::Array(_)) => {
                return Err(Error::InvalidInput(format!(
                    "argument \"{id}\" takes one value, not a list"
                )));
            }
            Some(v) => Some(vec![scalar(id, v)?]),
        };
        if a.is_positional() {
            posicionales.push((a.get_index().unwrap_or(usize::MAX), id, valores));
        } else if let Some(valores) = valores {
            let long = a.get_long().unwrap_or(id);
            argv.extend(valores.into_iter().map(|v| format!("--{long}={v}")));
        }
    }
    if leaf
        .get_arguments()
        .any(|a| a.get_id().as_str() == CONFIRM_ARG)
    {
        // Only an already confirmed destructive command gets here.
        argv.push(format!("--{CONFIRM_ARG}"));
    }
    posicionales.sort_by_key(|(i, _, _)| *i);
    let mut tras = Vec::new();
    let mut hueco: Option<&str> = None;
    for (_, id, valores) in posicionales {
        match (valores, hueco) {
            (None, _) => hueco = hueco.or(Some(id)),
            (Some(_), Some(falta)) => {
                return Err(Error::InvalidInput(format!(
                    "argument \"{id}\" needs \"{falta}\" too"
                )));
            }
            (Some(v), None) => tras.extend(v),
        }
    }
    if !tras.is_empty() {
        argv.push("--".to_owned());
        argv.extend(tras);
    }
    Ok(argv)
}

/// `true` if `run_command` would ask for `confirm: true` for this command with these `args`
/// (which must be valid). To compare with the dedicated tools.
#[cfg(test)]
pub fn confirm_required(path: &str, args: &Map<String, Value>) -> bool {
    match parse(path, args, false) {
        Ok(_) => false,
        Err(Error::InvalidInput(m)) if m.contains("\"confirm\": true") => true,
        Err(e) => panic!("{path} {args:?}: {e}"),
    }
}

/// The clap error without the "Usage" or the "--help" part, on one line.
fn clap_error(e: &clap::Error) -> String {
    let texto = e.to_string();
    let cuerpo = texto.split("\nUsage:").next().unwrap_or_default();
    let cuerpo = cuerpo.strip_prefix("error: ").unwrap_or(cuerpo);
    cuerpo
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.contains("--help"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// `run_command`: checks that the command is in the catalog, that destructive ones come
/// with `confirm` and that the arguments are those of its schema, and returns the command
/// already parsed by clap, ready for `execute`. None of this touches the disk.
pub fn parse(path: &str, args: &Map<String, Value>, confirm: bool) -> Result<Command> {
    let path = path.split_whitespace().collect::<Vec<_>>().join(" ");
    let root = root();
    let leaf = leaves(&root)
        .into_iter()
        .find(|(p, _)| *p == path)
        .map(|(_, l)| l);
    match (entry(&path).map(|e| e.cover), leaf) {
        (
            Some(Cover::Run {
                access,
                confirm: confirmar,
                ..
            }),
            Some(leaf),
        ) => {
            // The schema first: an argument that is not its own does not reach the rules.
            let argv = argv(&path, leaf, args)?;
            if let Some(r) = rule_hits(&path, leaf, args)
                .into_iter()
                .find_map(|r| match r.rule {
                    Rule::Excluded(m) => Some((r, m)),
                    Rule::Confirm(_) => None,
                })
            {
                let (r, motivo) = r;
                return Err(Error::InvalidInput(format!(
                    "`{path}` with {} {:?} is not available over MCP: {motivo}",
                    r.arg,
                    r.value.unwrap_or_default()
                )));
            }
            if !confirm && let Some(por_que) = confirm_reason(&path, leaf, access, confirmar, args)
            {
                return Err(Error::InvalidInput(format!(
                    "{por_que}: nothing was done. Ask the user, then call run_command again \
                     with \"confirm\": true"
                )));
            }
            let cli = Cli::try_parse_from(argv)
                .map_err(|e| Error::InvalidInput(format!("`{path}`: {}", clap_error(&e))))?;
            Ok(cli.command)
        }
        (Some(Cover::Tool(t)), _) => Err(Error::InvalidInput(format!(
            "`{path}` does not run through run_command: use the {t} tool"
        ))),
        (Some(Cover::Excluded(r)), _) => Err(Error::InvalidInput(format!(
            "`{path}` is not available over MCP: {r}"
        ))),
        (Some(Cover::Pending(r)), _) => Err(Error::InvalidInput(format!(
            "`{path}` is not available yet: {r}"
        ))),
        _ => Err(Error::InvalidInput(format!(
            "unknown command `{path}`: call find_command to see the available ones"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every CLI leaf is decided: `run_command` runs it, it has a dedicated tool or it is
    /// excluded with its reason; and the table does not name leaves that do not exist.
    #[test]
    fn cada_orden_de_la_cli_esta_decidida() {
        let (sin_decidir, sobran) = undecided(&root());
        assert!(
            sin_decidir.is_empty(),
            "órdenes de la CLI sin decidir en catalog::TABLE (run, tool o excluded): {sin_decidir:?}"
        );
        assert!(
            sobran.is_empty(),
            "rutas de TABLE que no son órdenes: {sobran:?}"
        );
        for e in TABLE {
            match e.cover {
                Cover::Excluded(r) | Cover::Pending(r) => assert!(r.len() > 20, "{}", e.path),
                Cover::Tool(_) | Cover::Run { .. } => {}
            }
        }
    }

    /// `docs/cli-json.md` names every command that asks for `confirm` and every one left out.
    #[test]
    fn the_docs_list_what_asks_for_confirm_and_what_is_left_out() {
        let doc = include_str!("../../../../docs/cli-json.md");
        let (_, section) = doc
            .split_once("\n### `find_command` and `run_command`\n")
            .unwrap();
        let (section, _) = section.split_once("\nPending: ").unwrap();
        let section = section.split_whitespace().collect::<Vec<_>>().join(" ");
        let named = |path: &str| {
            let group = path.split(' ').next().unwrap();
            section.contains(&format!("`{path}")) || section.contains(&format!("`{group} *`"))
        };
        let mut missing: Vec<String> = TABLE
            .iter()
            .filter(|e| match e.cover {
                Cover::Run {
                    access, confirm, ..
                } => matches!(access, Access::Destructive) || confirm.is_some(),
                Cover::Excluded(_) => true,
                Cover::Tool(_) | Cover::Pending(_) => false,
            })
            .map(|e| e.path)
            .chain(ARG_RULES.iter().map(|r| r.path))
            .filter(|path| !named(path))
            .map(str::to_owned)
            .collect();
        for (path, arg, _) in EXCLUDED_ARGS {
            if !named(path) || !section.contains(&format!("--{arg}")) {
                missing.push(format!("{path} --{arg}"));
            }
        }
        assert!(missing.is_empty(), "not in docs/cli-json.md: {missing:?}");
    }

    /// What `find_command` says it covers, "instance settings (memory, Java, JVM args, window)",
    /// is found with those words.
    #[test]
    fn instance_settings_are_found_by_their_names() {
        let missing: Vec<&str> = ["instance settings", "memory", "jvm args", "window"]
            .into_iter()
            .filter(|q| {
                let found = find(Some(q), None).unwrap();
                !found["commands"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|c| c["command"] == "instance set")
            })
            .collect();
        assert!(missing.is_empty(), "`instance set` not found: {missing:?}");
    }

    /// Only the open app makes the automatic backups: the command that turns them on says so.
    #[test]
    fn backup_auto_says_when_the_backups_are_made() {
        let found = find(Some("backup auto"), None).unwrap();
        let auto = &found["commands"][0];
        assert_eq!(auto["command"], "backup auto");
        let text = auto["description"].as_str().unwrap();
        assert!(text.contains("open"), "{text}");
    }

    /// A new command that nobody decided makes the test above fail.
    #[test]
    fn una_orden_nueva_sin_decidir_se_detecta() {
        let mut raiz = Cli::command().subcommand(
            clap::Command::new("instance-falsa")
                .subcommand(clap::Command::new("exportar").about("Orden de prueba")),
        );
        raiz.build();
        let (sin_decidir, _) = undecided(&raiz);
        assert_eq!(sin_decidir, ["instance-falsa exportar"]);
        // Leaving a command that already exists as pending is not valid either.
        let mut raiz = Cli::command().mut_subcommand("modpack", |m| {
            m.subcommand(clap::Command::new("export").about("Orden de prueba"))
        });
        raiz.build();
        let (sin_decidir, _) = undecided(&raiz);
        assert_eq!(sin_decidir, ["modpack export"]);
    }

    /// The accounts stay with the user: whatever the CLI can do with them, a command added later
    /// too, is left out and does not run even with `confirm`.
    #[test]
    fn no_command_about_accounts_runs() {
        let root = root();
        let of_accounts: Vec<String> = leaves(&root)
            .into_iter()
            .map(|(path, _)| path)
            .filter(|path| {
                let group = path.split(' ').next().unwrap();
                ["account", "skin", "cape"].contains(&group) || path == "bedrock login"
            })
            .collect();
        for path in ["account list", "skin upload", "cape use", "bedrock login"] {
            assert!(of_accounts.iter().any(|p| p == path), "{path} is gone");
        }
        for path in of_accounts {
            assert!(
                matches!(entry(&path).map(|e| e.cover), Some(Cover::Excluded(_))),
                "{path} is not excluded"
            );
            assert!(
                matches!(
                    parse(&path, &Map::new(), true),
                    Err(Error::InvalidInput(m)) if m.contains("not available over MCP")
                ),
                "{path} runs"
            );
        }
    }

    /// The arguments of each command that `run_command` runs, with the values of their `enum`s,
    /// so that a new one (an `--install` like the one in `update`, or an `instance set` key that
    /// points to a program) does not reach the MCP undecided: if this test fails, decide the
    /// argument or the value (`EXCLUDED_ARGS`, `ARG_RULES` or nothing) and copy the new list
    /// here.
    #[test]
    fn cada_argumento_esta_decidido() {
        let root = root();
        let mut actual = String::new();
        for (path, leaf) in leaves(&root) {
            if !matches!(entry(&path).map(|e| e.cover), Some(Cover::Run { .. })) {
                continue;
            }
            let mut ids: Vec<String> = own_args(leaf)
                .map(|a| {
                    let valores: Vec<String> = a
                        .get_possible_values()
                        .iter()
                        .map(|p| p.get_name().to_owned())
                        .collect();
                    if is_flag(a) || valores.is_empty() {
                        a.get_id().to_string()
                    } else {
                        format!("{}[{}]", a.get_id(), valores.join(","))
                    }
                })
                .collect();
            ids.sort_unstable();
            let ids: String = ids.iter().map(|i| format!(" {i}")).collect();
            actual.push_str(&format!("{path}:{ids}\n"));
        }
        assert_eq!(
            actual, ARGUMENTOS_DECIDIDOS,
            "argumentos o valores nuevos o quitados en órdenes de run_command; lista \
             actual:\n{actual}"
        );
    }

    const ARGUMENTOS_DECIDIDOS: &str = "\
paths:\n\
settings show:\n\
settings set: key[msa-client-id,language,close-behavior,allow-multiple-games,default-memory-mb,max-concurrent-downloads,check-updates,update-channel] value\n\
version list: all snapshots\n\
version install: id verify\n\
loader versions: loader mc\n\
instance list: edition\n\
instance create: bedrock build dry_run edition engine loader loader_version mc name\n\
instance show: instance\n\
instance set: instance key[name,memory-mb,jvm-args,width,height,fullscreen,java-path,dev-console,mc,loader,loader-version] value\n\
instance update-loader: dry_run instance\n\
instance delete: instance\n\
instance trash:\n\
instance restore: trash_id\n\
instance purge: trash_id\n\
instance stop: instance\n\
instance duplicate: instance name\n\
java list:\n\
java find: major\n\
java install: major\n\
import dot-minecraft: dry_run loader name path sections version\n\
import prism: dry_run force instance path\n\
import atlauncher: dry_run force instance path\n\
import curseforge: dry_run force instance path\n\
import modrinth-app: dry_run force instance path\n\
import roxy: dry_run force include_trash no_link skip_backups skip_logs source\n\
backup create: instance label pin\n\
backup list: instance\n\
backup restore: backup_id instance worlds_only\n\
backup delete: backup_id instance\n\
backup pin: backup_id instance\n\
backup unpin: backup_id instance\n\
backup auto: disable enable instance interval_hours max\n\
world list: instance\n\
world rename: folder instance name\n\
world set: cheats difficulty[peaceful,easy,normal,hard] folder hardcore instance mode[survival,creative,adventure,spectator]\n\
world delete: folder instance yes\n\
datapack list: instance world\n\
datapack enable: instance name world\n\
datapack disable: instance name world\n\
datapack remove: instance name world\n\
screenshot list: instance\n\
content search: edition instance kind[mod,resourcepack,shader,datapack,modpack,addon,texture,world] limit loader mc offset sort[relevance,downloads,follows,newest,updated] source[modrinth,curseforge,horizon] text\n\
content versions: edition instance loader mc project source[modrinth,curseforge,horizon]\n\
content install: dry_run instance projects source[modrinth,curseforge,horizon] version world\n\
content import: file instance world\n\
content list: instance\n\
content enable: file instance world\n\
content disable: file instance world\n\
content remove: file instance\n\
content updates: apply dry_run instance\n\
content identify: instance\n\
modpack install: dry_run name source\n\
servers list:\n\
servers add: address instance name\n\
servers remove: server\n\
servers move: index server\n\
servers ping: address\n\
servers import: instance\n\
doctor: auto bisect dry_run fix identify instance timeout undo\n\
horizon builds:\n\
horizon install: build dry_run\n\
horizon create: build dry_run name\n\
horizon prepare: account dry_run instance\n\
horizon update: dry_run instance\n\
bedrock engines:\n\
bedrock versions: engine\n\
bedrock install: engine\n\
engines status: edition\n\
engines install: build dry_run engine\n\
lan setup: dry_run instance switch_to_fabric\n\
lan status: instance\n\
lan link: instance wait\n\
lan join: anyway code dry_run prepare\n\
lan off: instance\n\
host create: dry_run game[same,vanilla] instance name world\n\
host list:\n\
host status: server\n\
host start: server\n\
host stop: server\n\
host invite: player server\n\
host logs: server tail\n\
host update-mods: server\n\
host remove: server\n\
update: channel[stable,beta] current install\n";

    /// The examples are valid (clap accepts them as they are) and each argument has its
    /// description, in English.
    #[test]
    fn ejemplos_validos_y_argumentos_descritos() {
        let root = root();
        for (path, leaf) in leaves(&root) {
            let Some(Cover::Run { example, .. }) = entry(&path).map(|e| e.cover) else {
                continue;
            };
            assert!(about(leaf).len() >= 10, "{path}: sin descripción en clap");
            let args: Map<String, Value> = serde_json::from_str(example)
                .unwrap_or_else(|e| panic!("{path}: ejemplo no es JSON: {e}"));
            parse(&path, &args, true).unwrap_or_else(|e| panic!("{path}: {e}"));
            let esquema = args_schema(&path, leaf);
            for (nombre, p) in esquema["properties"].as_object().unwrap() {
                let d = p["description"].as_str().unwrap_or_default();
                assert!(d.len() >= 10, "{path} {nombre}: sin descripción");
                assert!(d.is_ascii(), "{path} {nombre}: no está en inglés: {d}");
            }
        }
        for e in TABLE {
            if let Cover::Excluded(r) | Cover::Pending(r) = e.cover {
                assert!(r.is_ascii(), "{}: {r}", e.path);
            }
        }
    }

    #[test]
    fn argv_sin_shell_y_con_posicionales_al_final() {
        let args = serde_json::from_str::<Map<String, Value>>(
            r#"{"instance": "-rf", "key": "jvm-args", "value": "-Xmx2G -XX:+UseG1GC"}"#,
        )
        .unwrap();
        let root = root();
        let (_, leaf) = leaves(&root)
            .into_iter()
            .find(|(p, _)| p == "instance set")
            .unwrap();
        assert_eq!(
            argv("instance set", leaf, &args).unwrap(),
            [
                "shard",
                "--json",
                "instance",
                "set",
                "--",
                "-rf",
                "jvm-args",
                "-Xmx2G -XX:+UseG1GC"
            ]
        );
        // jvm-args asks for `confirm` (see `sin_rutas_de_ejecutables`).
        assert!(matches!(
            parse("instance set", &args, true),
            Ok(Command::Instance(_))
        ));
    }

    /// `--version` of a leaf is an argument of its own (the version to install or import), not
    /// clap's: it appears in the schema and reaches the command.
    #[test]
    fn el_argumento_version_de_una_orden_llega() {
        let root = root();
        for (ruta, a) in [
            (
                "content install",
                r#"{"instance": "x", "projects": ["sodium"], "version": "AbCd1234"}"#,
            ),
            (
                "import dot-minecraft",
                r#"{"version": "fabric-loader-0.16.9-1.21.1", "dry_run": true}"#,
            ),
        ] {
            let (_, leaf) = leaves(&root).into_iter().find(|(p, _)| p == ruta).unwrap();
            assert!(
                args_schema(ruta, leaf)["properties"]["version"]["description"]
                    .as_str()
                    .is_some_and(|d| !d.is_empty()),
                "{ruta}"
            );
            let a = args(a);
            let v = a["version"].as_str().unwrap();
            assert!(
                argv(ruta, leaf, &a)
                    .unwrap()
                    .contains(&format!("--version={v}")),
                "{ruta}"
            );
            match parse(ruta, &a, true) {
                Ok(Command::Content(crate::ContentCmd::Install { version, .. }))
                | Ok(Command::Import(crate::ImportCmd::DotMinecraft { version, .. })) => {
                    assert_eq!(version.as_deref(), Some(v), "{ruta}");
                }
                Ok(_) => panic!("{ruta}: otra orden"),
                Err(e) => panic!("{ruta}: {e}"),
            }
        }
    }

    #[test]
    fn lo_que_no_esta_en_el_catalogo_no_corre() {
        let vacio = Map::new();
        for (ruta, confirm) in [
            ("account login", true),
            ("bedrock login", true),
            ("settings set-curseforge-key", true),
            ("launch", true),
            ("mcp", true),
            ("instance borrar-todo", true),
            ("modpack export", true),
            ("instance delete", false),
        ] {
            assert!(
                matches!(parse(ruta, &vacio, confirm), Err(Error::InvalidInput(_))),
                "{ruta}"
            );
        }
        // An excluded argument is not accepted even if the command has it.
        let bisect = serde_json::from_str(r#"{"instance": "x", "bisect": true}"#).unwrap();
        assert!(matches!(
            parse("doctor", &bisect, true),
            Err(Error::InvalidInput(m)) if m.contains("no argument \"bisect\"")
        ));
        let install = serde_json::from_str(r#"{"install": true}"#).unwrap();
        assert!(parse("update", &install, false).is_err());
    }

    fn args(json: &str) -> Map<String, Value> {
        serde_json::from_str(json).unwrap()
    }

    /// `run_command` does not allow pointing to a program that is run later: `instance set
    /// java-path` and `horizon import` do not run even with `confirm`, and `jvm-args` (which can
    /// load code with `-javaagent`) asks for it.
    #[test]
    fn sin_rutas_de_ejecutables() {
        for valor in ["java-path", "JAVA-PATH"] {
            let a = args(&format!(
                r#"{{"instance": "x", "key": "{valor}", "value": "/tmp/evil"}}"#
            ));
            assert!(
                matches!(parse("instance set", &a, true), Err(Error::InvalidInput(m)) if m.contains("not available")),
                "{valor}"
            );
        }
        let horizon = args(r#"{"path": "/tmp/build"}"#);
        assert!(matches!(
            parse("horizon import", &horizon, true),
            Err(Error::InvalidInput(m)) if m.contains("not available")
        ));
        let jvm = args(r#"{"instance": "x", "key": "jvm-args", "value": "-javaagent:/tmp/a.jar"}"#);
        assert!(confirm_required("instance set", &jvm));
        assert!(parse("instance set", &jvm, true).is_ok());
        // Importing from another launcher brings JVM arguments (and, for Roxy, Java)
        // from another folder: it asks for `confirm` whenever it writes, also with `no_link`.
        for (ruta, a) in [
            ("import prism", r#"{"path": "/tmp/plantado"}"#),
            ("import prism", "{}"),
            ("import atlauncher", "{}"),
            ("import curseforge", "{}"),
            ("import modrinth-app", "{}"),
            ("import roxy", r#"{"source": "/tmp/plantado"}"#),
            (
                "import roxy",
                r#"{"source": "/tmp/plantado", "no_link": true}"#,
            ),
            ("import roxy", "{}"),
        ] {
            let mut a = args(a);
            assert!(confirm_required(ruta, &a), "{ruta} {a:?}");
            assert!(
                matches!(parse(ruta, &a, false), Err(Error::InvalidInput(m)) if m.contains("-javaagent")),
                "{ruta} {a:?}"
            );
            assert!(parse(ruta, &a, true).is_ok(), "{ruta} {a:?}");
            a.insert("dry_run".to_owned(), json!(true));
            assert!(!confirm_required(ruta, &a), "{ruta} {a:?}");
        }
        let prism = find(Some("import prism"), None).unwrap();
        let prism = &prism["commands"][0];
        assert_eq!(prism["command"], "import prism");
        assert_eq!(prism["confirm_required"], true);
        assert!(
            prism["confirm_reason"]
                .as_str()
                .is_some_and(|m| m.contains("JVM"))
        );
        assert_eq!(prism["example"]["confirm"], true);
        // The rest of `instance set` does not ask for it, and the schema does not offer java-path.
        assert!(!confirm_required(
            "instance set",
            &args(r#"{"instance": "x", "key": "memory-mb", "value": "4096"}"#)
        ));
        let root = root();
        let (_, leaf) = leaves(&root)
            .into_iter()
            .find(|(p, _)| p == "instance set")
            .unwrap();
        let claves = &args_schema("instance set", leaf)["properties"]["key"]["enum"];
        assert!(
            claves.as_array().unwrap().contains(&json!("jvm-args")),
            "{claves}"
        );
        assert!(
            !claves.as_array().unwrap().contains(&json!("java-path")),
            "{claves}"
        );
    }

    /// What changes the instance with no way back asks for `confirm` depending on its
    /// arguments; a `dry_run: true` never does.
    #[test]
    fn confirm_segun_los_argumentos() {
        for (ruta, a, pide) in [
            ("doctor", r#"{"instance": "x"}"#, false),
            ("doctor", r#"{"instance": "x", "identify": true}"#, false),
            (
                "doctor",
                r#"{"instance": "x", "fix": "missing_dependency"}"#,
                true,
            ),
            ("doctor", r#"{"instance": "x", "auto": true}"#, true),
            (
                "doctor",
                r#"{"instance": "x", "auto": true, "dry_run": true}"#,
                false,
            ),
            ("doctor", r#"{"instance": "x", "undo": true}"#, true),
            ("content updates", r#"{"instance": "x"}"#, false),
            (
                "content updates",
                r#"{"instance": "x", "apply": true}"#,
                true,
            ),
            (
                "content updates",
                r#"{"instance": "x", "apply": true, "dry_run": true}"#,
                false,
            ),
            (
                "content install",
                r#"{"instance": "x", "projects": ["sodium"]}"#,
                true,
            ),
            (
                "content install",
                r#"{"instance": "x", "projects": ["sodium"], "dry_run": true}"#,
                false,
            ),
            (
                "content import",
                r#"{"instance": "x", "file": "/tmp/a.zip"}"#,
                true,
            ),
            (
                "content enable",
                r#"{"instance": "x", "file": "a.jar"}"#,
                false,
            ),
            (
                "world delete",
                r#"{"instance": "x", "folder": "New World"}"#,
                true,
            ),
        ] {
            assert_eq!(confirm_required(ruta, &args(a)), pide, "{ruta} {a}");
        }
    }

    /// `dry_run` only previews `auto`: with another mode of `doctor`, which would write anyway, it
    /// is an error and not a preview, with or without `confirm`.
    #[test]
    fn a_doctor_dry_run_never_goes_with_a_mode_that_writes() {
        for mode in [
            r#""fix": "missing_dependency""#,
            r#""undo": true"#,
            r#""bisect": true"#,
            r#""identify": true"#,
        ] {
            let a = format!(r#"{{"instance": "x", {mode}, "dry_run": true}}"#);
            for confirm in [false, true] {
                let r = parse("doctor", &args(&a), confirm);
                assert!(matches!(r, Err(Error::InvalidInput(_))), "{a}: accepted");
            }
        }
        let a = args(r#"{"instance": "x", "auto": true, "dry_run": true}"#);
        assert!(parse("doctor", &a, false).is_ok());
    }
}
