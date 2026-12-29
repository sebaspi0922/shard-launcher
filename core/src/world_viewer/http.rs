//! The little of HTTP/1.1 that the page needs: a request without a body and an answer, one per
//! connection.

use std::io;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::timeout;

/// Most bytes of a request.
const MAX_HEAD: usize = 8 << 10;
/// For the whole request to arrive.
const HEAD_TIME: Duration = Duration::from_secs(5);
/// For each piece of an answer to leave.
const WRITE_TIME: Duration = Duration::from_secs(30);
/// A file is sent in pieces of this size: only one is in memory.
const PIECE: usize = 128 << 10;

/// The page can only load what comes from this server, and no other page can load or frame it.
const HEADERS: &str = "Content-Security-Policy: default-src 'none'; script-src 'self'; \
    worker-src 'self'; connect-src 'self'; style-src 'self'; base-uri 'none'; \
    form-action 'none'; frame-ancestors 'none'\r\n\
    Cross-Origin-Resource-Policy: same-origin\r\n\
    X-Content-Type-Options: nosniff\r\n\
    Referrer-Policy: no-referrer\r\n\
    Cache-Control: no-store\r\n\
    Connection: close\r\n";

#[derive(Debug, PartialEq)]
pub(super) struct Request {
    pub method: String,
    pub target: String,
    pub host: String,
}

pub(super) enum Body {
    Text(String),
    Page(&'static [u8]),
    File(std::fs::File, u64),
}

pub(super) struct Response {
    pub status: &'static str,
    pub kind: &'static str,
    pub body: Body,
}

impl Response {
    pub fn new(status: &'static str) -> Self {
        Self::ok("text/plain", Body::Page(b"")).with_status(status)
    }

    pub fn ok(kind: &'static str, body: Body) -> Self {
        Self {
            status: "200 OK",
            kind,
            body,
        }
    }

    fn with_status(self, status: &'static str) -> Self {
        Self { status, ..self }
    }

    pub fn not_found() -> Self {
        Self::new("404 Not Found")
    }
}

/// An integer written in the only way that Shard and the game write it: `+1`, `01` or `-0` are not.
pub(super) fn integer(s: &str) -> Option<i32> {
    s.parse().ok().filter(|n: &i32| n.to_string() == s)
}

/// Reads a request, or says what to answer to what is not one.
pub(super) async fn read_request(
    stream: &mut (impl AsyncRead + Unpin),
) -> Result<Request, Response> {
    match timeout(HEAD_TIME, read_head(stream)).await {
        Ok(Ok(Some(head))) => parse(&head).ok_or_else(|| Response::new("400 Bad Request")),
        Ok(Ok(None)) => Err(Response::new("431 Request Header Fields Too Large")),
        Ok(Err(_)) => Err(Response::new("400 Bad Request")),
        Err(_) => Err(Response::new("408 Request Timeout")),
    }
}

/// Until the empty line, or nothing if it is too long.
async fn read_head(stream: &mut (impl AsyncRead + Unpin)) -> io::Result<Option<Vec<u8>>> {
    let mut head = Vec::with_capacity(1024);
    let mut limited = stream.take(MAX_HEAD as u64);
    loop {
        let searched = head.len().saturating_sub(3);
        if limited.read_buf(&mut head).await? == 0 {
            return match limited.limit() {
                0 => Ok(None),
                _ => Err(io::ErrorKind::UnexpectedEof.into()),
            };
        }
        let end = head[searched..].windows(4).position(|w| w == b"\r\n\r\n");
        if let Some(end) = end {
            head.truncate(searched + end);
            return Ok(Some(head));
        }
    }
}

fn parse(head: &[u8]) -> Option<Request> {
    let mut lines = std::str::from_utf8(head).ok()?.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let (method, target) = (first.next()?, first.next()?);
    if first.next()? != "HTTP/1.1" || first.next().is_some() {
        return None;
    }
    let mut hosts = Vec::new();
    for line in lines {
        let (name, value) = line.split_once(':')?;
        if name.eq_ignore_ascii_case("host") {
            hosts.push(value.trim_matches([' ', '\t']));
        }
    }
    match hosts[..] {
        [host] => Some(Request {
            method: method.into(),
            target: target.into(),
            host: host.into(),
        }),
        _ => None,
    }
}

pub(super) async fn write_response(
    stream: &mut (impl AsyncWrite + Unpin),
    response: Response,
    with_body: bool,
) -> io::Result<()> {
    let Response { status, kind, body } = response;
    let length = match &body {
        Body::Text(text) => text.len() as u64,
        Body::Page(bytes) => bytes.len() as u64,
        Body::File(_, size) => *size,
    };
    let allow = match status.starts_with("405") {
        true => "Allow: GET, HEAD\r\n",
        false => "",
    };
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {length}\r\n\
         {allow}{HEADERS}\r\n"
    );
    write(stream, head.as_bytes()).await?;
    if with_body {
        match body {
            Body::Text(text) => write(stream, text.as_bytes()).await?,
            Body::Page(bytes) => write(stream, bytes).await?,
            Body::File(file, size) => write_file(stream, file, size).await?,
        }
    }
    timeout(WRITE_TIME, stream.shutdown()).await?
}

async fn write(stream: &mut (impl AsyncWrite + Unpin), bytes: &[u8]) -> io::Result<()> {
    timeout(WRITE_TIME, stream.write_all(bytes)).await?
}

/// Sends `size` bytes of a file. If the game made it shorter meanwhile, the connection closes
/// before the end and the page knows that it is not whole.
async fn write_file(
    stream: &mut (impl AsyncWrite + Unpin),
    file: std::fs::File,
    size: u64,
) -> io::Result<()> {
    let mut file = tokio::fs::File::from_std(file).take(size);
    let mut piece = Vec::with_capacity(PIECE);
    while file.read_buf(&mut piece).await? > 0 {
        write(stream, &piece).await?;
        piece.clear();
    }
    Ok(())
}
