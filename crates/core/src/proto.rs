//! Wire protocol definitions.
//!
//! Every connection starts with an unencrypted handshake that proves knowledge
//! of the room PIN and derives a session key. After the handshake, payload
//! frames are optionally sealed with AES-256-GCM, depending on the mode the
//! host selected when the room was opened.

use serde::{Deserialize, Serialize};

/// Bumped whenever the wire format changes in a breaking way.
pub const PROTOCOL_VERSION: u16 = 1;

/// Description of one file inside an offer.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileMeta {
    /// Index inside the offer.
    pub index: u32,
    /// File name only, never a path.
    pub name: String,
    /// Size in bytes.
    pub size: u64,
    /// Last modified time in seconds since the Unix epoch, zero if unknown.
    pub modified: u64,
}

/// Control frames. Raw file bytes travel in separate data chunks.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Frame {
    /// First message from the connecting side.
    Hello {
        version: u16,
        name: String,
        /// Long term identity public key.
        id: [u8; 32],
        /// Ephemeral X25519 public key.
        eph: [u8; 32],
    },
    /// Response from the hosting side. Carries the encryption decision.
    HelloAck {
        version: u16,
        name: String,
        id: [u8; 32],
        eph: [u8; 32],
        encrypted: bool,
    },
    /// Key confirmation bound to the PIN and the handshake transcript.
    Proof { tag: [u8; 32] },
    /// Both sides are ready and the cipher is active.
    Ready,
    /// A set of files is offered. The receiver answers with Accept or Reject.
    Offer {
        transfer: u64,
        files: Vec<FileMeta>,
    },
    Accept {
        transfer: u64,
        accepted: Vec<u32>,
    },
    Reject {
        transfer: u64,
        reason: String,
    },
    /// A single file starts. Data chunks follow until FileEnd.
    FileBegin {
        transfer: u64,
        file: FileMeta,
    },
    FileEnd {
        transfer: u64,
        digest: [u8; 32],
    },
    FileAbort {
        transfer: u64,
        reason: String,
    },
    /// Keepalive, answered with Pong.
    Ping,
    /// Answer to Ping.
    Pong,
    /// Graceful close.
    Bye { reason: String },
}

/// Tagged message header: a control frame or a raw file chunk.
pub const TAG_FRAME: u8 = 0;
pub const TAG_DATA: u8 = 1;

/// Largest control frame accepted, protects memory from a hostile length.
pub const MAX_FRAME_LEN: u32 = 1 << 20;
/// Largest data chunk accepted.
pub const MAX_DATA_LEN: u32 = 4 << 20;
/// Chunk size used when sending files.
pub const CHUNK_SIZE: usize = 256 * 1024;

/// Which side of the connection a device is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Client,
    Server,
}

impl Role {
    pub fn proof_label(self) -> &'static [u8] {
        match self {
            Role::Client => b"client",
            Role::Server => b"server",
        }
    }
}

/// Direction of a transfer, from the local point of view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Sending,
    Receiving,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip_postcard() {
        let frame = Frame::Offer {
            transfer: 42,
            files: vec![FileMeta {
                index: 0,
                name: "notes.tar.gz".into(),
                size: 1234,
                modified: 99,
            }],
        };
        let bytes = postcard::to_allocvec(&frame).unwrap();
        let back: Frame = postcard::from_bytes(&bytes).unwrap();
        match back {
            Frame::Offer { transfer, files } => {
                assert_eq!(transfer, 42);
                assert_eq!(files[0].name, "notes.tar.gz");
                assert_eq!(files[0].size, 1234);
            }
            other => panic!("unexpected frame {other:?}"),
        }
    }
}
