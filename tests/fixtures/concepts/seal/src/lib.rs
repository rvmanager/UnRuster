pub struct KeyId(pub [u8; 16]);

pub enum Error {
    Disk(String),
    Corrupt(String),
}

pub type Result<T> = std::result::Result<T, Error>;

pub struct SealKey;

impl SealKey {
    pub fn id(&self) -> KeyId {
        KeyId([0; 16])
    }
}

pub struct VaultKey;

impl VaultKey {
    pub fn id(&self) -> KeyId {
        KeyId([1; 16])
    }
}
