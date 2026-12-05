use crate::{
    common::{http, tls, transport::Tunnel},
    settings,
};
use anyhow::{ensure, Result};
use std::io::Write;

pub fn run(tunnel: Tunnel) -> Result<()> {
    let mut inner = tls::connect(tunnel, "CLIENT", settings::SERVICE_NAME)?;
    inner.write_all(settings::REQUEST)?;
    let response = http::read(&mut inner)?;
    ensure!(response == settings::RESPONSE, "unexpected response");
    println!("CLIENT received 200 / hello");
    Ok(())
}
