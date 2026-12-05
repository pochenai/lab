use crate::{
    common::{http, tls, transport::Tunnel},
    settings,
};
use anyhow::{ensure, Result};
use std::{
    io::Write,
    net::{SocketAddr, TcpStream},
};

pub fn run(tunnel: Tunnel, service_addr: SocketAddr) -> Result<()> {
    let mut inner = tls::accept(tunnel, "GATEWAY")?;
    let request = http::read(&mut inner)?;
    ensure!(
        request == settings::REQUEST,
        "unexpected inner HTTP request"
    );
    println!(
        "GATEWAY decrypted inner HTTPS: {}",
        std::str::from_utf8(&request)?
    );
    let tcp = TcpStream::connect_timeout(&service_addr, settings::TIMEOUT)?;
    tcp.set_read_timeout(Some(settings::TIMEOUT))?;
    let mut upstream = tls::connect(tcp, "GATEWAY", settings::SERVICE_NAME)?;
    upstream.write_all(&request)?;
    let response = http::read(&mut upstream)?;
    inner.write_all(&response)?;
    Ok(())
}
