use crate::{
    common::{http, tls},
    settings,
};
use anyhow::{ensure, Result};
use std::{io::Write, net::TcpListener};

pub fn run(listener: TcpListener, peer: &'static str, path: &str) -> Result<()> {
    let (tcp, remote) = listener.accept()?;
    if path == "L3 end-to-end" {
        ensure!(
            remote.ip() == settings::CLIENT_IP,
            "L3 client source IP changed"
        );
    }
    println!(
        "SERVICE {path}: TCP local={} peer={remote}",
        tcp.local_addr()?
    );
    tcp.set_read_timeout(Some(settings::TIMEOUT))?;
    let mut stream = tls::accept(tcp, "SERVICE", peer)?;
    let request = http::read(&mut stream)?;
    ensure!(
        request == settings::REQUEST,
        "service received different HTTP request"
    );
    println!("SERVICE {path}: received HTTP request and body; authenticated {peer}");
    stream.write_all(settings::RESPONSE)?;
    Ok(())
}
