use crate::{
    common::{http, tls},
    settings,
};
use anyhow::{ensure, Result};
use std::{io::Write, net::TcpListener};

pub fn run(listener: TcpListener) -> Result<()> {
    let (tcp, _) = listener.accept()?;
    tcp.set_read_timeout(Some(settings::TIMEOUT))?;
    let mut stream = tls::accept(tcp, "SERVICE")?;
    let request = http::read(&mut stream)?;
    ensure!(
        request == settings::REQUEST,
        "service received different HTTP request"
    );
    println!("SERVICE received forwarded HTTP request and body");
    stream.write_all(settings::RESPONSE)?;
    Ok(())
}
