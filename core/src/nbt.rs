//! Repaso de un NBT antes de dárselo a fastnbt, que no se protege de todo:
//! recurre sin límite (un archivo con miles de compuestos anidados desborda la
//! pila y aborta el proceso) y una lista de `End` no vacía en un campo que se
//! ignora llega a un `unreachable!()`. Se recorre sin recursión.

/// Profundidad máxima. Minecraft admite 512, pero fastnbt sin optimizar no
/// llega con 2 MiB de pila; un level.dat real no pasa de unas decenas.
const MAX_DEPTH: usize = 128;

/// Por qué se deja de leer.
enum Stop {
    /// Haría daño a fastnbt.
    Unsafe(String),
    /// Mal formado: fastnbt lo verá en el mismo punto y dará su error.
    Malformed,
}

type Step<T> = Result<T, Stop>;

enum Frame {
    Compound,
    List { tag: u8, left: u32 },
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl Reader<'_> {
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
        let len = u16::from_be_bytes([b[0], b[1]]);
        self.take(usize::from(len)).map(|_| ())
    }

    fn array(&mut self, elem: usize) -> Step<()> {
        let len = usize::try_from(self.i32()?).map_err(|_| Stop::Malformed)?;
        self.take(len.checked_mul(elem).ok_or(Stop::Malformed)?)
            .map(|_| ())
    }

    /// Lee la carga de `tag`; los compuestos y listas se apilan.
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
                // Negativa: fastnbt la trata como vacía al ignorarla.
                let left = u32::try_from(self.i32()?).unwrap_or(0);
                if elem == 0 && left > 0 {
                    return Err(Stop::Unsafe("lista NBT de End no vacía".into()));
                }
                stack.push(Frame::List { tag: elem, left });
                Ok(())
            }
            10 => {
                stack.push(Frame::Compound);
                Ok(())
            }
            11 => self.array(4),
            12 => self.array(8),
            _ => Err(Stop::Malformed),
        }
    }
}

/// `Err` si el NBT anida demasiado o trae algo que haría entrar en pánico a
/// fastnbt. Lo demás (también lo que está mal de otra forma) lo decide fastnbt.
pub(crate) fn check(bytes: &[u8]) -> Result<(), String> {
    match walk(bytes) {
        Err(Stop::Unsafe(why)) => Err(why),
        Ok(()) | Err(Stop::Malformed) => Ok(()),
    }
}

fn walk(bytes: &[u8]) -> Step<()> {
    let mut r = Reader { bytes, pos: 0 };
    let mut stack = Vec::new();
    let root = r.u8()?;
    if root == 0 {
        return Ok(());
    }
    r.string()?;
    r.value(root, &mut stack)?;
    while let Some(top) = stack.last_mut() {
        let tag = match top {
            Frame::Compound => {
                let tag = r.u8()?;
                if tag == 0 {
                    stack.pop();
                    continue;
                }
                r.string()?;
                tag
            }
            Frame::List { left: 0, .. } => {
                stack.pop();
                continue;
            }
            Frame::List { tag, left } => {
                *left -= 1;
                *tag
            }
        };
        r.value(tag, &mut stack)?;
        if stack.len() > MAX_DEPTH {
            return Err(Stop::Unsafe(format!(
                "NBT anidado más de {MAX_DEPTH} niveles"
            )));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Raíz con `depth` niveles de compuestos en total.
    fn nested(depth: usize) -> Vec<u8> {
        let mut b = vec![0x0a, 0, 0];
        for _ in 1..depth {
            b.extend_from_slice(&[0x0a, 0, 1, b'x']);
        }
        b.extend(std::iter::repeat_n(0, depth));
        b
    }

    /// Raíz con una lista de listas: `depth` niveles en total.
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
            // Con la pila de un hilo de test (2 MiB) y sin optimizar.
            assert!(fastnbt::from_bytes::<fastnbt::Value>(&ok).is_ok());
            assert!(check(&too_deep).is_err());
        }
    }

    #[test]
    fn lo_mal_formado_lo_decide_fastnbt() {
        for bad in [&[][..], &[0x0a, 0], &[0x0a, 0, 0, 0x07, 0, 0, 0xff, 0xff, 0xff, 0xff], &[0x0d, 0, 0]] {
            assert!(check(bad).is_ok(), "{bad:?}");
        }
        assert!(check(&[0x0a, 0, 0, 0x09, 0, 0, 0, 0, 0, 0, 0, 0]).is_ok());
        assert!(check(&[0x0a, 0, 0, 0x09, 0, 0, 0, 0, 0, 0, 1, 0]).is_err());
    }
}

/// NBT de prueba: un compuesto raíz con una cadena de contenedores anidados
/// (compuestos y listas) de profundidad cualquiera, hojas de todos los tipos y,
/// al final, quizá una lista de `End`. Sabe qué debe decidir [`check`].
#[cfg(test)]
pub(crate) mod arbitrario {
    use proptest::prelude::*;

    use super::MAX_DEPTH;

    /// Un NBT serializado y lo que se sabe de él.
    #[derive(Debug, Clone)]
    pub struct Nbt {
        pub bytes: Vec<u8>,
        /// Contenedores anidados en el camino más hondo (la raíz cuenta).
        pub depth: usize,
        /// Trae una lista de `End` con elementos (fastnbt entra en pánico con ella).
        pub end_list: bool,
        /// Está bien formado (fastnbt no lo rechaza por otra razón): una longitud
        /// negativa no lo está.
        pub valido: bool,
    }

    impl Nbt {
        /// Lo que `check` debe rechazar: demasiado hondo o lista de `End` no vacía.
        pub fn debe_rechazarse(&self) -> bool {
            self.depth > MAX_DEPTH || self.end_list
        }
    }

    #[derive(Debug, Clone)]
    enum Final {
        Nada,
        /// Campo `e` con una lista de `End` de `n` elementos declarados.
        ListaEnd(i32),
        /// Campo `e` con una lista vacía de compuestos.
        ListaVacia,
    }

    /// Hoja `(tag, semilla)`: el tamaño sale del tag y la semilla.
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
                // ASCII: fastnbt rechaza el UTF-8 inválido.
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

    /// `niveles[i] = (es_lista, hojas)`: el nivel 0 es la raíz (siempre
    /// compuesto) y cada nivel contiene al siguiente; el último termina en
    /// `final_` (si es compuesto) o en una lista de `lista_de_hojas` (si es lista).
    fn construir(niveles: &[(bool, Vec<Hoja>)], final_: &Final, lista_de_hojas: &Hoja) -> Nbt {
        let mut bytes = Vec::new();
        let (mut depth, mut compuestos) = (0, 0);
        campo("", 10, &mut bytes);
        for (i, (lista, hojas)) in niveles.iter().enumerate() {
            let lista = *lista && i > 0;
            let ultimo = i + 1 == niveles.len();
            let hijo = if niveles.get(i + 1).is_some_and(|n| n.0) {
                9
            } else {
                10
            };
            depth += 1;
            if lista && ultimo {
                let (tag, seed) = lista_de_hojas;
                bytes.push(*tag);
                bytes.extend_from_slice(&2i32.to_be_bytes());
                for _ in 0..2 {
                    payload(*tag, seed, &mut bytes);
                }
            } else if lista {
                // Un solo elemento, el nivel siguiente (sin cabecera).
                bytes.push(hijo);
                bytes.extend_from_slice(&1i32.to_be_bytes());
            } else {
                compuestos += 1;
                for (n, (tag, seed)) in hojas.iter().enumerate() {
                    campo(&format!("h{n}"), *tag, &mut bytes);
                    payload(*tag, seed, &mut bytes);
                }
                if !ultimo {
                    campo("c", hijo, &mut bytes);
                }
            }
        }
        let (mut end_list, mut valido) = (false, true);
        let termina_en_compuesto = !(niveles.len() > 1 && niveles[niveles.len() - 1].0);
        if termina_en_compuesto {
            match final_ {
                Final::Nada => {}
                Final::ListaEnd(n) => {
                    campo("e", 9, &mut bytes);
                    bytes.push(0);
                    bytes.extend_from_slice(&n.to_be_bytes());
                    end_list = *n > 0;
                    valido = *n >= 0;
                    depth += 1;
                }
                Final::ListaVacia => {
                    campo("e", 9, &mut bytes);
                    bytes.push(10);
                    bytes.extend_from_slice(&0i32.to_be_bytes());
                    depth += 1;
                }
            }
        }
        // Un `End` por cada compuesto abierto.
        bytes.extend(std::iter::repeat_n(0u8, compuestos));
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
        (
            niveles,
            prop_oneof![
                Just(Final::Nada),
                (-2i32..4).prop_map(Final::ListaEnd),
                Just(Final::ListaVacia),
            ],
            hoja(),
        )
            .prop_map(|(niveles, final_, lista)| construir(&niveles, &final_, &lista))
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

        /// `check` rechaza justo lo que anida más de `MAX_DEPTH` niveles o trae
        /// una lista de `End` con elementos; lo demás pasa y fastnbt lo lee.
        #[test]
        fn rechaza_lo_hondo_y_las_listas_de_end(n in nbt()) {
            prop_assert_eq!(check(&n.bytes).is_err(), n.debe_rechazarse(), "profundidad {}", n.depth);
            if !n.debe_rechazarse() && n.valido {
                prop_assert!(fastnbt::from_bytes::<fastnbt::Value>(&n.bytes).is_ok());
            }
        }

        /// Con un byte cambiado, quitado o añadido, o cortado: `check` no entra en
        /// pánico y lo que deja pasar no hace caer a fastnbt.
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
