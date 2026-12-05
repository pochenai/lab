use super::tls;
use anyhow::{anyhow, Context, Result};
use boring::ssl::SslContextBuilder;
use bytes::{Bytes, BytesMut};
use std::{
    io::{self, Read, Write},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::mpsc;
use tokio_quiche::{
    http3::driver::{InboundFrame, InboundFrameStream, OutboundFrame, OutboundFrameSender},
    quic::ConnectionHook,
    settings::{CertificateKind, ConnectionParams, Hooks, QuicSettings, TlsCertificatePaths},
};

// The hook is called once per socket. It avoids tokio-quiche's file-key API.
struct TlsHook(Mutex<Option<SslContextBuilder>>);
impl ConnectionHook for TlsHook {
    fn create_custom_ssl_context_builder(
        &self,
        _: TlsCertificatePaths<'_>,
    ) -> Option<SslContextBuilder> {
        self.0.lock().expect("TLS hook mutex").take()
    }
}

pub(crate) fn params(server: bool) -> Result<ConnectionParams<'static>> {
    let builder = tls::builder(if server { "GATEWAY" } else { "CLIENT" }, server)?;
    let paths = TlsCertificatePaths {
        cert: "unused-env-certificate",
        private_key: "unused-env-key",
        kind: CertificateKind::X509,
    };
    let hooks = Hooks {
        connection_hook: Some(Arc::new(TlsHook(Mutex::new(Some(builder))))),
    };
    let mut settings = QuicSettings::default();
    // Verification is configured by the custom context. Setting this flag true
    // makes quiche replace PEER|FAIL_IF_NO_PEER_CERT with PEER alone.
    settings.verify_peer = false;
    settings.enable_early_data = false;
    settings.max_idle_timeout = Some(Duration::from_secs(8));
    settings.handshake_timeout = Some(Duration::from_secs(5));
    Ok(if server {
        ConnectionParams::new_server(settings, paths, hooks)
    } else {
        ConnectionParams::new_client(settings, Some(paths), hooks)
    })
}

// CONNECT DATA carries genuine inner TLS records, independently of QUIC TLS.
pub(crate) struct Tunnel {
    recv: InboundFrameStream,
    send: mpsc::Sender<OutboundFrame>,
    pending: BytesMut,
    fin: bool,
}
impl Tunnel {
    pub(crate) fn new(recv: InboundFrameStream, send: OutboundFrameSender) -> Result<Self> {
        Ok(Self {
            recv,
            send: send.get_ref().context("CONNECT sender closed")?.clone(),
            pending: BytesMut::new(),
            fin: false,
        })
    }
    pub(crate) fn finish(&self) -> Result<()> {
        self.send
            .blocking_send(OutboundFrame::Body(Bytes::new(), true))
            .map_err(|_| anyhow!("CONNECT closed"))
    }
}
impl Read for Tunnel {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        while self.pending.is_empty() && !self.fin {
            match self.recv.blocking_recv() {
                Some(InboundFrame::Body(data, fin)) => {
                    self.pending = data;
                    self.fin = fin;
                }
                None => self.fin = true,
                _ => return Err(io::Error::other("unexpected datagram")),
            }
        }
        let n = out.len().min(self.pending.len());
        out[..n].copy_from_slice(&self.pending.split_to(n));
        Ok(n)
    }
}
impl Write for Tunnel {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.send
            .blocking_send(OutboundFrame::Body(Bytes::copy_from_slice(data), false))
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "CONNECT closed"))?;
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
