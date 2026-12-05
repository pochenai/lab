// Client-side multiplexing of complete IP packets; no gateway TCP logic here.
use crate::settings;
use anyhow::{ensure, Result};
use masque_rs::IpTunnel;
use smoltcp::wire::Ipv4Packet;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
    time::{Duration, Instant},
};

pub fn link(target: std::net::Ipv4Addr, server: bool) -> (IpTunnel, IpTunnel) {
    let (a_send, b_recv) = mpsc::sync_channel(256);
    let (b_send, a_recv) = mpsc::sync_channel(256);
    let a = IpTunnel {
        send: a_send,
        recv: a_recv,
        local_ip: settings::CLIENT_IP,
        peer_ip: target,
        mtu: settings::IP_MTU,
    };
    let b = IpTunnel {
        send: b_send,
        recv: b_recv,
        local_ip: target,
        peer_ip: settings::CLIENT_IP,
        mtu: settings::IP_MTU,
    };
    if server {
        (b, a)
    } else {
        (a, b)
    }
}

pub fn client(
    tunnel: IpTunnel,
    stop: Arc<AtomicBool>,
) -> ([IpTunnel; 2], thread::JoinHandle<Result<()>>) {
    let mut links = Vec::new();
    let endpoints = settings::TARGET_IPS.map(|target| {
        let (endpoint, router) = link(target, false);
        links.push(router);
        endpoint
    });
    let worker = thread::spawn(move || {
        let start = Instant::now();
        while !stop.load(Ordering::Relaxed) {
            while let Ok(packet) = tunnel.recv.try_recv() {
                let target = Ipv4Packet::new_checked(&packet)?.src_addr();
                let index = settings::TARGET_IPS
                    .iter()
                    .position(|ip| *ip == target)
                    .ok_or_else(|| anyhow::anyhow!("no client route for {target}"))?;
                let _ = links[index].send.try_send(packet);
            }
            for link in &links {
                while let Ok(packet) = link.recv.try_recv() {
                    let _ = tunnel.send.try_send(packet);
                }
            }
            ensure!(
                start.elapsed() < settings::TIMEOUT,
                "client IP router deadline reached"
            );
            thread::sleep(Duration::from_millis(1));
        }
        Ok(())
    });
    (endpoints, worker)
}
