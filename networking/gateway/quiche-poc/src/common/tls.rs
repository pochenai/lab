use crate::settings;
use anyhow::{ensure, Context, Result};
use boring::{
    asn1::Asn1Object,
    pkey::PKey,
    ssl::{SslContextBuilder, SslMethod, SslOptions, SslVerifyMode, SslVersion},
    x509::X509,
};

pub fn context(
    role: &str,
    server: bool,
    label: &'static str,
    peer_name: &'static str,
) -> Result<SslContextBuilder> {
    let mut ctx = SslContextBuilder::new(SslMethod::tls())?;
    ctx.set_min_proto_version(Some(SslVersion::TLS1_3))?;
    ctx.set_max_proto_version(Some(SslVersion::TLS1_3))?;
    ctx.set_options(SslOptions::NO_TICKET);
    // Early data remains disabled (default); no resumption sessions are supplied.
    ctx.set_curves_list(settings::GROUP)?;
    ctx.set_sigalgs_list(settings::SIGNATURES)?;
    let mldsa = "2.16.840.1.101.3.4.3.17".parse::<Asn1Object>()?.nid();
    let ca = X509::from_pem(std::env::var("POC_CA_CERT")?.as_bytes())?;
    ensure!(
        ca.signature_algorithm().object().nid() == mldsa,
        "CA must use ML-DSA-44 signatures; observed {}",
        ca.signature_algorithm().object()
    );
    ctx.cert_store_mut().add_cert(ca)?;
    let cert = X509::from_pem(std::env::var(format!("POC_{role}_CERT"))?.as_bytes())?;
    ensure!(
        cert.signature_algorithm().object().nid() == mldsa,
        "leaf must use ML-DSA-44 signatures"
    );
    let key = PKey::private_key_from_pem(std::env::var(format!("POC_{role}_KEY"))?.as_bytes())
        .context("parse environment private key")?;
    ctx.set_certificate(&cert)?;
    ctx.set_private_key(&key)?;
    ctx.check_private_key()?;
    let mode = if server {
        SslVerifyMode::PEER | SslVerifyMode::FAIL_IF_NO_PEER_CERT
    } else {
        SslVerifyMode::PEER
    };
    ctx.set_verify_callback(mode, move |valid, store| {
        valid
            && store.current_cert().is_some_and(|cert| {
                cert.signature_algorithm().object().nid() == mldsa
                    && (!server
                        || store.error_depth() != 0
                        || cert.subject_alt_names().is_some_and(|names| {
                            names.iter().any(|n| n.dnsname() == Some(peer_name))
                        }))
            })
    });
    ctx.set_info_callback(move |ssl, mode, _| {
        if mode == boring::ssl::SslInfoCallbackMode::HANDSHAKE_DONE {
            println!(
                "TLS {label} locally complete group={:?} peer_signature={:?} local_signature={:?}",
                ssl.curve_name(),
                ssl.peer_signature_algorithm().and_then(|s| s.name()),
                ssl.signature_algorithm_used().and_then(|s| s.name())
            );
        }
    });
    Ok(ctx)
}

use boring::ssl::{Ssl, SslStream};
use std::io::{Read, Write};

pub fn connect<S: Read + Write>(stream: S, role: &str, name: &str) -> Result<SslStream<S>> {
    let ctx = context(
        role,
        false,
        if role == "CLIENT" {
            "inner client"
        } else {
            "upstream gateway"
        },
        settings::GATEWAY_NAME,
    )?
    .build();
    let mut ssl = Ssl::new(&ctx)?;
    ssl.set_hostname(name)?;
    ssl.param_mut().set_host(name)?;
    let mut stream = SslStream::new(ssl, stream)?;
    stream
        .connect()
        .map_err(|e| anyhow::anyhow!("TLS connect: {e}"))?;
    Ok(stream)
}
pub fn accept<S: Read + Write>(
    stream: S,
    role: &str,
    peer_name: &'static str,
) -> Result<SslStream<S>> {
    let ctx = context(
        role,
        true,
        if role == "SERVICE" {
            "service"
        } else {
            "inner gateway"
        },
        peer_name,
    )?
    .build();
    let mut stream = SslStream::new(Ssl::new(&ctx)?, stream)?;
    stream
        .accept()
        .map_err(|e| anyhow::anyhow!("TLS accept: {e}"))?;
    Ok(stream)
}
