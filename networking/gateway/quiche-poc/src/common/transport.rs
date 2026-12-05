use super::tls;
use crate::settings;
use anyhow::{bail, ensure, Result};
use boring::ssl::SslContextBuilder;
use std::{
    collections::VecDeque,
    io::{self, Read, Write},
    net::UdpSocket,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
    time::{Duration, Instant},
};

// A blocking byte stream backed by an HTTP/3 CONNECT body in each direction.
pub(crate) struct Tunnel {
    tx: mpsc::SyncSender<Vec<u8>>,
    rx: mpsc::Receiver<Vec<u8>>,
    pending: VecDeque<u8>,
}
impl Read for Tunnel {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.pending.is_empty() {
            match self.rx.recv_timeout(settings::TIMEOUT) {
                Ok(data) => self.pending.extend(data),
                Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(0),
                Err(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "tunnel read timeout",
                    ))
                }
            }
        }
        let n = out.len().min(self.pending.len());
        for b in &mut out[..n] {
            *b = self.pending.pop_front().unwrap();
        }
        Ok(n)
    }
}
impl Write for Tunnel {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.tx
            .send(data.to_vec())
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "tunnel closed"))?;
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
struct Endpoint {
    socket: UdpSocket,
    conn: quiche::Connection,
    h3: Option<quiche::h3::Connection>,
    from_app: mpsc::Receiver<Vec<u8>>,
    to_app: mpsc::SyncSender<Vec<u8>>,
    pending: VecDeque<u8>,
    connected: bool,
}
fn channels() -> (Tunnel, mpsc::Receiver<Vec<u8>>, mpsc::SyncSender<Vec<u8>>) {
    let (app_tx, from_app) = mpsc::sync_channel(16);
    let (to_app, app_rx) = mpsc::sync_channel(16);
    (
        Tunnel {
            tx: app_tx,
            rx: app_rx,
            pending: VecDeque::new(),
        },
        from_app,
        to_app,
    )
}
fn config(ctx: SslContextBuilder) -> Result<quiche::Config> {
    let mut c = quiche::Config::with_boring_ssl_ctx_builder(quiche::PROTOCOL_VERSION, ctx)?;
    c.set_application_protos(quiche::h3::APPLICATION_PROTOCOL)?;
    c.set_max_idle_timeout(settings::TIMEOUT.as_millis() as u64);
    c.set_initial_max_data(1_000_000);
    c.set_initial_max_stream_data_bidi_local(200_000);
    c.set_initial_max_stream_data_bidi_remote(200_000);
    c.set_initial_max_stream_data_uni(200_000);
    c.set_initial_max_streams_bidi(4);
    c.set_initial_max_streams_uni(4);
    c.set_max_recv_udp_payload_size(1350);
    c.set_max_send_udp_payload_size(1350);
    Ok(c)
}
impl Endpoint {
    fn tick(&mut self, client: bool) -> Result<()> {
        let mut packet = [0; 65536];
        loop {
            match self.socket.recv_from(&mut packet) {
                Ok((n, from)) => {
                    self.conn.recv(
                        &mut packet[..n],
                        quiche::RecvInfo {
                            from,
                            to: self.socket.local_addr()?,
                        },
                    )?;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e.into()),
            }
        }
        if self.conn.is_closed() {
            bail!("QUIC closed: {:?}", self.conn.local_error());
        }
        if self.conn.is_established() && self.h3.is_none() {
            ensure!(self.conn.peer_cert().is_some(), "peer certificate required");
            self.h3 = Some(quiche::h3::Connection::with_transport(
                &mut self.conn,
                &quiche::h3::Config::new()?,
            )?);
            if client {
                let stream = self.h3.as_mut().unwrap().send_request(
                    &mut self.conn,
                    &[
                        quiche::h3::Header::new(b":method", b"CONNECT"),
                        quiche::h3::Header::new(b":authority", settings::AUTHORITY),
                    ],
                    false,
                )?;
                ensure!(stream == 0, "unexpected CONNECT stream");
            }
        }
        if let Some(h3) = self.h3.as_mut() {
            loop {
                match h3.poll(&mut self.conn) {
                    Ok((0, quiche::h3::Event::Headers { list, .. })) => {
                        use quiche::h3::NameValue;
                        if client {
                            ensure!(
                                list.iter()
                                    .any(|h| h.name() == b":status" && h.value() == b"200"),
                                "CONNECT rejected"
                            );
                        } else {
                            ensure!(
                                list.iter()
                                    .any(|h| h.name() == b":method" && h.value() == b"CONNECT"),
                                "CONNECT required"
                            );
                            ensure!(
                                list.iter().any(|h| h.name() == b":authority"
                                    && h.value() == settings::AUTHORITY),
                                "destination denied"
                            );
                            h3.send_response(
                                &mut self.conn,
                                0,
                                &[quiche::h3::Header::new(b":status", b"200")],
                                false,
                            )?;
                        }
                        self.connected = true;
                    }
                    Ok((0, quiche::h3::Event::Data)) => loop {
                        match h3.recv_body(&mut self.conn, 0, &mut packet) {
                            Ok(n) => {
                                self.to_app.send(packet[..n].to_vec())?;
                            }
                            Err(quiche::h3::Error::Done) => break,
                            Err(e) => return Err(e.into()),
                        }
                    },
                    Ok(_) => (),
                    Err(quiche::h3::Error::Done) => break,
                    Err(e) => return Err(e.into()),
                }
            }
            if self.connected {
                while let Ok(data) = self.from_app.try_recv() {
                    self.pending.extend(data);
                }
                if !self.pending.is_empty() {
                    match h3.send_body(&mut self.conn, 0, self.pending.make_contiguous(), false) {
                        Ok(n) => {
                            self.pending.drain(..n);
                        }
                        Err(quiche::h3::Error::Done | quiche::h3::Error::StreamBlocked) => (),
                        Err(e) => return Err(e.into()),
                    }
                }
            }
        }
        if self.conn.timeout().is_some_and(|t| t.is_zero()) {
            self.conn.on_timeout();
        }
        loop {
            match self.conn.send(&mut packet) {
                Ok((n, info)) => {
                    self.socket.send_to(&packet[..n], info.to)?;
                }
                Err(quiche::Error::Done) => break,
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }
}
pub(crate) fn outer() -> Result<(
    Tunnel,
    Tunnel,
    Arc<AtomicBool>,
    thread::JoinHandle<Result<()>>,
)> {
    let mut cc = config(tls::context("CLIENT", false, "outer client")?)?;
    let mut sc = config(tls::context("GATEWAY", true, "outer gateway")?)?;
    let cs = UdpSocket::bind(settings::LOOPBACK)?;
    let ss = UdpSocket::bind(settings::LOOPBACK)?;
    cs.set_nonblocking(true)?;
    ss.set_nonblocking(true)?;
    let ca = cs.local_addr()?;
    let sa = ss.local_addr()?;
    let client_cid = quiche::ConnectionId::from_ref(&settings::CLIENT_CID);
    let server_cid = quiche::ConnectionId::from_ref(&settings::SERVER_CID);
    let client = quiche::connect(Some(settings::GATEWAY_NAME), &client_cid, ca, sa, &mut cc)?;
    let server = quiche::accept(&server_cid, None, sa, ca, &mut sc)?;
    let (ct, cr, cw) = channels();
    let (st, sr, sw) = channels();
    let mut client = Endpoint {
        socket: cs,
        conn: client,
        h3: None,
        from_app: cr,
        to_app: cw,
        pending: VecDeque::new(),
        connected: false,
    };
    let mut server = Endpoint {
        socket: ss,
        conn: server,
        h3: None,
        from_app: sr,
        to_app: sw,
        pending: VecDeque::new(),
        connected: false,
    };
    let stop = Arc::new(AtomicBool::new(false));
    let halt = stop.clone();
    let worker = thread::spawn(move || {
        let start = Instant::now();
        while !halt.load(Ordering::Relaxed) {
            client.tick(true)?;
            server.tick(false)?;
            ensure!(start.elapsed() < settings::TIMEOUT, "demo deadline reached");
            thread::sleep(Duration::from_millis(1));
        }
        Ok(())
    });
    Ok((ct, st, stop, worker))
}
