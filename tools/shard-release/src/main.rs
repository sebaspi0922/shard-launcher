//! shard-release manifest <carpeta> <versión> <url-base> <fecha> [--notes TEXTO] [--notes-url URL]
//!     Signs the `Shard-*` files in the folder with the key in the variable
//!     `MINISIGN_KEY` (the file's text, without a password), checks each
//!     signature with `tools/release/minisign.pub` and writes `latest.json`.
//!     `fecha` is the publication date (`date -u +%FT%TZ`).
//! shard-release keygen <clave-privada> <clave-pública>
//!     New pair without a password. The private key is written with permissions 0600.

use std::path::Path;
use std::process::ExitCode;

use shard_release::{Release, Result, build, generate_keypair, read_public_key, read_secret_key};

const PUBLIC_KEY_FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../release/minisign.pub");
const USAGE: &str =
    "uso: shard-release manifest <carpeta> <versión> <url-base> <fecha> [--notes T] [--notes-url U]
     shard-release keygen <privada> <pública>";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("manifest") => manifest(&args[1..]),
        Some("keygen") if args.len() == 3 => keygen(&args[1], &args[2]),
        _ => Err(USAGE.into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("shard-release: {e}");
            ExitCode::FAILURE
        }
    }
}

fn manifest(args: &[String]) -> Result<()> {
    let [dir, version, base_url, pub_date, rest @ ..] = args else {
        return Err(USAGE.into());
    };
    let (mut notes, mut notes_url) = (None, None);
    let mut it = rest.iter();
    while let Some(flag) = it.next() {
        let value = it
            .next()
            .ok_or_else(|| format!("falta el valor de {flag}"))?
            .clone();
        match flag.as_str() {
            "--notes" => notes = Some(value),
            "--notes-url" => notes_url = Some(value),
            _ => return Err(format!("opción desconocida: {flag}")),
        }
    }
    let sk = read_secret_key(&std::env::var("MINISIGN_KEY").map_err(|_| "falta MINISIGN_KEY")?)?;
    let pk_text =
        std::fs::read_to_string(PUBLIC_KEY_FILE).map_err(|e| format!("{PUBLIC_KEY_FILE}: {e}"))?;
    let pk = read_public_key(&pk_text)?;
    let m = build(
        &Release {
            dir: Path::new(dir),
            version,
            base_url,
            pub_date,
            notes,
            notes_url,
        },
        &sk,
        &pk,
    )?;
    for (key, a) in &m.files {
        println!("{key}: {} ({} bytes)", a.url, a.size);
    }
    Ok(())
}

fn keygen(secret: &str, public: &str) -> Result<()> {
    let (sk, pk) = generate_keypair()?;
    write_private(Path::new(secret), &sk)?;
    std::fs::write(public, pk).map_err(|e| format!("{public}: {e}"))
}

fn write_private(path: &Path, text: &str) -> Result<()> {
    use std::io::Write;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let mut f = opts
        .open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    f.write_all(text.as_bytes())
        .map_err(|e| format!("{}: {e}", path.display()))
}
