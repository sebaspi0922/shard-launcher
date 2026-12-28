//! A game that opened a world: what the log or the metadata say about not starting is not true.
use serde_json::json;

use super::*;
use crate::sessions::{Ending, LaunchRecord};

const MIXIN: &str = "[20:25:43] [main/ERROR]: The specified mixin 'org.trees.mixin.SeedMixin' was not found\norg.spongepowered.asm.mixin.transformer.throwables.InvalidMixinException: The specified mixin 'org.trees.mixin.SeedMixin' was not found\n";
const MARK: &str = "[20:26:01] [Client thread/ERROR]: ---- Minecraft Crash Report ----\n// Oops.\n\nDescription: Loading sounds\n\njava.lang.NullPointerException: Loading sounds\n";
const STARTING: &str =
    "[20:27:01] [Server thread/INFO]: Starting integrated minecraft server version 1.20.4\n";
const JOIN: &str = "[20:27:10] [Server thread/INFO]: Alex joined the game\n";

const EXIT: fn(i32) -> Option<Ending> = |code| {
    Some(Ending {
        code: Some(code),
        ..Default::default()
    })
};

fn found(text: &str, ending: Option<Ending>, stop_requested: bool) -> Vec<String> {
    let input = DoctorInput {
        ending,
        stop_requested,
        ..log(text)
    };
    analyze(&input).into_iter().map(|d| d.kind).collect()
}

#[test]
fn a_game_closed_with_stop_was_played_if_someone_joined_a_world() {
    let none: [&str; 0] = [];
    let entity = "[20:27:09] [Server thread/INFO]: Alex[local:E:1] logged in with entity id 7 at (1.5, 64.0, 1.5)\n";
    for join in [JOIN, entity] {
        assert_eq!(found(&[MIXIN, join].concat(), None, true), none, "{join}");
        // Nobody saw how it ended.
        let unseen = found(&[MIXIN, join].concat(), None, false);
        assert_eq!(unseen, ["mixin_crash_unknown"], "{join}");
        // It ended before the stop arrived.
        let failed = found(&[MIXIN, join].concat(), EXIT(1), true);
        assert_eq!(failed, ["mixin_crash_unknown"], "{join}");
    }
    // A world that was still opening when it was stopped may be one that never opens.
    let done = "[20:27:05] [Server thread/INFO]: Done (3.2s)! For help, type \"help\"\n";
    for text in ["", STARTING, done] {
        let d = found(&[MIXIN, text].concat(), None, true);
        assert_eq!(d, ["mixin_crash_unknown"], "{text}");
    }
}

/// It joined a world, but it did not respond: everything is looked at as if nobody had played, and
/// it is said.
#[test]
fn a_game_that_froze_was_not_played() {
    let froze = Some(Ending {
        froze: true,
        ..Default::default()
    });
    const FROZEN: &str = "closed_while_frozen";
    assert_eq!(found(JOIN, froze, true), [FROZEN]);
    // The same as without a world, and that it froze.
    let unplayed = found(MIXIN, None, true);
    assert_eq!(unplayed, ["mixin_crash_unknown"]);
    let mut d = found(&[MIXIN, JOIN].concat(), froze, true);
    d.retain(|k| k != FROZEN);
    assert_eq!(d, unplayed);
    // Nor is it a crash because of one that it had survived.
    let survived = DoctorInput {
        ending: froze,
        ..log(&[MARK, JOIN].concat())
    };
    assert!(!signatures::is_crash(&survived));
    assert_eq!(found(&[MARK, JOIN].concat(), froze, true), [FROZEN]);
    // Windows says it with the code, and closes it itself.
    let windows = EXIT(0xCFFF_FFFFu32 as i32);
    assert_eq!(found(JOIN, windows, false), [FROZEN]);

    // The text is the same for both.
    let input = DoctorInput {
        ending: froze,
        ..log(JOIN)
    };
    let d = analyze(&input);
    assert!(
        !d[0].explanation.contains("Windows"),
        "{}",
        d[0].explanation
    );
    assert!(d[0].culprit.is_none() && d[0].fix.is_none());
}

/// The player left the first world, and the game froze while the second one was opening.
#[test]
fn an_earlier_world_does_not_count_for_the_one_that_was_opening() {
    let none: [&str; 0] = [];
    let frozen = [JOIN, STARTING, MIXIN].concat();
    assert_eq!(found(&frozen, None, true), ["mixin_crash_unknown"]);
    assert_eq!(found(&[&frozen, JOIN].concat(), None, true), none);
    // Closed by itself without an error, it was not frozen.
    assert_eq!(found(&frozen, EXIT(0), false), none);
}

#[test]
fn a_world_joined_before_the_end_of_the_log_counts() {
    let with = |ending, stop_requested, joined| {
        let input = DoctorInput {
            ending,
            stop_requested,
            joined,
            ..log(MIXIN)
        };
        analyze(&input).len()
    };
    assert_eq!(with(EXIT(0), false, true), 0);
    assert_eq!(with(None, true, true), 0);
    for (ending, stop, joined) in [
        (EXIT(0), false, false),
        (EXIT(1), false, true),
        (None, false, true),
        (None, true, false),
    ] {
        assert_eq!(with(ending, stop, joined), 1, "{ending:?} {stop} {joined}");
    }
}

#[test]
fn a_crash_in_the_log_before_joining_a_world_was_survived() {
    let none: [&str; 0] = [];
    let survived = [MARK, STARTING, JOIN].concat();
    assert_eq!(found(&survived, EXIT(0), false), none);
    assert_eq!(found(&survived, None, true), none);
    assert_eq!(crash_excerpt(&log(&survived)), None);
    for (text, ending) in [
        // It failed later.
        (survived.clone(), EXIT(1)),
        // The mark is after the world, even with a good exit code.
        ([JOIN, MARK].concat(), EXIT(0)),
        ([MARK, JOIN, MARK].concat(), EXIT(0)),
        // The world only started to open.
        ([MARK, STARTING].concat(), EXIT(0)),
        (MARK.into(), EXIT(0)),
    ] {
        assert_eq!(
            found(&text, ending, false),
            ["unknown_crash"],
            "{ending:?} {text}"
        );
        assert!(
            crash_excerpt(&DoctorInput {
                ending,
                ..log(&text)
            })
            .is_some()
        );
    }
    // Killed from outside after the world: the mark counts, as it did.
    let killed = Some(Ending {
        signal: Some(9),
        ..Default::default()
    });
    assert!(!found(&survived, killed, false).is_empty());
    // A file of the crash says more than the log.
    let mut with_file = log(&survived);
    with_file.ending = EXIT(0);
    with_file.crash_text =
        Some("---- Minecraft Crash Report ----\nDescription: Loading sounds\n".into());
    assert_eq!(kinds(&analyze(&with_file)), ["unknown_crash"]);
    with_file.crash_text = None;
    with_file.hs_err_text = Some("# A fatal error has been detected\n".into());
    assert!(!analyze(&with_file).is_empty());
}

/// The join is outside `log_tail`: every mark that is in it came after.
#[test]
fn a_crash_at_the_end_of_the_log_is_not_survived_by_an_earlier_world() {
    let input = DoctorInput {
        ending: EXIT(0),
        joined: true,
        ..log(MARK)
    };
    assert_eq!(kinds(&analyze(&input)), ["unknown_crash"]);
}

#[test]
fn the_loader_already_checked_the_mods_of_a_game_that_opened_a_world() {
    use metadata::tests::{fabric, read, toml_for};
    let input = |loader, mc: &str, jars| DoctorInput {
        loader,
        mc: Some(mc.into()),
        loader_version: Some("0.15.7".into()),
        jars: Some(jars),
        ending: EXIT(0),
        ..log(JOIN)
    };
    let one = |file: &str, meta| input(LoaderKind::Fabric, "1.20.4", vec![fabric(file, meta)]);
    let two = |a, b| {
        let jars = vec![fabric("a.jar", a), fabric("b.jar", b)];
        input(LoaderKind::Fabric, "1.20.4", jars)
    };
    let b = || json!({"id": "b", "version": "1.0"});
    let copy = |file: &str| {
        let toml = toml_for("maps", "[1.20.1]").replace("somelib", "minecraft");
        let toml = toml.replace("[2,)", "[1.20.1]").replace("[36,)", "[0,)");
        read(
            file,
            metadata::tests::jar(&[("META-INF/mods.toml", toml.as_bytes())]),
        )
    };
    use Severity::{Critical, Info, Warning};
    for (kind, before, after, input) in [
        (
            "missing_dependency",
            Critical,
            None,
            one(
                "a.jar",
                json!({"id": "a", "version": "1", "depends": {"lib": "*"}}),
            ),
        ),
        (
            "dependency_version_mismatch",
            Critical,
            None,
            two(
                json!({"id": "a", "version": "1", "depends": {"b": ">=2"}}),
                b(),
            ),
        ),
        (
            "dependency_version_mismatch",
            Critical,
            None,
            one(
                "a.jar",
                json!({"id": "a", "version": "1", "depends": {"minecraft": "1.21.1"}}),
            ),
        ),
        (
            "loader_too_old",
            Critical,
            None,
            one(
                "a.jar",
                json!({"id": "a", "version": "1", "depends": {"fabricloader": ">=0.16"}}),
            ),
        ),
        (
            "incompatible_mods",
            Critical,
            None,
            two(
                json!({"id": "a", "version": "1", "breaks": {"b": "*"}}),
                b(),
            ),
        ),
        // The copies are there, but the loader kept one.
        (
            "duplicate_mods",
            Critical,
            Some(Info),
            input(
                LoaderKind::Forge,
                "1.20.1",
                vec![copy("maps-1.jar"), copy("maps-2.jar")],
            ),
        ),
        // What does not stop the game stays as it was.
        (
            "incompatible_mods",
            Warning,
            Some(Warning),
            two(
                json!({"id": "a", "version": "1", "conflicts": {"b": "*"}}),
                b(),
            ),
        ),
        ("duplicate_mods", Warning, Some(Warning), two(b(), b())),
        (
            "wrong_loader_mod",
            Warning,
            Some(Warning),
            input(LoaderKind::Fabric, "1.20.4", vec![copy("maps-1.jar")]),
        ),
        (
            "corrupted_archive",
            Critical,
            Some(Critical),
            input(
                LoaderKind::Fabric,
                "1.20.4",
                vec![read("a.jar", b"cut".to_vec())],
            ),
        ),
    ] {
        let severity = |input: &DoctorInput| {
            let d = analyze(input);
            assert!(d.iter().all(|d| d.kind == kind), "{kind}: {:?}", kinds(&d));
            d.first().map(|d| d.severity)
        };
        // Other mods since then, or it is not known.
        assert_eq!(severity(&input), Some(before), "{kind}");
        let same = DoctorInput {
            same_setup: true,
            ..input
        };
        assert_eq!(severity(&same), after, "{kind}");
        // Closed at the menu, or badly.
        for (text, ending) in [("", EXIT(0)), (JOIN, None)] {
            let not_played = DoctorInput {
                log_tail: Some(text.into()),
                ending,
                ..same.clone()
            };
            assert_eq!(severity(&not_played), Some(before), "{kind} {ending:?}");
        }
        let failed = DoctorInput {
            ending: EXIT(1),
            ..same
        };
        assert!(
            (analyze(&failed).iter()).any(|d| d.kind == kind && d.severity == before),
            "{kind}"
        );
    }
}

// --- With the files of an instance ---

/// An instance with a mod that asks for another one, last played a long time ago.
struct Played {
    _dir: tempfile::TempDir,
    core: Core,
    id: String,
    mods: PathBuf,
    record: LaunchRecord,
}

const AGE: u64 = 10_000;

impl Played {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let core = core(dir.path()).await;
        let new = NewInstance {
            name: "Played".into(),
            game: fabric(),
        };
        let id = core.create_instance(new).await.unwrap().id;
        let mods = core.instance_game_dir(&id).unwrap().join("mods");
        std::fs::create_dir_all(&mods).unwrap();
        let record = LaunchRecord {
            started_at: crate::fsutil::now_secs() - AGE as i64,
            pid: None,
            running: false,
            ended_at: None,
            stop_requested: false,
            game: Some(fabric()),
            ending: EXIT(0),
        };
        let p = Self {
            _dir: dir,
            core,
            id,
            mods,
            record,
        };
        p.put("a.jar", AGE + 500);
        p.age_folder(AGE + 500);
        p.write_log(JOIN);
        p
    }

    fn put(&self, file: &str, age: u64) {
        let needs = json!({"id": "a", "version": "1", "depends": {"lib": "*"}});
        let path = self.mods.join(file);
        std::fs::write(&path, metadata::tests::fabric_jar(needs)).unwrap();
        set_age(&path, age);
    }

    /// Unix lets a folder be opened to change its date; Windows needs another way in.
    fn age_folder(&self, age: u64) {
        let mut open = std::fs::File::options();
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // FILE_WRITE_ATTRIBUTES, FILE_FLAG_BACKUP_SEMANTICS
            open.access_mode(0x100).custom_flags(0x0200_0000);
        }
        #[cfg(not(windows))]
        open.read(true);
        open.open(&self.mods)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(age))
            .unwrap();
    }

    fn write_log(&self, text: &str) {
        let path = self.core.instance_dir(&self.id).unwrap();
        write(&path.join("logs/latest.log"), text);
    }

    async fn kinds(&self) -> Vec<String> {
        self.core
            .write_launch_record(&self.id, &self.record)
            .await
            .unwrap();
        self.diagnose().await
    }

    async fn diagnose(&self) -> Vec<String> {
        let report = self.core.diagnose(&self.id).await.unwrap();
        report.diagnoses.into_iter().map(|d| d.kind).collect()
    }
}

const MISSING: [&str; 1] = ["missing_dependency"];
const NOTHING: [&str; 0] = [];

#[tokio::test]
async fn the_metadata_is_a_forecast_until_the_game_is_played_with_those_mods() {
    let mut p = Played::new().await;
    assert_eq!(p.diagnose().await, MISSING, "never played");
    assert_eq!(p.kinds().await, NOTHING);

    p.record.ending = None;
    assert_eq!(p.kinds().await, MISSING, "nobody saw it end");
    p.record.stop_requested = true;
    assert_eq!(p.kinds().await, NOTHING, "closed with Stop");
    p.record.ending = Some(Ending {
        froze: true,
        ..Default::default()
    });
    assert_eq!(
        p.kinds().await,
        ["missing_dependency", "closed_while_frozen"]
    );
    p.record.ending = EXIT(1);
    assert_eq!(p.kinds().await, ["missing_dependency", "unknown_crash"]);
    p.record.ending = EXIT(0);

    // The loader or Minecraft changed later, or the record is from before it said them.
    let mut other_loader = fabric();
    other_loader.loader_version = Some("0.15.6".into());
    let mut other_minecraft = fabric();
    other_minecraft.mc = "1.20.3".into();
    for game in [None, Some(other_loader), Some(other_minecraft)] {
        p.record.game = game.clone();
        assert_eq!(p.kinds().await, MISSING, "{game:?}");
    }
    p.record.game = Some(fabric());
    assert_eq!(p.kinds().await, NOTHING);
}

/// Only the player knows if a game that closed when asked had frozen, and only then is there
/// something to ask.
#[tokio::test]
async fn the_player_can_say_that_a_stopped_game_froze() {
    let mut p = Played::new().await;
    p.record.ending = None;
    p.record.stop_requested = true;
    assert_eq!(p.kinds().await, NOTHING);
    let asks = async |p: &Played| {
        p.core.write_launch_record(&p.id, &p.record).await.unwrap();
        p.core.stopped_in_a_world(&p.id).await.unwrap()
    };
    let started_at = p.record.started_at;
    assert_eq!(asks(&p).await, Some(started_at));

    // Without a world, still open, not closed by Shard, or known to have ended in another way.
    p.write_log(STARTING);
    assert_eq!(asks(&p).await, None);
    p.write_log(JOIN);
    let changes: [fn(&mut LaunchRecord); 4] = [
        |r| r.running = true,
        |r| r.stop_requested = false,
        |r| r.ending.get_or_insert_default().froze = true,
        |r| r.ending = EXIT(0),
    ];
    for change in changes {
        let good = p.record.clone();
        change(&mut p.record);
        assert_eq!(asks(&p).await, None, "{:?}", p.record);
        p.record = good;
    }

    assert_eq!(asks(&p).await, Some(started_at));
    p.core.game_froze(&p.id, started_at).await.unwrap();
    assert_eq!(
        p.diagnose().await,
        ["missing_dependency", "closed_while_frozen"]
    );
    assert_eq!(p.core.stopped_in_a_world(&p.id).await.unwrap(), None);
}

/// Shard closed before the player joined, and its copy of the log stopped there: whether there is
/// something to ask comes from the log of the game, like the answer of the doctor.
#[tokio::test]
async fn the_question_and_the_doctor_read_the_same_log() {
    let mut p = Played::new().await;
    p.record.ending = None;
    p.record.stop_requested = true;
    let copy = p.core.instance_dir(&p.id).unwrap().join("logs/latest.log");
    let own = (p.core.instance_game_dir(&p.id).unwrap()).join("logs/latest.log");
    let last = Some(p.record.started_at);
    for (ours, of_the_game, kinds, asks) in [
        (STARTING, JOIN, &NOTHING[..], last),
        (JOIN, STARTING, &MISSING[..], None),
    ] {
        write(&copy, ours);
        set_age(&copy, 600);
        write(&own, of_the_game);
        assert_eq!(p.kinds().await, kinds, "{of_the_game}");
        let question = p.core.stopped_in_a_world(&p.id).await.unwrap();
        assert_eq!(question, asks, "{of_the_game}");
    }
}

/// Some changes happen before the last line of the log, or do not touch the folder.
#[tokio::test]
async fn mods_changed_since_the_game_started_are_not_the_ones_it_checked() {
    let p = Played::new().await;
    assert_eq!(p.kinds().await, NOTHING);
    // Overwritten in place: only the file is newer.
    p.put("a.jar", AGE - 60);
    p.age_folder(AGE + 500);
    assert_eq!(p.kinds().await, MISSING, "overwritten");
    p.put("a.jar", AGE + 500);
    p.age_folder(AGE + 500);
    assert_eq!(p.kinds().await, NOTHING);
    // Put in with the game open, or another one taken out: only the folder is newer.
    p.age_folder(AGE - 60);
    assert_eq!(p.kinds().await, MISSING, "added during the game");
}

/// A minute of a mod that writes in every frame is more than what the rules read.
#[tokio::test]
async fn the_world_is_looked_for_in_the_whole_log() {
    let p = Played::new().await;
    let noise = "[20:28:00] [Render thread/INFO]: frame\n".repeat(30_000);
    assert!(noise.len() as u64 > 2 * LOG_TAIL_BYTES);
    let specs = MARK.replace(
        "// Oops.",
        "// Oops.\nThis is just a prompt for computer specs to be printed. THIS IS NOT A ERROR",
    );
    for (text, expected) in [
        (vec![JOIN, &noise], &NOTHING[..]),
        (vec![&noise, JOIN, &noise], &NOTHING),
        (vec![MARK, JOIN, &noise], &NOTHING),
        // Old Forge writes the computer's details as a crash report.
        (vec![JOIN, &specs, &noise], &NOTHING),
        // Without a world, or with a crash after it.
        (vec![STARTING, &noise], &MISSING),
        (vec![JOIN, MARK, &noise], &MISSING),
        (vec![MARK, &noise], &MISSING),
    ] {
        p.write_log(&text.concat());
        let start = &text[0][..40.min(text[0].len())];
        assert_eq!(p.kinds().await, expected, "{start}");
    }
    // Bytes that are not text, and a line that never ends.
    let mut bytes = vec![0xff; 3 << 20];
    bytes.extend_from_slice(b"\n");
    bytes.extend_from_slice(JOIN.as_bytes());
    bytes.extend(vec![b'x'; 3 << 20]);
    let path = p.core.instance_dir(&p.id).unwrap().join("logs/latest.log");
    std::fs::write(path, bytes).unwrap();
    assert_eq!(p.kinds().await, NOTHING);
}
