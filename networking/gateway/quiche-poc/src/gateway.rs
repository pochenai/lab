use crate::{
    common::{http, netstack::TcpStream, tls},
    settings,
};
use anyhow::{ensure, Result};
use std::{
    io::Write,
    net::{SocketAddr, TcpStream as HostTcpStream},
};

pub fn run(tunnel: TcpStream, service_addr: SocketAddr) -> Result<()> {
    let mut inner = tls::accept(tunnel, "GATEWAY", settings::CLIENT_NAME)?;
    let request = http::read(&mut inner)?;
    ensure!(
        request == settings::REQUEST,
        "unexpected inner HTTP request"
    );
    println!(
        "GATEWAY decrypted inner HTTPS: {}",
        std::str::from_utf8(&request)?
    );
    let tcp = HostTcpStream::connect_timeout(&service_addr, settings::TIMEOUT)?;
    tcp.set_read_timeout(Some(settings::TIMEOUT))?;
    let mut upstream = tls::connect(tcp, "GATEWAY", settings::SERVICE_NAME)?;
    upstream.write_all(&request)?;
    let response = http::read(&mut upstream)?;
    inner.write_all(&response)?;
    Ok(())
}

// Decide by destination IP before handing any packet to a TCP endpoint.
pub fn packets(
    tunnel: masque_rs::IpTunnel,
    mut tun: std::fs::File,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> (masque_rs::IpTunnel, std::thread::JoinHandle<Result<()>>) {
    use smoltcp::wire::Ipv4Packet;
    use std::{
        io::{self, Read},
        sync::atomic::Ordering,
        thread,
        time::{Duration, Instant},
    };
    let (inspect, router) = crate::common::ip::link(settings::INSPECT_IP, true);
    let worker = thread::spawn(move || {
        let start = Instant::now();
        let mut buffer = [0; 65536];
        let mut forwarded = [0; 2];
        while !stop.load(Ordering::Relaxed) {
            while let Ok(packet) = tunnel.recv.try_recv() {
                let target = Ipv4Packet::new_checked(&packet)?.dst_addr();
                if target == settings::INSPECT_IP {
                    let _ = router.send.try_send(packet);
                } else {
                    ensure!(target == settings::DIRECT_IP, "unknown target IP");
                    // Inject a full packet. Linux routes it over veth; no TCP accept/connect.
                    match tun.write(&packet) {
                        Ok(n) => {
                            ensure!(n == packet.len(), "short TUN write");
                            forwarded[0] += 1;
                        }
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => (),
                        Err(e) => return Err(e.into()),
                    }
                }
            }
            loop {
                match tun.read(&mut buffer) {
                    Ok(n) => {
                        let _ = tunnel.send.try_send(buffer[..n].to_vec());
                        forwarded[1] += 1;
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) => return Err(e.into()),
                }
            }
            while let Ok(packet) = router.recv.try_recv() {
                let _ = tunnel.send.try_send(packet);
            }
            ensure!(
                start.elapsed() < settings::TIMEOUT,
                "Gateway IP router deadline reached"
            );
            thread::sleep(Duration::from_millis(1));
        }
        ensure!(
            forwarded.iter().all(|n| *n > 0),
            "no bidirectional TUN traffic"
        );
        println!("GATEWAY L3 TUN packets: to-service={}, to-client={} (kernel IP forwarding, no TCP/TLS endpoint)", forwarded[0], forwarded[1]);
        Ok(())
    });
    (inspect, worker)
}
