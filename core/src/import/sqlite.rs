//! Reads some tables of another program's SQLite database, without SQLite.
//!
//! The library cannot do what the import needs: to see what is still in the `-wal` of a database
//! that is open, it writes a `-shm` next to it, and a copy to read apart would also copy the
//! accounts it holds. This only opens the database and its `-wal` for reading, takes no lock and
//! parses no table but the ones asked for.
//!
//! What it reads is the documented file format (<https://www.sqlite.org/fileformat2.html>) and the
//! JSONB one (<https://sqlite.org/jsonb.html>): tables with a rowid, in UTF-8. There is no SQL, no
//! index and no default value of a column (it is `Null`). Every size and page number comes from a
//! file that may be damaged, so each one is checked and there is a limit to what is read.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::time::Duration;

use serde_json::Value as Json;

use super::common::MAX_META_BYTES;

/// Pages read in one go over the database, at most: the tables of a launcher take a few dozen.
const MAX_PAGES: u32 = 100_000;
/// Levels of a table's tree. SQLite's own limit is 20.
const MAX_DEPTH: u32 = 20;
/// Times it is read again while another program is writing to it.
const TRIES: u32 = 8;

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Value {
    Null,
    Int(i64),
    Real(f64),
    Text(String),
    Blob(Vec<u8>),
}

impl Value {
    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Text(t) => Some(t),
            _ => None,
        }
    }

    pub fn int(&self) -> Option<i64> {
        match self {
            Self::Int(n) => Some(*n),
            _ => None,
        }
    }

    /// The JSON in a column: SQLite's JSONB, or text. `None` if it is neither.
    pub fn json(&self) -> Option<Json> {
        match self {
            Self::Text(t) => serde_json::from_str(t).ok(),
            Self::Blob(b) => {
                let (value, rest) = jsonb(b, 0)?;
                rest.is_empty().then_some(value)
            }
            _ => None,
        }
    }
}

fn damaged(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("damaged ({what})"))
}

/// What `read` gets from the database at `path`, as it was at one moment. A program can be writing
/// to it meanwhile, and nothing locks it: it is read until two times in a row say the same.
pub(super) fn snapshot<T: PartialEq>(
    path: &Path,
    read: impl Fn(&mut Db) -> io::Result<T>,
) -> io::Result<T> {
    let once = || Db::open(path).and_then(|mut db| read(&mut db));
    let mut last = once();
    for n in 1..TRIES {
        let next = once();
        match (&last, &next) {
            (Ok(a), Ok(b)) if a == b => return next,
            // A damaged one does not get better.
            (Err(a), Err(b)) if n > 2 && a.to_string() == b.to_string() => return next,
            (Err(a), Err(_)) if a.kind() != io::ErrorKind::InvalidData => return next,
            _ => std::thread::sleep(Duration::from_millis(25)),
        }
        last = next;
    }
    last.and(Err(io::Error::new(
        io::ErrorKind::ResourceBusy,
        "another program keeps writing to it",
    )))
}

pub(super) struct Db {
    main: File,
    /// The `-wal` and where in it the last committed version of each page is.
    wal: Option<(File, HashMap<u32, u64>)>,
    page_size: usize,
    /// Bytes of each page that are used.
    usable: usize,
    pages_left: u32,
}

impl Db {
    fn open(path: &Path) -> io::Result<Self> {
        let mut main = File::open(path)?;
        let mut head = [0u8; 100];
        main.read_exact(&mut head)
            .map_err(|_| damaged("no header"))?;
        if &head[..16] != b"SQLite format 3\0" {
            return Err(damaged("not a SQLite database"));
        }
        let page_size = match u16::from_be_bytes([head[16], head[17]]) {
            1 => 65536,
            n if n >= 512 && n.is_power_of_two() => usize::from(n),
            _ => return Err(damaged("page size")),
        };
        let usable = page_size - usize::from(head[20]);
        if usable < 480 {
            return Err(damaged("reserved space"));
        }
        // The encoding; 0 is a database with nothing in it.
        if u32_at(&head, 56)? > 1 {
            return Err(damaged("text that is not UTF-8"));
        }
        let mut wal_path = path.as_os_str().to_owned();
        wal_path.push("-wal");
        let wal = match File::open(Path::new(&wal_path)) {
            Ok(mut file) => {
                let pages = wal_pages(&mut file, page_size)?;
                Some((file, pages))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        Ok(Self {
            main,
            wal,
            page_size,
            usable,
            pages_left: MAX_PAGES,
        })
    }

    fn page(&mut self, number: u32) -> io::Result<Vec<u8>> {
        self.pages_left = self
            .pages_left
            .checked_sub(1)
            .ok_or_else(|| damaged("too many pages"))?;
        let index = number.checked_sub(1).ok_or_else(|| damaged("page 0"))?;
        let in_wal = self
            .wal
            .as_mut()
            .and_then(|(file, pages)| pages.get(&number).map(|at| (file, *at)));
        let (file, at) = match in_wal {
            Some(found) => found,
            None => (&mut self.main, u64::from(index) * self.page_size as u64),
        };
        file.seek(SeekFrom::Start(at))?;
        let mut page = vec![0; self.page_size];
        file.read_exact(&mut page).map_err(|e| match e.kind() {
            io::ErrorKind::UnexpectedEof => damaged("a page is missing"),
            _ => e,
        })?;
        Ok(page)
    }

    /// The rows of the table `name`, with its columns in the order of `required` and then
    /// `optional` (`Null` if the table does not have that one). `None` if there is no such table.
    pub fn table(
        &mut self,
        name: &str,
        required: &[&str],
        optional: &[&str],
    ) -> io::Result<Option<Vec<Vec<Value>>>> {
        // type, name, tbl_name, rootpage, sql
        let schema = self.rows(1, &[Some(0), Some(1), Some(3), Some(4)])?;
        let found = schema.iter().find_map(|row| match &row[..] {
            [
                Value::Text(kind),
                Value::Text(n),
                Value::Int(root),
                Value::Text(sql),
            ] if kind == "table" && n == name => Some((*root, sql)),
            _ => None,
        });
        let Some((root, sql)) = found else {
            return Ok(None);
        };
        let root = u32::try_from(root).map_err(|_| damaged("root page"))?;
        let columns = column_names(sql);
        let at = |c: &&str| columns.iter().position(|n| n.eq_ignore_ascii_case(c));
        if let Some(missing) = required.iter().find(|c| at(c).is_none()) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("the table {name} has no column {missing}"),
            ));
        }
        let wanted: Vec<_> = required.iter().chain(optional).map(at).collect();
        self.rows(root, &wanted).map(Some)
    }

    /// The columns `wanted` of every row of the table whose tree starts in the page `root`.
    fn rows(&mut self, root: u32, wanted: &[Option<usize>]) -> io::Result<Vec<Vec<Value>>> {
        let mut rows = Vec::new();
        // A row takes this much even if it has nothing in the file.
        let row_bytes = size_of::<Vec<Value>>() + wanted.len() * size_of::<Value>();
        let mut bytes = 0;
        let mut pending = vec![(root, 0)];
        while let Some((number, depth)) = pending.pop() {
            if depth > MAX_DEPTH {
                return Err(damaged("a tree with no end"));
            }
            let page = self.page(number)?;
            // The first page starts with the header of the file.
            let start = if number == 1 { 100 } else { 0 };
            let cells = usize::from(u16_at(&page, start + 3)?);
            let leaf = match page[start] {
                0x0d => true,
                0x05 => false,
                _ => return Err(damaged("not a table")),
            };
            let first = start + if leaf { 8 } else { 12 };
            // The last ones first: `pending` is taken from the end, and the order is kept.
            if !leaf {
                pending.push((u32_at(&page, start + 8)?, depth + 1));
            }
            let mut children = Vec::new();
            for n in 0..cells {
                let cell = usize::from(u16_at(&page, first + 2 * n)?);
                if leaf {
                    let payload = self.payload(&page, cell)?;
                    bytes += (row_bytes + payload.len()) as u64;
                    if bytes > MAX_META_BYTES {
                        return Err(damaged("too large"));
                    }
                    rows.push(record(&payload, wanted)?);
                } else {
                    children.push((u32_at(&page, cell)?, depth + 1));
                }
            }
            pending.extend(children.into_iter().rev());
        }
        Ok(rows)
    }

    /// The record of a cell of a leaf, with what does not fit in the page.
    fn payload(&mut self, page: &[u8], cell: usize) -> io::Result<Vec<u8>> {
        let mut rest = page.get(cell..self.usable).ok_or_else(|| damaged("cell"))?;
        let size = varint(&mut rest)?;
        varint(&mut rest)?; // the rowid
        if size > MAX_META_BYTES {
            return Err(damaged("too large"));
        }
        let size = size as usize;
        let max = self.usable - 35;
        let local = if size <= max {
            size
        } else {
            let min = (self.usable - 12) * 32 / 255 - 23;
            let fits = min + (size - min) % (self.usable - 4);
            if fits <= max { fits } else { min }
        };
        let cut = || damaged("a cell goes past its page");
        let mut out = rest.get(..local).ok_or_else(cut)?.to_vec();
        if local < size {
            let mut next = u32_at(rest, local)?;
            while out.len() < size {
                let page = self.page(next)?;
                next = u32_at(&page, 0)?;
                let take = (size - out.len()).min(self.usable - 4);
                out.extend_from_slice(&page[4..4 + take]);
            }
        }
        Ok(out)
    }
}

/// Where the last committed version of each page is in a `-wal`. What was not committed, or is
/// left from before, does not count: its salts or its checksum do not follow.
fn wal_pages(file: &mut File, page_size: usize) -> io::Result<HashMap<u32, u64>> {
    let mut committed = HashMap::new();
    let mut file = BufReader::with_capacity(1 << 16, file);
    let mut head = [0u8; 32];
    if !read_whole(&mut file, &mut head)? {
        return Ok(committed);
    }
    let big_endian = match u32_at(&head, 0)? {
        0x377f_0682 => false,
        0x377f_0683 => true,
        // Emptied, or nothing written yet.
        _ => return Ok(committed),
    };
    let mut sum = checksum(big_endian, (0, 0), &head[..24]);
    if sum != (u32_at(&head, 24)?, u32_at(&head, 28)?) {
        return Ok(committed);
    }
    if u32_at(&head, 8)? as usize != page_size {
        return Err(damaged("page size of the -wal"));
    }
    let mut pending = Vec::new();
    let mut frame = vec![0; 24 + page_size];
    let mut at = 32;
    while read_whole(&mut file, &mut frame)? {
        sum = checksum(big_endian, sum, &frame[..8]);
        sum = checksum(big_endian, sum, &frame[24..]);
        if frame[8..16] != head[16..24] || sum != (u32_at(&frame, 16)?, u32_at(&frame, 20)?) {
            break;
        }
        pending.push((u32_at(&frame, 0)?, at + 24));
        // The size of the database, only in the last frame of a transaction.
        if u32_at(&frame, 4)? != 0 {
            committed.extend(pending.drain(..));
        }
        at += frame.len() as u64;
    }
    Ok(committed)
}

/// Fills `buf`; `false` if the file ends before.
fn read_whole(file: &mut impl Read, buf: &mut [u8]) -> io::Result<bool> {
    match file.read_exact(buf) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(e),
    }
}

/// The running checksum of a `-wal`, over a multiple of 8 bytes.
fn checksum(big_endian: bool, (mut a, mut b): (u32, u32), bytes: &[u8]) -> (u32, u32) {
    let word = |w: &[u8]| {
        let w = [w[0], w[1], w[2], w[3]];
        if big_endian {
            u32::from_be_bytes(w)
        } else {
            u32::from_le_bytes(w)
        }
    };
    for pair in bytes.as_chunks::<8>().0 {
        a = a.wrapping_add(word(pair)).wrapping_add(b);
        b = b.wrapping_add(word(&pair[4..])).wrapping_add(a);
    }
    (a, b)
}

fn u16_at(bytes: &[u8], at: usize) -> io::Result<u16> {
    match bytes.get(at..at + 2) {
        Some(b) => Ok(u16::from_be_bytes([b[0], b[1]])),
        None => Err(damaged("cut")),
    }
}

fn u32_at(bytes: &[u8], at: usize) -> io::Result<u32> {
    match bytes.get(at..at + 4) {
        Some(b) => Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]])),
        None => Err(damaged("cut")),
    }
}

/// Takes a number of 1 to 9 bytes from the front.
fn varint(bytes: &mut &[u8]) -> io::Result<u64> {
    let mut n = 0u64;
    for i in 0..9 {
        let (&b, rest) = bytes.split_first().ok_or_else(|| damaged("cut"))?;
        *bytes = rest;
        if i == 8 {
            return Ok((n << 8) | u64::from(b));
        }
        n = (n << 7) | u64::from(b & 0x7f);
        if b < 0x80 {
            break;
        }
    }
    Ok(n)
}

/// The columns `wanted` of a record. One that it does not have, because the column was added
/// later, is `Null`.
fn record(payload: &[u8], wanted: &[Option<usize>]) -> io::Result<Vec<Value>> {
    let mut head = payload;
    let head_size = usize::try_from(varint(&mut head)?).unwrap_or(usize::MAX);
    let size_len = payload.len() - head.len();
    let mut types = payload
        .get(size_len..head_size)
        .ok_or_else(|| damaged("record"))?;
    let mut body = &payload[head_size..];
    let mut out = vec![Value::Null; wanted.len()];
    let mut column = 0;
    while !types.is_empty() {
        let kind = varint(&mut types)?;
        let len = match kind {
            0 | 8 | 9 => 0,
            1..=4 => kind,
            5 => 6,
            6 | 7 => 8,
            10 | 11 => return Err(damaged("record")),
            _ => (kind - 12) / 2,
        };
        let (bytes, rest) = usize::try_from(len)
            .ok()
            .and_then(|len| body.split_at_checked(len))
            .ok_or_else(|| damaged("record"))?;
        body = rest;
        for (slot, _) in out
            .iter_mut()
            .zip(wanted)
            .filter(|(_, w)| **w == Some(column))
        {
            *slot = value(kind, bytes);
        }
        column += 1;
    }
    Ok(out)
}

fn value(kind: u64, bytes: &[u8]) -> Value {
    match kind {
        0 => Value::Null,
        8 => Value::Int(0),
        9 => Value::Int(1),
        1..=6 => {
            let sign = if bytes[0] & 0x80 == 0 { 0 } else { -1i64 };
            Value::Int(bytes.iter().fold(sign, |n, b| (n << 8) | i64::from(*b)))
        }
        7 => Value::Real(f64::from_bits(
            bytes.iter().fold(0, |n, b| (n << 8) | u64::from(*b)),
        )),
        k if k % 2 == 0 => Value::Blob(bytes.to_vec()),
        _ => Value::Text(String::from_utf8_lossy(bytes).into_owned()),
    }
}

/// Names of the columns in a `CREATE TABLE`, in order.
fn column_names(sql: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut depth = 0;
    // What comes next is the name of a column.
    let mut expecting = false;
    let mut chars = sql.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let next = chars.peek().map(|(_, c)| *c);
        match c {
            '-' if next == Some('-') => while chars.next().is_some_and(|(_, c)| c != '\n') {},
            '/' if next == Some('*') => {
                chars.next();
                let mut before = ' ';
                for (_, c) in chars.by_ref() {
                    if before == '*' && c == '/' {
                        break;
                    }
                    before = c;
                }
            }
            '(' => {
                depth += 1;
                expecting = depth == 1;
            }
            ')' => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            ',' if depth == 1 => expecting = true,
            '"' | '`' | '[' | '\'' => {
                let end = if c == '[' { ']' } else { c };
                let mut name = String::new();
                while let Some((_, c)) = chars.next() {
                    if c != end {
                        name.push(c);
                    } else if end != ']' && chars.next_if(|(_, c)| *c == end).is_some() {
                        name.push(end);
                    } else {
                        break;
                    }
                }
                if std::mem::take(&mut expecting) {
                    names.push(name);
                }
            }
            c if c.is_alphanumeric() || c == '_' => {
                let mut end = i + c.len_utf8();
                while let Some((at, c)) =
                    chars.next_if(|(_, c)| c.is_alphanumeric() || matches!(c, '_' | '$'))
                {
                    end = at + c.len_utf8();
                }
                if std::mem::take(&mut expecting) {
                    let word = &sql[i..end];
                    // The constraints of the table go after all the columns.
                    let constraint = ["CONSTRAINT", "PRIMARY", "UNIQUE", "CHECK", "FOREIGN"];
                    if constraint.iter().any(|k| word.eq_ignore_ascii_case(k)) {
                        break;
                    }
                    names.push(word.to_owned());
                }
            }
            _ => {}
        }
    }
    names
}

/// An element of SQLite's JSONB and what comes after it.
fn jsonb(bytes: &[u8], depth: u32) -> Option<(Json, &[u8])> {
    let (&first, rest) = bytes.split_first()?;
    let (size, rest) = match first >> 4 {
        n @ 0..=11 => (u64::from(n), rest),
        n => {
            let (size, rest) = rest.split_at_checked(1 << (n - 12))?;
            let size = size.iter().fold(0u64, |n, b| (n << 8) | u64::from(*b));
            (size, rest)
        }
    };
    let (body, rest) = rest.split_at_checked(usize::try_from(size).ok()?)?;
    let text = || std::str::from_utf8(body).ok();
    let value = match first & 0x0f {
        0 => Json::Null,
        1 => Json::Bool(true),
        2 => Json::Bool(false),
        3 | 5 => serde_json::from_str(text()?).ok()?,
        7 | 10 => Json::String(text()?.to_owned()),
        // With the escapes of JSON.
        8 => Json::String(serde_json::from_str(&format!("\"{}\"", text()?)).ok()?),
        kind @ (11 | 12) if depth < 64 => {
            let mut items = Vec::new();
            let mut left = body;
            while !left.is_empty() {
                let (item, after) = jsonb(left, depth + 1)?;
                items.push(item);
                left = after;
            }
            if kind == 11 {
                Json::Array(items)
            } else {
                let mut map = serde_json::Map::new();
                let mut items = items.into_iter();
                while let Some(key) = items.next() {
                    map.insert(key.as_str()?.to_owned(), items.next()?);
                }
                Json::Object(map)
            }
        }
        // The ones of JSON5 (4, 6 and 9): only from JSON written by hand.
        _ => return None,
    };
    Some((value, rest))
}

#[cfg(test)]
mod tests {
    //! Against files made by SQLite itself (`tests/fixtures/modrinth_app/make.py`).

    use std::fs;
    use std::path::PathBuf;

    use proptest::prelude::*;

    use super::*;
    use crate::proptest_util::config;

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/modrinth_app")
            .join(name)
    }

    /// The rows of `t` in `tree.db`.
    fn tree(path: &Path) -> io::Result<Option<Vec<Vec<Value>>>> {
        snapshot(path, |db| {
            db.table("t", &["n", "odd name", "BIG", "r", "b"], &["later", "none"])
        })
    }

    /// Names of the instances.
    fn names(path: &Path) -> io::Result<Vec<String>> {
        let rows = snapshot(path, |db| db.table("instances", &["name"], &[]))?;
        let name = |row: Vec<Value>| row[0].text().unwrap().to_owned();
        Ok(rows.unwrap().into_iter().map(name).collect())
    }

    #[test]
    fn trees_of_several_levels_and_rows_of_several_pages() {
        let rows = tree(&fixture("tree.db")).unwrap().unwrap();
        assert_eq!(rows.len(), 121);
        for (n, row) in rows[..120].iter().enumerate() {
            let big = 3i64.pow(n as u32 % 40) * if n % 2 == 0 { 1 } else { -1 };
            let expected = [
                Value::Int(n as i64),
                Value::Text("é".repeat(n * 7 % 900)),
                Value::Int(big),
                Value::Real(n as f64 / 4.0 + 0.1),
                Value::Blob(vec![n as u8; n % 9]),
                // Added after the row, and one that the table does not have.
                Value::Null,
                Value::Null,
            ];
            assert_eq!(row[..], expected, "row {n}");
        }
        assert_eq!(rows[120][5], Value::Text("here".into()));
        let ask = |table: &str, column: &str| {
            snapshot(&fixture("tree.db"), |db| db.table(table, &[column], &[]))
        };
        assert_eq!(ask("other", "n").unwrap(), None);
        let e = ask("t", "gone").unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::Unsupported);
    }

    /// With the app open the last changes are only in the `-wal`; one that was not finished does
    /// not count, and neither does what is left from before.
    #[test]
    fn what_is_committed_in_the_wal_counts() {
        let tmp = tempfile::tempdir().unwrap();
        let (db, wal) = (tmp.path().join("app.db"), tmp.path().join("app.db-wal"));
        fs::copy(fixture("instances.db"), &db).unwrap();
        let old = names(&db).unwrap();
        assert_eq!((old.len(), &*old[0]), (6, "Old name"));

        let whole = fs::read(fixture("instances.db-wal")).unwrap();
        fs::write(&wal, &whole).unwrap();
        let new = names(&db).unwrap();
        assert_eq!((new.len(), &*new[0], &*new[6]), (7, "Fabulous ñ", "Neo"));

        // Frames of 24 + 4096 bytes. Cut in any place: a state that existed.
        let mut seen = vec![];
        for cut in (0..=whole.len()).step_by(1030).chain([31, 32, whole.len()]) {
            fs::write(&wal, &whole[..cut]).unwrap();
            let now = names(&db).unwrap();
            assert!((6..=7).contains(&now.len()), "cut at {cut}");
            seen.push((now.len(), now[0].clone()));
        }
        assert!(seen.contains(&(6, "Fabulous ñ".into())), "{seen:?}");
        // One damaged frame ends it.
        let mut bad = whole.clone();
        bad[32 + 24 + 9] ^= 1;
        fs::write(&wal, &bad).unwrap();
        assert_eq!(names(&db).unwrap(), old);
        let mut stale = whole.clone();
        stale.extend_from_slice(&whole[32..32 + 24 + 4096]);
        fs::write(&wal, &stale).unwrap();
        assert_eq!(names(&db).unwrap(), new);
        // Nothing was created next to it.
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 2);
    }

    #[test]
    fn what_keeps_changing_is_not_half_read() {
        let turn = std::cell::Cell::new(0);
        let read = |settled: u32| {
            turn.set(0);
            snapshot(&fixture("tree.db"), |_| {
                turn.set(turn.get() + 1);
                Ok(turn.get().min(settled))
            })
        };
        assert_eq!(read(3).unwrap(), 3);
        assert_eq!(
            read(u32::MAX).unwrap_err().kind(),
            io::ErrorKind::ResourceBusy
        );
    }

    #[test]
    fn json_of_a_column() {
        let decode = |b: &[u8]| Value::Blob(b.to_vec()).json();
        assert_eq!(decode(&[0x00]), Some(Json::Null));
        // `hex(jsonb('{"a":[1,-2.5,true,"x\n"]}'))`
        let object = hex::decode("CC101761CB0C1331452D322E350138785C6E").unwrap();
        assert_eq!(
            decode(&object),
            Some(serde_json::json!({"a": [1, -2.5, true, "x\n"]}))
        );
        for bad in [
            &object[..5],
            b"",
            b"\x17",
            b"\xfc\xff",
            b"\x1c\x17",
            b"\x00\x00",
        ] {
            assert_eq!(decode(bad), None, "{bad:?}");
        }
        // As deep as someone wants to make it.
        let mut deep = vec![0x0b];
        for _ in 0..5000 {
            let len = (deep.len() as u32).to_be_bytes();
            deep.splice(0..0, [0xeb].into_iter().chain(len));
        }
        assert_eq!(decode(&deep), None);
        let text = Value::Text(r#"{"a":1}"#.into());
        assert_eq!(text.json(), Some(serde_json::json!({"a": 1})));
    }

    /// 800 000 rows of one byte: little in the file, a lot in memory.
    #[test]
    fn rows_with_nothing_in_them_count_too() {
        const PAGE: usize = 65536;
        const CELL: usize = 50_000;
        let mut file = vec![0; 3 * PAGE];
        file[..18].copy_from_slice(b"SQLite format 3\0\0\x01");
        // Page 2 has page 3 as its child again and again, and page 3 the same cell.
        for (page, kind, cells, first) in [(1, 0x05, 40u16, 12), (2, 0x0d, 20_000, 8)] {
            let page = &mut file[page * PAGE..][..PAGE];
            page[0] = kind;
            page[3..5].copy_from_slice(&cells.to_be_bytes());
            for n in 0..usize::from(cells) {
                page[first + 2 * n..][..2].copy_from_slice(&(CELL as u16).to_be_bytes());
            }
        }
        file[PAGE + 8..][..4].copy_from_slice(&3u32.to_be_bytes());
        file[PAGE + CELL..][..4].copy_from_slice(&3u32.to_be_bytes());
        // One byte of payload, the rowid, and a record with no columns.
        file[2 * PAGE + CELL..][..3].copy_from_slice(&[1, 0, 1]);
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("app.db");
        fs::write(&path, &file).unwrap();
        let mut db = Db::open(&path).unwrap();
        assert_eq!(db.rows(3, &[Some(0)]).unwrap().len(), 20_000);
        let e = db.rows(2, &[Some(0)]).unwrap_err();
        assert_eq!(e.to_string(), "damaged (too large)");
    }

    #[test]
    fn what_is_not_a_database_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("app.db");
        assert_eq!(tree(&path).unwrap_err().kind(), io::ErrorKind::NotFound);
        let whole = fs::read(fixture("tree.db")).unwrap();
        for content in [
            &b""[..],
            b"hello",
            &[0; 4096],
            &whole[..100],
            &whole[..5000],
        ] {
            fs::write(&path, content).unwrap();
            let e = tree(&path).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::InvalidData, "{e}");
        }
    }

    proptest! {
        #![proptest_config(config(64))]

        /// With any bytes changed it ends, without a panic: with rows or with an error.
        #[test]
        fn damaged_files_end(
            changes in proptest::collection::vec((0usize..200_000, any::<u8>()), 1..40),
            header in any::<bool>(),
        ) {
            let tmp = tempfile::tempdir().unwrap();
            let path = tmp.path().join("app.db");
            let mut bytes = fs::read(fixture("tree.db")).unwrap();
            let len = if header { 1024 } else { bytes.len() };
            for (at, byte) in changes {
                bytes[at % len] = byte;
            }
            fs::write(&path, &bytes).unwrap();
            let _ = Db::open(&path).and_then(|mut db| {
                db.table("t", &["n", "odd name", "big", "r", "b"], &["later"])
            });
        }

        #[test]
        fn any_bytes_as_json_end(bytes in proptest::collection::vec(any::<u8>(), 0..80)) {
            let _ = Value::Blob(bytes).json();
        }

        #[test]
        fn any_text_as_a_table_ends(sql in "[-a-z\"'`\\[\\](),*/ \n]{0,80}") {
            column_names(&sql);
        }
    }
}
