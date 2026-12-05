use anyhow::{ensure, Context, Result};
use boring::{pkey::PKey, ssl::*, x509::X509};

use crate::config;

pub fn builder(role: &str, server: bool) -> Result<SslContextBuilder> {
    let mut ctx = SslContextBuilder::new(SslMethod::tls())?;
    ctx.set_min_proto_version(Some(SslVersion::TLS1_3))?;
    ctx.set_max_proto_version(Some(SslVersion::TLS1_3))?;
    ctx.set_curves_list(config::GROUP)?;
    // This API sets both signing and verification preferences in BoringSSL.
    ctx.set_sigalgs_list(config::SIGNATURE)?;
    ctx.set_session_cache_mode(SslSessionCacheMode::OFF);
    ctx.set_options(SslOptions::NO_TICKET);
    let ca = X509::from_pem(env("POC_CA_CERT")?.as_bytes())?;
    ensure!(is_mldsa(&ca), "CA signature must use ML-DSA-44");
    ctx.cert_store_mut().add_cert(ca)?;
    let certificate = X509::from_pem(env(&format!("POC_{role}_CERT"))?.as_bytes())?;
    ctx.set_certificate(&certificate)?;
    let private_key = PKey::private_key_from_pem(env(&format!("POC_{role}_KEY"))?.as_bytes())?;
    ctx.set_private_key(&private_key)?;
    ctx.check_private_key()?;
    let mode = if server {
        SslVerifyMode::PEER | SslVerifyMode::FAIL_IF_NO_PEER_CERT
    } else {
        SslVerifyMode::PEER
    };
    ctx.set_verify_callback(mode, |valid, chain| {
        valid && chain.current_cert().is_some_and(is_mldsa)
    });
    let label = role.to_owned();
    ctx.set_info_callback(move |ssl, mode, _| {
        if mode == SslInfoCallbackMode::HANDSHAKE_DONE {
            eprintln!(
                "TLS role={label} group={:?} local_signature={:?} peer_signature={:?}",
                ssl.curve_name(),
                ssl.signature_algorithm_used().and_then(|a| a.name()),
                ssl.peer_signature_algorithm().and_then(|a| a.name())
            );
        }
    });
    Ok(ctx)
}

pub fn client_ssl(role: &str, name: &str) -> Result<Ssl> {
    let ctx = builder(role, false)?.build();
    let mut ssl = Ssl::new(&ctx)?;
    ssl.set_hostname(name)?;
    ssl.param_mut().set_host(name)?;
    Ok(ssl)
}

pub fn verify(ssl: &SslRef) -> Result<()> {
    ensure!(
        ssl.peer_certificate().is_some(),
        "peer certificate required"
    );
    ensure!(
        ssl.verify_result().is_ok(),
        "certificate verification failed"
    );
    ensure!(
        ssl.curve_name() == Some(config::GROUP),
        "PQC key exchange required"
    );
    ensure!(
        ssl.peer_signature_algorithm() == Some(SslSignatureAlgorithm::ML_DSA_44),
        "ML-DSA authentication required"
    );
    ensure!(!ssl.session_reused(), "full certificate handshake required");
    Ok(())
}

fn env(name: &str) -> Result<String> {
    std::env::var(name).with_context(|| format!("set ${name}; private keys must stay in memory"))
}

fn is_mldsa(cert: &boring::x509::X509Ref) -> bool {
    let oid = "2.16.840.1.101.3.4.3.17"
        .parse::<boring::asn1::Asn1Object>()
        .expect("ML-DSA OID");
    cert.signature_algorithm().object().nid() == oid.nid()
}
