//! A small command line driver for the WirelessFiles engine.
//!
//! It exists to exercise a real transfer without clicking through the interface:
//! useful for testing against a phone, for scripted backups, and for checking a
//! build on a machine with no display.
//!
//! Examples:
//!   wirelessfiles-probe host 123456 --encrypt --send ./report.pdf
//!   wirelessfiles-probe join 192.168.1.10 123456 --send ./photo.jpg --out ./inbox

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use wirelessfiles_core::config::Settings;
use wirelessfiles_core::crypto::Identity;
use wirelessfiles_core::proto::Direction;
use wirelessfiles_core::{human_bytes, human_speed, Command, Engine, Event};

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

struct Args {
    join: Option<(String, String)>,
    pin: String,
    encrypted: bool,
    port: u16,
    send: Vec<PathBuf>,
    out: PathBuf,
    /// Overall lifetime. A room host may need to wait for a person to type on
    /// the other device, so this is generous by default and settable.
    timeout: u64,
}

fn parse_args() -> Result<Args, String> {
    let mut args = std::env::args().skip(1);
    let mode = args.next().ok_or(usage())?;
    let mut out = Args {
        join: None,
        pin: String::new(),
        encrypted: true,
        port: wirelessfiles_core::DEFAULT_PORT,
        send: Vec::new(),
        out: std::env::temp_dir().join("wirelessfiles-probe"),
        timeout: 600,
    };

    match mode.as_str() {
        "host" => {
            args.next().map(|pin| out.pin = pin).ok_or_else(|| "host needs a PIN".to_string())?;
        }
        "join" => {
            let addr = args.next().ok_or_else(|| "join needs an address".to_string())?;
            let pin = args.next().ok_or_else(|| "join needs a PIN".to_string())?;
            out.join = Some((addr, pin));
        }
        "help" | "--help" | "-h" => return Err(usage()),
        other => return Err(format!("unknown mode '{other}'\n\n{}", usage())),
    }

    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--send" => {
                let path = args.next().ok_or_else(|| "--send needs a path".to_string())?;
                out.send.push(PathBuf::from(path));
            }
            "--out" => {
                let path = args.next().ok_or_else(|| "--out needs a directory".to_string())?;
                out.out = PathBuf::from(path);
            }
            "--port" => {
                let port = args.next().ok_or_else(|| "--port needs a number".to_string())?;
                out.port = port.parse().map_err(|_| "invalid port".to_string())?;
            }
            "--timeout" => {
                let secs = args.next().ok_or_else(|| "--timeout needs seconds".to_string())?;
                out.timeout = secs.parse().map_err(|_| "invalid timeout".to_string())?;
            }
            "--encrypt" => out.encrypted = true,
            "--plain" => out.encrypted = false,
            other => return Err(format!("unknown flag '{other}'\n\n{}", usage())),
        }
    }
    Ok(out)
}

fn usage() -> String {
    "usage:\n  \
     wirelessfiles-probe host <pin> [--encrypt|--plain] [--port N] [--timeout SECS] [--send FILE]... [--out DIR]\n  \
     wirelessfiles-probe join <address> <pin> [--send FILE]... [--out DIR]"
        .to_string()
}

async fn run() -> Result<(), String> {
    let args = parse_args()?;
    std::fs::create_dir_all(&args.out).map_err(|err| err.to_string())?;

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let engine = Engine::start(
        Settings {
            device_name: "wirelessfiles-probe".into(),
            port: args.port,
            auto_accept: true,
            ..Settings::default()
        },
        Identity::generate(),
        args.out.clone(),
        tx,
    )
    .map_err(|err| format!("cannot start the engine: {err}"))?;

    let mut waiting_for_send = !args.send.is_empty();
    let mut session_up = false;

    match &args.join {
        Some((addr, pin)) => {
            println!("joining {addr} as PIN {pin}");
            engine.send(Command::Join {
                addr: addr.clone(),
                pin: pin.clone(),
            });
        }
        None => {
            let pin = args.pin.clone();
            println!("opening a room with PIN {pin}");
            engine.send(Command::Host {
                pin,
                encrypted: args.encrypted,
            });
        }
    }

    let deadline = tokio::time::Instant::now() + Duration::from_secs(args.timeout);
    loop {
        let event = match tokio::time::timeout_at(deadline, rx.recv()).await {
            Ok(Some(event)) => event,
            Ok(None) => break,
            Err(_) => return Err("timed out".into()),
        };
        match event {
            Event::RoomOpened(room) => {
                println!(
                    "ROOM address={} port={} pin={} encrypted={}",
                    room.address, room.port, room.pin, room.encrypted
                );
            }
            Event::Peers(peers) => {
                for peer in peers {
                    println!("peer {} at {}:{}", peer.name, peer.addr.ip(), peer.port);
                }
            }
            Event::SessionEstablished(view) => {
                println!(
                    "CONNECTED peer={} encrypted={} sas={}",
                    view.peer, view.encrypted, view.sas
                );
                session_up = true;
                if waiting_for_send {
                    engine.send(Command::Offer(args.send.clone()));
                }
            }
            Event::Offer(offer) => {
                println!(
                    "offer of {} file(s), {}",
                    offer.files.len(),
                    human_bytes(offer.total)
                );
            }
            Event::Progress(progress) => {
                let verb = match progress.direction {
                    Direction::Sending => "send",
                    Direction::Receiving => "recv",
                };
                println!(
                    "{verb} {} {}/{} {}",
                    progress.name,
                    human_bytes(progress.done),
                    human_bytes(progress.total),
                    human_speed(progress.bytes_per_sec)
                );
            }
            Event::TransferDone {
                direction,
                files,
                saved_to,
                ..
            } => {
                match direction {
                    Direction::Sending => {
                        println!("SENT {files} file(s)");
                        waiting_for_send = false;
                    }
                    Direction::Receiving => {
                        println!(
                            "RECEIVED {files} file(s) into {}",
                            saved_to.unwrap_or_default().display()
                        );
                    }
                }
            }
            Event::Error(reason) => {
                eprintln!("error: {reason}");
                if !session_up {
                    return Err(reason);
                }
            }
            Event::SessionClosed(reason) => {
                println!("closed: {reason}");
                break;
            }
            Event::Connecting(addr) => {
                if !addr.is_empty() {
                    println!("connecting to {addr}");
                }
            }
            Event::RoomClosed | Event::Notice(_) => {}
        }

        if session_up && !waiting_for_send && !args.send.is_empty() {
            // Give the sender a moment to see its own TransferDone event, then
            // hang up so the command exits.
            tokio::time::sleep(Duration::from_millis(200)).await;
            break;
        }
    }

    engine.send(Command::Shutdown);
    Ok(())
}
