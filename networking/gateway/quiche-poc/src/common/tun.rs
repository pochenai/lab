// Linux-only demo topology: isolated Gateway netns -> TUN -> veth -> Service netns.
use crate::{service, settings};
use anyhow::{ensure, Context, Result};
use std::{
    fs::{self, File, OpenOptions},
    net::TcpListener,
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    process::Command,
    sync::mpsc,
    thread,
};

pub fn ip(args: &[&str]) -> Result<()> {
    let output = Command::new("/usr/sbin/ip").args(args).output()?;
    ensure!(
        output.status.success(),
        "ip {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

pub fn isolated() -> Result<()> {
    ensure!(
        fs::metadata("/proc/thread-self/ns/net")?.ino() != fs::metadata("/proc/1/ns/net")?.ino(),
        "run in an isolated network namespace: sudo unshare --net <binary>"
    );
    ip(&["link", "set", "lo", "up"])
}

pub fn start() -> Result<(File, thread::JoinHandle<Result<()>>)> {
    isolated()?;
    let tun = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NONBLOCK)
        .open("/dev/net/tun")?;
    // SAFETY: zero is a valid ifreq representation; ioctl receives its full mutable buffer.
    let mut request: libc::ifreq = unsafe { std::mem::zeroed() };
    for (slot, byte) in request.ifr_name.iter_mut().zip(settings::TUN_NAME.bytes()) {
        *slot = byte as libc::c_char;
    }
    request.ifr_ifru.ifru_flags = (libc::IFF_TUN | libc::IFF_NO_PI) as libc::c_short;
    ensure!(
        unsafe { libc::ioctl(tun.as_raw_fd(), libc::TUNSETIFF, &mut request) } == 0,
        "create TUN (CAP_NET_ADMIN required): {}",
        std::io::Error::last_os_error()
    );
    ip(&[
        "link",
        "set",
        settings::TUN_NAME,
        "mtu",
        &settings::IP_MTU.to_string(),
        "up",
    ])?;
    ip(&[
        "route",
        "add",
        &format!("{}/32", settings::CLIENT_IP),
        "dev",
        settings::TUN_NAME,
    ])?;
    fs::write("/proc/sys/net/ipv4/ip_forward", "1")?;
    // Demo links use static routes, not source validation or NAT.
    for name in ["all", "default", settings::TUN_NAME] {
        fs::write(format!("/proc/sys/net/ipv4/conf/{name}/rp_filter"), "0")?;
    }
    ip(&[
        "link",
        "add",
        settings::GATEWAY_LINK,
        "type",
        "veth",
        "peer",
        "name",
        settings::SERVICE_LINK,
    ])?;
    let (tid_send, tid_recv) = mpsc::sync_channel(1);
    let (go, wait) = mpsc::sync_channel(1);
    let (ready, started) = mpsc::sync_channel(1);
    let service = thread::spawn(move || {
        let result = (|| -> Result<()> {
            // SAFETY: changes only this new thread's network namespace, before it opens sockets.
            ensure!(
                unsafe { libc::unshare(libc::CLONE_NEWNET) } == 0,
                "create Service network namespace: {}",
                std::io::Error::last_os_error()
            );
            tid_send.send(unsafe { libc::syscall(libc::SYS_gettid) }.to_string())?;
            wait.recv_timeout(settings::TIMEOUT)?;
            ip(&["link", "set", "lo", "up"])?;
            ip(&[
                "addr",
                "add",
                settings::SERVICE_LINK_IP,
                "dev",
                settings::SERVICE_LINK,
            ])?;
            ip(&[
                "link",
                "set",
                settings::SERVICE_LINK,
                "mtu",
                &settings::IP_MTU.to_string(),
                "up",
            ])?;
            ip(&[
                "route",
                "add",
                &format!("{}/32", settings::CLIENT_IP),
                "via",
                settings::SERVICE_ROUTE_GATEWAY,
            ])?;
            let direct = TcpListener::bind((settings::DIRECT_IP, settings::HTTPS_PORT))?;
            let backend = TcpListener::bind((settings::DIRECT_IP, settings::BACKEND_PORT))?;
            ready.send(Ok(()))?;
            let backend =
                thread::spawn(move || service::run(backend, settings::GATEWAY_NAME, "L7 backend"));
            service::run(direct, settings::CLIENT_NAME, "L3 end-to-end")?;
            backend.join().unwrap()?;
            Ok(())
        })();
        if let Err(error) = &result {
            let _ = ready.try_send(Err(error.to_string()));
        }
        result
    });
    let tid = tid_recv
        .recv_timeout(settings::TIMEOUT)
        .context("Service namespace startup")?;
    ip(&["link", "set", settings::SERVICE_LINK, "netns", &tid])?;
    ip(&[
        "addr",
        "add",
        settings::GATEWAY_LINK_IP,
        "dev",
        settings::GATEWAY_LINK,
    ])?;
    ip(&[
        "link",
        "set",
        settings::GATEWAY_LINK,
        "mtu",
        &settings::IP_MTU.to_string(),
        "up",
    ])?;
    go.send(())?;
    started
        .recv_timeout(settings::TIMEOUT)?
        .map_err(anyhow::Error::msg)?;
    println!("NETWORK Gateway TUN + kernel IP forwarding -> veth -> isolated Service (no NAT)");
    Ok((tun, service))
}
