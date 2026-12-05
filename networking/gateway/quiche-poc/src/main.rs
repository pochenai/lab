mod client;
mod common;
mod gateway;
mod service;
#[path = "../config/settings.rs"]
mod settings;

use anyhow::Result;
use std::{sync::atomic::Ordering, thread};

fn main() -> Result<()> {
    if std::env::args().nth(1).as_deref() != Some("demo") {
        if unsafe { libc::geteuid() } != 0 {
            let status = std::process::Command::new("sudo")
                .args(["-n", "unshare", "--net"])
                .arg(std::env::current_exe()?)
                .status()?;
            anyhow::ensure!(
                status.success(),
                "requires sudo unshare --net <binary>; see README"
            );
            return Ok(());
        }
        common::tun::isolated()?;
        let status = std::process::Command::new(std::env::current_exe()?)
            .arg("demo")
            .env_clear()
            .envs(common::credentials::generate()?)
            .status()?;
        anyhow::ensure!(status.success(), "demo failed");
        return Ok(());
    }
    let (tun, service) = common::tun::start()?;
    let masque_rs::Pair {
        client,
        gateway,
        stop,
        worker,
    } = common::transport::outer()?;
    let ([client_direct, client_inspect], client_router) = common::ip::client(client, stop.clone());
    let (gateway_inspect, gateway_router) = gateway::packets(gateway, tun, stop.clone());
    // L3 Service uses the real Linux TCP stack in its own network namespace.
    let (client_direct, direct_client_tcp) =
        common::netstack::open(client_direct, false, stop.clone(), "client L3")?;
    let (client_inspect, inspect_client_tcp) =
        common::netstack::open(client_inspect, false, stop.clone(), "client L7")?;
    let (gateway_inspect, gateway_tcp) =
        common::netstack::open(gateway_inspect, true, stop.clone(), "gateway L7")?;
    let gateway = thread::spawn(move || {
        gateway::run(
            gateway_inspect,
            (settings::DIRECT_IP, settings::BACKEND_PORT).into(),
        )
    });
    let result = (|| -> Result<()> {
        client::run(client_direct, "SERVICE", "L3 direct")?;
        client::run(client_inspect, "GATEWAY", "L7 inspect")?;
        gateway.join().unwrap()?;
        service.join().unwrap()?;
        Ok(())
    })();
    stop.store(true, Ordering::Relaxed);
    let results = [
        worker,
        client_router,
        gateway_router,
        direct_client_tcp,
        inspect_client_tcp,
        gateway_tcp,
    ]
    .map(|worker| worker.join().unwrap());
    result?;
    for result in results {
        result?;
    }
    println!("PASS one PQC mTLS CONNECT-IP tunnel: L3 end-to-end TCP/TLS + selective L7 HTTPS inspection");
    Ok(())
}
