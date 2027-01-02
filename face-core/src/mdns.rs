//! The face's Bonjour name: answers to multicast DNS questions, so LensFlash finds it on the network
//! without an address being typed.
//!
//! Only what a browser and a resolver ask is answered: the list of service types, the `_lensface._tcp`
//! service, this face's instance of it (where and what, as SRV and TXT) and its host name's address.
//! Names are written in full; nothing here is long enough for compression to matter.

use alloc::string::String;
use alloc::vec::Vec;
use core::net::Ipv4Addr;

pub const GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
pub const PORT: u16 = 5353;
pub const SERVICE: &str = "_lensface._tcp.local";
const TYPES: &str = "_services._dns-sd._udp.local";

const A: u16 = 1;
const PTR: u16 = 12;
const TXT: u16 = 16;
const SRV: u16 = 33;
const ANY: u16 = 255;
/// Class IN, and the same with the bit that tells listeners to drop what they had for the name.
const IN: u16 = 1;
const ONLY: u16 = 0x8001;
const HOST_TTL: u32 = 120;
const OTHER_TTL: u32 = 4500;

#[derive(Clone, Debug, PartialEq)]
pub struct Info {
    /// The instance, as a browser lists it: "LensFace-1A2B".
    pub instance: String,
    /// The host name without ".local".
    pub host: String,
    pub ip: Ipv4Addr,
    pub port: u16,
    /// `key=value` entries, each at most 255 bytes.
    pub txt: Vec<String>,
}

impl Info {
    fn instance_name(&self) -> String {
        alloc::format!("{}.{SERVICE}", self.instance)
    }

    fn host_name(&self) -> String {
        alloc::format!("{}.local", self.host)
    }
}

/// The longest name a face can be given, in bytes: what a Wi-Fi network's name may be.
pub const NAME_MAX: usize = 32;

/// A name a face can go by, with the spaces around it gone: 1 to [`NAME_MAX`] bytes, none of
/// them a control character, and no dot, which would split its Bonjour name in two.
pub fn face_name(name: &str) -> Option<&str> {
    let name = name.trim();
    (!name.is_empty() && name.len() <= NAME_MAX && !name.chars().any(|c| c.is_control() || c == '.')).then_some(name)
}

/// The host name a face called `name` answers to, without ".local": its letters and digits in
/// lower case, with one dash for each run of anything else. `None` when nothing is left.
pub fn host_of(name: &str) -> Option<String> {
    let mut host = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            host.push(c.to_ascii_lowercase());
        } else if !host.is_empty() && !host.ends_with('-') {
            host.push('-');
        }
    }
    let host = host.trim_end_matches('-');
    (!host.is_empty()).then(|| String::from(host))
}

fn name(out: &mut Vec<u8>, dotted: &str) {
    for label in dotted.split('.').filter(|l| !l.is_empty()) {
        let label = &label.as_bytes()[..label.len().min(63)];
        out.push(label.len() as u8);
        out.extend_from_slice(label);
    }
    out.push(0);
}

fn record(out: &mut Vec<u8>, owner: &str, kind: u16, class: u16, ttl: u32, data: &[u8]) {
    name(out, owner);
    out.extend_from_slice(&kind.to_be_bytes());
    out.extend_from_slice(&class.to_be_bytes());
    out.extend_from_slice(&ttl.to_be_bytes());
    out.extend_from_slice(&(data.len() as u16).to_be_bytes());
    out.extend_from_slice(data);
}

/// Which records to send.
#[derive(Clone, Copy, Default)]
struct Wanted {
    types: bool,
    ptr: bool,
    srv: bool,
    txt: bool,
    a: bool,
}

fn respond(info: &Info, w: Wanted) -> Option<Vec<u8>> {
    let mut records = Vec::new();
    let mut count = 0u16;
    let mut add = |owner: &str, kind: u16, class: u16, ttl: u32, data: &[u8]| {
        record(&mut records, owner, kind, class, ttl, data);
        count += 1;
    };
    let (instance, host) = (info.instance_name(), info.host_name());
    if w.types {
        let mut d = Vec::new();
        name(&mut d, SERVICE);
        add(TYPES, PTR, IN, OTHER_TTL, &d);
    }
    if w.ptr {
        let mut d = Vec::new();
        name(&mut d, &instance);
        add(SERVICE, PTR, IN, OTHER_TTL, &d);
    }
    if w.srv {
        let mut d = alloc::vec![0, 0, 0, 0];
        d.extend_from_slice(&info.port.to_be_bytes());
        name(&mut d, &host);
        add(&instance, SRV, ONLY, HOST_TTL, &d);
    }
    if w.txt {
        let mut d = Vec::new();
        for entry in &info.txt {
            let entry = &entry.as_bytes()[..entry.len().min(255)];
            d.push(entry.len() as u8);
            d.extend_from_slice(entry);
        }
        if d.is_empty() {
            d.push(0);
        }
        add(&instance, TXT, ONLY, OTHER_TTL, &d);
    }
    if w.a {
        add(&host, A, ONLY, HOST_TTL, &info.ip.octets());
    }
    if count == 0 {
        return None;
    }
    // a response that is authoritative, with answers only
    let mut out = alloc::vec![0, 0, 0x84, 0, 0, 0];
    out.extend_from_slice(&count.to_be_bytes());
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&records);
    Some(out)
}

/// Everything about the face, unasked: sent when it joins a network and when what it says changes.
pub fn announce(info: &Info) -> Vec<u8> {
    respond(info, Wanted { types: false, ptr: true, srv: true, txt: true, a: true }).unwrap_or_default()
}

/// Read the name at `at`, following pointers, as lower-case labels joined with dots. Returns it with
/// the position after the name where it was written.
fn read_name(msg: &[u8], mut at: usize) -> Option<(String, usize)> {
    let mut out = String::new();
    let mut after = None;
    for _ in 0..32 {
        let len = *msg.get(at)? as usize;
        if len & 0xC0 == 0xC0 {
            after.get_or_insert(at + 2);
            at = (len & 0x3F) << 8 | *msg.get(at + 1)? as usize;
        } else if len == 0 {
            return Some((out, after.unwrap_or(at + 1)));
        } else {
            let label = msg.get(at + 1..at + 1 + len)?;
            if !out.is_empty() {
                out.push('.');
            }
            out.extend(label.iter().map(|b| b.to_ascii_lowercase() as char));
            at += 1 + len;
        }
    }
    None
}

/// The response to the questions in `query` that are about this face, if any are.
pub fn answer(query: &[u8], info: &Info) -> Option<Vec<u8>> {
    if query.len() < 12 || query[2] & 0x80 != 0 {
        return None;
    }
    let questions = u16::from_be_bytes([query[4], query[5]]);
    let (instance, host) = (info.instance_name().to_ascii_lowercase(), info.host_name().to_ascii_lowercase());
    let mut w = Wanted::default();
    let mut at = 12;
    for _ in 0..questions {
        let (asked, next) = read_name(query, at)?;
        let kind = u16::from_be_bytes([*query.get(next)?, *query.get(next + 1)?]);
        at = next + 4;
        let is = |k: u16| kind == k || kind == ANY;
        if asked == TYPES && is(PTR) {
            w.types = true;
        } else if asked == SERVICE && is(PTR) {
            // with the rest, so the asker needn't ask again
            w = Wanted { ptr: true, srv: true, txt: true, a: true, ..w };
        } else if asked == instance {
            w.srv |= is(SRV);
            w.txt |= is(TXT);
            w.a |= is(SRV);
        } else if asked == host && is(A) {
            w.a = true;
        }
    }
    respond(info, w)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info() -> Info {
        Info {
            instance: "LensFace-1A2B".into(),
            host: "lensface-1a2b".into(),
            ip: Ipv4Addr::new(192, 168, 1, 42),
            port: 80,
            txt: alloc::vec!["id=a1b2c3d4e5f6".into(), "v=0.3.0".into(), "paired=0".into(), "ip=192.168.1.42".into()],
        }
    }

    fn question(names: &[(&str, u16)]) -> Vec<u8> {
        let mut q = alloc::vec![0, 0, 0, 0, 0, names.len() as u8, 0, 0, 0, 0, 0, 0];
        for (n, kind) in names {
            name(&mut q, n);
            q.extend_from_slice(&kind.to_be_bytes());
            q.extend_from_slice(&IN.to_be_bytes());
        }
        q
    }

    /// The records of a response: owner, type and data.
    fn records(msg: &[u8]) -> Vec<(String, u16, Vec<u8>)> {
        assert_eq!(&msg[..6], [0, 0, 0x84, 0, 0, 0]);
        let n = u16::from_be_bytes([msg[6], msg[7]]);
        let mut at = 12;
        let mut out = Vec::new();
        for _ in 0..n {
            let (owner, next) = read_name(msg, at).unwrap();
            let kind = u16::from_be_bytes([msg[next], msg[next + 1]]);
            let len = u16::from_be_bytes([msg[next + 8], msg[next + 9]]) as usize;
            out.push((owner, kind, msg[next + 10..next + 10 + len].to_vec()));
            at = next + 10 + len;
        }
        assert_eq!(at, msg.len());
        out
    }

    #[test]
    fn names_become_host_names() {
        assert_eq!(host_of("LensFace-1A2B").as_deref(), Some("lensface-1a2b"));
        assert_eq!(host_of("Sammy's Face!").as_deref(), Some("sammy-s-face"));
        assert_eq!(host_of("  Desk   Buddy 2 ").as_deref(), Some("desk-buddy-2"));
        assert_eq!(host_of("Zoë").as_deref(), Some("zo"));
        assert_eq!(host_of("日本"), None);
        assert_eq!(face_name("  Desk Buddy "), Some("Desk Buddy"));
        assert_eq!(face_name(""), None);
        assert_eq!(face_name("a.b"), None);
        assert_eq!(face_name("line\nbreak"), None);
        assert_eq!(face_name(&"x".repeat(NAME_MAX)).map(str::len), Some(NAME_MAX));
        assert_eq!(face_name(&"x".repeat(NAME_MAX + 1)), None);
    }

    #[test]
    fn a_browser_gets_the_instance_with_where_and_what() {
        let r = records(&answer(&question(&[("_lensface._tcp.local", PTR)]), &info()).unwrap());
        assert_eq!(r.iter().map(|r| r.1).collect::<Vec<_>>(), [PTR, SRV, TXT, A]);
        assert_eq!(read_name(&r[0].2, 0).unwrap().0, "lensface-1a2b._lensface._tcp.local");
        assert_eq!(r[1].0, "lensface-1a2b._lensface._tcp.local");
        assert_eq!(&r[1].2[4..6], [0, 80]);
        assert_eq!(read_name(&r[1].2, 6).unwrap().0, "lensface-1a2b.local");
        assert_eq!(&r[2].2[..16], b"\x0fid=a1b2c3d4e5f6");
        assert_eq!(r[3], ("lensface-1a2b.local".into(), A, alloc::vec![192, 168, 1, 42]));
        assert_eq!(records(&announce(&info())), r);
    }

    #[test]
    fn each_question_gets_its_own_answer() {
        let kinds = |q: &[(&str, u16)]| answer(&question(q), &info()).map(|m| records(&m).iter().map(|r| r.1).collect::<Vec<_>>());
        assert_eq!(kinds(&[("_services._dns-sd._udp.local", PTR)]), Some(alloc::vec![PTR]));
        assert_eq!(kinds(&[("LensFace-1A2B._lensface._tcp.local", SRV)]), Some(alloc::vec![SRV, A]));
        assert_eq!(kinds(&[("lensface-1a2b._LENSFACE._tcp.local", TXT)]), Some(alloc::vec![TXT]));
        assert_eq!(kinds(&[("LensFace-1a2b.local", A)]), Some(alloc::vec![A]));
        assert_eq!(kinds(&[("other.local", A), ("lensface-1a2b.local", ANY)]), Some(alloc::vec![A]));
        assert_eq!(kinds(&[("other.local", A)]), None);
        assert_eq!(kinds(&[("_airplay._tcp.local", PTR)]), None);
        assert_eq!(kinds(&[("lensface-1a2b.local", 28)]), None);
    }

    #[test]
    fn responses_and_rubbish_are_left_alone() {
        let mut response = question(&[("_lensface._tcp.local", PTR)]);
        response[2] = 0x84;
        assert_eq!(answer(&response, &info()), None);
        assert_eq!(answer(&[0; 5], &info()), None);
        let mut cut = question(&[("_lensface._tcp.local", PTR)]);
        cut.truncate(20);
        assert_eq!(answer(&cut, &info()), None);
        // a name that points at itself
        let looped = [0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0xC0, 12, 0, 12, 0, 1];
        assert_eq!(answer(&looped, &info()), None);
    }

    #[test]
    fn a_name_written_with_a_pointer_is_followed() {
        // "_lensface._tcp.local" once in full, then a second question for "x" + pointer to ".local"
        let mut q = question(&[("_lensface._tcp.local", PTR)]);
        q[5] = 2;
        let local = 12 + 1 + 9 + 1 + 4;
        q.extend_from_slice(&[13]);
        q.extend_from_slice(b"lensface-1a2b");
        q.extend_from_slice(&[0xC0, local as u8, 0, 1, 0, 1]);
        assert_eq!(read_name(&q, local).unwrap().0, "local");
        assert_eq!(records(&answer(&q, &info()).unwrap()).len(), 4);
    }
}
