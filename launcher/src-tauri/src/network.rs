//! Where a slow or uneven connection comes from: the way to the router, the
//! way from there to the internet, or the name servers. Measures only: it
//! changes nothing in Windows, and it runs only when the player asks.
//!
//! It sends small echo requests to the router and to two public resolvers,
//! and asks each name server for a well-known name. Nothing about the player
//! or the PC is in them.

use serde::Serialize;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

/// Both answer echo requests from anywhere and stand near most providers.
const PUBLIC: [(&str, Ipv4Addr); 2] = [("Cloudflare", Ipv4Addr::new(1, 1, 1, 1)), ("Google", Ipv4Addr::new(8, 8, 8, 8))];
const ECHOES: u32 = 50;
const EVERY: Duration = Duration::from_millis(120);
const PATIENCE: Duration = Duration::from_millis(1000);
/// The router is in the same building.
const ROUTER_PATIENCE: Duration = Duration::from_millis(250);
const QUESTIONS: u32 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Medium {
    Cable,
    Wifi,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Adapter {
    pub medium: Medium,
    pub link_mbps: u64,
    #[serde(skip)]
    pub gateway: Option<Ipv4Addr>,
    #[serde(skip)]
    pub name_servers: Vec<Ipv4Addr>,
}

/// What a row of answers looked like, in milliseconds.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Times {
    pub sent: u32,
    pub received: u32,
    pub median_ms: f64,
    pub worst_ms: f64,
    /// The mean change from one answer to the next.
    pub jitter_ms: f64,
}

impl Times {
    fn new(answers: &[Option<Duration>]) -> Self {
        let ms: Vec<f64> = answers.iter().flatten().map(|d| d.as_secs_f64() * 1000.0).collect();
        let mut sorted = ms.clone();
        sorted.sort_by(f64::total_cmp);
        let changes = ms.windows(2).map(|w| (w[1] - w[0]).abs());
        Self {
            sent: answers.len() as u32,
            received: ms.len() as u32,
            median_ms: sorted.get(sorted.len() / 2).copied().unwrap_or(0.0),
            worst_ms: sorted.last().copied().unwrap_or(0.0),
            jitter_ms: if ms.len() > 1 { changes.sum::<f64>() / (ms.len() - 1) as f64 } else { 0.0 },
        }
    }

    fn lost(&self) -> f64 {
        if self.sent == 0 { 0.0 } else { f64::from(self.sent - self.received) / f64::from(self.sent) }
    }

    /// One answer lost out of fifty happens on a sound connection.
    fn loses(&self) -> bool {
        self.sent - self.received >= 2 && self.lost() >= 0.03
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Place {
    pub name: String,
    pub times: Times,
}

/// What the figures bear out. The page has the words.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Finding {
    NoConnection,
    /// The part between the PC and the router is slow, uneven or loses answers.
    LocalWifi,
    LocalCable,
    /// The router does not answer echoes, so the two parts cannot be told apart.
    RouterSilent,
    /// It leaves echoes unanswered and still passes everything on, as many do to spare themselves.
    RouterSparing,
    /// The router is fine and what lies behind it is not.
    ProviderLoss,
    ProviderUneven,
    NameServerSlow,
    NameServerSilent,
    Sound,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Report {
    pub adapter: Option<Adapter>,
    pub router: Option<Times>,
    pub internet: Vec<Place>,
    /// The PC's own name server first.
    pub names: Vec<Place>,
    pub findings: Vec<Finding>,
}

const OWN: &str = "own";

fn judge(medium: Medium, router: Option<&Times>, internet: &[Place], names: &[Place]) -> Vec<Finding> {
    let answering = || internet.iter().filter(|p| p.times.received > 0);
    let own = names.iter().find(|p| p.name == OWN).map(|p| &p.times);
    if answering().next().is_none() && names.iter().all(|p| p.times.received == 0) {
        return vec![Finding::NoConnection];
    }
    let mut found = Vec::new();
    let router = router.filter(|t| t.received > 0);
    // All that comes from beyond has crossed the router: what is wrong with the
    // router's own answers alone is how it answers, not the way to it.
    let beyond = |bad: fn(&Times) -> bool| answering().all(|p| bad(&p.times));
    let local = router.is_some_and(|t| {
        (t.loses() && beyond(Times::loses))
            || (t.jitter_ms > 5.0 && beyond(|p| p.jitter_ms > 5.0))
            || (t.median_ms > 8.0 && answering().all(|p| p.times.median_ms >= t.median_ms))
    });
    match router {
        None => found.push(Finding::RouterSilent),
        Some(_) if local => found.push(if medium == Medium::Wifi { Finding::LocalWifi } else { Finding::LocalCable }),
        Some(t) if t.loses() => found.push(Finding::RouterSparing),
        Some(_) => {}
    }
    // Trouble on the way to the router shows in everything behind it. Both
    // places must agree: one busy resolver is not the provider.
    if !local && answering().count() == internet.len() && !internet.is_empty() {
        if internet.iter().all(|p| p.times.loses()) {
            found.push(Finding::ProviderLoss);
        } else if internet.iter().all(|p| p.times.jitter_ms > 10.0) {
            found.push(Finding::ProviderUneven);
        }
    }
    if let Some(own) = own {
        let best = names.iter().filter(|p| p.name != OWN && p.times.received > 0)
            .map(|p| p.times.median_ms).min_by(f64::total_cmp);
        if own.received == 0 {
            found.push(Finding::NameServerSilent);
        } else if best.is_some_and(|best| own.median_ms > best + 25.0) {
            found.push(Finding::NameServerSlow);
        }
    }
    if found.iter().all(|f| matches!(f, Finding::RouterSilent | Finding::RouterSparing)) {
        found.push(Finding::Sound);
    }
    found
}

/// A question for the address of `name`, as RFC 1035 writes it.
fn question(id: u16, name: &str) -> Vec<u8> {
    let mut packet = Vec::with_capacity(32);
    packet.extend(id.to_be_bytes());
    packet.extend([0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0]);
    for part in name.split('.') {
        packet.push(part.len() as u8);
        packet.extend(part.bytes());
    }
    packet.extend([0, 0, 1, 0, 1]);
    packet
}

fn ask(server: SocketAddr, id: u16, patience: Duration) -> Option<Duration> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect(server).ok()?;
    let start = Instant::now();
    socket.send(&question(id, "example.com")).ok()?;
    let mut answer = [0u8; 512];
    loop {
        let left = patience.checked_sub(start.elapsed()).filter(|d| !d.is_zero())?;
        socket.set_read_timeout(Some(left)).ok()?;
        let n = socket.recv(&mut answer).ok()?;
        if n >= 12 && answer[..2] == id.to_be_bytes() && answer[2] & 0x80 != 0 {
            return Some(start.elapsed());
        }
    }
}

fn ask_all(server: Ipv4Addr) -> Times {
    let answers: Vec<_> = (0..QUESTIONS).map(|i| ask((server, 53).into(), 0x4f52 + i as u16, PATIENCE)).collect();
    // The first one may wait for the server to look the name up.
    Times::new(&answers[1..])
}

#[cfg(windows)]
mod host {
    use super::{Adapter, Duration, ECHOES, EVERY, Instant, Ipv4Addr, Medium, Times};
    use windows::Win32::NetworkManagement::IpHelper::{
        GAA_FLAG_INCLUDE_GATEWAYS, GetAdaptersAddresses, GetBestInterface, IP_ADAPTER_ADDRESSES_LH, IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho,
    };
    use windows::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN, SOCKET_ADDRESS};

    /// # Safety
    /// `address` is one Windows filled in.
    unsafe fn v4(address: &SOCKET_ADDRESS) -> Option<Ipv4Addr> {
        let to = address.lpSockaddr;
        // SAFETY: the family is read before the address is taken as IPv4's.
        unsafe {
            if to.is_null() || (*to).sa_family != AF_INET {
                return None;
            }
            Some(Ipv4Addr::from((*to.cast::<SOCKADDR_IN>()).sin_addr.S_un.S_addr.to_ne_bytes()))
        }
    }

    /// The adapter the internet is reached through.
    pub fn adapter() -> Option<Adapter> {
        let mut best = 0u32;
        // SAFETY: an IPv4 address in network order and a place for the index.
        if unsafe { GetBestInterface(u32::from_ne_bytes([1, 1, 1, 1]), &mut best) } != 0 {
            return None;
        }
        let mut size = 32 * 1024u32;
        // u64s, so the records are aligned.
        let mut room = Vec::new();
        for _ in 0..3 {
            room = vec![0u64; size.div_ceil(8) as usize];
            // SAFETY: `size` bytes of room, which Windows is told.
            let code = unsafe {
                GetAdaptersAddresses(u32::from(AF_INET.0), GAA_FLAG_INCLUDE_GATEWAYS, None, Some(room.as_mut_ptr().cast()), &mut size)
            };
            match code {
                0 => break,
                111 => {} // ERROR_BUFFER_OVERFLOW: `size` is what it needs.
                _ => return None,
            }
        }
        let mut at: *const IP_ADAPTER_ADDRESSES_LH = room.as_ptr().cast();
        // SAFETY: a list Windows made inside `room`, ended by a null.
        unsafe {
            while !at.is_null() {
                let a = &*at;
                if a.Anonymous1.Anonymous.IfIndex == best {
                    let mut gateway = None;
                    let mut next = a.FirstGatewayAddress;
                    while !next.is_null() && gateway.is_none() {
                        gateway = v4(&(*next).Address);
                        next = (*next).Next;
                    }
                    let mut name_servers = Vec::new();
                    let mut next = a.FirstDnsServerAddress;
                    while !next.is_null() {
                        name_servers.extend(v4(&(*next).Address));
                        next = (*next).Next;
                    }
                    let medium = match a.IfType {
                        6 => Medium::Cable,
                        71 => Medium::Wifi,
                        _ => Medium::Other,
                    };
                    return Some(Adapter { medium, link_mbps: a.ReceiveLinkSpeed / 1_000_000, gateway, name_servers });
                }
                at = a.Next;
            }
        }
        None
    }

    /// Echo requests to `to`, evenly spaced.
    pub fn echo(to: Ipv4Addr, patience: Duration) -> Times {
        // SAFETY: a handle of ours, closed below.
        let Ok(handle) = (unsafe { IcmpCreateFile() }) else { return Times::default() };
        let data = [0x4fu8; 32];
        let mut answers = Vec::with_capacity(ECHOES as usize);
        for _ in 0..ECHOES {
            let start = Instant::now();
            let mut reply = [0u64; 32];
            // SAFETY: both buffers are as large as said; the reply has room for
            // one ICMP_ECHO_REPLY, the data and an error.
            let n = unsafe {
                IcmpSendEcho(
                    handle, u32::from_ne_bytes(to.octets()), data.as_ptr().cast(), data.len() as u16, None,
                    reply.as_mut_ptr().cast(), size_of_val(&reply) as u32, patience.as_millis() as u32,
                )
            };
            let took = start.elapsed();
            // ICMP_ECHO_REPLY: the address, then the status; 0 is an answer.
            let status = (reply[0] >> 32) as u32;
            answers.push((n > 0 && status == 0).then_some(took));
            std::thread::sleep(EVERY.saturating_sub(took).max(Duration::from_millis(1)));
        }
        // SAFETY: made above, not used again.
        let _ = unsafe { IcmpCloseHandle(handle) };
        Times::new(&answers)
    }
}

#[cfg(windows)]
fn measure() -> Report {
    let adapter = host::adapter();
    let gateway = adapter.as_ref().and_then(|a| a.gateway);
    let own = adapter.as_ref().and_then(|a| a.name_servers.first().copied());
    let (router, internet) = std::thread::scope(|scope| {
        let router = gateway.map(|to| scope.spawn(move || host::echo(to, ROUTER_PATIENCE)));
        let places = PUBLIC.map(|(name, to)| (name, scope.spawn(move || host::echo(to, PATIENCE))));
        (
            router.and_then(|r| r.join().ok()),
            places.into_iter().map(|(name, p)| Place { name: name.into(), times: p.join().unwrap_or_default() }).collect::<Vec<_>>(),
        )
    });
    // After the echoes, so neither waits for the other.
    let mut names = Vec::new();
    names.extend(own.map(|server| Place { name: OWN.into(), times: ask_all(server) }));
    names.extend(PUBLIC.iter().filter(|(_, to)| Some(*to) != own)
        .map(|&(name, to)| Place { name: name.into(), times: ask_all(to) }));
    let medium = adapter.as_ref().map_or(Medium::Other, |a| a.medium);
    let findings = judge(medium, router.as_ref(), &internet, &names);
    Report { adapter, router, internet, names, findings }
}

/// Measures the connection for about ten seconds. Changes nothing.
#[tauri::command]
pub(crate) async fn measure_network() -> Result<Report, String> {
    #[cfg(windows)]
    {
        tauri::async_runtime::spawn_blocking(measure).await.map_err(|e| e.to_string())
    }
    #[cfg(not(windows))]
    {
        Err("The connection can be measured on Windows only.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn times(median: f64, jitter: f64, lost: u32) -> Times {
        Times { sent: 50, received: 50 - lost, median_ms: median, worst_ms: median * 2.0, jitter_ms: jitter }
    }

    fn places(a: Times, b: Times) -> Vec<Place> {
        vec![Place { name: "Cloudflare".into(), times: a }, Place { name: "Google".into(), times: b }]
    }

    fn names(own: Times, other: f64) -> Vec<Place> {
        vec![Place { name: OWN.into(), times: own }, Place { name: "Cloudflare".into(), times: times(other, 1.0, 0) }]
    }

    #[test]
    fn times_count_losses_and_the_change_between_answers() {
        let ms = |n| Some(Duration::from_millis(n));
        let t = Times::new(&[ms(10), ms(14), None, ms(12), ms(40)]);
        assert_eq!((t.sent, t.received, t.median_ms, t.worst_ms), (5, 4, 14.0, 40.0));
        assert!((t.jitter_ms - 34.0 / 3.0).abs() < 1e-9);
        assert!(t.loses() == (t.sent - t.received >= 2));
        assert_eq!(Times::new(&[]), Times::default());
        assert_eq!(Times::new(&[None, None]).received, 0);
    }

    #[test]
    fn the_fault_is_put_where_the_figures_put_it() {
        let good = || places(times(18.0, 1.0, 0), times(20.0, 1.0, 1));
        let fine = times(1.0, 0.3, 0);
        let own = || names(times(12.0, 1.0, 0), 14.0);
        assert_eq!(judge(Medium::Cable, Some(&fine), &good(), &own()), [Finding::Sound]);
        // A bad way to the router shows behind it too, and is said once.
        let bad = places(times(60.0, 25.0, 6), times(64.0, 24.0, 5));
        assert_eq!(judge(Medium::Wifi, Some(&times(20.0, 15.0, 5)), &bad, &own()), [Finding::LocalWifi]);
        assert_eq!(judge(Medium::Cable, Some(&times(2.0, 0.5, 4)), &bad, &own()), [Finding::LocalCable]);
        // Half the router's answers missing with nothing lost beyond it: seen on a real one.
        assert_eq!(judge(Medium::Cable, Some(&times(2.3, 0.4, 25)), &good(), &own()), [Finding::RouterSparing, Finding::Sound]);
        assert_eq!(judge(Medium::Cable, Some(&times(30.0, 9.0, 0)), &good(), &own()), [Finding::Sound]);
        assert_eq!(judge(Medium::Wifi, Some(&times(15.0, 1.0, 0)), &good(), &own()), [Finding::LocalWifi]);
        assert_eq!(judge(Medium::Cable, Some(&fine), &bad, &own()), [Finding::ProviderLoss]);
        let uneven = places(times(60.0, 25.0, 0), times(64.0, 24.0, 0));
        assert_eq!(judge(Medium::Cable, Some(&fine), &uneven, &own()), [Finding::ProviderUneven]);
        // One place alone is that place's.
        let one = places(times(18.0, 1.0, 0), times(80.0, 40.0, 9));
        assert_eq!(judge(Medium::Cable, Some(&fine), &one, &own()), [Finding::Sound]);
        assert_eq!(judge(Medium::Cable, Some(&fine), &good(), &names(times(70.0, 1.0, 0), 15.0)), [Finding::NameServerSlow]);
        assert_eq!(judge(Medium::Cable, Some(&fine), &good(), &names(times(0.0, 0.0, 50), 15.0)), [Finding::NameServerSilent]);
        assert_eq!(judge(Medium::Cable, None, &good(), &own()), [Finding::RouterSilent, Finding::Sound]);
        let gone = || times(0.0, 0.0, 50);
        let silent = vec![Place { name: OWN.into(), times: gone() }];
        assert_eq!(judge(Medium::Wifi, None, &places(gone(), gone()), &silent), [Finding::NoConnection]);
    }

    #[test]
    #[cfg(windows)]
    #[ignore = "Measures this PC's own connection"]
    fn this_connection_is_measured() {
        let report = measure();
        println!("{}", serde_json::to_string_pretty(&report).unwrap());
        assert!(report.adapter.is_some() && !report.findings.is_empty());
        assert!(report.internet.iter().all(|p| p.times.sent == ECHOES));
    }

    #[test]
    fn a_name_server_is_timed_and_strangers_answers_are_passed_over() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        let at = server.local_addr().unwrap();
        let answering = std::thread::spawn(move || {
            let mut asked = [0u8; 512];
            let (n, from) = server.recv_from(&mut asked).unwrap();
            assert_eq!(&asked[..n], &question(7, "example.com")[..]);
            assert_eq!(&asked[12..25], b"\x07example\x03com\0");
            asked[2] |= 0x80;
            asked[1] = 8;
            server.send_to(&asked[..n], from).unwrap();
            asked[1] = 7;
            server.send_to(&asked[..n], from).unwrap();
        });
        assert!(ask(at, 7, Duration::from_secs(5)).is_some());
        answering.join().unwrap();
        let silent = UdpSocket::bind("127.0.0.1:0").unwrap();
        assert!(ask(silent.local_addr().unwrap(), 7, Duration::from_millis(50)).is_none());
    }
}
