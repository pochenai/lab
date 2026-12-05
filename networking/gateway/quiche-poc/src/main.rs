mod client;
mod common;
mod gateway;
mod service;
#[path = "../config/settings.rs"]
mod settings;

use anyhow::Result;
use std::{net::TcpListener, sync::atomic::Ordering, thread};

fn main() -> Result<()> {
    if std::env::args().nth(1).as_deref() != Some("demo") {
        let status = std::process::Command::new(std::env::current_exe()?)
            .arg("demo")
            .env_clear()
            .envs(common::credentials::generate()?)
            .status()?;
        anyhow::ensure!(status.success(), "demo failed");
        return Ok(());
    }
    let (client_tunnel, gateway_tunnel, stop, worker) = common::transport::outer()?;
    let listener = TcpListener::bind(settings::LOOPBACK)?;
    let service_addr = listener.local_addr()?;
    let service = thread::spawn(move || service::run(listener));
    let gateway = thread::spawn(move || gateway::run(gateway_tunnel, service_addr));
    let result = (|| -> Result<()> {
        client::run(client_tunnel)?;
        gateway.join().unwrap()?;
        service.join().unwrap()?;
        println!("PASS outer PQC mTLS + CONNECT + inner PQC TLS termination + HTTPS forwarding");
        Ok(())
    })();
    stop.store(true, Ordering::Relaxed);
    worker.join().unwrap()?;
    result
}
