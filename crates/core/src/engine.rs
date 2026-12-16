//! The engine is the only thing the UI interacts with.
//!
//! The UI sends [`Command`] values and receives [`Event`] values on a channel.
//! All networking runs on a Tokio runtime inside the engine, so the UI thread
//! never blocks. After every event the UI should call `request_repaint`.
//!
//! Lifecycle:
//!   * [`Command::Host`] opens a room: binds TCP, starts the beacon, and shows
//!     the PIN and address the other device types in.
//!   * [`Command::Join`] connects to a room with an address and PIN.
//!   * [`Command::Offer`] sends local paths over the active session.
//!   * [`Command::StopHost`] / [`Command::Disconnect`] tear down.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use tokio::sync::{mpsc, watch};

use crate::config::Settings;
use crate::crypto::{generate_pin, Identity};
use crate::discovery::{announce, listen, Beacon, Discovery, Peer};
use crate::proto::{Direction, FileMeta, Role};
use crate::session::{
    bind, client_handshake, local_address, run_session, server_handshake, Handshake, SessionCommand,
    SessionConfig, SessionEvent,
};
use crate::{DISCOVERY_PORT, PROTOCOL_VERSION};

/// Which side this device plays in the current session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionRole {
    Host,
    Guest,
}

/// Current session, as far as the UI is concerned.
#[derive(Debug, Clone)]
pub struct SessionView {
    pub role: SessionRole,
    pub peer: String,
    pub peer_id: String,
    pub encrypted: bool,
    pub sas: String,
}

/// A pending incoming offer awaiting approval.
#[derive(Debug, Clone)]
pub struct OfferView {
    pub transfer: u64,
    pub files: Vec<FileMeta>,
    pub total: u64,
}

/// Transfer progress for the UI.
#[derive(Debug, Clone)]
pub struct Progress {
    pub transfer: u64,
    pub direction: Direction,
    pub name: String,
    pub done: u64,
    pub total: u64,
    pub bytes_per_sec: f64,
    pub files_done: u32,
    pub files_total: u32,
}

impl Progress {
    pub fn fraction(&self) -> f32 {
        if self.total == 0 {
            return 1.0;
        }
        (self.done as f64 / self.total as f64).clamp(0.0, 1.0) as f32
    }
}

/// A peer found on the LAN.
#[derive(Debug, Clone)]
pub struct PeerView {
    pub name: String,
    pub addr: SocketAddr,
    pub port: u16,
    pub encrypted: bool,
}

/// Hosted room information for display.
#[derive(Debug, Clone)]
pub struct RoomView {
    pub address: String,
    pub port: u16,
    pub pin: String,
    pub encrypted: bool,
}

/// Events pushed to the UI.
#[derive(Debug, Clone)]
pub enum Event {
    RoomOpened(RoomView),
    RoomClosed,
    Peers(Vec<PeerView>),
    /// A join or host handshake is in progress. The UI shows a loading state
    /// instead of appearing to hang while the socket connects.
    Connecting(String),
    SessionEstablished(SessionView),
    SessionClosed(String),
    Offer(OfferView),
    Progress(Progress),
    TransferDone {
        transfer: u64,
        direction: Direction,
        files: u32,
        saved_to: Option<PathBuf>,
    },
    Error(String),
    Notice(String),
}

/// Commands sent from the UI.
#[derive(Debug, Clone)]
pub enum Command {
    Host { pin: String, encrypted: bool },
    StopHost,
    Join { addr: String, pin: String },
    Disconnect,
    Offer(Vec<PathBuf>),
    Decide { transfer: u64, accept: bool },
    /// Apply changed settings immediately instead of waiting for a restart.
    UpdateSettings {
        device_name: String,
        port: u16,
        auto_accept: bool,
        download_dir: PathBuf,
    },
    Shutdown,
}

/// Shared flag that stops the currently hosted room.
struct HostControl {
    stop: Mutex<Option<watch::Sender<bool>>>,
}

impl HostControl {
    fn new() -> Self {
        Self {
            stop: Mutex::new(None),
        }
    }

    fn set(&self, tx: watch::Sender<bool>) {
        if let Ok(mut guard) = self.stop.lock() {
            *guard = Some(tx);
        }
    }

    fn stop(&self) {
        if let Ok(mut guard) = self.stop.lock() {
            if let Some(tx) = guard.take() {
                let _ = tx.send(true);
            }
        }
    }
}

/// Handle used by the UI.
#[derive(Clone)]
pub struct Engine {
    tx: mpsc::UnboundedSender<Command>,
    host_ctl: Arc<HostControl>,
}

impl Engine {
    /// Start the engine on a background Tokio runtime.
    pub fn start(
        settings: Settings,
        identity: Identity,
        download_dir: PathBuf,
        events: mpsc::UnboundedSender<Event>,
    ) -> Result<Self> {
        let (tx, rx) = mpsc::unbounded_channel();
        let host_ctl = Arc::new(HostControl::new());
        let ctl = host_ctl.clone();

        std::thread::Builder::new()
            .name("wirelessfiles-engine".into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(3)
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(err) => {
                        let _ = events.send(Event::Error(format!(
                            "cannot start the network runtime: {err}"
                        )));
                        return;
                    }
                };
                runtime.block_on(run(settings, identity, download_dir, ctl, rx, events));
            })
            .context("cannot start the engine thread")?;

        Ok(Self { tx, host_ctl })
    }

    pub fn send(&self, command: Command) {
        let _ = self.tx.send(command);
    }

    /// Stop the hosted room, if any.
    ///
    /// This goes through the command loop rather than flipping the internal
    /// stop flag directly. The loop is what tears the listener down and emits
    /// [`Event::RoomClosed`], and without that event the interface kept showing
    /// an open room that was no longer listening, so a device trying to join it
    /// was refused. The flag alone is only for shutdown, where no event matters.
    pub fn stop_host(&self) {
        let _ = self.tx.send(Command::StopHost);
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.host_ctl.stop();
        let _ = self.tx.send(Command::Shutdown);
    }
}

/// Engine state shared across the command loop.
struct State {
    settings: Settings,
    identity: Identity,
    download_dir: PathBuf,
    events: mpsc::UnboundedSender<Event>,
    session_tx: Option<mpsc::Sender<SessionCommand>>,
    room: Option<RoomView>,
    room_stop: Option<watch::Sender<bool>>,
    discovery_stop: Option<watch::Sender<bool>>,
    discovery: Discovery,
}

impl State {
    fn emit(&self, event: Event) {
        let _ = self.events.send(event);
    }

    fn session_config(&self) -> SessionConfig {
        SessionConfig {
            identity: self.identity.clone_identity(),
            name: self.settings.device_name.clone(),
            download_dir: self.download_dir.clone(),
            auto_accept: self.settings.auto_accept,
        }
    }

    fn close_session(&mut self, reason: &str) {
        let had_session = self.session_tx.is_some();
        if let Some(tx) = self.session_tx.take() {
            let _ = tx.try_send(SessionCommand::Close);
        }
        if had_session {
            self.emit(Event::SessionClosed(reason.to_string()));
        }
    }

    fn close_room(&mut self) {
        let had_room = self.room.is_some();
        if let Some(stop) = self.room_stop.take() {
            let _ = stop.send(true);
        }
        self.room = None;
        self.discovery.set_self_room("");
        if had_room {
            self.emit(Event::RoomClosed);
        }
    }

    fn publish_peers(&mut self) {
        let peers: Vec<PeerView> = self
            .discovery
            .peers()
            .into_iter()
            .map(|peer| PeerView {
                name: peer.beacon.name.clone(),
                addr: peer.addr,
                port: peer.beacon.port,
                encrypted: peer.beacon.encrypted,
            })
            .collect();
        self.emit(Event::Peers(peers));
    }

    /// Adopt a handshake that the accept loop completed.
    fn adopt_host_session(&mut self, handshake: Handshake) {
        self.close_session("another device connected");
        let (cmd_tx, cmd_rx) = mpsc::channel::<SessionCommand>(32);
        let (event_tx, event_rx) = mpsc::channel::<SessionEvent>(128);
        let events = self.events.clone();
        tokio::spawn(forward_events(SessionRole::Host, event_rx, events));
        let cfg = self.session_config();
        tokio::spawn(async move {
            run_session(Role::Server, handshake, cfg, cmd_rx, event_tx).await;
        });
        self.session_tx = Some(cmd_tx);
    }

    fn adopt_guest_session(&mut self, handshake: Handshake) {
        let (cmd_tx, cmd_rx) = mpsc::channel::<SessionCommand>(32);
        let (event_tx, event_rx) = mpsc::channel::<SessionEvent>(128);
        let events = self.events.clone();
        tokio::spawn(forward_events(SessionRole::Guest, event_rx, events));
        let cfg = self.session_config();
        tokio::spawn(async move {
            run_session(Role::Client, handshake, cfg, cmd_rx, event_tx).await;
        });
        self.session_tx = Some(cmd_tx);
    }
}

async fn run(
    settings: Settings,
    identity: Identity,
    download_dir: PathBuf,
    host_ctl: Arc<HostControl>,
    mut commands: mpsc::UnboundedReceiver<Command>,
    events: mpsc::UnboundedSender<Event>,
) {
    let (peer_tx, mut peer_rx) = mpsc::channel::<Peer>(64);
    let (discovery_stop, discovery_rx) = watch::channel(false);
    tokio::spawn(listen(discovery_rx, peer_tx));

    let mut state = State {
        settings,
        identity,
        download_dir,
        events,
        session_tx: None,
        room: None,
        room_stop: None,
        discovery_stop: Some(discovery_stop),
        discovery: Discovery::new(),
    };

    let (incoming_tx, mut incoming_rx) = mpsc::channel::<Handshake>(8);
    let mut prune = tokio::time::interval(Duration::from_secs(3));

    loop {
        tokio::select! {
            command = commands.recv() => {
                let command = match command {
                    Some(command) => command,
                    None => break,
                };
                match command {
                    Command::Host { pin, encrypted } => {
                        state.close_session("room restarted");
                        state.close_room();
                        host_ctl.stop();
                        match start_room(&mut state, &incoming_tx, pin, encrypted).await {
                            Ok((stop, room)) => {
                                host_ctl.set(stop.clone());
                                state.room_stop = Some(stop);
                                state.discovery.set_self_room(&room.pin);
                                state.room = Some(room.clone());
                                state.emit(Event::RoomOpened(room));
                            }
                            Err(err) => state.emit(Event::Error(format!("could not open the room: {err}"))),
                        }
                    }
                    Command::StopHost => {
                        host_ctl.stop();
                        state.close_session("room closed");
                        state.close_room();
                    }
                    Command::Join { addr, pin } => {
                        // Tell the interface a handshake is starting so it can
                        // show a loading state and refuse a second tap, instead
                        // of looking frozen during the connect and handshake.
                        state.emit(Event::Connecting(addr.clone()));
                        state.close_session("reconnecting");
                        match join_room(&mut state, &addr, &pin).await {
                            Ok(()) => {}
                            Err(err) => {
                                state.emit(Event::Connecting(String::new()));
                                state.emit(Event::Error(format!("could not join: {err}")));
                            }
                        }
                    }
                    Command::Disconnect => state.close_session("disconnected"),
                    Command::UpdateSettings {
                        device_name,
                        port,
                        auto_accept,
                        download_dir,
                    } => {
                        state.settings.device_name = device_name;
                        if port > 0 {
                            state.settings.port = port;
                        }
                        state.settings.auto_accept = auto_accept;
                        state.download_dir = download_dir.clone();
                        if let Some(tx) = &state.session_tx {
                            let _ = tx
                                .send(SessionCommand::UpdateConfig {
                                    auto_accept,
                                    download_dir,
                                })
                                .await;
                        }
                    }
                    Command::Offer(paths) => {
                        match &state.session_tx {
                            Some(tx) => {
                                if tx.send(SessionCommand::Offer(paths)).await.is_err() {
                                    state.emit(Event::Error("the connection is gone".into()));
                                }
                            }
                            None => state.emit(Event::Error("connect to a device first".into())),
                        }
                    }
                    Command::Decide { transfer, accept } => {
                        if let Some(tx) = &state.session_tx {
                            let _ = tx.send(SessionCommand::Decide {
                                transfer,
                                accept,
                                reason: if accept { String::new() } else { "declined".into() },
                            }).await;
                        }
                    }
                    Command::Shutdown => break,
                }
            }
            Some(handshake) = incoming_rx.recv() => {
                state.adopt_host_session(handshake);
            }
            peer = peer_rx.recv() => {
                if let Some(peer) = peer {
                    if state.discovery.observe(peer.beacon, peer.addr) {
                        state.publish_peers();
                    }
                }
            }
            _ = prune.tick() => {
                if state.discovery.prune() {
                    state.publish_peers();
                }
            }
        }
    }

    host_ctl.stop();
    state.close_session("shutting down");
    state.close_room();
    if let Some(stop) = state.discovery_stop.take() {
        let _ = stop.send(true);
    }
}

async fn start_room(
    state: &mut State,
    incoming: &mpsc::Sender<Handshake>,
    pin: String,
    encrypted: bool,
) -> Result<(watch::Sender<bool>, RoomView)> {
    let pin = if pin.trim().is_empty() {
        generate_pin()
    } else {
        pin.trim().to_string()
    };
    if pin.len() < 4 {
        return Err(anyhow!("the PIN must be at least 4 characters"));
    }
    let port = state.settings.port;
    let listener = bind(port).await?;
    let address = local_address();

    let (stop, stop_rx) = watch::channel(false);
    let beacon = Beacon {
        app: crate::APP_NAME.to_string(),
        version: PROTOCOL_VERSION,
        name: state.settings.device_name.clone(),
        port,
        room: pin.clone(),
        encrypted,
    };
    tokio::spawn(announce(beacon, stop_rx.clone()));

    let cfg = state.session_config();
    let mut accept_stop = stop_rx.clone();
    let incoming = incoming.clone();
    let accept_pin = pin.clone();
    tokio::spawn(async move {
        loop {
            let accepted = tokio::select! {
                _ = accept_stop.changed() => {
                    if *accept_stop.borrow() {
                        break;
                    }
                    continue;
                }
                accepted = listener.accept() => accepted,
            };
            let (stream, peer_addr) = match accepted {
                Ok(pair) => pair,
                Err(err) => {
                    tracing::warn!("accept failed: {err}");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
            };
            stream.set_nodelay(true).ok();
            let cfg = cfg.clone();
            let pin = accept_pin.clone();
            let incoming = incoming.clone();
            tokio::spawn(async move {
                match server_handshake(stream, &cfg, &pin, encrypted).await {
                    Ok(handshake) => {
                        tracing::info!("peer {peer_addr} authenticated");
                        if incoming.send(handshake).await.is_err() {
                            tracing::info!("engine is gone, dropping the connection");
                        }
                    }
                    Err(err) => tracing::info!("handshake from {peer_addr} failed: {err}"),
                }
            });
        }
    });

    Ok((
        stop,
        RoomView {
            address,
            port,
            pin,
            encrypted,
        },
    ))
}

async fn join_room(state: &mut State, addr: &str, pin: &str) -> Result<()> {
    let target = normalize_addr(addr, state.settings.port)?;
    let resolved = tokio::time::timeout(Duration::from_secs(5), tokio::net::lookup_host(&target))
        .await
        .map_err(|_| anyhow!("timed out resolving {target}"))?
        .with_context(|| format!("cannot resolve {target}"))?;

    // The host binds IPv4 by default, so prefer IPv4 and fall back to the rest.
    let mut candidates: Vec<SocketAddr> = resolved.collect();
    candidates.sort_by_key(|addr| if addr.is_ipv4() { 0 } else { 1 });
    if candidates.is_empty() {
        return Err(anyhow!("{target} did not resolve to any address"));
    }

    let mut last_error = None;
    let mut stream = None;
    for candidate in &candidates {
        match tokio::time::timeout(
            Duration::from_secs(4),
            tokio::net::TcpStream::connect(candidate),
        )
        .await
        {
            Ok(Ok(connected)) => {
                stream = Some(connected);
                break;
            }
            Ok(Err(err)) => last_error = Some(err.to_string()),
            Err(_) => last_error = Some(format!("timed out connecting to {candidate}")),
        }
    }
    let stream = stream.ok_or_else(|| {
        // Turn the raw socket error into something a person can act on. The most
        // common failure by far is connection refused, which means either the
        // other device is not hosting, or the address and port are not the ones
        // its room screen shows.
        let detail = last_error.unwrap_or_else(|| "no address worked".into());
        let hint = if detail.contains("refused") {
            "connection refused. Check that the room is still open on the other device, \
             and that the address and port match the ones shown there, including the port \
             after the colon."
        } else if detail.contains("timed out") {
            "the device did not answer. Check that both devices are on the same network \
             and that its firewall allows this port."
        } else {
            "check the address and that both devices are on the same network."
        };
        anyhow!("cannot connect to {target}: {detail}. {hint}")
    })?;
    stream.set_nodelay(true).ok();

    let cfg = state.session_config();
    let handshake = client_handshake(stream, &cfg, pin).await?;
    state.adopt_guest_session(handshake);
    Ok(())
}

async fn forward_events(
    role: SessionRole,
    mut rx: mpsc::Receiver<SessionEvent>,
    out: mpsc::UnboundedSender<Event>,
) {
    while let Some(event) = rx.recv().await {
        let mapped = match event {
            SessionEvent::Established {
                peer,
                peer_id,
                encrypted,
                sas,
            } => Event::SessionEstablished(SessionView {
                role,
                peer,
                peer_id,
                encrypted,
                sas,
            }),
            SessionEvent::Offer { transfer, files } => {
                let total = files.iter().map(|f| f.size).sum();
                Event::Offer(OfferView {
                    transfer,
                    files,
                    total,
                })
            }
            SessionEvent::Progress {
                transfer,
                direction,
                name,
                done,
                total,
                bytes_per_sec,
                files_done,
                files_total,
            } => Event::Progress(Progress {
                transfer,
                direction,
                name,
                done,
                total,
                bytes_per_sec,
                files_done,
                files_total,
            }),
            SessionEvent::TransferDone {
                transfer,
                direction,
                files,
                saved_to,
            } => Event::TransferDone {
                transfer,
                direction,
                files,
                saved_to,
            },
            SessionEvent::Failed { reason } => Event::Error(reason),
            SessionEvent::Closed => Event::SessionClosed("the connection closed".into()),
        };
        if out.send(mapped).is_err() {
            break;
        }
    }
}

fn normalize_addr(input: &str, default_port: u16) -> Result<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(anyhow!("enter the address of the host"));
    }
    if trimmed.starts_with('[') {
        // Already bracketed, assume the port is included.
        return Ok(trimmed.to_string());
    }
    let colons = trimmed.matches(':').count();
    if colons == 0 {
        return Ok(format!("{trimmed}:{default_port}"));
    }
    if colons == 1 {
        return Ok(trimmed.to_string());
    }
    // More than one colon: a bare IPv6 literal such as fe80::1 or ::1.
    Ok(format!("[{trimmed}]:{default_port}"))
}

/// Discovery port used by the beacon, exposed for the settings screen.
pub fn discovery_port() -> u16 {
    DISCOVERY_PORT
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_normalization() {
        assert_eq!(
            normalize_addr("192.168.1.10", 47823).unwrap(),
            "192.168.1.10:47823"
        );
        assert_eq!(
            normalize_addr("192.168.1.10:9000", 47823).unwrap(),
            "192.168.1.10:9000"
        );
        assert_eq!(normalize_addr("::1", 47823).unwrap(), "[::1]:47823");
        assert!(normalize_addr("", 47823).is_err());
    }

    #[test]
    fn hostname_with_port_keeps_its_port() {
        // A device that hosts on a custom port advertises that port, and the
        // join must not fall back to the default. This was the connection
        // refused case: the address arrived without a port and was dialled on
        // the default one.
        assert_eq!(
            normalize_addr("my-laptop.local:50000", 47823).unwrap(),
            "my-laptop.local:50000"
        );
    }

    #[test]
    fn bracketed_ipv6_keeps_its_port() {
        assert_eq!(
            normalize_addr("[fe80::1]:6000", 47823).unwrap(),
            "[fe80::1]:6000"
        );
    }

    #[test]
    fn progress_fraction_is_clamped() {
        let progress = Progress {
            transfer: 0,
            direction: Direction::Sending,
            name: "x".into(),
            done: 5,
            total: 10,
            bytes_per_sec: 1.0,
            files_done: 0,
            files_total: 1,
        };
        assert!((progress.fraction() - 0.5).abs() < 0.001);
    }
}
