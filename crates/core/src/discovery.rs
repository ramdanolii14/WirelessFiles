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
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use tokio::net::UdpSocket;
use tokio::sync::{mpsc, watch};

use crate::DISCOVERY_PORT;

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
pub async fn announce(
    beacon: Beacon,
    mut shutdown: watch::Receiver<bool>,
) {
    let socket = match UdpSocket::bind(("0.0.0.0", 0)).await {
        Ok(socket) => socket,
        Err(err) => {
            tracing::warn!("cannot open the discovery socket: {err}");
            return;
        }
    };
    if let Err(err) = socket.set_broadcast(true) {
        tracing::warn!("cannot enable broadcast: {err}");
        return;
    }
    let payload = match serde_json::to_vec(&beacon) {
        Ok(payload) => payload,
        Err(_) => return,
    };
    let target = SocketAddr::from(([255, 255, 255, 255], DISCOVERY_PORT));
    let mut ticker = tokio::time::interval(Duration::from_millis(1200));
    loop {
        tokio::select! {
            _ = shutdown.changed() => {
                if *shutdown.borrow() {
                    break;
                }
            }
            _ = ticker.tick() => {
                let _ = socket.send_to(&payload, target).await;
                if let Ok(local) = SocketAddr::from(([127, 0, 0, 1], DISCOVERY_PORT)).to_string().parse::<SocketAddr>() {
                    let _ = socket.send_to(&payload, local).await;
                }
            }
        }
    }
}

fn bind_shared(port: u16) -> Result<UdpSocket> {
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
    UdpSocket::from_std(socket.into()).context("cannot wrap the discovery socket")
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
