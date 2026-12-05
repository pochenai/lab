use crate::{
    common::{http, netstack::TcpStream, tls},
    settings,
};
use anyhow::{ensure, Result};
use std::io::Write;

pub fn run(tunnel: TcpStream, peer_role: &str, path: &str) -> Result<()> {
    let mut inner = tls::connect(tunnel, "CLIENT", settings::SERVICE_NAME)?;
    // Prove the L3 path reached Service's TLS endpoint; L7 must reach Gateway's.
    let expected =
        boring::x509::X509::from_pem(std::env::var(format!("POC_{peer_role}_CERT"))?.as_bytes())?;
    ensure!(
        inner.ssl().peer_certificate().unwrap().to_der()? == expected.to_der()?,
        "wrong business TLS endpoint on {path}"
    );
    inner.write_all(settings::REQUEST)?;
    let response = http::read(&mut inner)?;
    ensure!(response == settings::RESPONSE, "unexpected response");
    println!("CLIENT {path}: received 200 / hello; verified TLS endpoint={peer_role}");
    Ok(())
}
