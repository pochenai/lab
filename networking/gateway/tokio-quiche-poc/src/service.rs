use crate::{
    common::{http, tls},
    config,
};
use anyhow::{ensure, Result};
use boring::ssl::{Ssl, SslStream};
use std::{io::Write, net::TcpListener, time::Duration};

pub fn run() -> Result<()> {
    let ctx = tls::builder("SERVICE", true)?.build();
    let listener = TcpListener::bind(config::SERVICE)?;
    eprintln!("SERVICE_READY {}", config::SERVICE);
    for tcp in listener.incoming() {
        let tcp = tcp?;
        tcp.set_read_timeout(Some(Duration::from_secs(5)))?;
        tcp.set_write_timeout(Some(Duration::from_secs(5)))?;
        let result = (|| -> Result<()> {
            let mut stream = SslStream::new(Ssl::new(&ctx)?, tcp)?;
            stream.accept()?;
            tls::verify(stream.ssl())?;
            let request = http::read(&mut stream)?;
            ensure!(request == config::REQUEST, "forwarded request changed");
            eprintln!("SERVICE_RECEIVED forwarded_request=exact-match");
            stream.write_all(config::RESPONSE)?;
            let _ = stream.shutdown();
            Ok(())
        })();
        if let Err(error) = result {
            eprintln!("SERVICE_REJECT {error}");
        }
    }
    Ok(())
}
