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
