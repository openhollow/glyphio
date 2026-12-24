//! Encryption for syncing the user's own snippets between their devices.
//!
//! The first device makes a random 160-bit **sync key**; every other device is given it by the
//! user. The server never sees it. Two values are derived from it with HKDF-SHA256:
//! * the encryption key (XChaCha20-Poly1305), and
//! * a public key id, by which a device can tell that it was given the right key.
//!
//! Being random rather than a password, the key can't be guessed from the key id or from stored
//! records. Each record's id, timestamp and version are authenticated with it, so a server can
//! withhold records but not alter, relabel or invent them. The envelope is specified in
//! `docs/SYNC-PROTOCOL.md`.

use base64::Engine as _;
use chacha20poly1305::aead::{Aead, KeyInit, OsRng, Payload};
use chacha20poly1305::{AeadCore, XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use snippet_store::{Group, PersonalChange, Snippet};
use sync_proto::SealedRec;

use crate::{Result, SyncError};

const KEY_BYTES: usize = 20;
const NONCE_BYTES: usize = 24;
/// Plaintexts are padded to a multiple of this, so short snippets don't show their length.
const PAD: usize = 256;
/// Crockford base32: no I, L, O or U to misread.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// What a sealed record says once opened.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", content = "record", rename_all = "lowercase")]
pub enum PersonalRecord {
    Snippet(Snippet),
    Group(Group),
    /// No longer personal on the device that wrote it. Readers leave their copy alone.
    Moved,
}

/// The user's sync key.
#[derive(Clone)]
pub struct PersonalKey([u8; KEY_BYTES]);

impl std::fmt::Debug for PersonalKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PersonalKey(..)")
    }
}

impl PersonalKey {
    pub fn generate() -> Self {
        let mut bytes = [0u8; KEY_BYTES];
        chacha20poly1305::aead::rand_core::RngCore::fill_bytes(&mut OsRng, &mut bytes);
        Self(bytes)
    }

    /// Read a key as a person types it: any case, any spacing or dashes, O for 0, I or L for 1.
    pub fn parse(text: &str) -> Result<Self> {
        let bad = || SyncError::Other("That isn't a complete sync key. It has 32 letters and digits.".into());
        let mut bits = 0u16;
        let mut held = 0;
        let mut out = Vec::with_capacity(KEY_BYTES);
        for c in text.chars().filter(|c| !c.is_whitespace() && *c != '-') {
            let c = match c.to_ascii_uppercase() {
                'O' => '0',
                'I' | 'L' => '1',
                c => c,
            };
            let v = ALPHABET.iter().position(|a| *a as char == c).ok_or_else(bad)?;
            bits = (bits << 5) | v as u16;
            held += 5;
            if held >= 8 {
                held -= 8;
                out.push((bits >> held) as u8);
                bits &= (1 << held) - 1;
            }
        }
        // 160 bits is exactly 32 characters, so nothing may be left over.
        if held != 0 {
            return Err(bad());
        }
        Ok(Self(out.try_into().map_err(|_| bad())?))
    }

    /// The key as shown to the user: eight groups of four.
    pub fn display(&self) -> String {
        let mut bits = 0u16;
        let mut held = 0;
        let mut out = String::new();
        let mut written = 0;
        for b in self.0 {
            bits = (bits << 8) | b as u16;
            held += 8;
            while held >= 5 {
                held -= 5;
                if written > 0 && written % 4 == 0 {
                    out.push('-');
                }
                out.push(ALPHABET[(bits >> held) as usize & 31] as char);
                written += 1;
                bits &= (1 << held) - 1;
            }
        }
        out
    }

    fn derive<const N: usize>(&self, purpose: &str) -> [u8; N] {
        let mut out = [0u8; N];
        Hkdf::<Sha256>::new(None, &self.0)
            .expand(purpose.as_bytes(), &mut out)
            .expect("a valid HKDF output length");
        out
    }

    /// Public name of this key, safe to give the server.
    pub fn id(&self) -> String {
        self.derive::<16>("glyphio personal key id v1").iter().map(|b| format!("{b:02x}")).collect()
    }

    fn cipher(&self) -> XChaCha20Poly1305 {
        XChaCha20Poly1305::new(&self.derive::<32>("glyphio personal encryption v1").into())
    }

    fn context(&self, id: &str, updated_at: &str, version: i64) -> Vec<u8> {
        format!("glyphio-personal-v1\n{}\n{id}\n{updated_at}\n{version}", self.id()).into_bytes()
    }

    pub fn seal(&self, change: &PersonalChange) -> Result<SealedRec> {
        let (id, updated_at, version, record) = match change {
            PersonalChange::Snippet(s) => {
                let mut s = s.clone();
                if s.deleted_at.is_some() {
                    // A deletion needs no text. Keep none of it on the server.
                    s.trigger.clear();
                    s.replacement.clear();
                    s.variables = None;
                    s.app_scope = None;
                }
                (s.id.clone(), s.updated_at.clone(), s.version, PersonalRecord::Snippet(s))
            }
            PersonalChange::Group(g) => {
                (g.id.clone(), g.updated_at.clone(), g.version, PersonalRecord::Group(g.clone()))
            }
            PersonalChange::Moved { id, updated_at, version } => {
                (id.clone(), updated_at.clone(), *version, PersonalRecord::Moved)
            }
        };
        let mut plain =
            serde_json::to_vec(&record).map_err(|e| SyncError::Other(e.to_string()))?;
        // Trailing spaces are valid JSON whitespace, so readers need no unpadding step.
        plain.resize(plain.len().next_multiple_of(PAD), b' ');
        let nonce = XChaCha20Poly1305::generate_nonce(&mut OsRng);
        let aad = self.context(&id, &updated_at, version);
        let sealed = self
            .cipher()
            .encrypt(&nonce, Payload { msg: &plain, aad: &aad })
            .map_err(|_| SyncError::Other("could not encrypt a snippet".into()))?;
        let mut bytes = nonce.to_vec();
        bytes.extend(sealed);
        Ok(SealedRec {
            id,
            updated_at,
            version,
            sealed: base64::engine::general_purpose::STANDARD.encode(bytes),
        })
    }

    /// Open a record. `None` when it wasn't sealed with this key, was altered, or is of a kind
    /// this version doesn't know.
    pub fn open(&self, rec: &SealedRec) -> Option<PersonalRecord> {
        let bytes = base64::engine::general_purpose::STANDARD.decode(&rec.sealed).ok()?;
        if bytes.len() < NONCE_BYTES {
            return None;
        }
        let (nonce, sealed) = bytes.split_at(NONCE_BYTES);
        let aad = self.context(&rec.id, &rec.updated_at, rec.version);
        let plain = self
            .cipher()
            .decrypt(XNonce::from_slice(nonce), Payload { msg: sealed, aad: &aad })
            .ok()?;
        let mut record = serde_json::from_slice(&plain).ok()?;
        match &mut record {
            PersonalRecord::Snippet(s) => {
                s.id = rec.id.clone();
                s.updated_at = rec.updated_at.clone();
                s.version = rec.version;
                s.team = None;
            }
            PersonalRecord::Group(g) => {
                g.id = rec.id.clone();
                g.updated_at = rec.updated_at.clone();
                g.version = rec.version;
                g.team = None;
            }
            PersonalRecord::Moved => {}
        }
        Some(record)
    }
}

/// Where the sync key is kept on this device.
pub trait KeyStore: Send + Sync {
    fn load(&self) -> Result<Option<PersonalKey>>;
    fn save(&self, key: &PersonalKey) -> Result<()>;
    fn delete(&self);
}

/// The OS keychain, beside the sync credential.
pub struct Keychain;

impl KeyStore for Keychain {
    fn load(&self) -> Result<Option<PersonalKey>> {
        crate::auth::keychain_get(crate::auth::KEY_PERSONAL)?
            .map(|t| PersonalKey::parse(&t))
            .transpose()
    }
    fn save(&self, key: &PersonalKey) -> Result<()> {
        crate::auth::keychain_set(crate::auth::KEY_PERSONAL, &key.display())
    }
    fn delete(&self) {
        crate::auth::keychain_delete(crate::auth::KEY_PERSONAL)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn moved() -> PersonalChange {
        PersonalChange::Moved {
            id: "a".into(),
            updated_at: "2026-12-24T00:00:00.000Z".into(),
            version: 3,
        }
    }

    #[test]
    fn keys_survive_being_typed_by_hand() {
        let key = PersonalKey::generate();
        let shown = key.display();
        assert_eq!(shown.len(), 39, "{shown}");
        let typed = shown.to_lowercase().replace('-', " ").replace('0', "o").replace('1', "l");
        assert_eq!(PersonalKey::parse(&typed).unwrap().id(), key.id());
        assert!(PersonalKey::parse(&shown[..38]).is_err(), "a character short");
        assert!(PersonalKey::parse(&format!("{shown}0")).is_err(), "a character over");
        assert!(PersonalKey::parse("").is_err());
        assert_ne!(PersonalKey::generate().id(), key.id());
    }

    /// Fixed values: a change here would lock every existing device out of its own records.
    #[test]
    fn derivation_and_envelope_are_stable() {
        let key = PersonalKey::parse("0123-4567-89AB-CDEF-GHJK-MNPQ-RSTV-WXYZ").unwrap();
        assert_eq!(key.id(), "b5db1121437287286723fcd2ea13f8f1");
        let rec = SealedRec {
            id: "a".into(),
            updated_at: "2026-12-24T00:00:00.000Z".into(),
            version: 3,
            sealed: "cS5iguNWE7L+6n49jCWc+u69zCBESWAdZGDbam877GJLNOIqFrGukeNyrXm+TDXZtp7wt/wz+hd+Nv93HHJba4Fs\
                     AGh/fqJjRBYnHxHafZlUGLyrB+DyF2r5pfpsIgPaqJZ1rxbEXE9Vi4Zz4slO8rg8ju+3l5yfPNk6SYAncoBv9RsZ\
                     wPHFwCfdcBm1RQd4zMvQu8v8zlgi5h5fyUdetDVLV2U7K7NWpZI8ZGPhChUoalb5igLVeUWr7cJw3//TYsg7e/BE\
                     wWQP1qkUZipZJjrEfj6J4E+c2ZG4JLodO9IGhJ9w9gpGhj+Y9V7sSkEzgIvfchgj+fSu/gXaH111q6rC48KxG5hZ\
                     8x9zOEkEhoGqNi/q7kHkp6H4rfrUsb+W3obzdzRUQvs=".into(),
        };
        assert!(matches!(key.open(&rec), Some(PersonalRecord::Moved)));
    }

    #[test]
    fn altered_or_relabelled_records_do_not_open() {
        let key = PersonalKey::generate();
        let rec = key.seal(&moved()).unwrap();
        assert!(key.open(&rec).is_some());
        assert!(PersonalKey::generate().open(&rec).is_none());
        assert!(key.open(&SealedRec { id: "b".into(), ..rec.clone() }).is_none());
        assert!(key.open(&SealedRec { version: 4, ..rec.clone() }).is_none());
        let later = SealedRec { updated_at: "2026-12-25T00:00:00.000Z".into(), ..rec.clone() };
        assert!(key.open(&later).is_none());
        assert!(key.open(&SealedRec { sealed: "AAAA".into(), ..rec }).is_none());
    }
}
