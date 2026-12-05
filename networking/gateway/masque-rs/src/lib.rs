//! Single-client CONNECT-IP PoC over quiche 0.30.1. TLS policy is supplied by the caller.
mod capsule;

use anyhow::{bail, ensure, Result};
use boring::ssl::SslContextBuilder;
use quiche::h3::{Header, NameValue};
use std::{
    collections::{HashSet, VecDeque},
    io,
    net::{Ipv4Addr, UdpSocket},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Clone)]
pub struct Config {
    pub server_name: String,
    pub authority: String,
    pub path: String,
    pub client_ip: Ipv4Addr,
    pub target_ips: Vec<Ipv4Addr>,
    pub mtu: usize,
    pub timeout: Duration,
    pub client_cid: [u8; 16],
    pub server_cid: [u8; 16],
}

/// Each channel item is one complete IPv4 packet, never application/TLS bytes.
pub struct IpTunnel {
    pub send: mpsc::SyncSender<Vec<u8>>,
    pub recv: mpsc::Receiver<Vec<u8>>,
    pub local_ip: Ipv4Addr,
    pub peer_ip: Ipv4Addr,
    pub mtu: usize,
}

pub struct Pair {
    pub client: IpTunnel,
    pub gateway: IpTunnel,
    pub stop: Arc<AtomicBool>,
    pub worker: thread::JoinHandle<Result<()>>,
}

struct Endpoint {
    socket: UdpSocket,
    conn: quiche::Connection,
    h3: Option<quiche::h3::Connection>,
    outgoing: mpsc::Receiver<Vec<u8>>,
    incoming: mpsc::SyncSender<Vec<u8>>,
    pending: VecDeque<Vec<u8>>,
    control_out: VecDeque<u8>,
    control_in: Vec<u8>,
    requested: bool,
    accepted: bool,
    assigned: bool,
    routed: HashSet<Ipv4Addr>,
    sent: usize,
    received: usize,
    client: bool,
    config: Config,
}

fn quic_config(tls: SslContextBuilder, timeout: Duration) -> Result<quiche::Config> {
    let mut config = quiche::Config::with_boring_ssl_ctx_builder(quiche::PROTOCOL_VERSION, tls)?;
    config.set_application_protos(quiche::h3::APPLICATION_PROTOCOL)?;
    config.set_max_idle_timeout(timeout.as_millis() as u64);
    config.set_initial_max_data(1_000_000);
    config.set_initial_max_stream_data_bidi_local(200_000);
    config.set_initial_max_stream_data_bidi_remote(200_000);
    config.set_initial_max_stream_data_uni(200_000);
    config.set_initial_max_streams_bidi(1);
    config.set_initial_max_streams_uni(4);
    config.enable_dgram(true, 256, 256);
    Ok(config)
}

impl Endpoint {
    fn new(
        socket: UdpSocket,
        conn: quiche::Connection,
        client: bool,
        config: Config,
    ) -> (Self, IpTunnel) {
        let (send, outgoing) = mpsc::sync_channel(256);
        let (incoming, recv) = mpsc::sync_channel(256);
        let (local_ip, peer_ip) = if client {
            (config.client_ip, config.target_ips[0])
        } else {
            (config.target_ips[0], config.client_ip)
        };
        let tunnel = IpTunnel {
            send,
            recv,
            local_ip,
            peer_ip,
            mtu: config.mtu,
        };
        (
            Self {
                socket,
                conn,
                h3: None,
                outgoing,
                incoming,
                pending: VecDeque::new(),
                control_out: VecDeque::new(),
                control_in: Vec::new(),
                requested: false,
                accepted: false,
                assigned: false,
                routed: HashSet::new(),
                sent: 0,
                received: 0,
                client,
                config,
            },
            tunnel,
        )
    }

    fn tick(&mut self) -> Result<()> {
        let mut buffer = [0; 65536];
        loop {
            match self.socket.recv_from(&mut buffer) {
                Ok((n, from)) => {
                    self.conn.recv(
                        &mut buffer[..n],
                        quiche::RecvInfo {
                            from,
                            to: self.socket.local_addr()?,
                        },
                    )?;
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) => return Err(error.into()),
            }
        }
        ensure!(
            !self.conn.is_closed(),
            "QUIC closed: {:?}",
            self.conn.local_error()
        );
        // No HTTP/3 or IP packet processing until the supplied mTLS policy succeeds.
        if self.conn.is_established() && self.h3.is_none() {
            ensure!(self.conn.peer_cert().is_some(), "peer certificate required");
            let mut config = quiche::h3::Config::new()?;
            config.enable_extended_connect(true);
            self.h3 = Some(quiche::h3::Connection::with_transport(
                &mut self.conn,
                &config,
            )?);
        }
        if let Some(h3) = self.h3.as_mut() {
            loop {
                match h3.poll(&mut self.conn) {
                    Ok((0, quiche::h3::Event::Headers { list, .. })) => {
                        let value =
                            |name: &[u8]| list.iter().find(|h| h.name() == name).map(|h| h.value());
                        ensure!(
                            value(b"capsule-protocol") == Some(&b"?1"[..]),
                            "Capsule Protocol required"
                        );
                        if self.client {
                            ensure!(
                                value(b":status") == Some(&b"200"[..]),
                                "CONNECT-IP rejected"
                            );
                        } else {
                            ensure!(
                                value(b":method") == Some(&b"CONNECT"[..])
                                    && value(b":protocol") == Some(&b"connect-ip"[..])
                                    && value(b":scheme") == Some(&b"https"[..])
                                    && value(b":authority")
                                        == Some(self.config.authority.as_bytes())
                                    && value(b":path") == Some(self.config.path.as_bytes()),
                                "CONNECT-IP target denied"
                            );
                            h3.send_response(
                                &mut self.conn,
                                0,
                                &[
                                    Header::new(b":status", b"200"),
                                    Header::new(b"capsule-protocol", b"?1"),
                                ],
                                false,
                            )?;
                            self.control_out.extend(capsule::configuration(
                                self.config.client_ip,
                                &self.config.target_ips,
                            ));
                        }
                        self.accepted = true;
                    }
                    Ok((0, quiche::h3::Event::Data)) => loop {
                        match h3.recv_body(&mut self.conn, 0, &mut buffer) {
                            Ok(n) => {
                                self.control_in.extend_from_slice(&buffer[..n]);
                                for capsule in capsule::decode(&mut self.control_in)? {
                                    match capsule {
                                        capsule::Capsule::Address(ip) => {
                                            ensure!(
                                                self.client && ip == self.config.client_ip,
                                                "unexpected assigned IP"
                                            );
                                            self.assigned = true;
                                        }
                                        capsule::Capsule::Route(ip) => {
                                            ensure!(
                                                self.client && self.config.target_ips.contains(&ip),
                                                "unexpected route"
                                            );
                                            self.routed.insert(ip);
                                        }
                                        capsule::Capsule::Unknown => (),
                                    }
                                }
                            }
                            Err(quiche::h3::Error::Done) => break,
                            Err(error) => return Err(error.into()),
                        }
                    },
                    Ok((0, quiche::h3::Event::Finished | quiche::h3::Event::Reset(_))) => {
                        bail!("CONNECT-IP stream closed")
                    }
                    Ok(_) => (),
                    Err(quiche::h3::Error::Done) => break,
                    Err(error) => return Err(error.into()),
                }
            }
            // Peer SETTINGS are only available after poll().
            if self.client
                && !self.requested
                && h3.extended_connect_enabled_by_peer()
                && h3.dgram_enabled_by_peer(&self.conn)
            {
                let id = h3.send_request(
                    &mut self.conn,
                    &[
                        Header::new(b":method", b"CONNECT"),
                        Header::new(b":protocol", b"connect-ip"),
                        Header::new(b":scheme", b"https"),
                        Header::new(b":authority", self.config.authority.as_bytes()),
                        Header::new(b":path", self.config.path.as_bytes()),
                        Header::new(b"capsule-protocol", b"?1"),
                    ],
                    false,
                )?;
                ensure!(id == 0, "PoC uses one CONNECT-IP stream");
                self.requested = true;
            }
            if self.accepted && !self.control_out.is_empty() {
                match h3.send_body(&mut self.conn, 0, self.control_out.make_contiguous(), false) {
                    Ok(n) => {
                        self.control_out.drain(..n);
                    }
                    Err(quiche::h3::Error::Done | quiche::h3::Error::StreamBlocked) => (),
                    Err(error) => return Err(error.into()),
                }
            }
        }
        if self.ready() {
            while let Ok(packet) = self.outgoing.try_recv() {
                self.pending.push_back(packet);
            }
            while let Some(packet) = self.pending.front() {
                self.validate(packet, self.client)?;
                let mut datagram = vec![0, 0]; // Quarter Stream ID 0, Context ID 0.
                datagram.extend_from_slice(packet);
                match self.conn.dgram_send(&datagram) {
                    Ok(()) => {
                        self.pending.pop_front();
                        self.sent += 1;
                    }
                    Err(quiche::Error::Done) => break,
                    Err(error) => return Err(error.into()),
                }
            }
            loop {
                match self.conn.dgram_recv(&mut buffer) {
                    Ok(n) => {
                        let mut reader = octets::Octets::with_slice(&buffer[..n]);
                        let stream = reader.get_varint()?;
                        let context = reader.get_varint()?;
                        if stream != 0 || context != 0 {
                            continue;
                        }
                        let packet = &buffer[reader.off()..n];
                        self.validate(packet, !self.client)?;
                        // Delivery is best effort; a full local queue behaves like IP packet loss.
                        let _ = self.incoming.try_send(packet.to_vec());
                        self.received += 1;
                    }
                    Err(quiche::Error::Done) => break,
                    Err(error) => return Err(error.into()),
                }
            }
        }
        if self.conn.timeout().is_some_and(|t| t.is_zero()) {
            self.conn.on_timeout();
        }
        loop {
            match self.conn.send(&mut buffer) {
                Ok((n, info)) => {
                    self.socket.send_to(&buffer[..n], info.to)?;
                }
                Err(quiche::Error::Done) => break,
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }

    fn ready(&self) -> bool {
        self.accepted
            && (!self.client
                || (self.assigned && self.routed.len() == self.config.target_ips.len()))
    }

    fn validate(&self, packet: &[u8], from_client: bool) -> Result<()> {
        ensure!(
            packet.len() >= 40
                && packet.len() <= self.config.mtu
                && packet[0] >> 4 == 4
                && packet[9] == 6
                && packet[8] > 0,
            "only bounded IPv4 TCP packets are supported"
        );
        let header = usize::from(packet[0] & 15) * 4;
        ensure!(
            header >= 20
                && header + 20 <= packet.len()
                && usize::from(u16::from_be_bytes([packet[2], packet[3]])) == packet.len()
                && u16::from_be_bytes([packet[6], packet[7]]) & 0x3fff == 0,
            "invalid or fragmented IP packet"
        );
        let src = Ipv4Addr::new(packet[12], packet[13], packet[14], packet[15]);
        let dst = Ipv4Addr::new(packet[16], packet[17], packet[18], packet[19]);
        let (client, target) = if from_client { (src, dst) } else { (dst, src) };
        ensure!(
            client == self.config.client_ip && self.config.target_ips.contains(&target),
            "IP address outside tunnel assignment/routes"
        );
        Ok(())
    }
}

/// Runs both ends over real loopback UDP sockets for the single-process PoC.
/// Callers must supply CA-verifying mTLS contexts. Returns only after address/route negotiation.
pub fn pair(
    client_tls: SslContextBuilder,
    gateway_tls: SslContextBuilder,
    config: Config,
) -> Result<Pair> {
    ensure!(
        (576..=1100).contains(&config.mtu),
        "IPv4 PoC MTU must fit QUIC's initial datagram budget"
    );
    ensure!(
        !config.target_ips.is_empty()
            && config.target_ips.iter().collect::<HashSet<_>>().len() == config.target_ips.len(),
        "at least one unique target route required"
    );
    let mut client_config = quic_config(client_tls, config.timeout)?;
    let mut server_config = quic_config(gateway_tls, config.timeout)?;
    let cs = UdpSocket::bind("127.0.0.1:0")?;
    let ss = UdpSocket::bind("127.0.0.1:0")?;
    cs.set_nonblocking(true)?;
    ss.set_nonblocking(true)?;
    let client = quiche::connect(
        Some(&config.server_name),
        &quiche::ConnectionId::from_ref(&config.client_cid),
        cs.local_addr()?,
        ss.local_addr()?,
        &mut client_config,
    )?;
    let server = quiche::accept(
        &quiche::ConnectionId::from_ref(&config.server_cid),
        None,
        ss.local_addr()?,
        cs.local_addr()?,
        &mut server_config,
    )?;
    let (mut client, client_ip) = Endpoint::new(cs, client, true, config.clone());
    let (mut server, server_ip) = Endpoint::new(ss, server, false, config.clone());
    let stop = Arc::new(AtomicBool::new(false));
    let halt = stop.clone();
    let (ready, wait) = mpsc::sync_channel(1);
    let worker = thread::spawn(move || {
        let result = (|| -> Result<()> {
            let start = Instant::now();
            let mut notified = false;
            while !halt.load(Ordering::Relaxed) {
                client.tick()?;
                server.tick()?;
                if !notified && client.ready() && server.ready() {
                    println!(
                        "CONNECT-IP ready: ADDRESS_ASSIGN {}/32, ROUTE_ADVERTISEMENT {:?} TCP",
                        config.client_ip, config.target_ips
                    );
                    ready.send(Ok(()))?;
                    notified = true;
                }
                ensure!(
                    start.elapsed() < config.timeout,
                    "CONNECT-IP demo deadline reached"
                );
                thread::sleep(Duration::from_millis(1));
            }
            ensure!(
                client.sent > 0 && client.received > 0 && server.sent > 0 && server.received > 0,
                "no bidirectional IP datagrams exchanged"
            );
            println!(
                "CONNECT-IP DATAGRAM packets: client tx={} rx={}, gateway tx={} rx={}",
                client.sent, client.received, server.sent, server.received
            );
            Ok(())
        })();
        if let Err(ref error) = result {
            let _ = ready.try_send(Err(error.to_string()));
        }
        result
    });
    match wait.recv_timeout(config.timeout) {
        Ok(Ok(())) => Ok(Pair {
            client: client_ip,
            gateway: server_ip,
            stop,
            worker,
        }),
        outcome => {
            stop.store(true, Ordering::Relaxed);
            let _ = worker.join();
            bail!("CONNECT-IP setup failed: {outcome:?}")
        }
    }
}
