//! End to end tests: two engines on loopback, real TCP, real AES-256-GCM.

use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::sync::mpsc;
use wirelessfiles_core::config::Settings;
use wirelessfiles_core::crypto::Identity;
use wirelessfiles_core::engine::RoomView;
use wirelessfiles_core::{Command, Engine, Event};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "wf-e2e-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn settings(name: &str, port: u16, auto_accept: bool) -> Settings {
    Settings {
        device_name: name.to_string(),
        port,
        encrypt_by_default: true,
        download_dir: String::new(),
        auto_accept,
        identity_secret: String::new(),
        ..Settings::default()
    }
}

struct Node {
    engine: Engine,
    events: mpsc::UnboundedReceiver<Event>,
}

fn node(name: &str, port: u16, download: &Path, auto_accept: bool) -> Node {
    let (tx, rx) = mpsc::unbounded_channel();
    let engine = Engine::start(
        settings(name, port, auto_accept),
        Identity::generate(),
        download.to_path_buf(),
        tx,
    )
    .unwrap();
    Node { engine, events: rx }
}

async fn wait_for<F>(node: &mut Node, mut predicate: F) -> Option<Event>
where
    F: FnMut(&Event) -> bool,
{
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return None;
        }
        match tokio::time::timeout(remaining, node.events.recv()).await {
            Ok(Some(event)) if predicate(&event) => return Some(event),
            Ok(Some(_)) => continue,
            Ok(None) => return None,
            Err(_) => return None,
        }
    }
}

fn write_file(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn transfers_a_file_with_encryption() {
    let work = temp_dir("enc");
    let inbox = work.join("inbox");
    std::fs::create_dir_all(&inbox).unwrap();

    let source = work.join("source.bin");
    let payload: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(&source, &payload).unwrap();

    let mut host = node("host", 49301, &inbox, true);
    let mut guest = node("guest", 49302, &work.join("guest"), false);

    host.engine.send(Command::Host {
        pin: "123456".into(),
        encrypted: true,
    });
    let room = match wait_for(&mut host, |e| matches!(e, Event::RoomOpened(_))).await {
        Some(Event::RoomOpened(room)) => room,
        _ => panic!("host did not open a room"),
    };
    assert!(room.encrypted);

    guest.engine.send(Command::Join {
        addr: format!("127.0.0.1:{}", room.port),
        pin: "123456".into(),
    });
    let session = wait_for(&mut guest, |e| matches!(e, Event::SessionEstablished(_))).await;
    match session {
        Some(Event::SessionEstablished(view)) => {
            assert!(view.encrypted, "session should be encrypted");
            assert_eq!(view.peer, "host");
            assert_eq!(view.sas.len(), 6);
        }
        other => panic!("guest did not establish a session: {other:?}"),
    }
    wait_for(&mut host, |e| matches!(e, Event::SessionEstablished(_)))
        .await
        .expect("host did not establish a session");

    guest.engine.send(Command::Offer(vec![source.clone()]));

    let done = wait_for(&mut guest, |e| matches!(e, Event::TransferDone { .. })).await;
    match done {
        Some(Event::TransferDone { direction, files, .. }) => {
            assert_eq!(direction, wirelessfiles_core::proto::Direction::Sending);
            assert_eq!(files, 1);
        }
        other => panic!("transfer did not finish: {other:?}"),
    }

    let received = wait_for(&mut host, |e| matches!(e, Event::TransferDone { .. })).await;
    assert!(matches!(received, Some(Event::TransferDone { .. })));

    let saved = inbox.join("source.bin");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !saved.exists() && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let got = std::fs::read(&saved).expect("the received file should exist");
    assert_eq!(got, payload);

    let _ = std::fs::remove_dir_all(&work);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn transfers_without_encryption() {
    let work = temp_dir("plain");
    let inbox = work.join("inbox");
    std::fs::create_dir_all(&inbox).unwrap();

    let source = write_file(&work, "note.txt", b"plain transfer payload, no extension rules");

    let mut host = node("host", 49311, &inbox, true);
    let mut guest = node("guest", 49312, &work.join("guest"), false);

    host.engine.send(Command::Host {
        pin: "abcdef".into(),
        encrypted: false,
    });
    let room = match wait_for(&mut host, |e| matches!(e, Event::RoomOpened(_))).await {
        Some(Event::RoomOpened(room)) => room,
        _ => panic!("host did not open a room"),
    };
    assert!(!room.encrypted);

    guest.engine.send(Command::Join {
        addr: format!("localhost:{}", room.port),
        pin: "abcdef".into(),
    });
    match wait_for(&mut guest, |e| matches!(e, Event::SessionEstablished(_))).await {
        Some(Event::SessionEstablished(view)) => assert!(!view.encrypted),
        other => panic!("guest did not connect: {other:?}"),
    }
    wait_for(&mut host, |e| matches!(e, Event::SessionEstablished(_))).await;

    guest.engine.send(Command::Offer(vec![source]));

    let done = wait_for(&mut host, |e| matches!(e, Event::TransferDone { .. })).await;
    assert!(matches!(done, Some(Event::TransferDone { .. })));

    let saved = inbox.join("note.txt");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !saved.exists() && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(
        std::fs::read(&saved).unwrap(),
        b"plain transfer payload, no extension rules"
    );

    let _ = std::fs::remove_dir_all(&work);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rejects_a_wrong_pin() {
    let work = temp_dir("pin");
    let mut host = node("host", 49321, &work, true);
    let mut guest = node("guest", 49322, &work, false);

    host.engine.send(Command::Host {
        pin: "111111".into(),
        encrypted: true,
    });
    let room = match wait_for(&mut host, |e| matches!(e, Event::RoomOpened(_))).await {
        Some(Event::RoomOpened(room)) => room,
        _ => panic!("host did not open a room"),
    };

    guest.engine.send(Command::Join {
        addr: format!("127.0.0.1:{}", room.port),
        pin: "999999".into(),
    });

    let error = wait_for(&mut guest, |e| matches!(e, Event::Error(_))).await;
    match error {
        Some(Event::Error(reason)) => {
            assert!(
                reason.contains("PIN does not match"),
                "unexpected error text: {reason}"
            );
        }
        other => panic!("a wrong PIN must be rejected, got {other:?}"),
    }

    let _ = std::fs::remove_dir_all(&work);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sends_file_without_extension() {
    let work = temp_dir("noext");
    let inbox = work.join("inbox");
    std::fs::create_dir_all(&inbox).unwrap();

    let source = write_file(&work, "binarydump", &[0u8, 1, 2, 3, 0xff, 0xfe, 0x00]);

    let mut host = node("host", 49331, &inbox, true);
    let mut guest = node("guest", 49332, &work.join("guest"), false);

    host.engine.send(Command::Host {
        pin: "4321".into(),
        encrypted: true,
    });
    let room = match wait_for(&mut host, |e| matches!(e, Event::RoomOpened(_))).await {
        Some(Event::RoomOpened(room)) => room,
        _ => panic!("host did not open a room"),
    };

    guest.engine.send(Command::Join {
        addr: format!("127.0.0.1:{}", room.port),
        pin: "4321".into(),
    });
    wait_for(&mut guest, |e| matches!(e, Event::SessionEstablished(_))).await;
    wait_for(&mut host, |e| matches!(e, Event::SessionEstablished(_))).await;

    guest.engine.send(Command::Offer(vec![source]));

    let saved = inbox.join("binarydump");
    let deadline = std::time::Instant::now() + Duration::from_secs(8);
    while !saved.exists() && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(std::fs::read(&saved).unwrap(), vec![0u8, 1, 2, 3, 0xff, 0xfe, 0x00]);

    let _ = std::fs::remove_dir_all(&work);
}

async fn connect(host: &mut Node, guest: &mut Node, pin: &str, encrypted: bool) -> RoomView {
    host.engine.send(Command::Host {
        pin: pin.into(),
        encrypted,
    });
    let room = match wait_for(host, |e| matches!(e, Event::RoomOpened(_))).await {
        Some(Event::RoomOpened(room)) => room,
        _ => panic!("host did not open a room"),
    };
    guest.engine.send(Command::Join {
        addr: format!("127.0.0.1:{}", room.port),
        pin: pin.into(),
    });
    match wait_for(guest, |e| matches!(e, Event::SessionEstablished(_))).await {
        Some(Event::SessionEstablished(_)) => {}
        other => panic!("guest did not connect: {other:?}"),
    }
    match wait_for(host, |e| matches!(e, Event::SessionEstablished(_))).await {
        Some(Event::SessionEstablished(_)) => {}
        other => panic!("host did not establish: {other:?}"),
    }
    room
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sends_several_files_in_one_offer() {
    let work = temp_dir("multi");
    let inbox = work.join("inbox");
    std::fs::create_dir_all(&inbox).unwrap();

    let a = write_file(&work, "one", b"first file with no extension");
    let b = write_file(&work, "two.png", &[0x89, b'P', b'N', b'G', 1, 2, 3, 4]);
    let c = write_file(&work, "three.pdf", b"%PDF-1.4 fake");

    let mut host = node("host", 49341, &inbox, true);
    let mut guest = node("guest", 49342, &work.join("guest"), false);
    connect(&mut host, &mut guest, "5555", true).await;

    guest.engine.send(Command::Offer(vec![a, b, c]));

    let done = wait_for(&mut guest, |e| matches!(e, Event::TransferDone { .. })).await;
    match done {
        Some(Event::TransferDone { direction, files, .. }) => {
            assert_eq!(direction, wirelessfiles_core::proto::Direction::Sending);
            assert_eq!(files, 3);
        }
        other => panic!("sender did not finish: {other:?}"),
    }
    let done = wait_for(&mut host, |e| matches!(e, Event::TransferDone { .. })).await;
    match done {
        Some(Event::TransferDone { files, .. }) => assert_eq!(files, 3),
        other => panic!("receiver did not finish: {other:?}"),
    }

    for (name, expected) in [
        ("one", b"first file with no extension".to_vec()),
        ("two.png", vec![0x89, b'P', b'N', b'G', 1, 2, 3, 4]),
        ("three.pdf", b"%PDF-1.4 fake".to_vec()),
    ] {
        let path = inbox.join(name);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !path.exists() && std::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(std::fs::read(&path).unwrap(), expected, "mismatch for {name}");
    }

    let _ = std::fs::remove_dir_all(&work);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn host_can_send_to_guest() {
    let work = temp_dir("hostsend");
    let guest_inbox = work.join("guest-inbox");
    let host_inbox = work.join("host-inbox");
    std::fs::create_dir_all(&guest_inbox).unwrap();
    std::fs::create_dir_all(&host_inbox).unwrap();

    let payload = vec![7u8; 500_000];
    let source = write_file(&work, "from-host.dat", &payload);

    let mut host = node("host", 49351, &host_inbox, false);
    let mut guest = node("guest", 49352, &guest_inbox, true);
    connect(&mut host, &mut guest, "7777", true).await;

    // The host offers first this time.
    host.engine.send(Command::Offer(vec![source.clone()]));

    let done = wait_for(&mut host, |e| matches!(e, Event::TransferDone { .. })).await;
    match done {
        Some(Event::TransferDone { direction, files, .. }) => {
            assert_eq!(direction, wirelessfiles_core::proto::Direction::Sending);
            assert_eq!(files, 1);
        }
        other => panic!("host transfer did not finish: {other:?}"),
    }
    let done = wait_for(&mut guest, |e| matches!(e, Event::TransferDone { .. })).await;
    assert!(matches!(done, Some(Event::TransferDone { .. })));

    let saved = guest_inbox.join("from-host.dat");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !saved.exists() && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(std::fs::read(&saved).unwrap(), payload);

    let _ = std::fs::remove_dir_all(&work);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn receiver_can_decline_an_offer() {
    let work = temp_dir("decline");
    let inbox = work.join("inbox");
    std::fs::create_dir_all(&inbox).unwrap();
    let source = write_file(&work, "wanted.bin", &[1u8; 1024]);

    let mut host = node("host", 49361, &inbox, false);
    let mut guest = node("guest", 49362, &work.join("guest"), false);
    connect(&mut host, &mut guest, "8888", true).await;

    guest.engine.send(Command::Offer(vec![source.clone()]));

    // Host must see the offer, then decline it.
    let offer = wait_for(&mut host, |e| matches!(e, Event::Offer(_))).await;
    let transfer = match offer {
        Some(Event::Offer(view)) => view.transfer,
        other => panic!("host did not see the offer: {other:?}"),
    };
    host.engine.send(Command::Decide {
        transfer,
        accept: false,
    });

    let error = wait_for(&mut guest, |e| matches!(e, Event::Error(_))).await;
    match error {
        Some(Event::Error(reason)) => assert!(
            reason.contains("rejected"),
            "unexpected error text: {reason}"
        ),
        other => panic!("sender should learn about the rejection, got {other:?}"),
    }

    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !inbox.join("wanted.bin").exists(),
        "a declined file must not be written"
    );

    let _ = std::fs::remove_dir_all(&work);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn closed_room_stops_accepting_and_can_reopen() {
    let work = temp_dir("stoproom");
    let inbox = work.join("inbox");
    std::fs::create_dir_all(&inbox).unwrap();

    let mut host = node("host", 49371, &inbox, true);

    // Open a room, then close it the way the UI does.
    host.engine.send(Command::Host {
        pin: "4321".into(),
        encrypted: false,
    });
    let room = match wait_for(&mut host, |e| matches!(e, Event::RoomOpened(_))).await {
        Some(Event::RoomOpened(room)) => room,
        other => panic!("host did not open a room: {other:?}"),
    };

    host.engine.send(Command::StopHost);
    match wait_for(&mut host, |e| matches!(e, Event::RoomClosed)).await {
        Some(Event::RoomClosed) => {}
        other => panic!("host did not report the room closing: {other:?}"),
    }

    // A closed room must stop listening. Give the listener a moment to shut down.
    tokio::time::sleep(Duration::from_millis(400)).await;
    let target = format!("127.0.0.1:{}", room.port);
    if tokio::net::TcpStream::connect(&target).await.is_ok() {
        panic!("the room still accepts connections after it was closed");
    }

    // And the same engine must be able to open a new room afterwards.
    host.engine.send(Command::Host {
        pin: "9999".into(),
        encrypted: false,
    });
    match wait_for(&mut host, |e| matches!(e, Event::RoomOpened(_))).await {
        Some(Event::RoomOpened(_)) => {}
        other => panic!("host could not reopen a room: {other:?}"),
    }

    let _ = std::fs::remove_dir_all(&work);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn discovery_finds_a_hosted_room_on_the_same_machine() {
    let work = temp_dir("discovery");
    let inbox = work.join("inbox");
    std::fs::create_dir_all(&inbox).unwrap();

    let mut host = node("discovery-host", 49381, &inbox, false);
    let mut guest = node("discovery-guest", 49382, &work.join("guest"), false);

    host.engine.send(Command::Host {
        pin: "998877".into(),
        encrypted: true,
    });
    assert!(wait_for(&mut host, |e| matches!(e, Event::RoomOpened(_)))
        .await
        .is_some(), "host did not open a room");

    let found = wait_for(&mut guest, |e| match e {
        Event::Peers(peers) => peers.iter().any(|peer| {
            peer.name == "discovery-host" && peer.port == 49381 && peer.encrypted
        }),
        _ => false,
    })
    .await;
    assert!(found.is_some(), "guest did not discover the hosted room");
}


#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn auto_accept_receives_without_offer_prompt() {
    let work = temp_dir("autoaccept");
    let inbox = work.join("inbox");
    std::fs::create_dir_all(&inbox).unwrap();
    let source = write_file(&work, "auto.bin", &[5u8; 4096]);

    let mut host = node("host", 49391, &inbox, true);
    let mut guest = node("guest", 49392, &work.join("guest"), false);
    connect(&mut host, &mut guest, "2468", true).await;

    guest.engine.send(Command::Offer(vec![source]));

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut saw_offer = false;
    let mut finished = false;
    while tokio::time::Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(remaining, host.events.recv()).await {
            Ok(Some(Event::Offer(_))) => saw_offer = true,
            Ok(Some(Event::TransferDone { .. })) => {
                finished = true;
                break;
            }
            Ok(Some(_)) => {}
            _ => break,
        }
    }
    assert!(finished, "auto accepted transfer did not finish");
    assert!(
        !saw_offer,
        "auto accept must not emit an offer that shows the Accept button"
    );

    let saved = inbox.join("auto.bin");
    assert_eq!(std::fs::read(&saved).unwrap(), vec![5u8; 4096]);

    let _ = std::fs::remove_dir_all(&work);
}


#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn updated_auto_accept_applies_without_restart() {
    let work = temp_dir("autoaccept-update");
    let inbox = work.join("inbox");
    std::fs::create_dir_all(&inbox).unwrap();
    let source = write_file(&work, "live.bin", &[9u8; 2048]);

    let mut host = node("host", 49401, &inbox, false);
    let mut guest = node("guest", 49402, &work.join("guest"), false);
    connect(&mut host, &mut guest, "1357", true).await;

    host.engine.send(Command::UpdateSettings {
        device_name: "host".into(),
        port: 49401,
        auto_accept: true,
        download_dir: inbox.clone(),
    });
    // Give the engine command loop a moment to apply the update to the live
    // session before the offer arrives.
    tokio::time::sleep(Duration::from_millis(100)).await;

    guest.engine.send(Command::Offer(vec![source]));

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut saw_offer = false;
    let mut finished = false;
    while tokio::time::Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(remaining, host.events.recv()).await {
            Ok(Some(Event::Offer(_))) => saw_offer = true,
            Ok(Some(Event::TransferDone { .. })) => {
                finished = true;
                break;
            }
            Ok(Some(_)) => {}
            _ => break,
        }
    }
    assert!(finished, "live auto accept transfer did not finish");
    assert!(!saw_offer, "live update still showed the accept prompt");
    assert_eq!(std::fs::read(inbox.join("live.bin")).unwrap(), vec![9u8; 2048]);

    let _ = std::fs::remove_dir_all(&work);
}
