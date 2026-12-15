//! Tanda de eventos `Progress`: los que llegan mientras el hilo de la UI aún
//! no atendió el primero se juntan y se entregan de una vez, así la UI
//! repinta una vez por tanda y no una por archivo descargado (un `1.21` en
//! frío son ~4000).
//!
//! Lo que ve la UI no cambia: de cada clave (tarea y etapa) se entrega su
//! primer evento (con él una tarea nueva reclama su instancia, en el mismo
//! orden de llegada) y después su último evento, en el orden en que llegaron,
//! así que el último valor de cada barra es el de siempre. Se saltan solo los
//! valores intermedios, que ningún cuadro habría llegado a pintar.

use std::collections::HashMap;

use lcore::events::Event;

/// Primer y último evento de una clave, con su número de llegada.
struct Clave {
    primero: (u64, Event),
    ultimo: (u64, Event),
}

/// Progresos pendientes de entregar a la UI.
#[derive(Default)]
pub struct Tanda {
    claves: HashMap<(u64, String), Clave>,
    /// Cuántos eventos han llegado (el número del siguiente).
    llegados: u64,
    /// Ya se entregó: lo que llegue después va a otra tanda.
    entregada: bool,
}

impl Tanda {
    /// Suma un `Progress` a la tanda. `Err` con el mismo evento si la tanda ya
    /// se entregó (la UI la atendió antes de que llegara este).
    pub fn sumar(&mut self, e: Event) -> Result<(), Event> {
        let Event::Progress { task_id, stage, .. } = &e else { return Err(e) };
        if self.entregada {
            return Err(e);
        }
        let n = self.llegados;
        self.llegados += 1;
        match self.claves.entry((*task_id, stage.clone())) {
            std::collections::hash_map::Entry::Occupied(mut c) => c.get_mut().ultimo = (n, e),
            std::collections::hash_map::Entry::Vacant(v) => {
                v.insert(Clave { primero: (n, e.clone()), ultimo: (n, e) });
            }
        }
        Ok(())
    }

    /// Lo que se entrega a la UI, en orden: el primer evento de cada clave y
    /// luego el último de cada una. Después de esto la tanda queda cerrada.
    pub fn entregar(&mut self) -> Vec<Event> {
        self.entregada = true;
        let (mut primeros, mut ultimos): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.claves).into_values().map(|c| (c.primero, c.ultimo)).unzip();
        primeros.sort_by_key(|(n, _)| *n);
        ultimos.sort_by_key(|(n, _)| *n);
        primeros.into_iter().chain(ultimos).map(|(_, e)| e).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launch::Launches;
    use proptest::prelude::*;
    use proptest::test_runner::{Config, RngSeed};

    fn config(cases: u32) -> Config {
        Config { cases, rng_seed: RngSeed::Fixed(0x53_4841_5244), failure_persistence: None, ..Config::default() }
    }

    fn progress(task_id: u64, stage: &str, done: u64) -> Event {
        Event::Progress { task_id, stage: stage.into(), done, total: 1000, unit: lcore::events::ProgressUnit::Files }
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

    /// Un progreso: (tarea, etapa), con `done` único.
    fn evento() -> impl Strategy<Value = (u64, usize)> {
        (0..4u64, 0..ETAPAS.len())
    }

    fn fases(l: &Launches) -> Vec<String> {
        IDS.iter().map(|id| format!("{id}: {:?}", l.state(id))).collect()
    }

    proptest! {
        #![proptest_config(config(256))]

        /// Entregar una tanda deja a las instancias en el mismo estado que
        /// entregar uno a uno todos los eventos: mismo dueño de cada tarea y
        /// misma barra (el último valor), con una o varias instancias
        /// preparándose y tareas ajenas (Java) mezcladas.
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
            prop_assert!(entregados.len() <= 2 * lista.len());
            let mut en_tanda = nuevo();
            for e in &entregados {
                en_tanda.on_event(e);
            }

            prop_assert_eq!(fases(&en_tanda), fases(&uno_a_uno));
        }
    }
}
