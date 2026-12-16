//! Length prefixed framing with optional AES-256-GCM sealing.
//!
//! A message on the wire is `tag (1 byte) | length (4 bytes LE) | payload`.
//! The length covers the payload only. When a cipher is active every payload is
//! sealed independently with a per direction counter nonce, so reordering,
//! duplication or truncation is detected.

use anyhow::{bail, Context, Result};
use std::io::ErrorKind;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::crypto::Cipher;
use crate::proto::{Frame, MAX_DATA_LEN, MAX_FRAME_LEN, TAG_DATA, TAG_FRAME};

/// One decoded message.
#[derive(Debug, Clone)]
pub enum Message {
    Frame(Frame),
    Data(Vec<u8>),
}

/// True when an error just means the peer hung up between messages. A clean
/// close looks like an unexpected end of file at a frame boundary, which is
/// normal and should not be reported as a failure.
pub fn is_peer_disconnect(err: &anyhow::Error) -> bool {
    err.chain().any(|cause| {
        matches!(
            cause.downcast_ref::<std::io::Error>().map(|io| io.kind()),
            Some(ErrorKind::UnexpectedEof)
                | Some(ErrorKind::ConnectionReset)
                | Some(ErrorKind::BrokenPipe)
        )
    })
}

/// Encode a control frame payload.
pub fn encode_frame(frame: &Frame) -> Result<Vec<u8>> {
    postcard::to_allocvec(frame).context("failed to encode frame")
}

/// Decode a control frame payload.
pub fn decode_frame(payload: &[u8]) -> Result<Frame> {
    postcard::from_bytes(payload).context("failed to decode frame")
}

fn header(tag: u8, len: usize) -> Result<[u8; 5]> {
    let limit = match tag {
        TAG_FRAME => MAX_FRAME_LEN as usize,
        TAG_DATA => MAX_DATA_LEN as usize,
        other => bail!("unknown message tag {other}"),
    };
    if len > limit {
        bail!("message of {len} bytes exceeds the limit of {limit}");
    }
    let mut out = [0u8; 5];
    out[0] = tag;
    out[1..].copy_from_slice(&(len as u32).to_le_bytes());
    Ok(out)
}

/// Reader half of a connection.
pub struct FrameReader<R> {
    inner: R,
    cipher: Option<Cipher>,
    counter: u64,
}

impl<R: AsyncRead + Unpin> FrameReader<R> {
    pub fn new(inner: R, cipher: Option<Cipher>, counter: u64) -> Self {
        Self {
            inner,
            cipher,
            counter,
        }
    }

    pub fn into_inner(self) -> R {
        self.inner
    }

    /// Read the next payload bytes and tag without interpreting the body.
    pub async fn recv_payload(&mut self) -> Result<(u8, Vec<u8>)> {
        let mut head = [0u8; 5];
        self.inner
            .read_exact(&mut head)
            .await
            .context("connection closed while reading a header")?;
        let tag = head[0];
        let len = u32::from_le_bytes([head[1], head[2], head[3], head[4]]) as usize;
        let limit = match tag {
            TAG_FRAME => MAX_FRAME_LEN as usize,
            TAG_DATA => MAX_DATA_LEN as usize,
            other => bail!("unknown message tag {other}"),
        };
        if len > limit {
            bail!("peer announced {len} bytes which exceeds the limit");
        }
        let mut buf = vec![0u8; len];
        self.inner
            .read_exact(&mut buf)
            .await
            .context("connection closed while reading a payload")?;
        if let Some(cipher) = &self.cipher {
            buf = cipher.open(self.counter, &buf)?;
            self.counter = self
                .counter
                .checked_add(1)
                .context("frame counter overflow")?;
        }
        Ok((tag, buf))
    }

    /// Read the next message, decoding control frames.
    pub async fn recv(&mut self) -> Result<Message> {
        let (tag, body) = self.recv_payload().await?;
        match tag {
            TAG_FRAME => Ok(Message::Frame(decode_frame(&body)?)),
            TAG_DATA => Ok(Message::Data(body)),
            other => bail!("unknown message tag {other}"),
        }
    }
}

/// Writer half of a connection.
pub struct FrameWriter<W> {
    inner: W,
    cipher: Option<Cipher>,
    counter: u64,
}

impl<W: AsyncWrite + Unpin> FrameWriter<W> {
    pub fn new(inner: W, cipher: Option<Cipher>, counter: u64) -> Self {
        Self {
            inner,
            cipher,
            counter,
        }
    }

    pub fn into_inner(self) -> W {
        self.inner
    }

    /// Write raw payload bytes, sealing them when a cipher is active.
    pub async fn send_payload(&mut self, tag: u8, payload: &[u8]) -> Result<()> {
        let body = match &self.cipher {
            Some(cipher) => {
                let sealed = cipher.seal(self.counter, payload)?;
                self.counter = self
                    .counter
                    .checked_add(1)
                    .context("frame counter overflow")?;
                sealed
            }
            None => payload.to_vec(),
        };
        let head = header(tag, body.len())?;
        self.inner
            .write_all(&head)
            .await
            .context("connection lost while writing a header")?;
        self.inner
            .write_all(&body)
            .await
            .context("connection lost while writing a payload")?;
        self.inner.flush().await.context("failed to flush")?;
        Ok(())
    }

    pub async fn send_frame(&mut self, frame: &Frame) -> Result<()> {
        let payload = encode_frame(frame)?;
        self.send_payload(TAG_FRAME, &payload).await
    }

    pub async fn send_data(&mut self, data: &[u8]) -> Result<()> {
        self.send_payload(TAG_DATA, data).await
    }

    pub async fn shutdown(&mut self) {
        let _ = self.inner.shutdown().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::Cipher;
    use crate::proto::FileMeta;

    #[tokio::test]
    async fn round_trip_plain() {
        let (a, b) = tokio::io::duplex(4096);
        let mut writer = FrameWriter::new(a, None, 0);
        let mut reader = FrameReader::new(b, None, 0);

        writer
            .send_frame(&Frame::Offer {
                transfer: 1,
                files: vec![FileMeta {
                    index: 0,
                    name: "a.bin".into(),
                    size: 10,
                    modified: 0,
                }],
            })
            .await
            .unwrap();
        writer.send_data(b"hello").await.unwrap();

        match reader.recv().await.unwrap() {
            Message::Frame(Frame::Offer { files, .. }) => assert_eq!(files[0].name, "a.bin"),
            other => panic!("unexpected {other:?}"),
        }
        match reader.recv().await.unwrap() {
            Message::Data(data) => assert_eq!(data, b"hello"),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[tokio::test]
    async fn round_trip_sealed() {
        let key = [9u8; 32];
        let (a, b) = tokio::io::duplex(8192);
        let mut writer = FrameWriter::new(a, Some(Cipher::from_key(&key)), 0);
        let mut reader = FrameReader::new(b, Some(Cipher::from_key(&key)), 0);

        writer.send_frame(&Frame::Ready).await.unwrap();
        writer.send_data(&[1, 2, 3, 4]).await.unwrap();

        assert!(matches!(reader.recv().await.unwrap(), Message::Frame(Frame::Ready)));
        match reader.recv().await.unwrap() {
            Message::Data(d) => assert_eq!(d, vec![1, 2, 3, 4]),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[tokio::test]
    async fn rejects_oversized_header() {
        let (mut a, b) = tokio::io::duplex(64);
        let mut reader = FrameReader::new(b, None, 0);
        tokio::io::AsyncWriteExt::write_all(&mut a, &[TAG_FRAME, 0xff, 0xff, 0xff, 0xff])
            .await
            .unwrap();
        assert!(reader.recv().await.is_err());
    }
}
