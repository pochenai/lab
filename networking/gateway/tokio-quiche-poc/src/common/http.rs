use crate::config;
use anyhow::{bail, ensure, Context, Result};
use std::io::Read;

// Deliberately bounded HTTP/1.1 PoC: one message, Content-Length, no chunking.
pub fn read(reader: &mut impl Read) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    let mut byte = [0];
    while !data.ends_with(b"\r\n\r\n") {
        ensure!(data.len() < 8192, "headers too large");
        reader.read_exact(&mut byte)?;
        data.push(byte[0]);
    }
    let headers = std::str::from_utf8(&data)?;
    let mut length = None;
    for line in headers.split("\r\n").skip(1).filter(|s| !s.is_empty()) {
        let (name, value) = line.split_once(':').context("malformed header")?;
        if name.eq_ignore_ascii_case("transfer-encoding") {
            bail!("chunked encoding outside PoC");
        }
        if name.eq_ignore_ascii_case("content-length") {
            ensure!(length.is_none(), "duplicate content-length");
            length = Some(value.trim().parse::<usize>()?);
        }
    }
    let length = length.context("content-length required")?;
    ensure!(length <= config::MAX_HTTP - data.len(), "message too large");
    let offset = data.len();
    data.resize(offset + length, 0);
    reader.read_exact(&mut data[offset..])?;
    Ok(data)
}

pub fn inspect(data: &[u8]) -> Result<()> {
    let text = std::str::from_utf8(data)?;
    let (head, body) = text
        .split_once("\r\n\r\n")
        .context("HTTP header boundary")?;
    let mut lines = head.split("\r\n");
    let request = lines.next().context("request line")?;
    ensure!(
        request == "POST /inspect?pqc=1 HTTP/1.1",
        "unexpected PoC request"
    );
    let headers: Vec<_> = lines.collect();
    ensure!(headers.contains(&"Host: examole.com"), "unexpected host");
    ensure!(
        headers.contains(&"X-PoC: inspect-me"),
        "missing test header"
    );
    ensure!(body == "hello-pqc", "unexpected test body");
    // Log only known non-sensitive test values; never arbitrary credentials.
    eprintln!("INSPECT method=POST url=https://examole.com/inspect?pqc=1 header=X-PoC:inspect-me body=hello-pqc");
    Ok(())
}
