//! Review of an NBT before handing it to fastnbt, which does not protect itself
//! against everything: it recurses without limit (a file with thousands of nested
//! compounds overflows the stack and aborts the process) and a non-empty `End` list
//! in a field that is ignored reaches an `unreachable!()`. And a list that declares
//! millions of one-byte elements (it fits in a few KB of gzip) becomes a
//! `Vec<Value>` of hundreds of MB: each value takes 56 bytes, each non-empty list
//! reserves at least 4, and each non-empty compound also a hash table of about 350.
//! It is walked without recursion and by adding up what it would take in memory, not
//! how many elements it carries.

/// Maximum depth. Minecraft allows 512, but unoptimized fastnbt does not make it
/// with 2 MiB of stack; a real level.dat does not go past a few dozen.
const MAX_DEPTH: usize = 128;

/// Memory that what fastnbt builds from the NBT may take (`Value`, or `DatServer`
/// in `servers.dat`), counted with [`Reader::cobrar`]. It is the cap on what is
/// alive at once in one read (the fuzzer, besides, has the read and the round-trip
/// one alive, and each small allocation weighs more with ASan), and a single
/// allocation always stays under the 64 MiB that the fuzzer allows (the largest
/// list, of 2^20 elements, reserves 56 MiB). A vanilla level.dat takes a few hundred
/// KB and one with many datapacks, a few MB; the Forge one (1.7.10 to 1.16) stores
/// each id of each registry as a `{K, V}` compound (about 460 bytes per id): the cap
/// allows about 120 000 ids, and the `world.rs` test reads a world with 100 000. It
/// has not been measured with a real pack.
const MAX_COSTE: u64 = 64 << 20;

/// `size_of::<fastnbt::Value>()`: what each slot of a list takes (with the capacity
/// of `capacidad`, not with the elements it carries).
const COSTE_VALOR: u64 = 56;

/// malloc header and padding of a non-empty allocation (`Vec` or table).
const COSTE_RESERVA: u64 = 24;

/// A slot of a compound's table: the key (`String`, 24) and the value (56).
const COSTE_HUECO: u64 = 80;

/// Memory of the hash table (`HashMap<String, Value>`) of a compound with `n`
/// entries: hashbrown's has 80-byte slots in a power of two (minimum 4, or 8 from 4
/// entries, and it does not go past 7/8 load) and one control byte per slot plus 16.
/// With one entry it is about 350 bytes; with 2^18 entries, about 42 MB at once.
fn tabla(n: u32) -> u64 {
    let n = u64::from(n);
    let huecos = match n {
        0 => return 0,
        1..=3 => 4,
        4..=7 => 8,
        _ => (n * 8 / 7).next_power_of_two(),
    };
    huecos * (COSTE_HUECO + 1) + 16 + COSTE_RESERVA
}

/// Elements that a `Vec<Value>` with `n` elements reserves: fastnbt does not know
/// how many are coming, so it starts at 4 and doubles when full (a list of
/// 2^20 + 1 elements reserves 2^21 x 56 = 112 MiB at once, measured with the
/// fuzzer: `malloc(117440512)`). During the jump the old and the new allocation
/// coexist; that peak is not counted.
fn capacidad(n: u32) -> u64 {
    match n {
        0 => 0,
        _ => u64::from(n).next_power_of_two().max(4),
    }
}

/// Memory of the allocation of a text or an array of `len` bytes (empty: none;
/// otherwise malloc gives at least 32 and rounds to 16).
fn reserva(len: usize) -> u64 {
    match u64::try_from(len) {
        Ok(0) => 0,
        Ok(n) => (n + 8).next_multiple_of(16).max(32),
        Err(_) => u64::MAX,
    }
}

/// Why reading stops.
enum Stop {
    /// It would hurt fastnbt.
    Unsafe(String),
    /// Malformed: fastnbt will see it at the same point and give its error.
    Malformed,
}

type Step<T> = Result<T, Stop>;

enum Frame {
    Compound { entradas: u32 },
    List { tag: u8, left: u32, cuenta: u32 },
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
    /// What what has been read so far takes in memory.
    coste: u64,
}

impl Reader<'_> {
    /// Adds `bytes` to the cost; more than `MAX_COSTE` is unsafe.
    fn cobrar(&mut self, bytes: u64) -> Step<()> {
        self.coste = self.coste.saturating_add(bytes);
        if self.coste > MAX_COSTE {
            return Err(Stop::Unsafe(format!(
                "NBT that would take more than {} MiB of memory",
                MAX_COSTE >> 20
            )));
        }
        Ok(())
    }

    fn take(&mut self, n: usize) -> Step<&[u8]> {
        let end = self
            .pos
            .checked_add(n)
            .filter(|e| *e <= self.bytes.len())
            .ok_or(Stop::Malformed)?;
        let out = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(out)
    }

    fn u8(&mut self) -> Step<u8> {
        Ok(self.take(1)?[0])
    }

    fn i32(&mut self) -> Step<i32> {
        let b = self.take(4)?;
        Ok(i32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn string(&mut self) -> Step<()> {
        let b = self.take(2)?;
        let len = usize::from(u16::from_be_bytes([b[0], b[1]]));
        self.take(len)?;
        self.cobrar(reserva(len))
    }

    fn array(&mut self, elem: usize) -> Step<()> {
        let len = usize::try_from(self.i32()?).map_err(|_| Stop::Malformed)?;
        let bytes = len.checked_mul(elem).ok_or(Stop::Malformed)?;
        self.take(bytes)?;
        self.cobrar(reserva(bytes))
    }

    /// Reads the payload of `tag`; compounds and lists are stacked.
    fn value(&mut self, tag: u8, stack: &mut Vec<Frame>) -> Step<()> {
        match tag {
            1 => self.take(1).map(|_| ()),
            2 => self.take(2).map(|_| ()),
            3 | 5 => self.take(4).map(|_| ()),
            4 | 6 => self.take(8).map(|_| ()),
            7 => self.array(1),
            8 => self.string(),
            9 => {
                let elem = self.u8()?;
                // Negative: fastnbt treats it as empty when ignoring it.
                let left = u32::try_from(self.i32()?).unwrap_or(0);
                if elem == 0 && left > 0 {
                    return Err(Stop::Unsafe("non-empty NBT End list".into()));
                }
                stack.push(Frame::List {
                    tag: elem,
                    left,
                    cuenta: 0,
                });
                Ok(())
            }
            10 => {
                stack.push(Frame::Compound { entradas: 0 });
                Ok(())
            }
            11 => self.array(4),
            12 => self.array(8),
            _ => Err(Stop::Malformed),
        }
    }
}

/// `Err` if the NBT nests too deeply or carries something that would make fastnbt
/// panic. The rest (including what is wrong in some other way) is decided by fastnbt.
pub(crate) fn check(bytes: &[u8]) -> Result<(), String> {
    match walk(bytes) {
        Err(Stop::Unsafe(why)) => Err(why),
        Ok(()) | Err(Stop::Malformed) => Ok(()),
    }
}

fn walk(bytes: &[u8]) -> Step<()> {
    let mut r = Reader {
        bytes,
        pos: 0,
        coste: 0,
    };
    let mut stack = Vec::new();
    let root = r.u8()?;
    if root == 0 {
        return Ok(());
    }
    r.string()?;
    r.value(root, &mut stack)?;
    while let Some(top) = stack.last_mut() {
        let tag = match top {
            Frame::Compound { entradas } => {
                let tag = r.u8()?;
                if tag == 0 {
                    stack.pop();
                    continue;
                }
                *entradas += 1;
                // The entry lives in the table (key and value), which grows in jumps.
                let salto = tabla(*entradas) - tabla(*entradas - 1);
                r.cobrar(salto)?;
                r.string()?;
                tag
            }
            Frame::List { left: 0, .. } => {
                stack.pop();
                continue;
            }
            Frame::List { tag, left, cuenta } => {
                *left -= 1;
                *cuenta += 1;
                // The `Vec` doubles when it fills: the element pays for the jump.
                let mut salto = COSTE_VALOR * (capacidad(*cuenta) - capacidad(*cuenta - 1));
                if *cuenta == 1 {
                    salto += COSTE_RESERVA;
                }
                r.cobrar(salto)?;
                *tag
            }
        };
        r.value(tag, &mut stack)?;
        if stack.len() > MAX_DEPTH {
            return Err(Stop::Unsafe(format!(
                "NBT nested more than {MAX_DEPTH} levels"
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Root with `depth` levels of compounds in total.
    fn nested(depth: usize) -> Vec<u8> {
        let mut b = vec![0x0a, 0, 0];
        for _ in 1..depth {
            b.extend_from_slice(&[0x0a, 0, 1, b'x']);
        }
        b.extend(std::iter::repeat_n(0, depth));
        b
    }

    /// Root with a list of lists: `depth` levels in total.
    fn nested_lists(depth: usize) -> Vec<u8> {
        let mut b = vec![0x0a, 0, 0, 0x09, 0, 1, b'x'];
        for _ in 2..depth {
            b.extend_from_slice(&[0x09, 0, 0, 0, 1]);
        }
        b.extend_from_slice(&[0x01, 0, 0, 0, 1, 7, 0]);
        b
    }

    #[test]
    fn hasta_el_limite_se_lee_entero() {
        for (ok, too_deep) in [
            (nested(MAX_DEPTH), nested(MAX_DEPTH + 1)),
            (nested_lists(MAX_DEPTH), nested_lists(MAX_DEPTH + 1)),
        ] {
            assert!(check(&ok).is_ok());
            // With the stack of a test thread (2 MiB) and unoptimized.
            assert!(fastnbt::from_bytes::<fastnbt::Value>(&ok).is_ok());
            assert!(check(&too_deep).is_err());
        }
    }

    use super::arbitrario::{compuestos_de_un_campo, lista_de_bytes, listas_de_un_elemento};

    /// Root with `n` one-byte fields (repeated: `check` does not look at the names).
    fn campos_de_byte(n: usize) -> Vec<u8> {
        let mut b = vec![0x0a, 0, 0];
        for _ in 0..n {
            b.extend_from_slice(&[0x01, 0, 1, b'x', 0]);
        }
        b.push(0);
        b
    }

    /// The largest byte list that is accepted: the fastnbt `Vec` doubles, so with one
    /// more element it would reserve 2^21 x 56 = 112 MiB.
    const BYTES_EN_EL_TOPE: usize = 1 << 20;

    /// A list of millions of bytes fits in little gzip but fastnbt would turn it into
    /// hundreds of MB: it passes up to the cap and no further, whether it is one big
    /// list, many small ones or fields of a compound.
    #[test]
    fn el_total_de_elementos_tiene_tope() {
        assert!(check(&lista_de_bytes(BYTES_EN_EL_TOPE)).is_ok());
        assert!(check(&lista_de_bytes(BYTES_EN_EL_TOPE + 1)).is_err());
        assert!(check(&lista_de_bytes(4_000_000)).is_err());
        // A list that declares more than it carries: what is malformed does not count as
        // unsafe as long as it does not exceed the cap.
        let mut corta = lista_de_bytes(10);
        corta[8..12].copy_from_slice(&i32::MAX.to_be_bytes());
        assert!(check(&corta).is_ok());
        // A list of empty compounds (one byte each): the shape that amplifies `servers.dat`.
        let mut b = vec![0x0a, 0, 0, 0x09, 0, 1, b'x', 0x0a];
        b.extend_from_slice(&(BYTES_EN_EL_TOPE as i32 + 1).to_be_bytes());
        b.extend(std::iter::repeat_n(0, BYTES_EN_EL_TOPE + 2));
        assert!(check(&b).is_err());
        // The total counts all the containers, not each one separately.
        let mitad = BYTES_EN_EL_TOPE / 2 + 1;
        let mut b = vec![0x0a, 0, 0];
        for nombre in *b"xy" {
            b.extend_from_slice(&[0x09, 0, 1, nombre, 0x01]);
            b.extend_from_slice(&(mitad as i32).to_be_bytes());
            b.extend(std::iter::repeat_n(0, mitad));
        }
        b.push(0);
        assert!(check(&b).is_err());
    }

    /// What weighs is not only how many elements there are: a compound with one field
    /// takes about 410 bytes (56 plus its hash table, about 350) and a one-element list
    /// about 280 (56 and a `Vec` that reserves 4 values), with 5 and 6 bytes in the
    /// file. With the element count, 2^19-1 of either (about 215 MB and 150 MB of live
    /// memory, and double with the round trip) passed the cap of 2^20.
    #[test]
    fn el_tope_cuenta_bytes_y_no_solo_elementos() {
        let casi_el_tope = (1 << 19) - 1;
        for forma in [compuestos_de_un_campo, listas_de_un_elemento] {
            assert!(check(&forma(casi_el_tope)).is_err());
            assert!(check(&forma(4_000_000)).is_err());
            // With an amount that fits, it is read.
            assert!(check(&forma(1000)).is_ok());
            assert!(check(&forma(100_000)).is_ok());
        }
        // The limits: the outer list reserves 2^18 slots (14 MB) and each element adds
        // 364 + 56 (compound) or 248 + 56 (list), without going past 64 MiB.
        assert!(check(&compuestos_de_un_campo(140_000)).is_ok());
        assert!(check(&compuestos_de_un_campo(150_000)).is_err());
        assert!(check(&listas_de_un_elemento(200_000)).is_ok());
        assert!(check(&listas_de_un_elemento(220_000)).is_err());
    }

    /// A map of Forge ids (`{K: text, V: integer}` per id, about 460 bytes each) fits up
    /// to about 120 000 ids.
    #[test]
    fn el_mapa_de_ids_de_forge_cabe_hasta_unos_120000() {
        let ids = |n: usize| {
            let mut b = vec![0x0a, 0, 0, 0x09, 0, 3, b'i', b'd', b's', 0x0a];
            b.extend_from_slice(&(n as i32).to_be_bytes());
            for i in 0..n {
                let id = format!("mod:objeto:{i}");
                b.extend_from_slice(&[0x08, 0, 1, b'K']);
                b.extend_from_slice(&(id.len() as u16).to_be_bytes());
                b.extend_from_slice(id.as_bytes());
                b.extend_from_slice(&[0x03, 0, 1, b'V', 0, 0, 0, 0, 0]);
            }
            b.push(0);
            b
        };
        assert!(check(&ids(100_000)).is_ok());
        assert!(check(&ids(120_000)).is_ok());
        assert!(check(&ids(140_000)).is_err());
    }

    /// A compound's table is reserved whole (with extra slots: double when it goes past
    /// 7/8 load): a single compound with more fields than fit is an error even if the
    /// rest of the file is small, and several compounds with fewer are read as long as
    /// the total does not go past.
    #[test]
    fn un_compuesto_tiene_tope_de_entradas() {
        // 458 752 = 7/8 of 2^19 slots (42 MB): the largest table that is accepted.
        let mayor = 7 << 16;
        assert!(check(&campos_de_byte(1 << 18)).is_ok());
        assert!(check(&campos_de_byte(mayor)).is_ok());
        // One more asks for 2^20 slots (85 MB at once).
        assert!(check(&campos_de_byte(mayor + 1)).is_err());
        // Three sibling compounds with 2^16 entries each (13 MB of table and names each):
        // the total fits.
        let mut b = vec![0x0a, 0, 0];
        for nombre in *b"xyz" {
            b.extend_from_slice(&[0x0a, 0, 1, nombre]);
            for _ in 0..(1 << 16) {
                b.extend_from_slice(&[0x01, 0, 1, b'x', 0]);
            }
            b.push(0);
        }
        b.push(0);
        assert!(check(&b).is_ok());
    }

    #[test]
    fn lo_mal_formado_lo_decide_fastnbt() {
        for bad in [
            &[][..],
            &[0x0a, 0],
            &[0x0a, 0, 0, 0x07, 0, 0, 0xff, 0xff, 0xff, 0xff],
            &[0x0d, 0, 0],
        ] {
            assert!(check(bad).is_ok(), "{bad:?}");
        }
        assert!(check(&[0x0a, 0, 0, 0x09, 0, 0, 0, 0, 0, 0, 0, 0]).is_ok());
        assert!(check(&[0x0a, 0, 0, 0x09, 0, 0, 0, 0, 0, 0, 1, 0]).is_err());
    }

    /// A non-empty `End` list inside another list (not as a field).
    #[test]
    fn la_lista_de_end_dentro_de_una_lista_tambien_se_rechaza() {
        let bytes = [
            0x0a, 0, 0, 0x09, 0, 1, b'x', 0x09, 0, 0, 0, 1, 0x00, 0, 0, 0, 1, 0,
        ];
        assert!(check(&bytes).is_err());
    }
}

/// Test NBT: a root compound with a chain of nested containers (compounds and
/// lists) of any depth, leaves of all types and, at some levels, `End` lists (with
/// 0, negative or more elements) and empty lists: as a field of a compound or as an
/// element of a list of lists, before or after the rest. It knows what [`check`]
/// must decide.
#[cfg(test)]
pub(crate) mod arbitrario {
    use proptest::prelude::*;

    /// The contract: more than 128 levels are rejected. Fixed on purpose, not
    /// `super::MAX_DEPTH`: if someone raises it, these tests have to notice.
    pub const LIMITE: usize = 128;

    /// Root with a list `x` of `n` bytes.
    pub fn lista_de_bytes(n: usize) -> Vec<u8> {
        let mut b = vec![0x0a, 0, 0, 0x09, 0, 1, b'x', 0x01];
        b.extend_from_slice(&(n as i32).to_be_bytes());
        b.extend(std::iter::repeat_n(0, n));
        b.push(0);
        b
    }

    /// Root with a list `servers` of `n` empty compounds: one byte each in the file, 56
    /// in memory as `DatServer`.
    pub fn servidores_vacios(n: usize) -> Vec<u8> {
        let mut b = vec![0x0a, 0, 0, 0x09, 0, 7];
        b.extend_from_slice(b"servers");
        b.push(0x0a);
        b.extend_from_slice(&(n as i32).to_be_bytes());
        b.extend(std::iter::repeat_n(0, n));
        b.push(0);
        b
    }

    /// Root with a list `x` of `n` compounds with one field `{"": 0b}`: 5 bytes each in
    /// the file, about 410 in memory (56 and its hash table).
    pub fn compuestos_de_un_campo(n: usize) -> Vec<u8> {
        let mut b = vec![0x0a, 0, 0, 0x09, 0, 1, b'x', 0x0a];
        b.extend_from_slice(&(n as i32).to_be_bytes());
        for _ in 0..n {
            b.extend_from_slice(&[0x01, 0, 0, 0, 0]);
        }
        b.push(0);
        b
    }

    /// Root with a list `x` of `n` one-byte lists: 6 bytes each in the file, about 120 in
    /// memory (56 and its one-element `Vec`).
    pub fn listas_de_un_elemento(n: usize) -> Vec<u8> {
        let mut b = vec![0x0a, 0, 0, 0x09, 0, 1, b'x', 0x09];
        b.extend_from_slice(&(n as i32).to_be_bytes());
        for _ in 0..n {
            b.extend_from_slice(&[0x01, 0, 0, 0, 1, 0]);
        }
        b.push(0);
        b
    }

    pub fn gzip(bytes: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(bytes).unwrap();
        e.finish().unwrap()
    }

    /// A serialized NBT and what is known about it.
    #[derive(Debug, Clone)]
    pub struct Nbt {
        pub bytes: Vec<u8>,
        /// Nested containers on the deepest path (the root counts).
        pub depth: usize,
        /// Carries an `End` list with elements (fastnbt panics on it).
        pub end_list: bool,
        /// It is well formed (fastnbt does not reject it for another reason): a negative
        /// length is not.
        pub valido: bool,
    }

    impl Nbt {
        /// What `check` must reject: too deep or a non-empty `End` list.
        pub fn debe_rechazarse(&self) -> bool {
            self.depth > LIMITE || self.end_list
        }
    }

    /// An extra list inserted at a level.
    #[derive(Debug, Clone, Copy)]
    enum Extra {
        /// `End` list with `n` declared elements.
        ListaEnd(i32),
        /// Empty list of compounds.
        ListaVacia,
    }

    impl Extra {
        /// Element tag and length: what follows `tag 9` in the NBT.
        fn payload(self, out: &mut Vec<u8>) {
            match self {
                Extra::ListaEnd(n) => {
                    out.push(0);
                    out.extend_from_slice(&n.to_be_bytes());
                }
                Extra::ListaVacia => {
                    out.push(10);
                    out.extend_from_slice(&0i32.to_be_bytes());
                }
            }
        }
    }

    /// Leaf `(tag, seed)`: the size comes from the tag and the seed.
    type Hoja = (u8, Vec<u8>);

    fn hoja() -> impl Strategy<Value = Hoja> {
        (
            prop::sample::select(&[1u8, 2, 3, 4, 5, 6, 7, 8, 11, 12][..]),
            prop::collection::vec(any::<u8>(), 0..6),
        )
    }

    fn payload(tag: u8, seed: &[u8], out: &mut Vec<u8>) {
        let fixed = |n: usize, out: &mut Vec<u8>| {
            out.extend((0..n).map(|i| seed.get(i).copied().unwrap_or(0)));
        };
        match tag {
            1 => fixed(1, out),
            2 => fixed(2, out),
            3 | 5 => fixed(4, out),
            4 | 6 => fixed(8, out),
            8 => {
                out.extend_from_slice(&(seed.len() as u16).to_be_bytes());
                // ASCII: fastnbt rejects invalid UTF-8.
                out.extend(seed.iter().map(|b| b & 0x7f));
            }
            // Arrays de bytes, enteros o longs: `seed.len()` elementos.
            _ => {
                let elem = match tag {
                    7 => 1,
                    11 => 4,
                    _ => 8,
                };
                out.extend_from_slice(&(seed.len() as i32).to_be_bytes());
                out.extend(std::iter::repeat_n(0u8, seed.len() * elem));
            }
        }
    }

    fn campo(name: &str, tag: u8, out: &mut Vec<u8>) {
        out.push(tag);
        out.extend_from_slice(&(name.len() as u16).to_be_bytes());
        out.extend_from_slice(name.as_bytes());
    }

    /// Un nivel de la cadena: `(es_lista, hojas)`.
    type Nivel = (bool, Vec<Hoja>);

    /// `extras[i]` is what is inserted at level `i`, and whether it goes before (`true`)
    /// or after the next level.
    ///
    /// Level 0 is the root (always a compound) and each level contains the next one. In
    /// a compound the extra is the field `x`; in a list whose element is another list,
    /// a second element; in the last list, all of it becomes a list of lists with two of
    /// these extras. In a list of compounds it does not fit and is ignored.
    fn construir(
        niveles: &[Nivel],
        extras: &[Option<(Extra, bool)>],
        lista_de_hojas: &Hoja,
    ) -> Nbt {
        let mut bytes = Vec::new();
        // What goes after the next level, to close them from the inside out.
        let mut colas: Vec<Vec<u8>> = Vec::new();
        let (mut depth, mut end_list, mut valido) = (0, false, true);
        let mut registrar = |e: Extra, nivel: usize, depth: &mut usize| {
            *depth = (*depth).max(nivel + 2);
            if let Extra::ListaEnd(n) = e {
                end_list |= n > 0;
                valido &= n >= 0;
            }
        };
        campo("", 10, &mut bytes);
        for (i, (lista, hojas)) in niveles.iter().enumerate() {
            let lista = *lista && i > 0;
            let ultimo = i + 1 == niveles.len();
            let hijo = if niveles.get(i + 1).is_some_and(|n| n.0) {
                9
            } else {
                10
            };
            depth = depth.max(i + 1);
            let extra = extras[i];
            let mut cola = Vec::new();
            if lista && ultimo {
                if let Some((e, _)) = extra {
                    // List of lists: two extras.
                    bytes.push(9);
                    bytes.extend_from_slice(&2i32.to_be_bytes());
                    for _ in 0..2 {
                        e.payload(&mut bytes);
                    }
                    registrar(e, i, &mut depth);
                } else {
                    let (tag, seed) = lista_de_hojas;
                    bytes.push(*tag);
                    bytes.extend_from_slice(&2i32.to_be_bytes());
                    for _ in 0..2 {
                        payload(*tag, seed, &mut bytes);
                    }
                }
            } else if lista {
                // The next level (without a header) and, perhaps, an extra.
                let extra = extra.filter(|_| hijo == 9);
                bytes.push(hijo);
                let n = if extra.is_some() { 2i32 } else { 1 };
                bytes.extend_from_slice(&n.to_be_bytes());
                if let Some((e, antes)) = extra {
                    let destino = if antes { &mut bytes } else { &mut cola };
                    e.payload(destino);
                    registrar(e, i, &mut depth);
                }
            } else {
                for (n, (tag, seed)) in hojas.iter().enumerate() {
                    campo(&format!("h{n}"), *tag, &mut bytes);
                    payload(*tag, seed, &mut bytes);
                }
                let campo_extra = |e: Extra, destino: &mut Vec<u8>| {
                    campo("x", 9, destino);
                    e.payload(destino);
                };
                match extra {
                    Some((e, antes)) if antes || ultimo => {
                        campo_extra(e, &mut bytes);
                        registrar(e, i, &mut depth);
                    }
                    Some((e, _)) => {
                        campo_extra(e, &mut cola);
                        registrar(e, i, &mut depth);
                    }
                    None => {}
                }
                if !ultimo {
                    campo("c", hijo, &mut bytes);
                }
                // The `End` that closes this compound goes after its extra.
                cola.push(0);
            }
            colas.push(cola);
        }
        for cola in colas.iter().rev() {
            bytes.extend_from_slice(cola);
        }
        Nbt {
            bytes,
            depth,
            end_list,
            valido,
        }
    }

    pub fn nbt() -> impl Strategy<Value = Nbt> {
        let largo = prop_oneof![
            3 => 1usize..20,
            3 => 120usize..140,
            2 => 1usize..320,
            1 => 1000usize..3000,
        ];
        let niveles = largo.prop_flat_map(|n| {
            prop::collection::vec((any::<bool>(), prop::collection::vec(hoja(), 0..3)), n..=n)
        });
        let extra = prop_oneof![
            // With elements only once in a while: otherwise almost none would reach the depth
            // that is to be tested.
            1 => (1i32..4).prop_map(Extra::ListaEnd),
            3 => (-2i32..1).prop_map(Extra::ListaEnd),
            2 => Just(Extra::ListaVacia),
        ];
        let extras = prop_oneof![
            3 => Just(Vec::new()),
            3 => prop::collection::vec((any::<prop::sample::Index>(), extra.clone(), any::<bool>()), 1..2),
            1 => prop::collection::vec((any::<prop::sample::Index>(), extra, any::<bool>()), 1..5),
        ];
        (niveles, extras, hoja()).prop_map(|(niveles, extras, lista)| {
            let mut por_nivel = vec![None; niveles.len()];
            for (at, e, antes) in extras {
                por_nivel[at.index(niveles.len())] = Some((e, antes));
            }
            construir(&niveles, &por_nivel, &lista)
        })
    }
}

#[cfg(test)]
mod props {
    use proptest::prelude::*;

    use super::arbitrario::nbt;
    use super::*;
    use crate::proptest_util::config;

    proptest! {
        #![proptest_config(config(256))]

        /// `check` rejects exactly what nests more than 128 levels or carries an `End` list
        /// with elements (as a field or inside another list, at any depth); the rest passes
        /// and fastnbt reads it.
        #[test]
        fn rechaza_lo_hondo_y_las_listas_de_end(n in nbt()) {
            prop_assert_eq!(check(&n.bytes).is_err(), n.debe_rechazarse(), "profundidad {}", n.depth);
            if !n.debe_rechazarse() && n.valido {
                prop_assert!(fastnbt::from_bytes::<fastnbt::Value>(&n.bytes).is_ok());
            }
        }

        /// With a byte changed, removed or added, or cut off: `check` does not panic and
        /// what it lets through does not make fastnbt fall.
        #[test]
        fn bytes_alterados(
            n in nbt(),
            op in 0u8..4,
            at in any::<prop::sample::Index>(),
            byte in any::<u8>(),
        ) {
            let mut bytes = n.bytes;
            let i = at.index(bytes.len());
            match op {
                0 => bytes[i] = byte,
                1 => bytes.truncate(i),
                2 => { bytes.remove(i); }
                _ => bytes.insert(i, byte),
            }
            if check(&bytes).is_ok() {
                let _ = fastnbt::from_bytes::<fastnbt::Value>(&bytes);
            }
        }
    }
}
