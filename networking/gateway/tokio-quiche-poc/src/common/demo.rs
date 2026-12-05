use super::credentials;
use anyhow::{ensure, Context, Result};
use std::{
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

// The default entry point launches the three roles and cleans up the servers.
struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn command(role: &str, credentials: &[(String, String)]) -> Result<Command> {
    let mut command = Command::new(std::env::current_exe()?);
    let prefix = format!("POC_{}_", role.to_uppercase());
    command.arg(role).env_clear().envs(
        credentials
            .iter()
            .filter(|(name, _)| name == "POC_CA_CERT" || name.starts_with(&prefix))
            .map(|(name, value)| (name, value)),
    );
    Ok(command)
}

fn start(role: &str, credentials: &[(String, String)]) -> Result<Server> {
    let mut server = Server(command(role, credentials)?.stderr(Stdio::piped()).spawn()?);
    let output = server.0.stderr.take().unwrap();
    let (ready, wait) = mpsc::sync_channel(1);
    thread::spawn(move || {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            eprintln!("{line}");
            if line.contains("_READY") {
                let _ = ready.send(());
            }
        }
    });
    wait.recv_timeout(Duration::from_secs(8))
        .context("server did not start")?;
    Ok(server)
}

pub fn run() -> Result<()> {
    let credentials = credentials::generate()?;
    let _service = start("service", &credentials)?;
    let _gateway = start("gateway", &credentials)?;
    let status = command("client", &credentials)?.status()?;
    ensure!(status.success(), "client failed");
    println!("PASS nested HTTPS decrypted, inspected, forwarded, response=hello");
    Ok(())
}
