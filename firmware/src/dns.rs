//! Captive-portal DNS: answers every A query with the hotspot's own address, so a phone that joins
//! the setup network opens the setup page (its connectivity check lands on our HTTP server).

use std::net::{Ipv4Addr, UdpSocket};

/// Build a response for one DNS query packet. Returns `None` for packets that aren't plain queries.
pub fn answer(req: &[u8], ip: Ipv4Addr) -> Option<Vec<u8>> {
    if req.len() < 12 {
        return None;
    }
    let flags = u16::from_be_bytes([req[2], req[3]]);
    let qd = u16::from_be_bytes([req[4], req[5]]);
    if flags & 0x8000 != 0 || qd == 0 {
        return None; // a response, or no question
    }
    // walk the first question's name
    let mut i = 12;
    loop {
        let l = *req.get(i)? as usize;
        if l == 0 {
            i += 1;
            break;
        }
        if l & 0xC0 != 0 {
            return None; // compression isn't used in questions
        }
        i += 1 + l;
    }
    let qend = i + 4;
    if req.len() < qend {
        return None;
    }
    let qtype = u16::from_be_bytes([req[i], req[i + 1]]);
    let is_a = qtype == 1 || qtype == 255;

    let mut out = Vec::with_capacity(qend + 16);
    out.extend_from_slice(&req[0..2]); // id
    out.extend_from_slice(&[0x80 | (req[2] & 0x01), 0x80]); // response, recursion desired/available
    out.extend_from_slice(&[0, 1]); // QDCOUNT
    out.extend_from_slice(&[0, is_a as u8]); // ANCOUNT
    out.extend_from_slice(&[0, 0, 0, 0]); // NS, AR
    out.extend_from_slice(&req[12..qend]);
    if is_a {
        out.extend_from_slice(&[0xC0, 0x0C, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4]);
        out.extend_from_slice(&ip.octets());
    }
    Some(out)
}

pub fn spawn(ip: Ipv4Addr) -> std::io::Result<()> {
    let sock = UdpSocket::bind("0.0.0.0:53")?;
    std::thread::Builder::new().name("dns".into()).stack_size(4096).spawn(move || {
        let mut buf = [0u8; 512];
        loop {
            if let Ok((n, from)) = sock.recv_from(&mut buf) {
                if let Some(resp) = answer(&buf[..n], ip) {
                    let _ = sock.send_to(&resp, from);
                }
            }
        }
    })?;
    Ok(())
}
