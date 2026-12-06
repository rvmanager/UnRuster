//! FIELD_REPORTS 2026-12-06 #3 and #4: a `KeyId` and a `Result` alias that
//! share a spelling with another crate's and are different types.

pub type KeyId = [u8; 8];

pub enum Error {
    Signing(String),
}

pub type Result<T> = std::result::Result<T, Error>;

pub struct PublicKey;

impl PublicKey {
    pub fn id(&self) -> KeyId {
        [0; 8]
    }
}
