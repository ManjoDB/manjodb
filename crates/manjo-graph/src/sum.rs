//! The checksum of every stored value (RFC-0001 §5).
//!
//! No store under the graph notices damaged bytes in ordinary reads
//! (`research/storage/faults.md`). So each value ends with the CRC-32C of its key
//! and itself, and every read checks it. The key is part of it, so a value that
//! turns up under another key is refused too.
//!
//! Only the value of `format` has none: any version must be able to read it.

use manjo_core::Corrupt;

use crate::graph::{Error, Result};
use crate::store::{Read, Write};

const BYTES: usize = 4;

/// A value whose checksum was right. As bytes, it is the value without it.
#[derive(Clone, Debug)]
pub struct Sound<B>(B);

impl<B: AsRef<[u8]>> AsRef<[u8]> for Sound<B> {
    fn as_ref(&self) -> &[u8] {
        let bytes = self.0.as_ref();
        &bytes[..bytes.len() - BYTES]
    }
}

fn sum(key: &[u8], value: &[u8]) -> [u8; BYTES] {
    crc32c::crc32c_append(crc32c::crc32c(key), value).to_be_bytes()
}

/// The bytes to store for a value under a key.
pub fn seal(key: &[u8], value: &[u8]) -> Vec<u8> {
    [value, &sum(key, value)].concat()
}

/// Checks bytes that were stored under a key.
///
/// # Errors
///
/// For any that [`seal`] did not make for this key.
pub fn unseal<B: AsRef<[u8]>>(key: &[u8], stored: B) -> std::result::Result<Sound<B>, Corrupt> {
    let (value, found) = stored.as_ref().split_last_chunk().ok_or(Corrupt)?;
    match sum(key, value) == *found {
        true => Ok(Sound(stored)),
        false => Err(Corrupt),
    }
}

/// Reads a value and checks it.
///
/// # Errors
///
/// Any error of the store, and [`Error::Corrupt`].
pub fn get<'r, R: Read>(read: &'r R, key: &[u8]) -> Result<Option<Sound<R::Bytes<'r>>>> {
    let sound = read.get(key)?.map(|bytes| unseal(key, bytes));
    sound.transpose().map_err(|_| wrong(key))
}

pub(crate) fn put(write: &mut impl Write, key: &[u8], value: &[u8]) -> Result {
    Ok(write.put(key, &seal(key, value))?)
}

pub(crate) fn wrong(key: &[u8]) -> Error {
    Error::Corrupt(format!("the checksum under the key {key:02x?} is wrong"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_checksum_is_crc_32c_of_the_key_and_the_value() {
        // The check value of CRC-32C, for "123456789".
        assert_eq!(seal(b"1234", b"56789"), b"56789\xe3\x06\x92\x83");
        let sealed = seal(b"key", b"value");
        assert_eq!(unseal(b"key", &sealed).unwrap().as_ref(), b"value");
        assert_eq!(unseal(b"key", seal(b"key", b"")).unwrap().as_ref(), b"");
    }

    #[test]
    fn any_changed_bit_is_noticed() {
        let sealed = seal(b"key", b"some value");
        for bit in 0..sealed.len() * 8 {
            let mut changed = sealed.clone();
            changed[bit / 8] ^= 1 << (bit % 8);
            assert!(unseal(b"key", &changed).is_err(), "bit {bit}");
        }
        assert!(unseal(b"kex", &sealed).is_err(), "another key");
        for length in 0..sealed.len() {
            assert!(
                unseal(b"key", &sealed[..length]).is_err(),
                "cut to {length}"
            );
        }
    }
}
