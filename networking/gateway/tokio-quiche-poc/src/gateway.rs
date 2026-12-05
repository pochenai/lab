use crate::{
    common::{
        http, tls,
        transport::{params, Tunnel},
    },
    config,
};
use anyhow::{anyhow, ensure, Result};
use boring::ssl::{Ssl, SslStream};
use futures_util::{SinkExt, StreamExt};
use std::{io::Write, net::TcpStream, time::Duration};
use tokio_quiche::{
    http3::{
        driver::{H3Event, IncomingH3Headers, OutboundFrame, ServerH3Event},
        settings::Http3Settings,
    },
    metrics::DefaultMetrics,
    quiche::h3::{Header, NameValue},
    ServerH3Driver,
};

fn inspect_and_forward(tunnel: Tunnel) -> Result<()> {
    let ctx = tls::builder("GATEWAY", true)?.build();
    let mut downstream = SslStream::new(Ssl::new(&ctx)?, tunnel)?;
    downstream.accept()?;
    tls::verify(downstream.ssl())?;
    let request = http::read(&mut downstream)?;
    http::inspect(&request)?;
    let tcp = TcpStream::connect(config::SERVICE)?;
    tcp.set_read_timeout(Some(Duration::from_secs(5)))?;
    tcp.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut upstream = SslStream::new(tls::client_ssl("GATEWAY", config::SERVICE_NAME)?, tcp)?;
    upstream.connect()?;
    tls::verify(upstream.ssl())?;
    upstream.write_all(&request)?;
    let response = http::read(&mut upstream)?;
    downstream.write_all(&response)?;
    let _ = downstream.shutdown();
    downstream.get_ref().finish()?;
    Ok(())
}

pub async fn run() -> Result<()> {
    let socket = tokio::net::UdpSocket::bind(config::GATEWAY).await?;
    let mut listeners = tokio_quiche::listen([socket], params(true)?, DefaultMetrics)
        .map_err(|error| anyhow!("listen: {error}"))?;
    eprintln!("GATEWAY_READY {}", config::GATEWAY);
    while let Some(connection) = listeners[0].next().await {
        let (driver, mut controller) = ServerH3Driver::new(Http3Settings::default());
        connection
            .map_err(|error| anyhow!("accept: {error}"))?
            .start(driver);
        tokio::spawn(async move {
            while let Some(event) = controller.event_receiver_mut().recv().await {
                let incoming = match event {
                    ServerH3Event::Headers {
                        incoming_headers, ..
                    } => incoming_headers,
                    ServerH3Event::Core(H3Event::IncomingHeaders(incoming)) => incoming,
                    _ => continue,
                };
                if let Err(error) = serve_connect(incoming).await {
                    eprintln!("GATEWAY_REJECT {error}");
                }
            }
        });
    }
    Ok(())
}

async fn serve_connect(mut incoming: IncomingH3Headers) -> Result<()> {
    let value = |name: &[u8]| {
        incoming
            .headers
            .iter()
            .find(|h| h.name() == name)
            .map(|h| h.value())
    };
    let allowed = value(b":method") == Some(&b"CONNECT"[..])
        && value(b":authority") == Some(config::AUTHORITY);
    incoming
        .send
        .send(OutboundFrame::Headers(
            vec![Header::new(
                b":status",
                if allowed { b"200" } else { b"403" },
            )],
            None,
        ))
        .await?;
    ensure!(allowed, "CONNECT target denied");
    let tunnel = Tunnel::new(incoming.recv, incoming.send)?;
    tokio::task::spawn_blocking(move || inspect_and_forward(tunnel)).await??;
    Ok(())
}
