//! Where a managed Java is downloaded from: Azul (Zulu) and, if it fails or does not have that
//! version, Amazon (Corretto) and then Adoptium (Eclipse Temurin). Each package is checked against
//! the SHA-256 that its own source publishes, over HTTPS; one that does not match is never
//! installed.
//!
//! Another source is another [`Vendor`]: its name, its question and how its answer is read.

use std::path::Path;
use std::time::Duration;

use serde::Deserialize;
use url::Url;

use crate::download::{Sha256File, download_sha256, download_sha256_once};
use crate::meta::rules::{Arch, Os, Platform};
use crate::net::{Http, RetryPolicy, check_status};
use crate::{Error, Result};

/// The sources of the app, in the order they are tried.
pub(super) const SOURCES: &[Source<'static>] = &[
    Source::azul("https://api.azul.com"),
    // On another network than the other two (both on Cloudflare), but almost always has only the
    // JDK, four times the size.
    Source::corretto("https://corretto.aws"),
    // The last one until Adoptium says that its infrastructure is clean after the security
    // incident of December 2026: its API gives both the link and the SHA-256.
    Source::adoptium("https://api.adoptium.net"),
];

/// How long a source that has another one behind may take to say which package it has.
const FIND_LIMIT: Duration = Duration::from_secs(if cfg!(test) { 5 } else { 6 });
/// How long its download may go without receiving anything.
const STALL_LIMIT: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 10 });

#[derive(Debug, Clone, Copy)]
pub(super) struct Source<'a> {
    vendor: Vendor,
    /// Base URL of what it is asked.
    pub(super) api: &'a str,
}

#[derive(Debug, Clone, Copy)]
enum Vendor {
    Adoptium,
    Azul,
    Corretto,
}

/// Why a source did not give the Java.
#[derive(Debug, thiserror::Error)]
pub(super) enum Failure {
    /// It answers, and it has no such Java for this platform.
    #[error("not available for this platform ({0})")]
    Missing(String),
    #[error(transparent)]
    Failed(Error),
    /// It is of this computer (the disk, or that Java does not run here): with another source it
    /// would be the same.
    #[error(transparent)]
    Here(Error),
}

impl From<Error> for Failure {
    fn from(e: Error) -> Self {
        use std::io::ErrorKind as K;
        match &e {
            // With these, what is wrong is the content of the archive.
            Error::Io { source, .. }
                if !matches!(
                    source.kind(),
                    K::InvalidData | K::InvalidInput | K::UnexpectedEof | K::Other
                ) =>
            {
                Failure::Here(e)
            }
            _ => Failure::Failed(e),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub(super) struct Package {
    link: String,
    pub(super) name: String,
    /// SHA-256 in hexadecimal.
    checksum: String,
    #[serde(default)]
    size: Option<u64>,
}

/// The platform whose Java `major` is downloaded for a computer like `here`.
///
/// The Minecraft versions that ask for a Java older than 17 only bring Intel libraries for macOS:
/// with an ARM Java the game does not start. On Apple Silicon they need the Intel one, which
/// macOS runs with Rosetta.
pub(super) fn platform_for(major: u32, here: Platform) -> Platform {
    if here.os == Os::Osx && here.arch == Arch::Aarch64 && major < 17 {
        return Platform::new(Os::Osx, Arch::X86_64);
    }
    here
}

/// What to say when none of the sources gave the Java `major`.
pub(super) fn all_failed(major: u32, mut failures: Vec<(&'static str, Failure)>) -> Error {
    if let [.., (_, Failure::Missing(why))] = failures.as_slice()
        && failures
            .iter()
            .all(|(_, f)| matches!(f, Failure::Missing(_)))
    {
        return Error::InvalidInput(format!(
            "Java {major} is not available for this platform ({why})"
        ));
    }
    // The same network failure with every source is of this computer or its connection, and that
    // error already says what to check.
    let cause = |f: &Failure| match f {
        Failure::Failed(e @ Error::Network(_)) => e.cause(),
        _ => None,
    };
    let first = failures.first().and_then(|(_, f)| cause(f));
    let same = first.is_some() && failures.iter().all(|(_, f)| cause(f) == first);
    if (same || failures.len() == 1)
        && let Some((_, Failure::Failed(e))) = failures.pop()
    {
        return e;
    }
    Error::JavaDownloadFailed {
        major,
        failures: failures
            .into_iter()
            .map(|(source, failure)| {
                let why = match failure {
                    Failure::Failed(e) | Failure::Here(e) => e.detail(),
                    missing => missing.to_string(),
                };
                (source, why)
            })
            .collect(),
    }
}

impl<'a> Source<'a> {
    pub(super) const fn adoptium(api: &'a str) -> Self {
        Self {
            vendor: Vendor::Adoptium,
            api,
        }
    }

    pub(super) const fn azul(api: &'a str) -> Self {
        Self {
            vendor: Vendor::Azul,
            api,
        }
    }

    pub(super) const fn corretto(api: &'a str) -> Self {
        Self {
            vendor: Vendor::Corretto,
            api,
        }
    }

    pub(super) fn name(&self) -> &'static str {
        match self.vendor {
            Vendor::Adoptium => "Adoptium",
            Vendor::Azul => "Azul",
            Vendor::Corretto => "Amazon Corretto",
        }
    }

    /// Its latest package of `major`: JRE and, if there is none, JDK. If it is not the `last`
    /// source, it gets one try and [`FIND_LIMIT`].
    pub(super) async fn find(
        &self,
        http: &Http,
        major: u32,
        platform: &Platform,
        last: bool,
    ) -> Result<Package, Failure> {
        let http = match last {
            true => http.clone(),
            false => one_try(http),
        };
        let mut why = String::from("no results");
        for image in ["jre", "jdk"] {
            let url = self.query(major, platform, image)?;
            let resp = http
                .send(|c| {
                    let get = c.get(url.clone());
                    if last { get } else { get.timeout(FIND_LIMIT) }
                })
                .await?;
            let status = resp.status();
            if matches!(status.as_u16(), 400 | 404) {
                why = format!("HTTP {}", status.as_u16());
                continue;
            }
            let text = crate::net::leer_texto(check_status(resp)?).await?;
            let found = match self.vendor {
                Vendor::Adoptium => {
                    first_of_adoptium(&text).map_err(|e| Error::json(url.as_str(), e))?
                }
                Vendor::Azul => newest_of_azul(&text, major, platform, image)
                    .map_err(|e| Error::json(url.as_str(), e))?,
                Vendor::Corretto => Some(package_of_corretto(&text, &url)?),
            };
            if let Some(package) = found {
                self.check_https(&package)?;
                return Ok(package);
            }
            why = "no results".into();
        }
        Err(Failure::Missing(why))
    }

    /// Who answers over HTTPS does not send the download elsewhere without it.
    fn check_https(&self, package: &Package) -> Result<()> {
        if self.api.starts_with("https://") && !package.link.starts_with("https://") {
            return Err(Error::InvalidInput(format!(
                "{} gives a link that is not https: {}",
                self.name(),
                package.link
            )));
        }
        Ok(())
    }

    fn query(&self, major: u32, platform: &Platform, image: &str) -> Result<Url> {
        let api = self.api.trim_end_matches('/');
        let major = major.to_string();
        match self.vendor {
            Vendor::Adoptium => {
                let (os, arch) = adoptium_target(platform);
                Url::parse_with_params(
                    &format!("{api}/v3/assets/latest/{major}/hotspot"),
                    [
                        ("architecture", arch),
                        ("image_type", image),
                        ("os", os),
                        ("vendor", "eclipse"),
                    ],
                )
            }
            Vendor::Azul => {
                let target = azul_target(platform);
                Url::parse_with_params(
                    &format!("{api}/metadata/v1/zulu/packages/"),
                    [
                        ("java_version", major.as_str()),
                        ("os", target.os_query),
                        ("arch", target.arch_query),
                        ("archive_type", target.archive),
                        ("java_package_type", image),
                        ("javafx_bundled", "false"),
                        ("crac_supported", "false"),
                        ("latest", "true"),
                        ("release_status", "ga"),
                        ("availability_types", "ca"),
                        ("include_fields", AZUL_FIELDS),
                    ],
                )
            }
            Vendor::Corretto => {
                let (os, arch, archive) = corretto_target(platform);
                Url::parse(&format!(
                    "{api}{CORRETTO_SHA256}amazon-corretto-{major}-{arch}-{os}-{image}.{archive}"
                ))
            }
        }
        .map_err(|e| Error::InvalidInput(format!("invalid {} URL: {e}", self.name())))
    }
}

impl Package {
    /// Downloads it to `dest`, checking its SHA-256. If it is not from the `last` source, it gets
    /// one try and stops when nothing arrives for [`STALL_LIMIT`].
    pub(super) async fn download(
        &self,
        http: &Http,
        dest: &Path,
        last: bool,
        progress: impl Fn(u64, u64),
    ) -> Result<()> {
        let file = Sha256File {
            url: &self.link,
            sha256: &self.checksum,
            size: self.size,
        };
        if last {
            return download_sha256(http, &file, dest, progress).await;
        }
        download_sha256_once(&one_try(http), &file, dest, Some(STALL_LIMIT), progress).await
    }
}

/// `http` without retries: with another source to go to, waiting to repeat is lost time.
fn one_try(http: &Http) -> Http {
    http.clone().with_retry(RetryPolicy {
        max_attempts: 1,
        ..RetryPolicy::default()
    })
}

// ---------------------------------------------------------------------------
// Adoptium
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct Asset {
    binary: Binary,
}

#[derive(Debug, Deserialize)]
struct Binary {
    package: Package,
}

fn first_of_adoptium(text: &str) -> serde_json::Result<Option<Package>> {
    let assets: Vec<Asset> = serde_json::from_str(text)?;
    Ok(assets.into_iter().next().map(|a| a.binary.package))
}

/// `(os, architecture)` in Adoptium's vocabulary.
fn adoptium_target(platform: &Platform) -> (&'static str, &'static str) {
    let os = match platform.os {
        Os::Linux => "linux",
        Os::Osx => "mac",
        Os::Windows => "windows",
    };
    let arch = match platform.arch {
        Arch::X86_64 => "x64",
        Arch::Aarch64 => "aarch64",
        Arch::X86 => "x32",
    };
    (os, arch)
}

// ---------------------------------------------------------------------------
// Azul
// ---------------------------------------------------------------------------

/// What [`AzulPackage`] reads and Azul only sends if asked.
const AZUL_FIELDS: &str = "sha256_hash,os,arch,hw_bitness,lib_c_type,java_package_type,\
                           javafx_bundled,crac_supported";

/// A platform in Azul's vocabulary: how it is asked for and how its packages say it.
struct AzulTarget {
    os_query: &'static str,
    arch_query: &'static str,
    archive: &'static str,
    os: &'static str,
    arch: &'static str,
    bits: u32,
}

fn azul_target(platform: &Platform) -> AzulTarget {
    let (os_query, os, archive) = match platform.os {
        Os::Linux => ("linux-glibc", "linux", "tar.gz"),
        Os::Osx => ("macos", "macos", "tar.gz"),
        Os::Windows => ("windows", "windows", "zip"),
    };
    let (arch_query, arch, bits) = match platform.arch {
        Arch::X86_64 => ("x64", "x86", 64),
        Arch::Aarch64 => ("aarch64", "arm", 64),
        Arch::X86 => ("i686", "x86", 32),
    };
    AzulTarget {
        os_query,
        arch_query,
        archive,
        os,
        arch,
        bits,
    }
}

/// Its `size` is not read: Azul rounds it, so it never matches the file.
#[derive(Debug, Deserialize)]
struct AzulPackage {
    name: String,
    download_url: String,
    sha256_hash: String,
    java_version: Vec<u32>,
    distro_version: Vec<u32>,
    os: String,
    arch: String,
    hw_bitness: u32,
    lib_c_type: Option<String>,
    java_package_type: String,
    javafx_bundled: bool,
    crac_supported: bool,
}

/// The newest of the packages in `text` that is the one asked for. The query already filters, but
/// Azul ignores a filter whose value it does not know and sends every platform.
fn newest_of_azul(
    text: &str,
    major: u32,
    platform: &Platform,
    image: &str,
) -> serde_json::Result<Option<Package>> {
    let target = azul_target(platform);
    let list: Vec<serde_json::Value> = serde_json::from_str(text)?;
    Ok(list
        .into_iter()
        // One without a hash or with another shape does not spoil the rest.
        .filter_map(|p| serde_json::from_value::<AzulPackage>(p).ok())
        .filter(|p| {
            p.java_version.first() == Some(&major)
                && p.java_package_type == image
                && (p.os.as_str(), p.arch.as_str(), p.hw_bitness)
                    == (target.os, target.arch, target.bits)
                && p.name.ends_with(target.archive)
                && p.lib_c_type.as_deref() != Some("musl")
                && !p.javafx_bundled
                && !p.crac_supported
        })
        .max_by(|a, b| {
            (&a.java_version, &a.distro_version).cmp(&(&b.java_version, &b.distro_version))
        })
        .map(|p| Package {
            link: p.download_url,
            name: p.name,
            checksum: p.sha256_hash,
            size: None,
        }))
}

// ---------------------------------------------------------------------------
// Amazon Corretto
// ---------------------------------------------------------------------------

/// Corretto has fixed addresses for the latest package of each version: here, its SHA-256 as
/// text, and with the same name in [`CORRETTO_FILES`], the file.
const CORRETTO_SHA256: &str = "/downloads/latest_sha256/";
const CORRETTO_FILES: &str = "/downloads/latest/";

/// `(os, architecture, archive)` in Corretto's vocabulary.
fn corretto_target(platform: &Platform) -> (&'static str, &'static str, &'static str) {
    let (os, archive) = match platform.os {
        Os::Linux => ("linux", "tar.gz"),
        Os::Osx => ("macos", "tar.gz"),
        Os::Windows => ("windows", "zip"),
    };
    let arch = match platform.arch {
        Arch::X86_64 => "x64",
        Arch::Aarch64 => "aarch64",
        Arch::X86 => "x86",
    };
    (os, arch, archive)
}

/// The package whose SHA-256 is `text`, asked for at `url`.
fn package_of_corretto(text: &str, url: &Url) -> Result<Package> {
    let checksum = text.trim();
    if checksum.len() != 64 || !checksum.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::InvalidInput(format!("{url} is not a SHA-256")));
    }
    Ok(Package {
        link: url.as_str().replace(CORRETTO_SHA256, CORRETTO_FILES),
        name: url.path().replace(CORRETTO_SHA256, ""),
        checksum: checksum.to_owned(),
        size: None,
    })
}

#[cfg(test)]
mod tests;
