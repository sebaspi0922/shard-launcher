//! Batch of `Progress` events: those that arrive while the UI thread has not yet handled
//! the first are gathered and delivered at once, so the UI repaints once per batch and not
//! once per `Progress` (with the UI up to date they arrive one by one and are not gathered;
//! they are grouped only if the UI falls behind).
//!
//! What the UI sees does not change: for each key (task and stage) its first event is
//! delivered (with it a new task claims its instance, in the same arrival order) and then
//! its last event, in the order they arrived, so the last value of each bar is the usual
//! one. Only the intermediate values are skipped, which no frame would have gotten to
//! paint.

use std::collections::HashMap;

use lcore::events::Event;

/// First and last event of a key, with its arrival number.
struct Clave {
    primero: (u64, Event),
    ultimo: (u64, Event),
}

/// Progresos pendientes de entregar a la UI.
#[derive(Default)]
pub struct Tanda {
    claves: HashMap<(u64, String), Clave>,
    /// How many events have arrived (the number of the next one).
    llegados: u64,
    /// Already delivered: what arrives later goes to another batch.
    entregada: bool,
}

impl Tanda {
    /// Adds a `Progress` to the batch. `Err` with the same event if the batch was already
    /// delivered (the UI handled it before this one arrived).
    pub fn sumar(&mut self, e: Event) -> Result<(), Event> {
        let Event::Progress { task_id, stage, .. } = &e else {
            return Err(e);
        };
        if self.entregada {
            return Err(e);
        }
        let n = self.llegados;
        self.llegados += 1;
        match self.claves.entry((*task_id, stage.clone())) {
            std::collections::hash_map::Entry::Occupied(mut c) => c.get_mut().ultimo = (n, e),
            std::collections::hash_map::Entry::Vacant(v) => {
                v.insert(Clave {
                    primero: (n, e.clone()),
                    ultimo: (n, e),
                });
            }
        }
        Ok(())
    }

    /// What is delivered to the UI, in order: the first event of each key and then the last of
    /// each one (a key with a single event delivers it once, unless another key could
    /// overwrite it). After this the batch is closed.
    pub fn entregar(&mut self) -> Vec<Event> {
        self.entregada = true;
        let claves: Vec<Clave> = std::mem::take(&mut self.claves).into_values().collect();
        // First event of a key with several: the key's last value repeats it at the end, so no old
        // value overwrites a new one.
        let primer_ultimo = claves
            .iter()
            .filter(|c| c.primero.0 != c.ultimo.0)
            .map(|c| c.ultimo.0)
            .min();
        let mut primeros = Vec::new();
        let mut ultimos = Vec::new();
        for c in claves {
            // With a single event, first and last are the same and it is delivered once (otherwise
            // the UI would handle it twice). It is repeated only if it arrived after the last one
            // of another key: that one is delivered later and would leave the bar with an older
            // value.
            let repetir =
                c.primero.0 != c.ultimo.0 || primer_ultimo.is_some_and(|m| c.ultimo.0 > m);
            if repetir {
                ultimos.push(c.ultimo);
            }
            primeros.push(c.primero);
        }
        primeros.sort_by_key(|(n, _)| *n);
        ultimos.sort_by_key(|(n, _)| *n);
        primeros
            .into_iter()
            .chain(ultimos)
            .map(|(_, e)| e)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launch::Launches;
    use proptest::prelude::*;
    use proptest::test_runner::{Config, RngSeed};

    fn config(cases: u32) -> Config {
        Config {
            cases,
            rng_seed: RngSeed::Fixed(0x53_4841_5244),
            failure_persistence: None,
            ..Config::default()
        }
    }

    fn progress(task_id: u64, stage: &str, done: u64) -> Event {
        Event::Progress {
            task_id,
            owner: None,
            stage: stage.into(),
            done,
            total: 1000,
            unit: lcore::events::ProgressUnit::Files,
        }
    }

    fn hecho(e: &Event) -> u64 {
        match e {
            Event::Progress { done, .. } => *done,
            _ => unreachable!(),
        }
    }

    #[test]
    fn una_clave_con_muchos_eventos_entrega_el_primero_y_el_ultimo() {
        let mut t = Tanda::default();
        for done in 1..=4000 {
            t.sumar(progress(7, "assets", done)).unwrap();
        }
        let dones: Vec<u64> = t.entregar().iter().map(hecho).collect();
        assert_eq!(dones, [1, 4000]);
    }

    #[test]
    fn un_solo_evento_se_entrega_una_vez() {
        let mut t = Tanda::default();
        t.sumar(progress(7, "assets", 5)).unwrap();
        let dones: Vec<u64> = t.entregar().iter().map(hecho).collect();
        assert_eq!(dones, [5]);
    }

    #[test]
    fn dos_eventos_de_la_misma_clave_se_entregan_los_dos() {
        let mut t = Tanda::default();
        t.sumar(progress(7, "assets", 1)).unwrap();
        t.sumar(progress(7, "assets", 2)).unwrap();
        let dones: Vec<u64> = t.entregar().iter().map(hecho).collect();
        assert_eq!(dones, [1, 2]);
    }

    #[test]
    fn un_valor_nuevo_no_queda_pisado_por_el_ultimo_de_otra_clave() {
        let mut t = Tanda::default();
        t.sumar(progress(7, "java", 1)).unwrap();
        t.sumar(progress(7, "java", 2)).unwrap();
        t.sumar(progress(7, "libraries", 3)).unwrap();
        let dones: Vec<u64> = t.entregar().iter().map(hecho).collect();
        assert_eq!(dones.last(), Some(&3));
    }

    #[test]
    fn tras_entregarse_no_admite_mas() {
        let mut t = Tanda::default();
        t.sumar(progress(7, "assets", 1)).unwrap();
        t.entregar();
        assert!(t.sumar(progress(7, "assets", 2)).is_err());
    }

    #[test]
    fn solo_admite_progress() {
        let mut t = Tanda::default();
        assert!(t.sumar(Event::AccountsChanged).is_err());
        assert!(t.entregar().is_empty());
    }

    const IDS: [&str; 3] = ["a", "b", "c"];
    const ETAPAS: [&str; 5] = ["libraries", "assets", "java", "modpack", "import"];

    /// A progress: (task, stage), with a unique `done`.
    fn evento() -> impl Strategy<Value = (u64, usize)> {
        (0..4u64, 0..ETAPAS.len())
    }

    fn fases(l: &Launches) -> Vec<String> {
        IDS.iter()
            .map(|id| format!("{id}: {:?}", l.state(id)))
            .collect()
    }

    proptest! {
        #![proptest_config(config(256))]

        /// Delivering a batch leaves the instances in the same state as delivering all the events
        /// one by one: same owner of each task and same bar (the last value), with one or several
        /// instances getting ready and foreign tasks (Java) mixed in.
        #[test]
        fn la_tanda_deja_el_mismo_estado_que_los_eventos_uno_a_uno(
            preparando in proptest::collection::vec(any::<bool>(), IDS.len()),
            ajena in proptest::option::of(0..4u64),
            eventos in proptest::collection::vec(evento(), 1..60),
        ) {
            let nuevo = || {
                let mut l = Launches::default();
                for (id, _) in IDS.iter().zip(&preparando).filter(|(_, p)| **p) {
                    l.begin(id);
                }
                if let Some(t) = ajena {
                    l.foreign_task(t);
                }
                l
            };
            let lista: Vec<Event> = eventos
                .iter()
                .enumerate()
                .map(|(i, (tarea, etapa))| progress(*tarea, ETAPAS[*etapa], i as u64 + 1))
                .collect();

            let mut uno_a_uno = nuevo();
            for e in &lista {
                uno_a_uno.on_event(e);
            }

            let mut tanda = Tanda::default();
            for e in &lista {
                prop_assert!(tanda.sumar(e.clone()).is_ok());
            }
            let entregados = tanda.entregar();
            // Each key is delivered once or twice, and if all have a single event, each one only
            // once.
            let claves: std::collections::HashSet<_> = eventos.iter().collect();
            prop_assert!(entregados.len() <= 2 * claves.len());
            if claves.len() == lista.len() {
                prop_assert_eq!(entregados.len(), lista.len());
            }
            let mut en_tanda = nuevo();
            for e in &entregados {
                en_tanda.on_event(e);
            }

            prop_assert_eq!(fases(&en_tanda), fases(&uno_a_uno));
        }
    }
}
