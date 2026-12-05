use crate::settings;
use anyhow::{ensure, Result};
use std::io::Read;

// Deliberately only one bounded HTTP/1.1 request/response with Content-Length.
pub fn read(stream: &mut impl Read) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut buf = [0; 4096];
    loop {
        let n = stream.read(&mut buf)?;
        ensure!(n > 0, "HTTP truncated");
        bytes.extend_from_slice(&buf[..n]);
        ensure!(bytes.len() <= settings::MAX_HTTP, "HTTP too large");
        if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = std::str::from_utf8(&bytes[..end])?;
            let length: usize = head
                .lines()
                .find_map(|l| {
                    l.split_once(':')
                        .filter(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                        .map(|(_, v)| v.trim())
                })
                .unwrap_or("0")
                .parse()?;
            if bytes.len() >= end + 4 + length {
                ensure!(
                    bytes.len() == end + 4 + length,
                    "unexpected extra HTTP data"
                );
                return Ok(bytes);
            }
        }
    }
}
