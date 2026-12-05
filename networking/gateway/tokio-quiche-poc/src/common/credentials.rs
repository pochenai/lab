use crate::config;
use anyhow::{ensure, Context, Result};
use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
};

// OpenSSL generates all keys; private material stays in memory and child environments.
fn openssl(args: &[&str], input: &[u8]) -> Result<Vec<u8>> {
    let mut child = Command::new(config::OPENSSL)
        .args(args)
        .env_clear()
        .env("OPENSSL_CONF", "/dev/null")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("start OpenSSL; check config OPENSSL path")?;
    child.stdin.take().unwrap().write_all(input)?;
    let output = child.wait_with_output()?;
    ensure!(output.status.success(), "OpenSSL {} failed", args[0]);
    Ok(output.stdout)
}

fn key() -> Result<Vec<u8>> {
    openssl(
        &[
            "genpkey",
            "-algorithm",
            "ML-DSA-44",
            "-encopt",
            "output_formats:seed-only",
        ],
        &[],
    )
}

struct PublicFiles(PathBuf);
impl Drop for PublicFiles {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn generate() -> Result<Vec<(String, String)>> {
    let directory = std::env::temp_dir().join(format!(
        "tokio-quiche-poc-pqc-public-{}",
        std::process::id()
    ));
    fs::create_dir(&directory)?;
    let files = PublicFiles(directory);
    let ca_key = key()?;
    let ca = openssl(
        &[
            "req",
            "-new",
            "-x509",
            "-key",
            "/dev/stdin",
            "-subj",
            "/CN=PQC PoC Root",
            "-days",
            "1",
            "-set_serial",
            "1",
            "-addext",
            "basicConstraints=critical,CA:TRUE",
            "-addext",
            "keyUsage=critical,keyCertSign,cRLSign",
        ],
        &ca_key,
    )?;
    let ca_path = files.0.join("ca.crt");
    fs::write(&ca_path, &ca)?; // Public certificates and CSRs only; never private keys.
    let csr_path = files.0.join("request.csr");
    let mut credentials = vec![("POC_CA_CERT".into(), String::from_utf8(ca)?)];
    for (index, role) in ["CLIENT", "GATEWAY", "SERVICE"].iter().enumerate() {
        let private_key = key()?;
        let csr = openssl(
            &[
                "req",
                "-new",
                "-key",
                "/dev/stdin",
                "-subj",
                &format!("/CN={role}"),
            ],
            &private_key,
        )?;
        fs::write(&csr_path, csr)?;
        let extension = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("config")
            .join(format!("{}.ext", role.to_lowercase()));
        let certificate = openssl(
            &[
                "x509",
                "-req",
                "-in",
                csr_path.to_str().unwrap(),
                "-CA",
                ca_path.to_str().unwrap(),
                "-CAkey",
                "/dev/stdin",
                "-set_serial",
                &(index + 2).to_string(),
                "-days",
                "1",
                "-extfile",
                extension.to_str().unwrap(),
            ],
            &ca_key,
        )?;
        credentials.push((format!("POC_{role}_KEY"), String::from_utf8(private_key)?));
        credentials.push((format!("POC_{role}_CERT"), String::from_utf8(certificate)?));
    }
    Ok(credentials)
}
