//! Image cache with a byte cap: when it goes over, it evicts those that have gone
//! longest without being used. Images the UI already shows stay alive (Slint shares
//! them); only the stored copy is lost.

use std::collections::HashMap;
use std::hash::Hash;

use slint::Image;

pub struct Capped<K> {
    max_bytes: usize,
    bytes: usize,
    tick: u64,
    entries: HashMap<K, (u64, usize, Image)>,
}

impl<K: Eq + Hash + Clone> Capped<K> {
    pub fn new(max_bytes: usize) -> Self {
        Self {
            max_bytes,
            bytes: 0,
            tick: 0,
            entries: HashMap::new(),
        }
    }

    pub fn get(&mut self, key: &K) -> Option<Image> {
        self.tick += 1;
        let e = self.entries.get_mut(key)?;
        e.0 = self.tick;
        Some(e.2.clone())
    }

    pub fn insert(&mut self, key: K, img: Image) {
        let size = img.size();
        let cost = size.width as usize * size.height as usize * 4;
        self.tick += 1;
        if let Some((_, old, _)) = self.entries.insert(key, (self.tick, cost, img)) {
            self.bytes -= old;
        }
        self.bytes += cost;
        // At least the one just stored always remains.
        while self.bytes > self.max_bytes && self.entries.len() > 1 {
            let oldest = self
                .entries
                .iter()
                .min_by_key(|(_, e)| e.0)
                .map(|(k, _)| k.clone());
            if let Some((_, cost, _)) = oldest.and_then(|k| self.entries.remove(&k)) {
                self.bytes -= cost;
            }
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::{Rgba8Pixel, SharedPixelBuffer};

    /// Imagen de `n`×`n` (n² × 4 bytes).
    fn img(n: u32) -> Image {
        Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::new(n, n))
    }

    #[test]
    fn no_pasa_del_tope() {
        let mut c = Capped::new(10 * 400);
        for i in 0..100 {
            c.insert(i, img(10));
            assert!(c.bytes() <= 10 * 400);
        }
        assert_eq!(c.len(), 10);
    }

    #[test]
    fn saca_la_menos_usada() {
        let mut c = Capped::new(3 * 400);
        c.insert("a", img(10));
        c.insert("b", img(10));
        c.insert("c", img(10));
        assert!(c.get(&"a").is_some());
        c.insert("d", img(10));
        assert!(c.get(&"b").is_none());
        assert!(c.get(&"a").is_some() && c.get(&"c").is_some() && c.get(&"d").is_some());
    }

    #[test]
    fn reemplazar_no_cuenta_doble() {
        let mut c = Capped::new(1000);
        c.insert("a", img(10));
        c.insert("a", img(10));
        assert_eq!((c.len(), c.bytes()), (1, 400));
    }

    #[test]
    fn guarda_una_aunque_sea_mayor_que_el_tope() {
        let mut c = Capped::new(100);
        c.insert("a", img(10));
        c.insert("b", img(10));
        assert_eq!(c.len(), 1);
        assert!(c.get(&"b").is_some());
    }

    /// Propiedades contra un modelo de referencia (lista ordenada por uso).
    mod propiedades {
        use proptest::prelude::*;
        use proptest::test_runner::{Config, RngSeed};

        use super::*;

        fn config(cases: u32) -> Config {
            Config {
                cases,
                rng_seed: RngSeed::Fixed(0x53_4841_5244),
                failure_persistence: None,
                ..Config::default()
            }
        }

        #[derive(Clone, Debug)]
        enum Op {
            Insertar(u8, u32, u32),
            Leer(u8),
        }

        fn op() -> impl Strategy<Value = Op> {
            prop_oneof![
                3 => (0u8..8, 0u32..64, 0u32..64).prop_map(|(k, w, h)| Op::Insertar(k, w, h)),
                2 => (0u8..8).prop_map(Op::Leer),
            ]
        }

        fn imagen(w: u32, h: u32) -> Image {
            Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::new(w, h))
        }

        proptest! {
            #![proptest_config(config(256))]

            /// With any sequence of insertions (sizes 0 to 63) and reads, the cache respects its
            /// cap (unless only one is left), the last one inserted is still there, reinserting
            /// does not count twice and it always evicts the one that has gone longest without
            /// being used.
            #[test]
            fn respeta_el_tope_y_expulsa_la_menos_usada(
                tope in 0usize..40_000,
                ops in prop::collection::vec(op(), 0..200),
            ) {
                let mut c = Capped::new(tope);
                // Model: (key, cost), from least to most recently used.
                let mut modelo: Vec<(u8, usize)> = Vec::new();
                for op in ops {
                    match op {
                        Op::Insertar(k, w, h) => {
                            let coste = w as usize * h as usize * 4;
                            c.insert(k, imagen(w, h));
                            modelo.retain(|(m, _)| *m != k);
                            modelo.push((k, coste));
                            while modelo.iter().map(|(_, b)| b).sum::<usize>() > tope && modelo.len() > 1 {
                                modelo.remove(0);
                            }
                            prop_assert!(c.get(&k).is_some(), "la recién insertada tiene que estar");
                            // The `get` above also counts as a use.
                            let e = modelo.iter().position(|(m, _)| *m == k).unwrap();
                            let e = modelo.remove(e);
                            modelo.push(e);
                        }
                        Op::Leer(k) => {
                            let esta = modelo.iter().position(|(m, _)| *m == k);
                            prop_assert_eq!(c.get(&k).is_some(), esta.is_some());
                            if let Some(i) = esta {
                                let e = modelo.remove(i);
                                modelo.push(e);
                            }
                        }
                    }
                    let suma: usize = modelo.iter().map(|(_, b)| b).sum();
                    prop_assert_eq!(c.bytes(), suma);
                    prop_assert_eq!(c.len(), modelo.len());
                    prop_assert!(c.bytes() <= tope || c.len() == 1, "{} bytes con tope {} y {} entradas", c.bytes(), tope, c.len());
                }
            }
        }
    }
}
