#![forbid(unsafe_code)]

#[cfg(unix)]
pub mod authority;
#[cfg(unix)]
pub mod decision;
#[cfg(unix)]
pub mod enrollment;
#[cfg(unix)]
pub mod freefall;
#[cfg(unix)]
mod http;
#[cfg(unix)]
pub mod mcp;
#[cfg(unix)]
pub mod media;
pub mod preview;
#[cfg(unix)]
mod process;
#[cfg(unix)]
pub mod remote;
#[cfg(unix)]
mod safe_fs;

use std::fmt;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub struct Error(&'static str);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(_: std::io::Error) -> Self {
        Self("file operation unavailable")
    }
}

impl From<rusqlite::Error> for Error {
    fn from(_: rusqlite::Error) -> Self {
        Self("SQLite operation unavailable")
    }
}

impl From<serde_json::Error> for Error {
    fn from(_: serde_json::Error) -> Self {
        Self("invalid JSON")
    }
}

#[cfg(unix)]
impl From<rustix::io::Errno> for Error {
    fn from(_: rustix::io::Errno) -> Self {
        Self("file operation unavailable")
    }
}

pub(crate) fn random_bytes<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|_| Error("randomness unavailable"))?;
    Ok(bytes)
}

#[cfg(unix)]
pub(crate) fn digest(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(bytes))
}

#[cfg(unix)]
pub(crate) fn ascii_json(value: &serde_json::Value) -> String {
    use std::fmt::Write;
    let json = value.to_string();
    let mut output = String::with_capacity(json.len());
    for ch in json.chars() {
        if ch.is_ascii() && ch != '\u{7f}' {
            output.push(ch);
        } else {
            for word in ch.encode_utf16(&mut [0; 2]) {
                write!(output, "\\u{word:04x}").expect("writing to a String cannot fail");
            }
        }
    }
    output
}

#[cfg(unix)]
pub mod document;

pub mod host_router;
