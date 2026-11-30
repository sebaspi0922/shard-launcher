//! Caché de imágenes con tope de bytes: al pasarse, saca las que llevan más
//! tiempo sin usarse. Las imágenes que la UI ya muestra siguen vivas (Slint
//! las comparte); solo se pierde la copia guardada.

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
        // Siempre queda al menos la recién guardada.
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
}
