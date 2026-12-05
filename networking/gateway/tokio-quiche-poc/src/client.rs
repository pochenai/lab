use crate::{
    common::{
        http, tls,
        transport::{params, Tunnel},
    },
    config,
};
use anyhow::{anyhow, ensure, Result};
use boring::ssl::SslStream;
use std::io::Write;
use tokio::sync::oneshot;
use tokio_quiche::{
    http3::{
        driver::{ClientH3Event, H3Event, NewClientRequest},
        settings::Http3Settings,
    },
    quic::connect_with_config,
    quiche::h3::{Header, NameValue},
    ClientH3Driver,
};

fn business_client(tunnel: Tunnel) -> Result<()> {
    let mut stream = SslStream::new(tls::client_ssl("CLIENT", config::BUSINESS_NAME)?, tunnel)?;
    stream.connect()?;
    tls::verify(stream.ssl())?;
    stream.write_all(config::REQUEST)?;
    let response = http::read(&mut stream)?;
    ensure!(response == config::RESPONSE, "unexpected service response");
    eprintln!("CLIENT_OK status=200 body=hello");
    let _ = stream.shutdown();
    stream.get_ref().finish()?;
    Ok(())
}

pub async fn run() -> Result<()> {
    let socket = tokio::net::UdpSocket::bind("127.0.0.1:0").await?;
    socket.connect(config::GATEWAY).await?;
    let (driver, mut controller) = ClientH3Driver::new(Http3Settings::default());
    let _connection = connect_with_config(
        socket.try_into()?,
        Some(config::GATEWAY_NAME),
        &params(false)?,
        driver,
    )
    .await
    .map_err(|error| anyhow!("QUIC handshake: {error}"))?;
    let (tx, _rx) = oneshot::channel();
    controller
        .request_sender()
        .send(NewClientRequest {
            request_id: 0,
            headers: vec![
                Header::new(b":method", b"CONNECT"),
                Header::new(b":authority", config::AUTHORITY),
            ],
            body_writer: Some(tx),
        })
        .map_err(|_| anyhow!("request channel closed"))?;
    while let Some(event) = controller.event_receiver_mut().recv().await {
        if let ClientH3Event::Core(H3Event::IncomingHeaders(incoming)) = event {
            ensure!(
                incoming
                    .headers
                    .iter()
                    .any(|h| h.name() == b":status" && h.value() == b"200"),
                "CONNECT denied"
            );
            let tunnel = Tunnel::new(incoming.recv, incoming.send)?;
            // Keep the controller alive while the driver transports nested TLS.
            tokio::task::spawn_blocking(move || business_client(tunnel)).await??;
            return Ok(());
        }
    }
    anyhow::bail!("connection closed before CONNECT response")
}
