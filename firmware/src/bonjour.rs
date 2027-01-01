//! Says on the network that a face is here, so LensFlash on a Mac finds it without an address being
//! typed (`face_core::mdns` has what is said). It runs while the face is on the saved network.

use crate::state::Shared;
use esp_idf_svc::sys::{ip4_addr_t, IPPROTO_IP, IP_MULTICAST_IF};
use face_core::mdns::{self, Info};
use log::{info, warn};
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::os::fd::AsRawFd;
use std::sync::Arc;
use std::time::{Duration, Instant};

extern "C" {
    /// What `setsockopt` is on this chip; std's sockets are lwIP's.
    fn lwip_setsockopt(s: i32, level: i32, name: i32, value: *const core::ffi::c_void, len: u32) -> i32;
}

/// Said again this often, for listeners that joined since.
const REPEAT: Duration = Duration::from_secs(120);

fn info_of(shared: &Shared) -> Option<Info> {
    let (ip, name) = {
        let n = shared.net.lock().unwrap();
        (n.sta_ip.as_ref()?.parse::<Ipv4Addr>().ok()?, n.ap_ssid.clone())
    };
    let paired = shared.mac().is_some();
    Some(Info {
        host: name.to_ascii_lowercase(),
        instance: name,
        ip,
        port: 80,
        txt: vec![format!("id={}", shared.id), concat!("v=", env!("CARGO_PKG_VERSION")).into(), format!("paired={}", paired as u8), format!("ip={ip}")],
    })
}

fn open(ip: Ipv4Addr) -> std::io::Result<UdpSocket> {
    let sock = UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, mdns::PORT))?;
    sock.join_multicast_v4(&mdns::GROUP, &ip)?;
    // out through the saved network, not the setup hotspot
    let addr = ip4_addr_t { addr: u32::from_ne_bytes(ip.octets()) };
    unsafe { lwip_setsockopt(sock.as_raw_fd(), IPPROTO_IP as _, IP_MULTICAST_IF as _, (&addr as *const ip4_addr_t).cast(), size_of::<ip4_addr_t>() as _) };
    sock.set_read_timeout(Some(Duration::from_secs(2)))?;
    Ok(sock)
}

fn serve(shared: &Shared) -> std::io::Result<()> {
    let Some(mut said) = info_of(shared) else { return Ok(()) };
    let sock = open(said.ip)?;
    let everyone = SocketAddrV4::new(mdns::GROUP, mdns::PORT);
    let mut at = Instant::now();
    sock.send_to(&mdns::announce(&said), everyone)?;
    info!("bonjour: {} at {}", said.instance, said.ip);
    let mut buf = [0u8; 1500];
    loop {
        if let Ok((n, _)) = sock.recv_from(&mut buf) {
            if let Some(reply) = mdns::answer(&buf[..n], &said) {
                let _ = sock.send_to(&reply, everyone);
            }
        }
        match info_of(shared) {
            // offline, or on another address: start again
            None => return Ok(()),
            Some(now) if now.ip != said.ip => return Ok(()),
            Some(now) => {
                if now != said || at.elapsed() >= REPEAT {
                    said = now;
                    at = Instant::now();
                    let _ = sock.send_to(&mdns::announce(&said), everyone);
                }
            }
        }
    }
}

pub fn spawn(shared: Arc<Shared>) -> anyhow::Result<()> {
    crate::spawn_psram("bonjour", 12 * 1024, move || loop {
        if let Err(e) = serve(&shared) {
            warn!("bonjour: {e}");
        }
        std::thread::sleep(Duration::from_secs(3));
    })
}
