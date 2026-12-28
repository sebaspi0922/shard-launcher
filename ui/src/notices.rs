//! Notices under the page: new version and unexpected game close. Pure logic.

use std::collections::HashSet;

use lcore::events::Event;

use crate::errors::Failure;

/// New version (what the notice shows; `lcore::update::UpdateInfo`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateView {
    pub version: String,
    pub current: String,
    pub notes: Option<String>,
    pub notes_url: Option<String>,
    /// It is downloaded and installed from the app (AppImage).
    pub can_install: bool,
    /// Package file or downloads page.
    pub download_url: String,
    /// Command that installs the downloaded file (`.deb`).
    pub install_command: Option<String>,
}

impl From<&lcore::update::UpdateInfo> for UpdateView {
    fn from(i: &lcore::update::UpdateInfo) -> Self {
        Self {
            version: i.version.clone(),
            current: i.current.clone(),
            notes: i.notes.clone(),
            notes_url: i.notes_url.clone(),
            can_install: i.can_install(),
            download_url: i.download_url().to_owned(),
            install_command: i.install_command(),
        }
    }
}

impl UpdateView {
    /// The new version and the current one as they are shown: without the package revision
    /// (`.r40`), unless it is the only difference.
    pub fn labels(&self) -> (&str, &str) {
        let (new, current) = (short(&self.version), short(&self.current));
        if new == current {
            (&self.version, &self.current)
        } else {
            (new, current)
        }
    }
}

/// `v` without a final `.r<digits>`.
fn short(v: &str) -> &str {
    match v.rsplit_once(".r") {
        Some((s, r)) if !r.is_empty() && r.bytes().all(|b| b.is_ascii_digit()) => s,
        _ => v,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available,
    Installing,
    Ready,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Update {
    pub status: UpdateStatus,
    pub info: Option<UpdateView>,
    /// The last failure.
    pub error: Option<Failure>,
    /// AppImage already updated (`Ready`).
    pub path: Option<std::path::PathBuf>,
    /// The notice was closed; Settings still shows the status.
    pub dismissed: bool,
}

impl Update {
    /// Is the notice visible?
    pub fn visible(&self) -> bool {
        self.info.is_some()
            && !self.dismissed
            && matches!(
                self.status,
                UpdateStatus::Available
                    | UpdateStatus::Installing
                    | UpdateStatus::Ready
                    | UpdateStatus::Failed
            )
    }

    /// Result of a check. A closed notice shows again only if there is another version (or if
    /// the user asked for the check).
    /// `false` if it is discarded: a check does not override an install in progress or ready,
    /// nor the manual one (the manifest is not signed: an old one would offer a lower version
    /// than the one already installed, which stays on disk even if it does not run until
    /// restart).
    pub fn checked(&mut self, info: Option<UpdateView>, manual: bool) -> bool {
        if matches!(self.status, UpdateStatus::Installing | UpdateStatus::Ready) {
            return false;
        }
        *self = match info {
            None => Update {
                status: UpdateStatus::UpToDate,
                ..Default::default()
            },
            Some(info) => {
                let same = self
                    .info
                    .as_ref()
                    .is_some_and(|p| p.version == info.version);
                Update {
                    status: UpdateStatus::Available,
                    dismissed: !manual && same && self.dismissed,
                    info: Some(info),
                    ..Default::default()
                }
            }
        };
        true
    }

    /// A check failed: automatic ones are not shown.
    pub fn check_failed(&mut self, error: Failure, manual: bool) {
        if matches!(self.status, UpdateStatus::Installing | UpdateStatus::Ready) {
            return;
        }
        if manual {
            self.status = UpdateStatus::Failed;
            self.error = Some(error);
        } else if self.status == UpdateStatus::Checking {
            self.status = if self.info.is_some() {
                UpdateStatus::Available
            } else {
                UpdateStatus::Idle
            };
        }
    }

    /// The update channel changed: the offered version belonged to the other one, so it is
    /// forgotten until the new channel's check answers. An installation in progress or
    /// ready stays.
    pub fn forget(&mut self) {
        if !matches!(self.status, UpdateStatus::Installing | UpdateStatus::Ready) {
            *self = Update::default();
        }
    }

    /// Starts installing. `false` if it cannot.
    pub fn begin_install(&mut self) -> bool {
        if !self.info.as_ref().is_some_and(|i| i.can_install) {
            return false;
        }
        self.status = UpdateStatus::Installing;
        self.dismissed = false;
        self.error = None;
        true
    }
}

/// `CrashNotice`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrashNotice {
    pub game_id: u64,
    pub instance_id: String,
    pub code: Option<i32>,
    pub crash_report: Option<String>,
    /// Unix signal that killed the game (11 = SIGSEGV), if Shard did not request it.
    pub signal: Option<i32>,
}

/// `CrashNoticeController`: one notice per game that closes badly.
#[derive(Debug, Default)]
pub struct Crashes {
    pub notice: Option<CrashNotice>,
    /// Games already notified (`GameCrashed` and `GameExited` arrive for the same one).
    seen: HashSet<u64>,
}

impl Crashes {
    fn show(&mut self, n: CrashNotice) {
        if self.seen.insert(n.game_id) {
            self.notice = Some(n);
        }
    }

    /// `true` if the notice changed.
    pub fn on_event(&mut self, e: &Event) -> bool {
        let before = self.notice.clone();
        match e {
            Event::GameCrashed {
                game_id,
                instance_id,
                crash_report,
                signal,
            } => self.show(CrashNotice {
                game_id: *game_id,
                instance_id: instance_id.clone(),
                code: None,
                crash_report: crash_report
                    .as_ref()
                    .map(|p| p.to_string_lossy().into_owned()),
                signal: *signal,
            }),
            Event::GameExited {
                game_id,
                instance_id,
                code: Some(code),
                ..
            } if *code != 0 => match &mut self.notice {
                // The `GameCrashed` of this game already notified (with the report): the code is
                // missing.
                Some(n) if n.game_id == *game_id => n.code = n.code.or(Some(*code)),
                _ => self.show(CrashNotice {
                    game_id: *game_id,
                    instance_id: instance_id.clone(),
                    code: Some(*code),
                    crash_report: None,
                    signal: None,
                }),
            },
            // A new game of the same instance makes the old notice meaningless.
            Event::GameStarted { instance_id, .. }
                if self
                    .notice
                    .as_ref()
                    .is_some_and(|n| &n.instance_id == instance_id) =>
            {
                self.notice = None
            }
            _ => {}
        }
        before != self.notice
    }

    pub fn dismiss(&mut self) {
        self.notice = None;
    }
}

/// A game that closed when Stop asked, with a world open. Only the player knows whether it had
/// frozen, and the doctor counts it as played unless they say so.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoppedGame {
    pub instance_id: String,
    /// It tells it apart from the next game of the instance.
    pub started_at: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(v: &str) -> UpdateView {
        UpdateView {
            version: v.into(),
            current: "0.1".into(),
            notes: None,
            notes_url: None,
            can_install: true,
            download_url: "u".into(),
            install_command: None,
        }
    }

    fn offline() -> Failure {
        Failure::new("es", &lcore::Error::Offline { url: "x".into() })
    }

    #[test]
    fn versiones_sin_la_revision_del_paquete() {
        for (version, current, shown) in [
            ("0.2.0.r40", "0.1.0.r27", ("0.2.0", "0.1.0")),
            // Only the revision changes: without it both would read the same.
            ("0.2.0.r41", "0.2.0.r40", ("0.2.0.r41", "0.2.0.r40")),
            (
                "0.2.0-beta.3",
                "0.2.0-beta.2",
                ("0.2.0-beta.3", "0.2.0-beta.2"),
            ),
        ] {
            let i = UpdateView {
                current: current.into(),
                ..info(version)
            };
            assert_eq!(i.labels(), shown);
        }
    }

    #[test]
    fn aviso_cerrado_solo_vuelve_con_otra_version() {
        let mut u = Update::default();
        u.checked(Some(info("0.2")), false);
        assert!(u.visible());
        u.dismissed = true;
        u.checked(Some(info("0.2")), false);
        assert!(!u.visible());
        u.checked(Some(info("0.3")), false);
        assert!(u.visible());
        u.dismissed = true;
        u.checked(Some(info("0.3")), true);
        assert!(u.visible(), "la consulta manual lo vuelve a mostrar");
        u.checked(None, false);
        assert_eq!(u.status, UpdateStatus::UpToDate);
        assert!(!u.visible());
    }

    #[test]
    fn consulta_automatica_no_pisa_la_instalacion() {
        let mut u = Update::default();
        u.checked(Some(info("0.2")), false);
        u.begin_install();
        assert!(!u.checked(Some(info("0.2")), false), "se descarta");
        assert_eq!(u.status, UpdateStatus::Installing);
        u.status = UpdateStatus::Ready;
        u.path = Some("/x".into());
        u.checked(None, false);
        assert_eq!(
            (u.status, u.path.as_deref()),
            (UpdateStatus::Ready, Some(std::path::Path::new("/x")))
        );
    }

    // Once 0.2 is installed, an old manifest (it is not signed) cannot offer 0.1.9, not even
    // with a manual check: what is installed stays on disk.
    #[test]
    fn ni_la_consulta_manual_pisa_lo_instalado() {
        let mut u = Update::default();
        u.checked(Some(info("0.2")), false);
        u.begin_install();
        u.status = UpdateStatus::Ready;
        u.path = Some("/x".into());
        for resultado in [Some(info("0.1.9")), Some(info("0.3")), None] {
            assert!(!u.checked(resultado, true), "se descarta");
            assert_eq!(u.status, UpdateStatus::Ready);
            assert_eq!(u.info.as_ref().map(|i| i.version.as_str()), Some("0.2"));
            assert_eq!(u.path.as_deref(), Some(std::path::Path::new("/x")));
        }
        u.check_failed(offline(), true);
        assert_eq!((u.status, u.error.as_ref()), (UpdateStatus::Ready, None));
        // With the install under way, the same.
        u.status = UpdateStatus::Installing;
        assert!(!u.checked(Some(info("0.1.9")), true));
        assert_eq!(u.status, UpdateStatus::Installing);
    }

    #[test]
    fn otro_canal_olvida_la_oferta_pero_no_la_instalacion() {
        let mut u = Update::default();
        u.checked(Some(info("0.2.0-beta.2")), true);
        u.forget();
        assert!(!u.visible());
        assert_eq!(u.status, UpdateStatus::Idle);
        // If the new channel's check fails, the old channel's offer does not come back.
        u.status = UpdateStatus::Checking;
        u.check_failed(offline(), true);
        assert!(u.info.is_none());
        u.checked(Some(info("0.2.0-beta.2")), true);
        u.begin_install();
        u.forget();
        assert_eq!(u.status, UpdateStatus::Installing);
        assert!(u.info.is_some());
    }

    #[test]
    fn fallo_automatico_no_se_muestra() {
        let mut u = Update {
            status: UpdateStatus::Checking,
            ..Default::default()
        };
        u.check_failed(offline(), false);
        assert_eq!(u.status, UpdateStatus::Idle);
        u.check_failed(offline(), true);
        assert_eq!(u.status, UpdateStatus::Failed);
    }

    #[test]
    fn instalar_solo_si_se_puede() {
        let mut u = Update::default();
        assert!(!u.begin_install());
        u.checked(
            Some(UpdateView {
                can_install: false,
                ..info("0.2")
            }),
            false,
        );
        assert!(!u.begin_install());
        u.checked(Some(info("0.2")), false);
        assert!(u.begin_install());
        assert_eq!(u.status, UpdateStatus::Installing);
    }

    #[test]
    fn un_aviso_por_partida_y_se_quita_al_relanzar() {
        let mut c = Crashes::default();
        assert!(c.on_event(&Event::GameCrashed {
            game_id: 1,
            instance_id: "a".into(),
            crash_report: None,
            signal: None
        }));
        // The code of the same game completes the notice, without another notice.
        assert!(c.on_event(&Event::GameExited {
            game_id: 1,
            instance_id: "a".into(),
            code: Some(1),
            seconds_played: 3
        }));
        assert_eq!(c.notice.as_ref().unwrap().code, Some(1));
        assert!(!c.on_event(&Event::GameExited {
            game_id: 1,
            instance_id: "a".into(),
            code: Some(1),
            seconds_played: 3
        }));
        c.dismiss();
        assert!(!c.on_event(&Event::GameExited {
            game_id: 2,
            instance_id: "a".into(),
            code: Some(0),
            seconds_played: 3
        }));
        assert!(c.on_event(&Event::GameExited {
            game_id: 3,
            instance_id: "a".into(),
            code: Some(-1),
            seconds_played: 3
        }));
        assert_eq!(c.notice.as_ref().unwrap().code, Some(-1));
        assert!(c.on_event(&Event::GameStarted {
            game_id: 4,
            instance_id: "a".into(),
            pid: None
        }));
        assert!(c.notice.is_none());
    }
}
