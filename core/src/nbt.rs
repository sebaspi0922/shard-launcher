//! Repaso de un NBT antes de dárselo a fastnbt, que no se protege de todo:
//! recurre sin límite (un archivo con miles de compuestos anidados desborda la
//! pila y aborta el proceso) y una lista de `End` no vacía en un campo que se
//! ignora llega a un `unreachable!()`. Y una lista que declara millones de
//! elementos de un byte cada uno (cabe en pocos KB de gzip) se convierte en un
//! `Vec<Value>` de cientos de MB: cada valor ocupa 56 bytes. Se recorre sin
//! recursión.

/// Profundidad máxima. Minecraft admite 512, pero fastnbt sin optimizar no
/// llega con 2 MiB de pila; un level.dat real no pasa de unas decenas.
const MAX_DEPTH: usize = 128;

/// Elementos de lista y entradas de compuesto que se admiten en total. Cada
/// elemento pasa a ser un `fastnbt::Value` (56 bytes) o, en `servers.dat`, un
/// `DatServer` (también 56): una lista con el tope entero se reserva de una vez
/// (medido con el fuzzer: `malloc(58720256)`, 56 MiB, por debajo de los 64 MB
/// que se permiten por reserva). Un level.dat de vanilla tiene unos miles de
/// elementos y uno con muchos datapacks, algunas decenas de miles; el de Forge
/// (1.7.10 a 1.16) guarda cada id de cada registro como un compuesto `{K, V}`,
/// 3 elementos por id: el tope da para unos 350 000 ids, y la prueba de
/// `world.rs` lee un mundo con 100 000. No se ha medido con un pack real.
const MAX_ELEMENTOS: u32 = 1 << 20;

/// Entradas que admite un solo compuesto. Su tabla guarda cada clave y cada
/// valor (80 bytes) y se reserva con huecos de más: con 2^18 entradas son unos
/// 42 MB de una sola vez, con el doble serían 84.
const MAX_ENTRADAS: u32 = 1 << 18;

/// Por qué se deja de leer.
enum Stop {
    /// Haría daño a fastnbt.
    Unsafe(String),
    /// Mal formado: fastnbt lo verá en el mismo punto y dará su error.
    Malformed,
}

type Step<T> = Result<T, Stop>;

enum Frame {
    Compound { entradas: u32 },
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
                stack.push(Frame::Compound { entradas: 0 });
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
    let mut elementos = 0u32;
    while let Some(top) = stack.last_mut() {
        let tag = match top {
            Frame::Compound { entradas } => {
                let tag = r.u8()?;
                if tag == 0 {
                    stack.pop();
                    continue;
                }
                *entradas += 1;
                if *entradas > MAX_ENTRADAS {
                    return Err(Stop::Unsafe(format!(
                        "compuesto NBT con más de {MAX_ENTRADAS} entradas"
                    )));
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
        elementos += 1;
        if elementos > MAX_ELEMENTOS {
            return Err(Stop::Unsafe(format!(
                "NBT con más de {MAX_ELEMENTOS} elementos"
            )));
        }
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

    use super::arbitrario::lista_de_bytes;

    /// Raíz con `n` campos de un byte (repetidos: `check` no mira los nombres).
    fn campos_de_byte(n: usize) -> Vec<u8> {
        let mut b = vec![0x0a, 0, 0];
        for _ in 0..n {
            b.extend_from_slice(&[0x01, 0, 1, b'x', 0]);
        }
        b.push(0);
        b
    }

    /// Una lista de millones de bytes cabe en poco gzip pero fastnbt la
    /// convertiría en cientos de MB: pasa hasta el tope y no más, sea una lista
    /// grande, muchas pequeñas o campos de un compuesto.
    #[test]
    fn el_total_de_elementos_tiene_tope() {
        let tope = MAX_ELEMENTOS as usize;
        assert!(check(&lista_de_bytes(tope - 1)).is_ok());
        assert!(check(&lista_de_bytes(tope)).is_err());
        assert!(check(&lista_de_bytes(4_000_000)).is_err());
        // Una lista que declara más de lo que trae: lo mal formado no cuenta
        // como inseguro mientras no pase del tope.
        let mut corta = lista_de_bytes(10);
        corta[8..12].copy_from_slice(&i32::MAX.to_be_bytes());
        assert!(check(&corta).is_ok());
        // Una lista de compuestos vacíos (un byte cada uno): la forma que
        // amplifica `servers.dat`.
        let mut b = vec![0x0a, 0, 0, 0x09, 0, 1, b'x', 0x0a];
        b.extend_from_slice(&(tope as i32).to_be_bytes());
        b.extend(std::iter::repeat_n(0, tope + 1));
        assert!(check(&b).is_err());
        // El total cuenta todos los contenedores, no cada uno por separado.
        let mitad = tope / 2 + 1;
        let mut b = vec![0x0a, 0, 0];
        for nombre in *b"xy" {
            b.extend_from_slice(&[0x09, 0, 1, nombre, 0x01]);
            b.extend_from_slice(&(mitad as i32).to_be_bytes());
            b.extend(std::iter::repeat_n(0, mitad));
        }
        b.push(0);
        assert!(check(&b).is_err());
    }

    /// La tabla de un compuesto se reserva entera: un solo compuesto con más de
    /// `MAX_ENTRADAS` campos es error aunque el total quede lejos del tope, y
    /// varios compuestos con menos sí se leen mientras el total no pase.
    #[test]
    fn un_compuesto_tiene_tope_de_entradas() {
        let tope = MAX_ENTRADAS as usize;
        assert!(check(&campos_de_byte(tope)).is_ok());
        assert!(check(&campos_de_byte(tope + 1)).is_err());
        // Tres compuestos hermanos con la mitad del tope cada uno: el total
        // (3/2 del tope de entradas) cabe.
        let mut b = vec![0x0a, 0, 0];
        for nombre in *b"xyz" {
            b.extend_from_slice(&[0x0a, 0, 1, nombre]);
            for _ in 0..tope / 2 {
                b.extend_from_slice(&[0x01, 0, 1, b'x', 0]);
            }
            b.push(0);
        }
        b.push(0);
        assert!(check(&b).is_ok());
    }

    #[test]
    fn lo_mal_formado_lo_decide_fastnbt() {
        for bad in [&[][..], &[0x0a, 0], &[0x0a, 0, 0, 0x07, 0, 0, 0xff, 0xff, 0xff, 0xff], &[0x0d, 0, 0]] {
            assert!(check(bad).is_ok(), "{bad:?}");
        }
        assert!(check(&[0x0a, 0, 0, 0x09, 0, 0, 0, 0, 0, 0, 0, 0]).is_ok());
        assert!(check(&[0x0a, 0, 0, 0x09, 0, 0, 0, 0, 0, 0, 1, 0]).is_err());
    }

    /// Una lista de `End` no vacía dentro de otra lista (no como campo).
    #[test]
    fn la_lista_de_end_dentro_de_una_lista_tambien_se_rechaza() {
        let bytes = [
            0x0a, 0, 0, 0x09, 0, 1, b'x', 0x09, 0, 0, 0, 1, 0x00, 0, 0, 0, 1, 0,
        ];
        assert!(check(&bytes).is_err());
    }
}

/// NBT de prueba: un compuesto raíz con una cadena de contenedores anidados
/// (compuestos y listas) de profundidad cualquiera, hojas de todos los tipos y,
/// en algunos niveles, listas de `End` (con 0, negativos o más elementos) y
/// listas vacías: como campo de un compuesto o como elemento de una lista de
/// listas, antes o después del resto. Sabe qué debe decidir [`check`].
#[cfg(test)]
pub(crate) mod arbitrario {
    use proptest::prelude::*;

    /// El contrato: más de 128 niveles se rechazan. Fijo a propósito, no
    /// `super::MAX_DEPTH`: si alguien lo sube, estos tests tienen que enterarse.
    pub const LIMITE: usize = 128;

    /// Raíz con una lista `x` de `n` bytes.
    pub fn lista_de_bytes(n: usize) -> Vec<u8> {
        let mut b = vec![0x0a, 0, 0, 0x09, 0, 1, b'x', 0x01];
        b.extend_from_slice(&(n as i32).to_be_bytes());
        b.extend(std::iter::repeat_n(0, n));
        b.push(0);
        b
    }

    /// Raíz con una lista `servers` de `n` compuestos vacíos: un byte cada uno
    /// en el archivo, 56 en memoria como `DatServer`.
    pub fn servidores_vacios(n: usize) -> Vec<u8> {
        let mut b = vec![0x0a, 0, 0, 0x09, 0, 7];
        b.extend_from_slice(b"servers");
        b.push(0x0a);
        b.extend_from_slice(&(n as i32).to_be_bytes());
        b.extend(std::iter::repeat_n(0, n));
        b.push(0);
        b
    }

    pub fn gzip(bytes: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(bytes).unwrap();
        e.finish().unwrap()
    }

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
            self.depth > LIMITE || self.end_list
        }
    }

    /// Una lista extra metida en un nivel.
    #[derive(Debug, Clone, Copy)]
    enum Extra {
        /// Lista de `End` con `n` elementos declarados.
        ListaEnd(i32),
        /// Lista vacía de compuestos.
        ListaVacia,
    }

    impl Extra {
        /// Etiqueta de elemento y longitud: lo que sigue a `tag 9` en el NBT.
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

    /// Un nivel de la cadena: `(es_lista, hojas)`.
    type Nivel = (bool, Vec<Hoja>);

    /// `extras[i]` es lo que se mete en el nivel `i`, y si va antes (`true`) o
    /// después del siguiente nivel.
    ///
    /// El nivel 0 es la raíz (siempre compuesto) y cada nivel contiene al
    /// siguiente. En un compuesto el extra es el campo `x`; en una lista cuyo
    /// elemento es otra lista, un segundo elemento; en la última lista, toda ella
    /// pasa a ser una lista de listas con dos de estos extras. En una lista de
    /// compuestos no cabe y se ignora.
    fn construir(
        niveles: &[Nivel],
        extras: &[Option<(Extra, bool)>],
        lista_de_hojas: &Hoja,
    ) -> Nbt {
        let mut bytes = Vec::new();
        // Lo que va tras el siguiente nivel, para cerrarlos de dentro afuera.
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
                    // Lista de listas: dos extras.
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
                // El nivel siguiente (sin cabecera) y, quizá, un extra.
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
                // El `End` que cierra este compuesto va tras su extra.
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
            // Con elementos solo de vez en cuando: si no, casi ninguno llegaría
            // a la profundidad que se quiere probar.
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

        /// `check` rechaza justo lo que anida más de 128 niveles o trae una lista
        /// de `End` con elementos (como campo o dentro de otra lista, a cualquier
        /// profundidad); lo demás pasa y fastnbt lo lee.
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
