//! Mundos and Capturas: the list shown is that of the last read requested, even if the answer
//! of an earlier one arrives later.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use lcore::world::WorldPatch;
use shard_ui::controller::Controller;
use shard_ui::fixtures::{self, Recorder};
use shard_ui::instance::InstanceDetail;
use shard_ui::screenshots::{ScreenshotActions, Screenshots};
use shard_ui::worlds::{WorldActions, Worlds};
use shard_ui::{InstanceTab, ScreenshotsState, WorldsState};
use slint::{ComponentHandle, Model};

use crate::comun;

const ID: &str = "survival-amigos";

/// The `seq` of each list read requested.
#[derive(Clone, Default)]
struct Rec(Rc<RefCell<Vec<u64>>>);

impl Rec {
    fn take(&self) -> Vec<u64> {
        std::mem::take(&mut self.0.borrow_mut())
    }
}

impl WorldActions for Rec {
    fn list(&self, _: &str, seq: u64) {
        self.0.borrow_mut().push(seq);
    }
    fn rename(&self, _: &str, _: &str, _: &str) {}
    fn update(&self, _: &str, _: &str, _: WorldPatch) {}
    fn delete(&self, _: &str, _: &str, _: &str) {}
    fn list_datapacks(&self, _: &str, _: &str) {}
    fn set_datapack(&self, _: &str, _: &str, _: &str, _: bool) {}
    fn remove_datapack(&self, _: &str, _: &str, _: &str) {}
    fn add_datapacks(&self, _: &str, _: &str) {}
    fn open_folder(&self, _: &Path) {}
    fn view_3d(&self, _: &str, _: &str, _: lcore::world_viewer::ViewerTexts) {}
}

impl ScreenshotActions for Rec {
    fn list(&self, _: &str, seq: u64) {
        self.0.borrow_mut().push(seq);
    }
    fn load_image(&self, _: &Path, _: u32) {}
    fn delete(&self, _: &str, _: &str) {}
    fn open_path(&self, _: &Path) {}
}

/// Two reads of Mundos in a row (the tab shown twice) and the first one's answer arrives last,
/// with a world deleted since: the list stays the second one's.
pub fn mundos_respuesta_vieja() {
    let (ui, ctl) = comun::shell();
    let detail = InstanceDetail::new(&ui, ctl, Box::new(Recorder::default()));
    let rec = Rec::default();
    let worlds = Worlds::new(
        &ui,
        &detail,
        Box::new(rec.clone()),
        Box::new(|| fixtures::NOW),
    );
    ui.show().unwrap();
    detail.open(ID, Some(InstanceTab::Worlds));
    worlds.load();
    let [old, new] = rec.take()[..] else {
        panic!("se esperaban dos lecturas")
    };
    let all = fixtures::worlds::sample_worlds();
    worlds.listed_seq(ID, new, Ok(all[1..].to_vec()));
    worlds.listed_seq(ID, old, Ok(all.clone()));
    let st = ui.global::<WorldsState>();
    let shown: Vec<String> = st
        .get_items()
        .iter()
        .map(|w| w.folder.to_string())
        .collect();
    let expected: Vec<String> = all[1..].iter().map(|w| w.folder.clone()).collect();
    assert_eq!(shown, expected, "la respuesta vieja pisó la lista");
}

/// The same in Capturas: the old answer still has a screenshot deleted since.
pub fn capturas_respuesta_vieja() {
    let (ui, ctl) = comun::shell();
    let detail = InstanceDetail::new(&ui, ctl, Box::new(Recorder::default()));
    let rec = Rec::default();
    let shots = Screenshots::new(
        &ui,
        &detail,
        Box::new(rec.clone()),
        Box::new(|_| fixtures::screenshots::UTC_OFFSET),
    );
    ui.show().unwrap();
    detail.open(ID, Some(InstanceTab::Screenshots));
    shots.load();
    let [old, new] = rec.take()[..] else {
        panic!("se esperaban dos lecturas")
    };
    let all = fixtures::screenshots::sample_screenshots();
    shots.listed_seq(ID, new, Ok(all[1..].to_vec()));
    shots.listed_seq(ID, old, Ok(all.clone()));
    let st = ui.global::<ScreenshotsState>();
    let shown: Vec<String> = st.get_items().iter().map(|s| s.file.to_string()).collect();
    let expected: Vec<String> = all[1..].iter().map(|s| s.file.clone()).collect();
    assert_eq!(shown, expected, "la respuesta vieja pisó la lista");
}

/// A game that opens and closes: the lists are read again.
fn play(ctl: &Controller) {
    ctl.sync_external_games(&[ID.into()]);
    ctl.sync_external_games(&[]);
}

/// A read of Mundos is in progress while a world is deleted and another one edited: its answer,
/// from before both, does not bring back the deleted world or the old value.
pub fn mundos_lectura_anterior_al_cambio() {
    let (ui, ctl) = comun::shell();
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(Recorder::default()));
    let rec = Rec::default();
    let worlds = Worlds::new(
        &ui,
        &detail,
        Box::new(rec.clone()),
        Box::new(|| fixtures::NOW),
    );
    ui.show().unwrap();
    let st = ui.global::<WorldsState>();
    let all = fixtures::worlds::sample_worlds();
    detail.open(ID, Some(InstanceTab::Worlds));
    worlds.listed_seq(ID, rec.take()[0], Ok(all.clone()));

    play(&ctl);
    let reading = rec.take()[0];
    worlds.deleted(ID, &all[0].folder, &all[0].name, Ok(()));
    worlds.listed_seq(ID, reading, Ok(all.clone()));
    let deleted_is_back = st.get_items().iter().any(|w| w.folder == all[0].folder);

    worlds.load();
    let reading = rec.take().pop().unwrap();
    let mut edited = all[1].clone();
    edited.name = "Otro nombre".into();
    worlds.changed(ID, Ok(edited));
    worlds.listed_seq(ID, reading, Ok(all[1..].to_vec()));
    let name = st
        .get_items()
        .iter()
        .find(|w| w.folder == all[1].folder)
        .map(|w| w.name.to_string());
    assert_eq!(
        (deleted_is_back, name.as_deref()),
        (false, Some("Otro nombre")),
        "(the deleted world is back, name of the edited one)"
    );
}

/// The same in Capturas with a deleted screenshot.
pub fn capturas_lectura_anterior_al_borrado() {
    let (ui, ctl) = comun::shell();
    let detail = InstanceDetail::new(&ui, ctl.clone(), Box::new(Recorder::default()));
    let rec = Rec::default();
    let shots = Screenshots::new(
        &ui,
        &detail,
        Box::new(rec.clone()),
        Box::new(|_| fixtures::screenshots::UTC_OFFSET),
    );
    ui.show().unwrap();
    let all = fixtures::screenshots::sample_screenshots();
    detail.open(ID, Some(InstanceTab::Screenshots));
    shots.listed_seq(ID, rec.take()[0], Ok(all.clone()));
    let st = ui.global::<ScreenshotsState>();
    // The read of the tab, and the one of a game that closes.
    for (shot, by_game) in [(0, false), (1, true)] {
        if by_game {
            play(&ctl);
        } else {
            shots.load();
        }
        let reading = rec.take()[0];
        shots.deleted(ID, &all[shot].file, Ok(()));
        shots.listed_seq(ID, reading, Ok(all[shot..].to_vec()));
        assert!(
            st.get_items().iter().all(|s| s.file != all[shot].file),
            "the deleted screenshot is back"
        );
        let after = rec.take()[0];
        shots.listed_seq(ID, after, Ok(all[shot + 1..].to_vec()));
    }
}
