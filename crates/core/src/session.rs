//! Connection handshake and the transfer state machine.
//!
//! After the handshake a connection is split into a reader loop and a writer
//! task. Everything that sends frames pushes them into one channel, so the
//! AES-256-GCM counter is owned by a single task and can never race.
//!
//! File streaming runs in a task per transfer and starts only after the peer
//! sends Accept. A connection carries at most one transfer per direction at a
//! time. Data chunks always follow the most recent FileBegin on that direction,
//! so chunks do not need their own header.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{mpsc, oneshot};

use crate::codec::{is_peer_disconnect, FrameReader, FrameWriter, Message};
use crate::crypto::{
    derive_session_key, directional_keys, proof, public_key_base64, short_auth_string,
    transcript_hash, verify_proof, Cipher, Ephemeral, Identity,
};
use crate::proto::{Direction, FileMeta, Frame, Role, CHUNK_SIZE, PROTOCOL_VERSION};
use crate::DEFAULT_PORT;

/// Something the session wants the UI to know or decide.
#[derive(Debug, Clone)]
pub enum SessionEvent {
    /// Handshake finished. The `sas` codes should match on both devices.
    Established {
        peer: String,
        peer_id: String,
        encrypted: bool,
        sas: String,
    },
    /// The peer offers files. Answer with [`SessionCommand::Decide`].
    Offer { transfer: u64, files: Vec<FileMeta> },
    /// Progress for one side of a transfer.
    Progress {
        transfer: u64,
        direction: Direction,
        name: String,
        done: u64,
        total: u64,
        bytes_per_sec: f64,
        files_done: u32,
        files_total: u32,
    },
    TransferDone {
        transfer: u64,
        direction: Direction,
        files: u32,
        saved_to: Option<PathBuf>,
    },
    Failed { reason: String },
    Closed,
}

/// What the UI tells the session to do.
#[derive(Debug, Clone)]
pub enum SessionCommand {
    /// Offer local paths to the peer.
    Offer(Vec<PathBuf>),
    /// Answer a pending offer.
    Decide {
        transfer: u64,
        accept: bool,
        reason: String,
    },
    /// Apply live settings without dropping the connection.
    UpdateConfig {
        auto_accept: bool,
        download_dir: PathBuf,
    },
    Close,
}

/// Configuration for one connection.
#[derive(Clone)]
pub struct SessionConfig {
    pub identity: Identity,
    pub name: String,
    pub download_dir: PathBuf,
    pub auto_accept: bool,
}

/// Result of a completed handshake.
pub struct Handshake {
    reader: FrameReader<Box<dyn AsyncRead + Send + Unpin>>,
    writer: FrameWriter<Box<dyn AsyncWrite + Send + Unpin>>,
    peer_name: String,
    peer_id: String,
    encrypted: bool,
    sas: String,
}

type BoxedRead = Box<dyn AsyncRead + Send + Unpin>;
type BoxedWrite = Box<dyn AsyncWrite + Send + Unpin>;

enum OutMsg {
    Frame(Frame),
    Data(Vec<u8>),
}

async fn writer_loop<W: AsyncWrite + Unpin>(mut writer: FrameWriter<W>, mut rx: mpsc::Receiver<OutMsg>) {
    while let Some(msg) = rx.recv().await {
        let sent = match msg {
            OutMsg::Frame(frame) => writer.send_frame(&frame).await,
            OutMsg::Data(bytes) => writer.send_data(&bytes).await,
        };
        if sent.is_err() {
            break;
        }
    }
    writer.shutdown().await;
}

/// Client side of the handshake.
pub async fn client_handshake<S>(stream: S, cfg: &SessionConfig, pin: &str) -> Result<Handshake>
where
    S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
{
    let (read_half, write_half) = tokio::io::split(stream);
    let mut reader = FrameReader::new(Box::new(read_half) as BoxedRead, None, 0);
    let mut writer = FrameWriter::new(Box::new(write_half) as BoxedWrite, None, 0);

    let eph = Ephemeral::generate();
    writer
        .send_frame(&Frame::Hello {
            version: PROTOCOL_VERSION,
            name: cfg.name.clone(),
            id: cfg.identity.public_bytes(),
            eph: eph.public_bytes(),
        })
        .await?;

    let (peer_name, peer_id, peer_eph, encrypted) = match reader.recv().await? {
        Message::Frame(Frame::HelloAck {
            version,
            name,
            id,
            eph,
            encrypted,
        }) => {
            if version != PROTOCOL_VERSION {
                bail!("peer speaks protocol {version}, this app speaks {PROTOCOL_VERSION}");
            }
            (name, id, eph, encrypted)
        }
        Message::Frame(Frame::Bye { reason }) => bail!("peer closed: {reason}"),
        other => bail!("expected HelloAck, got {other:?}"),
    };

    let salt = transcript_hash(&[
        b"WirelessFiles handshake",
        &cfg.identity.public_bytes(),
        &peer_id,
        &eph.public_bytes(),
        &peer_eph,
    ]);
    let dh = [
        eph.agree(&peer_eph),
        cfg.identity.agree_static(&peer_eph),
        eph.agree(&peer_id),
    ];
    let keyed_pin = crate::crypto::pin_key(pin);
    let salt = transcript_hash(&[&salt, &keyed_pin]);
    let session_key = derive_session_key(&dh, &salt);

    writer
        .send_frame(&Frame::Proof {
            tag: proof(&keyed_pin, &salt, Role::Client.proof_label()),
        })
        .await?;

    match reader.recv().await? {
        Message::Frame(Frame::Proof { tag }) => {
            if !verify_proof(&proof(&keyed_pin, &salt, Role::Server.proof_label()), &tag) {
                let _ = writer
                    .send_frame(&Frame::Bye {
                        reason: "pin mismatch".into(),
                    })
                    .await;
                bail!("the room PIN does not match, or a man in the middle is present");
            }
        }
        Message::Frame(Frame::Bye { reason }) if reason == "pin mismatch" => {
            bail!("the room PIN does not match, or a man in the middle is present");
        }
        other => bail!("expected Proof, got {other:?}"),
    }
    writer.send_frame(&Frame::Ready).await?;
    match reader.recv().await? {
        Message::Frame(Frame::Ready) => {}
        Message::Frame(Frame::Bye { reason }) => bail!("peer closed: {reason}"),
        other => bail!("expected Ready, got {other:?}"),
    }

    let sas = short_auth_string(&session_key);
    let (reader, writer) = seal(reader, writer, encrypted, &session_key, Role::Client);
    Ok(Handshake {
        reader,
        writer,
        peer_name,
        peer_id: public_key_base64(&peer_id),
        encrypted,
        sas,
    })
}

/// Server side of the handshake.
pub async fn server_handshake<S>(
    stream: S,
    cfg: &SessionConfig,
    pin: &str,
    encrypted: bool,
) -> Result<Handshake>
where
    S: AsyncRead + AsyncWrite + Send + Unpin + 'static,
{
    let (read_half, write_half) = tokio::io::split(stream);
    let mut reader = FrameReader::new(Box::new(read_half) as BoxedRead, None, 0);
    let mut writer = FrameWriter::new(Box::new(write_half) as BoxedWrite, None, 0);

    let (peer_name, peer_id, peer_eph) = match reader.recv().await? {
        Message::Frame(Frame::Hello {
            version,
            name,
            id,
            eph,
        }) => {
            if version != PROTOCOL_VERSION {
                let _ = writer
                    .send_frame(&Frame::Bye {
                        reason: format!("this app speaks protocol {PROTOCOL_VERSION}"),
                    })
                    .await;
                bail!("peer speaks protocol {version}");
            }
            (name, id, eph)
        }
        other => bail!("expected Hello, got {other:?}"),
    };

    let eph = Ephemeral::generate();
    writer
        .send_frame(&Frame::HelloAck {
            version: PROTOCOL_VERSION,
            name: cfg.name.clone(),
            id: cfg.identity.public_bytes(),
            eph: eph.public_bytes(),
            encrypted,
        })
        .await?;

    let salt = transcript_hash(&[
        b"WirelessFiles handshake",
        &peer_id,
        &cfg.identity.public_bytes(),
        &peer_eph,
        &eph.public_bytes(),
    ]);
    let dh = [
        eph.agree(&peer_eph),
        eph.agree(&peer_id),
        cfg.identity.agree_static(&peer_eph),
    ];
    let keyed_pin = crate::crypto::pin_key(pin);
    let salt = transcript_hash(&[&salt, &keyed_pin]);
    let session_key = derive_session_key(&dh, &salt);

    match reader.recv().await? {
        Message::Frame(Frame::Proof { tag }) => {
            if !verify_proof(&proof(&keyed_pin, &salt, Role::Client.proof_label()), &tag) {
                let _ = writer
                    .send_frame(&Frame::Bye {
                        reason: "pin mismatch".into(),
                    })
                    .await;
                bail!("the room PIN does not match, or a man in the middle is present");
            }
        }
        other => bail!("expected Proof, got {other:?}"),
    }
    writer
        .send_frame(&Frame::Proof {
            tag: proof(&keyed_pin, &salt, Role::Server.proof_label()),
        })
        .await?;

    match reader.recv().await? {
        Message::Frame(Frame::Ready) => {}
        other => bail!("expected Ready, got {other:?}"),
    }
    writer.send_frame(&Frame::Ready).await?;

    let sas = short_auth_string(&session_key);
    let (reader, writer) = seal(reader, writer, encrypted, &session_key, Role::Server);
    Ok(Handshake {
        reader,
        writer,
        peer_name,
        peer_id: public_key_base64(&peer_id),
        encrypted,
        sas,
    })
}

fn seal(
    reader: FrameReader<BoxedRead>,
    writer: FrameWriter<BoxedWrite>,
    encrypted: bool,
    session_key: &[u8; 32],
    role: Role,
) -> (FrameReader<BoxedRead>, FrameWriter<BoxedWrite>) {
    if !encrypted {
        return (reader, writer);
    }
    let (c2s, s2c) = directional_keys(session_key);
    let (read_key, write_key) = match role {
        Role::Client => (s2c, c2s),
        Role::Server => (c2s, s2c),
    };
    (
        FrameReader::new(reader.into_inner(), Some(Cipher::from_key(&read_key)), 0),
        FrameWriter::new(writer.into_inner(), Some(Cipher::from_key(&write_key)), 0),
    )
}

/// A file queued for sending.
struct FileJob {
    path: PathBuf,
    meta: FileMeta,
}

/// Run an established session until either side closes.
pub async fn run_session(
    role: Role,
    handshake: Handshake,
    mut cfg: SessionConfig,
    mut commands: mpsc::Receiver<SessionCommand>,
    events: mpsc::Sender<SessionEvent>,
) {
    let Handshake {
        mut reader,
        writer,
        peer_name,
        peer_id,
        encrypted,
        sas,
    } = handshake;

    let _ = events
        .send(SessionEvent::Established {
            peer: peer_name,
            peer_id,
            encrypted,
            sas,
        })
        .await;

    let (out_tx, out_rx) = mpsc::channel::<OutMsg>(128);
    let writer_task = tokio::spawn(writer_loop(writer, out_rx));

    let mut next_transfer: u64 = if role == Role::Client { 0 } else { 1 };
    let mut pending_out: HashMap<u64, oneshot::Sender<()>> = HashMap::new();
    let mut incoming: Option<Incoming> = None;

    loop {
        tokio::select! {
            command = commands.recv() => {
                match command {
                    Some(SessionCommand::Offer(paths)) => {
                        match collect_jobs(&paths) {
                            Ok(jobs) => {
                                let transfer = next_transfer;
                                next_transfer += 2;
                                let metas: Vec<FileMeta> = jobs.iter().map(|j| j.meta.clone()).collect();
                                if out_tx.send(OutMsg::Frame(Frame::Offer { transfer, files: metas })).await.is_err() {
                                    break;
                                }
                                let (tx, rx) = oneshot::channel();
                                pending_out.insert(transfer, tx);
                                spawn_sender(transfer, jobs, rx, out_tx.clone(), events.clone());
                            }
                            Err(err) => {
                                let _ = events.send(SessionEvent::Failed { reason: err.to_string() }).await;
                            }
                        }
                    }
                    Some(SessionCommand::Decide { transfer, accept, reason }) => {
                        let accept = accept || cfg.auto_accept;
                        if accept {
                            if let Some(tx) = pending_out.remove(&transfer) {
                                let _ = tx.send(());
                            } else if let Some(pending) = incoming.as_ref() {
                                if pending.transfer == transfer {
                                    let accepted: Vec<u32> = pending.metas.iter().map(|m| m.index).collect();
                                    if out_tx.send(OutMsg::Frame(Frame::Accept { transfer, accepted })).await.is_err() {
                                        break;
                                    }
                                }
                            }
                        } else {
                            let _ = out_tx.send(OutMsg::Frame(Frame::Reject { transfer, reason })).await;
                            pending_out.remove(&transfer);
                            if incoming.as_ref().map(|p| p.transfer) == Some(transfer) {
                                incoming = None;
                            }
                        }
                    }
                    Some(SessionCommand::UpdateConfig {
                        auto_accept,
                        download_dir,
                    }) => {
                        cfg.auto_accept = auto_accept;
                        cfg.download_dir = download_dir;
                    }
                    Some(SessionCommand::Close) | None => {
                        let _ = out_tx.send(OutMsg::Frame(Frame::Bye { reason: "closed by user".into() })).await;
                        break;
                    }
                }
            }
            message = reader.recv() => {
                let message = match message {
                    Ok(message) => message,
                    Err(err) if is_peer_disconnect(&err) => {
                        tracing::info!("peer closed the connection");
                        break;
                    }
                    Err(err) => {
                        let _ = events.send(SessionEvent::Failed { reason: err.to_string() }).await;
                        break;
                    }
                };
                match message {
                    Message::Frame(Frame::Offer { transfer, files }) => {
                        if incoming.is_some() {
                            let _ = out_tx.send(OutMsg::Frame(Frame::Reject {
                                transfer,
                                reason: "a transfer is already running".into(),
                            })).await;
                            continue;
                        }
                        let accepted: Vec<u32> = files.iter().map(|m| m.index).collect();
                        incoming = Some(Incoming::new(transfer, files.clone(), &cfg.download_dir));
                        if cfg.auto_accept {
                            // Auto accept means no prompt. Emitting the offer made
                            // the interface draw the Accept and Decline card on
                            // top of the progress bar, even though the transfer
                            // had already started.
                            let _ = out_tx.send(OutMsg::Frame(Frame::Accept { transfer, accepted })).await;
                        } else {
                            let _ = events.send(SessionEvent::Offer { transfer, files }).await;
                        }
                    }
                    Message::Frame(Frame::Accept { transfer, .. }) => {
                        if let Some(tx) = pending_out.remove(&transfer) {
                            let _ = tx.send(());
                        }
                    }
                    Message::Frame(Frame::Reject { transfer, reason }) => {
                        pending_out.remove(&transfer);
                        let _ = events.send(SessionEvent::Failed {
                            reason: format!("peer rejected transfer {transfer}: {reason}"),
                        }).await;
                    }
                    Message::Frame(Frame::FileBegin { transfer, file }) => {
                        if let Some(pending) = incoming.as_mut() {
                            if pending.transfer == transfer {
                                if let Err(err) = pending.begin(file).await {
                                    let _ = events.send(SessionEvent::Failed { reason: err.to_string() }).await;
                                    break;
                                }
                            }
                        }
                    }
                    Message::Frame(Frame::FileEnd { transfer, digest }) => {
                        let done = match incoming.as_mut() {
                            Some(pending) if pending.transfer == transfer => pending.finish_file(digest).await,
                            _ => continue,
                        };
                        match done {
                            Ok(Some((files, saved))) => {
                                incoming = None;
                                let _ = events.send(SessionEvent::TransferDone {
                                    transfer,
                                    direction: Direction::Receiving,
                                    files,
                                    saved_to: Some(saved),
                                }).await;
                            }
                            Ok(None) => {}
                            Err(err) => {
                                incoming = None;
                                let _ = events.send(SessionEvent::Failed { reason: err.to_string() }).await;
                            }
                        }
                    }
                    Message::Frame(Frame::FileAbort { transfer, reason }) => {
                        if incoming.as_ref().map(|p| p.transfer) == Some(transfer) {
                            incoming = None;
                        }
                        let _ = events.send(SessionEvent::Failed { reason }).await;
                    }
                    Message::Frame(Frame::Ping) => {
                        let _ = out_tx.send(OutMsg::Frame(Frame::Pong)).await;
                    }
                    Message::Frame(Frame::Pong) => {}
                    Message::Frame(Frame::Bye { reason }) => {
                        tracing::info!("peer closed: {reason}");
                        break;
                    }
                    Message::Frame(_) => {}
                    Message::Data(chunk) => {
                        let update = match incoming.as_mut() {
                            Some(pending) => pending.chunk(&chunk).await,
                            None => continue,
                        };
                        match update {
                            Ok(Some(event)) => {
                                let _ = events.send(event).await;
                            }
                            Ok(None) => {}
                            Err(err) => {
                                let _ = events.send(SessionEvent::Failed { reason: err.to_string() }).await;
                                break;
                            }
                        }
                    }
                }
            }
        }
    }

    drop(out_tx);
    let _ = writer_task.await;
    let _ = events.send(SessionEvent::Closed).await;
}

fn spawn_sender(
    transfer: u64,
    jobs: Vec<FileJob>,
    accepted: oneshot::Receiver<()>,
    out_tx: mpsc::Sender<OutMsg>,
    events: mpsc::Sender<SessionEvent>,
) {
    tokio::spawn(async move {
        if accepted.await.is_err() {
            return;
        }
        let total: u64 = jobs.iter().map(|j| j.meta.size).sum();
        let mut done: u64 = 0;
        let files_total = jobs.len() as u32;
        let started = Instant::now();
        let mut last_progress: Option<Instant> = None;

        for (files_done, job) in (0u32..).zip(jobs.iter()) {
            if out_tx
                .send(OutMsg::Frame(Frame::FileBegin {
                    transfer,
                    file: job.meta.clone(),
                }))
                .await
                .is_err()
            {
                return;
            }
            let mut hasher = blake3::Hasher::new();
            let mut file = match tokio::fs::File::open(&job.path).await {
                Ok(file) => file,
                Err(err) => {
                    let _ = out_tx
                        .send(OutMsg::Frame(Frame::FileAbort {
                            transfer,
                            reason: err.to_string(),
                        }))
                        .await;
                    return;
                }
            };
            use tokio::io::AsyncReadExt;
            let mut buf = vec![0u8; CHUNK_SIZE];
            loop {
                let n = match file.read(&mut buf).await {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(err) => {
                        let _ = events
                            .send(SessionEvent::Failed {
                                reason: err.to_string(),
                            })
                            .await;
                        return;
                    }
                };
                hasher.update(&buf[..n]);
                if out_tx.send(OutMsg::Data(buf[..n].to_vec())).await.is_err() {
                    return;
                }
                done += n as u64;
                let now = Instant::now();
                let due = last_progress
                    .map(|last| now.duration_since(last) >= Duration::from_millis(60))
                    .unwrap_or(true);
                if due || done == total {
                    last_progress = Some(now);
                    let elapsed = started.elapsed().as_secs_f64().max(0.001);
                    let _ = events
                        .send(SessionEvent::Progress {
                            transfer,
                            direction: Direction::Sending,
                            name: job.meta.name.clone(),
                            done,
                            total,
                            bytes_per_sec: done as f64 / elapsed,
                            files_done,
                            files_total,
                        })
                        .await;
                }
            }
            let digest = *hasher.finalize().as_bytes();
            if out_tx
                .send(OutMsg::Frame(Frame::FileEnd { transfer, digest }))
                .await
                .is_err()
            {
                return;
            }
        }

        let _ = events
            .send(SessionEvent::TransferDone {
                transfer,
                direction: Direction::Sending,
                files: files_total,
                saved_to: None,
            })
            .await;
    });
}

/// Incoming transfer state. One transfer at a time.
struct Incoming {
    transfer: u64,
    metas: Vec<FileMeta>,
    remaining: usize,
    current: Option<OpenFile>,
    dir: PathBuf,
    done_bytes: u64,
    total_bytes: u64,
    files_done: u32,
    started: Instant,
    last_progress: Option<Instant>,
}

struct OpenFile {
    path: PathBuf,
    file: tokio::fs::File,
    hasher: blake3::Hasher,
    written: u64,
    size: u64,
    name: String,
}

impl Incoming {
    fn new(transfer: u64, metas: Vec<FileMeta>, dir: &Path) -> Self {
        let total_bytes = metas.iter().map(|m| m.size).sum();
        Self {
            transfer,
            remaining: metas.len(),
            metas,
            current: None,
            dir: dir.to_path_buf(),
            done_bytes: 0,
            total_bytes,
            files_done: 0,
            started: Instant::now(),
            last_progress: None,
        }
    }

    async fn begin(&mut self, meta: FileMeta) -> Result<()> {
        if self.current.is_some() {
            bail!("a file is already open in this transfer");
        }
        tokio::fs::create_dir_all(&self.dir).await.ok();
        // Keep the file handle open for the whole file. Opening and flushing on
        // every chunk made slow storage, especially a phone's shared storage,
        // fall behind the network and made transfers stutter.
        let mut path = unique_path(&self.dir, &meta.name);
        let file = loop {
            match tokio::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&path)
                .await
            {
                Ok(file) => break file,
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                    path = unique_path(&self.dir, &meta.name);
                    if path == self.dir.join(&meta.name) {
                        bail!("cannot create a unique file for {}", meta.name);
                    }
                }
                Err(err) => {
                    return Err(err)
                        .with_context(|| format!("failed to create {}", path.display()));
                }
            }
        };
        self.current = Some(OpenFile {
            path,
            file,
            hasher: blake3::Hasher::new(),
            written: 0,
            size: meta.size,
            name: meta.name,
        });
        Ok(())
    }

    async fn chunk(&mut self, bytes: &[u8]) -> Result<Option<SessionEvent>> {
        use tokio::io::AsyncWriteExt;
        let file = self
            .current
            .as_mut()
            .ok_or_else(|| anyhow!("received data with no open file"))?;
        file.hasher.update(bytes);
        file.written += bytes.len() as u64;
        file.file.write_all(bytes).await?;
        self.done_bytes += bytes.len() as u64;
        let now = Instant::now();
        let due = self
            .last_progress
            .map(|last| now.duration_since(last) >= Duration::from_millis(60))
            .unwrap_or(true);
        if !due && self.done_bytes < self.total_bytes {
            return Ok(None);
        }
        self.last_progress = Some(now);
        let elapsed = self.started.elapsed().as_secs_f64().max(0.001);
        Ok(Some(SessionEvent::Progress {
            transfer: self.transfer,
            direction: Direction::Receiving,
            name: file.name.clone(),
            done: self.done_bytes,
            total: self.total_bytes,
            bytes_per_sec: self.done_bytes as f64 / elapsed,
            files_done: self.files_done,
            files_total: self.metas.len() as u32,
        }))
    }

    /// Finish the current file. Returns the completed summary when the whole
    /// transfer is done, or `None` when more files follow.
    async fn finish_file(&mut self, digest: [u8; 32]) -> Result<Option<(u32, PathBuf)>> {
        use tokio::io::AsyncWriteExt;
        let file = self
            .current
            .take()
            .ok_or_else(|| anyhow!("transfer ended with no open file"))?;
        let OpenFile {
            path,
            mut file,
            hasher,
            written,
            size,
            name,
        } = file;
        // Tokio's file write copies bytes into a background task and returns
        // before the operating system write finishes. Flush waits for that task,
        // and closing drops the handle, so the completed event never reports a
        // file that is still empty on disk.
        if let Err(err) = file.flush().await {
            let _ = std::fs::remove_file(&path);
            return Err(err).with_context(|| format!("failed to flush {name}"));
        }
        drop(file);
        if *hasher.finalize().as_bytes() != digest {
            let _ = std::fs::remove_file(&path);
            bail!("checksum mismatch on {name}: the file was corrupted or tampered with");
        }
        if written != size {
            let _ = std::fs::remove_file(&path);
            bail!("size mismatch on {name}: expected {size} bytes, got {written}");
        }
        self.files_done += 1;
        self.remaining = self.remaining.saturating_sub(1);
        if self.remaining == 0 {
            Ok(Some((self.files_done, self.dir.clone())))
        } else {
            Ok(None)
        }
    }
}

/// Return a path in `dir` that does not collide with an existing file.
pub fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let candidate = dir.join(name);
    if !candidate.exists() {
        return candidate;
    }
    let path = Path::new(name);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("file");
    let ext = path.extension().and_then(|s| s.to_str());
    for n in 1..100_000 {
        let name = match ext {
            Some(ext) => format!("{stem} ({n}).{ext}"),
            None => format!("{stem} ({n})"),
        };
        let candidate = dir.join(name);
        if !candidate.exists() {
            return candidate;
        }
    }
    dir.join(format!("{stem}-{}", std::process::id()))
}

fn collect_jobs(paths: &[PathBuf]) -> Result<Vec<FileJob>> {
    if paths.is_empty() {
        bail!("no files selected");
    }
    let mut jobs = Vec::new();
    for (index, path) in paths.iter().enumerate() {
        let meta = std::fs::metadata(path).with_context(|| format!("cannot read {}", path.display()))?;
        if !meta.is_file() {
            bail!("{} is not a regular file", path.display());
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
            .to_string();
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        jobs.push(FileJob {
            meta: FileMeta {
                index: index as u32,
                name,
                size: meta.len(),
                modified,
            },
            path: path.clone(),
        });
    }
    Ok(jobs)
}

/// Local LAN address used for display. Falls back to loopback.
///
/// The obvious approach, opening a UDP socket towards a public address and
/// reading back the local address, asks the routing table which interface would
/// carry internet traffic. On a phone with mobile data that is the cellular
/// interface, so the address shown to the other device is one it cannot reach,
/// which is a connection refused on the other side. A LAN file transfer must
/// advertise a private address instead, so this probes the private ranges
/// directly and rejects loopback, link local and carrier grade NAT addresses.
pub fn local_address() -> String {
    if let Ok(socket) = std::net::UdpSocket::bind("0.0.0.0:0") {
        // Connecting a UDP socket sends nothing, it only asks the routing table
        // which interface would carry a packet to that address. Probing the
        // three private ranges picks the LAN interface even when mobile data is
        // the default route.
        for target in [
            "192.168.255.255:47823",
            "10.255.255.255:47823",
            "172.31.255.255:47823",
        ] {
            if socket.connect(target).is_ok() {
                if let Ok(addr) = socket.local_addr() {
                    if is_lan_address(&addr.ip()) {
                        return addr.ip().to_string();
                    }
                }
            }
        }
    }
    // Fall back to the host name, which usually resolves to the LAN address on
    // a desktop. Better than showing an address the other side cannot reach.
    if let Ok(name) = std::env::var("HOSTNAME") {
        if let Ok(addrs) = std::net::ToSocketAddrs::to_socket_addrs(&(name.as_str(), 0)) {
            for addr in addrs {
                if is_lan_address(&addr.ip()) {
                    return addr.ip().to_string();
                }
            }
        }
    }
    "127.0.0.1".to_string()
}

/// Whether an address is one another device on the same network could use.
fn is_lan_address(ip: &std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            // Private ranges only: the mobile carrier range 100.64.0.0/10 is
            // reported as private by some stacks but is not reachable from a
            // home network.
            v4.is_private() && !v4.is_loopback() && !v4.is_link_local()
        }
        std::net::IpAddr::V6(v6) => {
            // Unique local addresses, fc00::/7.
            (v6.segments()[0] & 0xfe00) == 0xfc00
        }
    }
}

/// Bind the room listener.
pub async fn bind(port: u16) -> Result<tokio::net::TcpListener> {
    tokio::net::TcpListener::bind(("0.0.0.0", port))
        .await
        .map_err(|err| {
            if err.kind() == std::io::ErrorKind::AddrInUse {
                anyhow!(
                    "cannot listen on port {port}: the port is already in use. \
                     Close any other WirelessFiles window hosting on this port, \
                     stop a test port forward, or choose a different Host port in Settings."
                )
            } else {
                anyhow!("cannot listen on port {port}: {err}")
            }
        })
}

/// Default port, reexported for callers that only import this module.
pub const HOST_PORT: u16 = DEFAULT_PORT;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unique_path_avoids_collisions() {
        let dir = std::env::temp_dir().join(format!("wf-unique-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let first = unique_path(&dir, "photo.jpg");
        std::fs::write(&first, b"x").unwrap();
        let second = unique_path(&dir, "photo.jpg");
        assert_ne!(first, second);
        assert_eq!(unique_path(&dir, "noext").file_name().unwrap(), "noext");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn offer_collects_metadata() {
        let dir = std::env::temp_dir().join(format!("wf-offer-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("archive.tar.gz");
        std::fs::write(&path, b"abc").unwrap();
        let jobs = collect_jobs(&[path]).unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].meta.name, "archive.tar.gz");
        assert_eq!(jobs[0].meta.size, 3);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
