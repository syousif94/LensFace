//! Answers Bonjour questions the way a face does, from this computer, to check the responder against
//! real browsers:
//!
//!   cargo run -p face-sim --bin mdns-demo -- 192.168.1.23      (this computer's address)
//!   dns-sd -B _lensface._tcp        and        dns-sd -L LensFace-DEMO _lensface._tcp

use face_core::mdns::{self, Info};
use socket2::{Domain, Protocol, Socket, Type};
use std::net::{Ipv4Addr, SocketAddrV4};

fn main() -> std::io::Result<()> {
    let ip: Ipv4Addr = std::env::args().nth(1).and_then(|a| a.parse().ok()).expect("give this computer's IPv4 address");
    let info = Info {
        instance: "LensFace-DEMO".into(),
        host: "lensface-demo".into(),
        ip,
        port: 80,
        txt: vec!["id=000000000000".into(), "v=demo".into(), "paired=0".into(), format!("ip={ip}")],
    };
    let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    sock.set_reuse_address(true)?;
    sock.set_reuse_port(true)?;
    sock.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, mdns::PORT).into())?;
    sock.join_multicast_v4(&mdns::GROUP, &ip)?;
    sock.set_multicast_if_v4(&ip)?;
    let sock: std::net::UdpSocket = sock.into();
    let to = SocketAddrV4::new(mdns::GROUP, mdns::PORT);
    sock.send_to(&mdns::announce(&info), to)?;
    let mut buf = [0u8; 1500];
    loop {
        let (n, from) = sock.recv_from(&mut buf)?;
        if let Some(reply) = mdns::answer(&buf[..n], &info) {
            println!("answered {from} with {} bytes", reply.len());
            sock.send_to(&reply, to)?;
        }
    }
}
