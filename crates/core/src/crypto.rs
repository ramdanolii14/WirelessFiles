//! Identity keys, ephemeral keys, key agreement and AES-256-GCM sealing.
//!
//! Threat model for the encrypted mode:
//!   * The room PIN is the only shared secret. It is never sent over the wire.
//!   * Each side contributes an ephemeral X25519 key so the session key is
//!     forward secret: a later leak of a static identity key does not reveal
//!     old sessions.
//!   * A triple Diffie-Hellman mix (ephemeral/ephemeral, static/ephemeral,
//!     ephemeral/static) is hashed with HKDF using the handshake transcript as
//!     salt. This is the same shape as Noise XX.
//!   * Both sides derive the same six digit short authentication string from
//!     the session key. An active man in the middle cannot make both sides
//!     derive the same key without the PIN, and even if it guessed, the two
//!     displayed codes would differ. Comparing the codes is the final check.
//!   * File payloads are sealed with AES-256-GCM under a counter nonce, so a
//!     tampered or reordered frame fails authentication and aborts the transfer.

use aes_gcm::{aead::Aead, Aes256Gcm, KeyInit, Nonce};
use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use hkdf::Hkdf;
use rand::rngs::OsRng;
use sha2::Sha256;
use x25519_dalek::{PublicKey, StaticSecret};

/// Long term device identity. Persisted as base64 inside the config file.
#[derive(Clone)]
pub struct Identity {
    secret: StaticSecret,
}

impl Identity {
    pub fn generate() -> Self {
        Self {
            secret: StaticSecret::random_from_rng(OsRng),
        }
    }

    pub fn from_base64(encoded: &str) -> Result<Self> {
        let raw = B64
            .decode(encoded.trim())
            .context("identity key is not valid base64")?;
        if raw.len() != 32 {
            bail!("identity key must be 32 bytes, got {}", raw.len());
        }
        let mut bytes = [0u8; 32];
        bytes.copy_from_slice(&raw);
        Ok(Self {
            secret: StaticSecret::from(bytes),
        })
    }

    pub fn secret_bytes(&self) -> [u8; 32] {
        self.secret.to_bytes()
    }

    pub fn from_raw(bytes: [u8; 32]) -> Self {
        Self {
            secret: StaticSecret::from(bytes),
        }
    }

    pub fn secret_base64(&self) -> String {
        B64.encode(self.secret.to_bytes())
    }

    pub fn public_base64(&self) -> String {
        public_key_base64(&self.public_bytes())
    }

    pub fn public_bytes(&self) -> [u8; 32] {
        PublicKey::from(&self.secret).to_bytes()
    }

    /// A copy for handing to a session. The secret is cloned, so both stay
    /// valid and independent.
    pub fn clone_identity(&self) -> Identity {
        Identity {
            secret: StaticSecret::from(self.secret.to_bytes()),
        }
    }

    /// Diffie-Hellman against a remote static public key.
    pub fn agree_static(&self, remote: &[u8; 32]) -> [u8; 32] {
        let pk = PublicKey::from(*remote);
        self.secret.diffie_hellman(&pk).to_bytes()
    }

    /// Diffie-Hellman against a remote ephemeral public key.
    pub fn agree_ephemeral(&self, remote: &[u8; 32]) -> [u8; 32] {
        self.agree_static(remote)
    }
}

/// Encode a public key the same way everywhere, so the key shown for a peer
/// matches the public key shown in the other device's settings.
pub fn public_key_base64(bytes: &[u8; 32]) -> String {
    B64.encode(bytes)
}

/// Per connection ephemeral key pair.
pub struct Ephemeral {
    secret: StaticSecret,
    public: [u8; 32],
}

impl Ephemeral {
    pub fn generate() -> Self {
        let secret = StaticSecret::random_from_rng(OsRng);
        let public = PublicKey::from(&secret).to_bytes();
        Self { secret, public }
    }

    pub fn public_bytes(&self) -> [u8; 32] {
        self.public
    }

    pub fn agree(&self, remote: &[u8; 32]) -> [u8; 32] {
        let pk = PublicKey::from(*remote);
        self.secret.diffie_hellman(&pk).to_bytes()
    }
}

/// Random bytes helper.
pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut out = [0u8; N];
    use rand::RngCore;
    OsRng.fill_bytes(&mut out);
    out
}

/// Derive a normal room PIN. Six digits, no leading zero problem because it is
/// rendered as a fixed width string.
pub fn generate_pin() -> String {
    use rand::Rng;
    let mut rng = OsRng;
    let n: u32 = rng.gen_range(0..1_000_000);
    format!("{:06}", n)
}

/// Key material derived from the PIN. The PIN itself never leaves the machine.
pub fn pin_key(pin: &str) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_derive_key("WirelessFiles v1 room pin");
    hasher.update(pin.trim().as_bytes());
    *hasher.finalize().as_bytes()
}

/// Hash of the handshake transcript. Used as HKDF salt and proof input.
pub fn transcript_hash(parts: &[&[u8]]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    for part in parts {
        hasher.update(&(part.len() as u32).to_le_bytes());
        hasher.update(part);
    }
    *hasher.finalize().as_bytes()
}

/// Keyed proof binding a peer to the PIN and the transcript.
pub fn proof(pin_key: &[u8; 32], transcript: &[u8; 32], role: &[u8]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_keyed(pin_key);
    hasher.update(b"proof");
    hasher.update(role);
    hasher.update(transcript);
    *hasher.finalize().as_bytes()
}

/// Verify a proof in constant time.
pub fn verify_proof(expected: &[u8; 32], actual: &[u8; 32]) -> bool {
    expected.ct_eq(actual)
}

trait CtEq {
    fn ct_eq(&self, other: &Self) -> bool;
}

impl CtEq for [u8; 32] {
    fn ct_eq(&self, other: &Self) -> bool {
        let mut diff = 0u8;
        for i in 0..32 {
            diff |= self[i] ^ other[i];
        }
        diff == 0
    }
}

/// Mix the three Diffie-Hellman outputs into a 32 byte session key.
pub fn derive_session_key(dh: &[[u8; 32]; 3], salt: &[u8; 32]) -> [u8; 32] {
    let mut ikm = Vec::with_capacity(96);
    for part in dh {
        ikm.extend_from_slice(part);
    }
    let hk = Hkdf::<Sha256>::new(Some(salt), &ikm);
    let mut out = [0u8; 32];
    hk.expand(b"WirelessFiles v1 session", &mut out)
        .expect("32 bytes is a valid hkdf length");
    out
}

/// Six digit code shown on both devices. Equal codes mean no man in the middle.
pub fn short_auth_string(key: &[u8; 32]) -> String {
    let mut hasher = blake3::Hasher::new_derive_key("WirelessFiles v1 sas");
    hasher.update(key);
    let digest = hasher.finalize();
    let n = u32::from_be_bytes([digest.as_bytes()[0], digest.as_bytes()[1], digest.as_bytes()[2], digest.as_bytes()[3]]);
    let value = n % 1_000_000;
    format!("{:06}", value)
}

/// AES-256-GCM frame sealer. Counter nonces are used once per direction.
pub struct Cipher {
    inner: Aes256Gcm,
}

impl Cipher {
    pub fn from_key(key: &[u8; 32]) -> Self {
        Self {
            inner: Aes256Gcm::new_from_slice(key).expect("32 byte key"),
        }
    }

    /// Encrypt a frame. The counter must never be reused with the same key.
    pub fn seal(&self, counter: u64, plaintext: &[u8]) -> Result<Vec<u8>> {
        let nonce = counter_nonce(counter);
        self.inner
            .encrypt(Nonce::from_slice(&nonce), plaintext)
            .map_err(|_| anyhow!("aes-gcm seal failed"))
    }

    /// Decrypt a frame, failing closed on any tampering.
    pub fn open(&self, counter: u64, ciphertext: &[u8]) -> Result<Vec<u8>> {
        let nonce = counter_nonce(counter);
        self.inner
            .decrypt(Nonce::from_slice(&nonce), ciphertext)
            .map_err(|_| anyhow!("aes-gcm open failed: frame was tampered with or replayed"))
    }
}

fn counter_nonce(counter: u64) -> [u8; 12] {
    let mut nonce = [0u8; 12];
    nonce[4..].copy_from_slice(&counter.to_be_bytes());
    nonce
}

/// Directional AES keys. The two directions must never share a key: both sides
/// start their counter at zero, so reusing one key for both directions would
/// reuse a nonce.
pub fn directional_keys(session: &[u8; 32]) -> ([u8; 32], [u8; 32]) {
    let hk = Hkdf::<Sha256>::new(Some(session), b"WirelessFiles v1 directions");
    let mut c2s = [0u8; 32];
    let mut s2c = [0u8; 32];
    hk.expand(b"client to server", &mut c2s)
        .expect("32 bytes is a valid hkdf length");
    hk.expand(b"server to client", &mut s2c)
        .expect("32 bytes is a valid hkdf length");
    (c2s, s2c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identities_round_trip() {
        let id = Identity::generate();
        let text = id.secret_base64();
        let back = Identity::from_base64(&text).unwrap();
        assert_eq!(id.public_bytes(), back.public_bytes());
        assert_eq!(id.public_base64(), back.public_base64());
    }

    #[test]
    fn session_keys_match() {
        let a_id = Identity::generate();
        let b_id = Identity::generate();
        let a_eph = Ephemeral::generate();
        let b_eph = Ephemeral::generate();

        let a_dh = [
            a_eph.agree(&b_eph.public_bytes()),
            a_id.agree_static(&b_eph.public_bytes()),
            a_eph.agree(&b_id.public_bytes()),
        ];
        let b_dh = [
            b_eph.agree(&a_eph.public_bytes()),
            b_eph.agree(&a_id.public_bytes()),
            b_id.agree_static(&a_eph.public_bytes()),
        ];
        let salt = transcript_hash(&[b"transcript"]);
        let ka = derive_session_key(&a_dh, &salt);
        let kb = derive_session_key(&b_dh, &salt);
        assert_eq!(ka, kb);
        assert_eq!(short_auth_string(&ka), short_auth_string(&kb));
    }

    #[test]
    fn wrong_pin_produces_different_key() {
        let a_id = Identity::generate();
        let b_id = Identity::generate();
        let a_eph = Ephemeral::generate();
        let b_eph = Ephemeral::generate();
        let dh = [
            a_eph.agree(&b_eph.public_bytes()),
            a_id.agree_static(&b_eph.public_bytes()),
            a_eph.agree(&b_id.public_bytes()),
        ];
        let salt = transcript_hash(&[&pin_key("111111")]);
        let salt2 = transcript_hash(&[&pin_key("222222")]);
        assert_ne!(derive_session_key(&dh, &salt), derive_session_key(&dh, &salt2));
    }

    #[test]
    fn cipher_round_trip_and_tamper() {
        let key = [7u8; 32];
        let cipher = Cipher::from_key(&key);
        let sealed = cipher.seal(1, b"payload").unwrap();
        assert_eq!(cipher.open(1, &sealed).unwrap(), b"payload");
        assert!(cipher.open(2, &sealed).is_err());

        let mut broken = sealed.clone();
        broken[0] ^= 0xff;
        assert!(cipher.open(1, &broken).is_err());
    }

    #[test]
    fn proof_rejects_wrong_pin() {
        let transcript = transcript_hash(&[b"hello"]);
        let good = proof(&pin_key("123456"), &transcript, b"client");
        assert!(verify_proof(&good, &good));
        let bad = proof(&pin_key("123457"), &transcript, b"client");
        assert!(!verify_proof(&good, &bad));
    }

    #[test]
    fn pin_is_six_digits() {
        for _ in 0..64 {
            let pin = generate_pin();
            assert_eq!(pin.len(), 6);
            assert!(pin.chars().all(|c| c.is_ascii_digit()));
        }
    }
}
