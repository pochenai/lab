mod client;
mod common;
#[path = "../config/mod.rs"]
mod config;
mod gateway;
mod service;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    match std::env::args().nth(1).as_deref() {
        Some("gateway") => gateway::run().await,
        Some("service") => tokio::task::spawn_blocking(service::run).await?,
        Some("client") => {
            tokio::time::timeout(std::time::Duration::from_secs(12), client::run()).await?
        }
        None => common::demo::run(),
        _ => anyhow::bail!("usage: tokio-quiche-pqc-poc [client|gateway|service]"),
    }
}
