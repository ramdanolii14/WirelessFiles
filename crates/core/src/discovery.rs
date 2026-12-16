//! LAN discovery beacon.
//!
//! A room broadcasts a small JSON packet every second on the discovery port.
//! Every WirelessFiles instance listens on that port and keeps a peer table.
//! Nothing sensitive is broadcast: only the room name, the TCP port to connect
//! to, and a random room id. The PIN is never included, so seeing a beacon does
//! not let anyone join.
//!
//! Endianness of the wire data is JSON, so the beacon stays debuggable with
//! `nc -ul 47824`.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use tokio::net::UdpSocket;
use tokio::sync::{mpsc, watch};

use crate::DISCOVERY_PORT;

/// Multicast group used for local same-machine discovery.
///
/// Broadcast packets are not looped back to the sending host on Linux, and a
/// plain unicast to 127.0.0.1 is load-balanced across `SO_REUSEPORT` sockets,
/// so only one of two instances on the same computer would see it. Multicast
/// with loop enabled reaches every joined socket, which makes testing two
/// windows on one desktop reliable. LAN discovery still uses broadcast.
const DISCOVERY_GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 77, 24);

/// Beacon payload. Kept small, around 200 bytes.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Beacon {
    pub app: String,
    pub version: u16,
    pub name: String,
    pub port: u16,
    pub room: String,
    pub encrypted: bool,
}

impl Beacon {
    pub fn is_wirelessfiles(&self) -> bool {
        self.app == crate::APP_NAME
    }
}

/// A discovered peer.
#[derive(Debug, Clone)]
pub struct Peer {
    pub beacon: Beacon,
    pub addr: SocketAddr,
    pub last_seen: Instant,
}

impl Peer {
    pub fn is_stale(&self) -> bool {
        self.last_seen.elapsed() > Duration::from_secs(6)
    }

    pub fn label(&self) -> String {
        let host = match self.addr.ip() {
            IpAddr::V4(v4) => v4.to_string(),
            IpAddr::V6(v6) => v6.to_string(),
        };
        format!("{} at {}:{}", self.beacon.name, host, self.beacon.port)
    }
}

/// Keeps a current picture of the peers on the LAN.
pub struct Discovery {
    peers: HashMap<String, Peer>,
    me: String,
}

impl Discovery {
    pub fn new() -> Self {
        Self {
            peers: HashMap::new(),
            me: String::new(),
        }
    }

    /// Stable key for a peer: address plus room id.
    fn key(addr: SocketAddr, room: &str) -> String {
        format!("{addr}|{room}")
    }

    /// Insert or refresh a peer. Returns true when the table changed in a way
    /// the UI should redraw for.
    pub fn observe(&mut self, beacon: Beacon, addr: SocketAddr) -> bool {
        if !beacon.is_wirelessfiles() {
            return false;
        }
        if !self.me.is_empty() && beacon.room == self.me {
            return false;
        }
        let key = Self::key(addr, &beacon.room);
        let fresh = !self.peers.contains_key(&key);
        self.peers.insert(
            key,
            Peer {
                beacon,
                addr,
                last_seen: Instant::now(),
            },
        );
        fresh
    }

    /// Drop peers that stopped broadcasting.
    pub fn prune(&mut self) -> bool {
        let before = self.peers.len();
        self.peers.retain(|_, peer| !peer.is_stale());
        self.peers.len() != before
    }

    pub fn peers(&self) -> Vec<Peer> {
        let mut list: Vec<Peer> = self.peers.values().cloned().collect();
        list.sort_by(|a, b| a.beacon.name.cmp(&b.beacon.name));
        list
    }

    pub fn set_self_room(&mut self, room: &str) {
        self.me = room.to_string();
    }
}

impl Default for Discovery {
    fn default() -> Self {
        Self::new()
    }
}

/// Run the listener until the shutdown signal fires. Every beacon seen is
/// forwarded to the engine.
pub async fn listen(mut shutdown: watch::Receiver<bool>, events: mpsc::Sender<Peer>) {
    let socket = match bind_shared(DISCOVERY_PORT) {
        Ok(socket) => socket,
        Err(err) => {
            tracing::warn!("discovery listener unavailable: {err}");
            return;
        }
    };
    if let Err(err) = socket.join_multicast_v4(&DISCOVERY_GROUP, &Ipv4Addr::LOCALHOST) {
        tracing::debug!("cannot join the loopback discovery group: {err}");
    }
    let socket = match socket.into_udp() {
        Ok(socket) => socket,
        Err(err) => {
            tracing::warn!("discovery listener unavailable: {err}");
            return;
        }
    };
    let mut buf = [0u8; 2048];
    loop {
        tokio::select! {
            _ = shutdown.changed() => {
                if *shutdown.borrow() {
                    break;
                }
            }
            result = socket.recv_from(&mut buf) => {
                let (n, addr) = match result {
                    Ok(pair) => pair,
                    Err(_) => continue,
                };
                if let Ok(beacon) = serde_json::from_slice::<Beacon>(&buf[..n]) {
                    let _ = events.send(Peer {
                        beacon,
                        addr,
                        last_seen: Instant::now(),
                    }).await;
                }
            }
        }
    }
}

/// Run the broadcaster for a hosted room until shutdown.
///
/// The beacon goes to the limited broadcast address and to every LAN
/// interface's directed broadcast address. Sending only to 255.255.255.255
/// lets the routing table choose one interface, which is the wrong one on a
/// machine with a VPN, a second NIC, or no default route. Directed broadcasts
/// reach the client on each attached network.
pub async fn announce(beacon: Beacon, mut shutdown: watch::Receiver<bool>) {
    let socket = match open_broadcast_socket() {
        Ok(socket) => socket,
        Err(err) => {
            tracing::warn!("cannot open the discovery socket: {err}");
            return;
        }
    };
    let payload = match serde_json::to_vec(&beacon) {
        Ok(payload) => payload,
        Err(_) => return,
    };
    let mut ticker = tokio::time::interval(Duration::from_millis(1200));
    loop {
        tokio::select! {
            _ = shutdown.changed() => {
                if *shutdown.borrow() {
                    break;
                }
            }
            _ = ticker.tick() => {
                let mut targets = vec![SocketAddr::from(([255, 255, 255, 255], DISCOVERY_PORT))];
                for broadcast in lan_broadcasts() {
                    targets.push(SocketAddr::from((broadcast, DISCOVERY_PORT)));
                }
                // Loopback multicast reaches every instance on this computer,
                // including one sharing the same UDP port via SO_REUSEPORT.
                targets.push(SocketAddr::from((DISCOVERY_GROUP, DISCOVERY_PORT)));
                targets.push(SocketAddr::from(([127, 0, 0, 1], DISCOVERY_PORT)));
                targets.sort();
                targets.dedup();
                for target in targets {
                    if let Err(err) = socket.send_to(&payload, target).await {
                        tracing::debug!("discovery send to {target} failed: {err}");
                    }
                }
            }
        }
    }
}

/// The directed broadcast address of each active IPv4 LAN interface.
fn lan_broadcasts() -> Vec<Ipv4Addr> {
    let mut broadcasts = Vec::new();
    match if_addrs::get_if_addrs() {
        Ok(interfaces) => {
            for interface in interfaces {
                if interface.is_loopback()
                    || interface.is_link_local()
                    || interface.is_p2p()
                    || !interface.is_oper_up()
                {
                    continue;
                }
                if let if_addrs::IfAddr::V4(v4) = interface.addr {
                    if let Some(broadcast) = v4.broadcast {
                        if !broadcast.is_unspecified()
                            && broadcast != Ipv4Addr::BROADCAST
                            && !broadcast.is_loopback()
                        {
                            broadcasts.push(broadcast);
                        }
                    }
                }
            }
        }
        Err(err) => tracing::debug!("cannot list network interfaces: {err}"),
    }
    broadcasts.sort();
    broadcasts.dedup();
    broadcasts
}

/// Open the socket used to send beacons.
///
/// Broadcast is enabled for LAN announcements, and multicast is pinned to the
/// loopback interface so the same-host copy never leaves the machine.
fn open_broadcast_socket() -> Result<UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))
        .context("cannot create the discovery socket")?;
    socket
        .set_broadcast(true)
        .context("cannot enable broadcast")?;
    let _ = socket.set_multicast_loop_v4(true);
    let _ = socket.set_multicast_ttl_v4(1);
    let _ = socket.set_multicast_if_v4(&Ipv4Addr::LOCALHOST);
    let addr: SocketAddr = SocketAddr::from(([0, 0, 0, 0], 0));
    socket
        .bind(&addr.into())
        .context("cannot bind the discovery socket")?;
    socket
        .set_nonblocking(true)
        .context("cannot set the socket non blocking")?;
    UdpSocket::from_std(socket.into()).context("cannot wrap the discovery socket")
}

/// The bound discovery socket, kept as a `socket2::Socket` long enough to join
/// the multicast group before converting to a Tokio socket.
struct BoundListener {
    socket: socket2::Socket,
}

impl BoundListener {
    fn join_multicast_v4(&self, group: &Ipv4Addr, interface: &Ipv4Addr) -> std::io::Result<()> {
        self.socket.join_multicast_v4(group, interface)
    }

    fn into_udp(self) -> Result<UdpSocket> {
        UdpSocket::from_std(self.socket.into()).context("cannot wrap the discovery socket")
    }
}

fn bind_shared(port: u16) -> Result<BoundListener> {
    use socket2::{Domain, Protocol, Socket, Type};
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))
        .context("cannot create the discovery socket")?;
    socket
        .set_reuse_address(true)
        .context("cannot set SO_REUSEADDR")?;
    #[cfg(all(unix, not(target_os = "android")))]
    {
        let _ = socket.set_reuse_port(true);
    }
    let addr: SocketAddr = SocketAddr::from(([0, 0, 0, 0], port));
    socket
        .bind(&addr.into())
        .with_context(|| format!("cannot bind UDP port {port}"))?;
    socket
        .set_nonblocking(true)
        .context("cannot set the socket non blocking")?;
    Ok(BoundListener { socket })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn beacon(name: &str, room: &str) -> Beacon {
        Beacon {
            app: crate::APP_NAME.to_string(),
            version: crate::PROTOCOL_VERSION,
            name: name.to_string(),
            port: 47823,
            room: room.to_string(),
            encrypted: true,
        }
    }

    #[test]
    fn ignores_foreign_beacons() {
        let mut discovery = Discovery::new();
        let mut foreign = beacon("Other", "abc");
        foreign.app = "SomeOtherApp".into();
        assert!(!discovery.observe(foreign, "127.0.0.1:1".parse().unwrap()));
        assert!(discovery.peers().is_empty());
    }

    #[test]
    fn ignores_own_room() {
        let mut discovery = Discovery::new();
        discovery.set_self_room("mine");
        assert!(!discovery.observe(beacon("self", "mine"), "127.0.0.1:2".parse().unwrap()));
        assert!(discovery.peers().is_empty());
    }

    #[test]
    fn tracks_and_prunes() {
        let mut discovery = Discovery::new();
        assert!(discovery.observe(beacon("laptop", "one"), "10.0.0.2:47824".parse().unwrap()));
        assert!(!discovery.observe(beacon("laptop", "one"), "10.0.0.2:47824".parse().unwrap()));
        assert_eq!(discovery.peers().len(), 1);
        assert!(!discovery.prune());
    }
}
