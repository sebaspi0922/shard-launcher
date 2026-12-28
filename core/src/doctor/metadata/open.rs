//! How the Doctor opens a jar.

use std::io::{self, Read, Seek, SeekFrom};

use zip::ZipArchive;
use zip::result::ZipResult;

/// Size of the end record of a zip, without its comment.
const END_LEN: usize = 22;

/// Opens a jar with the end record that Java would use.
///
/// The zip crate takes the last end mark of the file, even if its comment does not reach the end,
/// and one that declares no files is enough for it: a mark followed by zeros in the comment of a
/// healthy jar makes it an empty one. When it comes out empty, the end is looked for again.
pub(super) fn open_jar<R: Read + Seek>(reader: R) -> ZipResult<ZipArchive<Jar<R>>> {
    let zip = ZipArchive::new(Jar { reader, end: None })?;
    if !zip.is_empty() {
        return Ok(zip);
    }
    let mut jar = zip.into_inner();
    jar.end = find_end(&mut jar.reader)?;
    ZipArchive::new(jar)
}

/// Where the end record that Java would use finishes, without its comment (`ZipFile.findEND` of
/// the JDK): the last one whose comment reaches the end of the file, or that has a central
/// directory where it says and a file at the start of the zip.
fn find_end<R: Read + Seek>(reader: &mut R) -> io::Result<Option<u64>> {
    let len = reader.seek(SeekFrom::End(0))?;
    let start = len.saturating_sub((END_LEN + usize::from(u16::MAX)) as u64);
    reader.seek(SeekFrom::Start(start))?;
    let mut tail = Vec::new();
    reader.by_ref().take(len - start).read_to_end(&mut tail)?;

    let mut signature_at = |pos: u64, signature: &[u8; 4]| {
        let mut found = [0; 4];
        reader.seek(SeekFrom::Start(pos))?;
        reader.read_exact(&mut found)?;
        io::Result::Ok(found == *signature)
    };
    for i in memchr::memmem::rfind_iter(&tail, b"PK\x05\x06") {
        let Some(record) = tail.get(i..i + END_LEN) else {
            continue;
        };
        let u32_at = |i: usize| u64::from(u32::from_le_bytes([0, 1, 2, 3].map(|n| record[i + n])));
        let comment = u64::from(u16::from_le_bytes([record[20], record[21]]));
        let pos = start + i as u64;
        let end = pos + END_LEN as u64;
        if end + comment == len {
            return Ok(Some(end));
        }
        let Some(directory) = pos.checked_sub(u32_at(12)) else {
            continue;
        };
        let Some(first_file) = directory.checked_sub(u32_at(16)) else {
            continue;
        };
        if signature_at(directory, b"PK\x01\x02")? && signature_at(first_file, b"PK\x03\x04")? {
            return Ok(Some(end));
        }
    }
    Ok(None)
}

/// The file of a jar. With an `end`, it finishes there and its end record has no comment, so the
/// zip crate finds no other mark after it.
pub(super) struct Jar<R> {
    reader: R,
    end: Option<u64>,
}

impl<R: Read + Seek> Read for Jar<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let Some(end) = self.end else {
            return self.reader.read(buf);
        };
        let pos = self.reader.stream_position()?;
        let left = |to: u64| usize::try_from(to.saturating_sub(pos)).unwrap_or(usize::MAX);
        let fits = buf.len().min(left(end));
        let n = self.reader.read(&mut buf[..fits])?;
        // The last two bytes are the length of the comment.
        if let Some(comment_len) = buf[..n].get_mut(left(end - 2)..) {
            comment_len.fill(0);
        }
        Ok(n)
    }
}

impl<R: Seek> Seek for Jar<R> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let to = match (to, self.end) {
            (SeekFrom::End(n), Some(end)) => SeekFrom::Start(
                end.checked_add_signed(n)
                    .ok_or(io::ErrorKind::InvalidInput)?,
            ),
            _ => to,
        };
        self.reader.seek(to)
    }
}
