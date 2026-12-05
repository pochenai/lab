// TCP endpoints for Client, Service, and the Gateway inspection branch only.
// This endpoint adapter is unprivileged; the L3 router separately uses a real TUN.
use crate::settings;
use anyhow::{ensure, Result};
use masque_rs::IpTunnel;
use smoltcp::{
    iface::{Config, Interface, SocketSet},
    phy::{Device, DeviceCapabilities, Medium, RxToken, TxToken},
    socket::tcp,
    time::Instant,
    wire::{HardwareAddress, IpAddress, IpCidr},
};
use std::{
    collections::VecDeque,
    io::{self, Read, Write},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
    time::{Duration, Instant as Clock},
};

pub struct TcpStream {
    send: mpsc::SyncSender<Vec<u8>>,
    recv: mpsc::Receiver<Vec<u8>>,
    pending: VecDeque<u8>,
}
impl Read for TcpStream {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        if self.pending.is_empty() {
            match self.recv.recv_timeout(settings::TIMEOUT) {
                Ok(bytes) => self.pending.extend(bytes),
                Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(0),
                Err(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "IP/TCP stream timeout",
                    ))
                }
            }
        }
        let count = out.len().min(self.pending.len());
        for byte in &mut out[..count] {
            *byte = self.pending.pop_front().unwrap();
        }
        Ok(count)
    }
}
impl Write for TcpStream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.send
            .send(bytes.to_vec())
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "TCP stack closed"))?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct IpDevice(IpTunnel);
struct Rx(Vec<u8>);
struct Tx<'a>(&'a mpsc::SyncSender<Vec<u8>>);
impl RxToken for Rx {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, f: F) -> R {
        f(&self.0)
    }
}
impl TxToken for Tx<'_> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, f: F) -> R {
        let mut packet = vec![0; len];
        let result = f(&mut packet);
        // Like a real IP link, a full datagram queue can drop packets; TCP recovers.
        let _ = self.0.try_send(packet);
        result
    }
}
impl Device for IpDevice {
    type RxToken<'a> = Rx;
    type TxToken<'a> = Tx<'a>;
    fn receive(&mut self, _: Instant) -> Option<(Rx, Tx<'_>)> {
        self.0
            .recv
            .try_recv()
            .ok()
            .map(|packet| (Rx(packet), Tx(&self.0.send)))
    }
    fn transmit(&mut self, _: Instant) -> Option<Tx<'_>> {
        Some(Tx(&self.0.send))
    }
    fn capabilities(&self) -> DeviceCapabilities {
        let mut caps = DeviceCapabilities::default();
        caps.medium = Medium::Ip;
        caps.max_transmission_unit = self.0.mtu;
        caps.max_burst_size = Some(1);
        caps
    }
}

pub fn open(
    link: IpTunnel,
    server: bool,
    stop: Arc<AtomicBool>,
    label: &'static str,
) -> Result<(TcpStream, thread::JoinHandle<Result<()>>)> {
    let (send, outgoing) = mpsc::sync_channel::<Vec<u8>>(16);
    let (incoming, recv) = mpsc::sync_channel(16);
    let stream = TcpStream {
        send,
        recv,
        pending: VecDeque::new(),
    };
    let worker = thread::spawn(move || {
        let start = Clock::now();
        let local = IpAddress::Ipv4(link.local_ip);
        let peer = IpAddress::Ipv4(link.peer_ip);
        let mut device = IpDevice(link);
        let mut iface =
            Interface::new(Config::new(HardwareAddress::Ip), &mut device, Instant::ZERO);
        iface.update_ip_addrs(|addresses| addresses.push(IpCidr::new(local, 32)).unwrap());
        iface
            .routes_mut()
            .add_default_ipv4_route(device.0.peer_ip)
            .unwrap();
        let mut socket = tcp::Socket::new(
            tcp::SocketBuffer::new(vec![0; settings::TCP_BUFFER]),
            tcp::SocketBuffer::new(vec![0; settings::TCP_BUFFER]),
        );
        socket.set_ack_delay(None);
        socket.set_nagle_enabled(false);
        if server {
            socket.listen(settings::HTTPS_PORT)?;
        } else {
            socket.connect(
                iface.context(),
                (peer, settings::HTTPS_PORT),
                (local, settings::CLIENT_PORT),
            )?;
        }
        let mut sockets = SocketSet::new(Vec::new());
        let handle = sockets.add(socket);
        let mut pending = VecDeque::<u8>::new();
        let mut connected = false;
        while !stop.load(Ordering::Relaxed) {
            let now = Instant::from_millis(start.elapsed().as_millis() as i64);
            iface.poll(now, &mut device, &mut sockets);
            let socket = sockets.get_mut::<tcp::Socket>(handle);
            if !connected && socket.state() == tcp::State::Established {
                println!(
                    "IPv4 TCP {} established: local={:?}, peer={:?}",
                    label,
                    socket.local_endpoint(),
                    socket.remote_endpoint()
                );
                connected = true;
            }
            while let Ok(bytes) = outgoing.try_recv() {
                pending.extend(bytes);
            }
            if socket.can_send() && !pending.is_empty() {
                let count = socket.send_slice(pending.make_contiguous())?;
                pending.drain(..count);
            }
            while socket.can_recv() {
                let mut bytes = vec![0; 4096];
                let count = socket.recv_slice(&mut bytes)?;
                bytes.truncate(count);
                if incoming.send(bytes).is_err() {
                    return Ok(());
                }
            }
            ensure!(
                start.elapsed() < settings::TIMEOUT,
                "TCP stack demo deadline reached"
            );
            thread::sleep(Duration::from_millis(1));
        }
        Ok(())
    });
    Ok((stream, worker))
}
