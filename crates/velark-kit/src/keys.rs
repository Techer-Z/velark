//! Keys as text, and a key that outlives the program.
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    path::Path,
};
use velark_native::{Identity, PublicKey};

/// 64 hex digits, to hand a key to somebody.
pub fn key_to_text(key: &PublicKey) -> String {
    key.iter().map(|b| format!("{b:02x}")).collect()
}

/// Reads what `key_to_text` wrote, also in capitals.
pub fn key_from_text(text: &str) -> Option<PublicKey> {
    if text.len() != 64 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut key = [0; 32];
    for (i, byte) in key.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(key)
}

/// The identity whose private key is in this file. Makes one and stores it there if there is
/// no such file, and never writes over one. It blocks.
///
/// Whoever has the file can pose as its owner. On Unix only the user can read a new one,
/// elsewhere it has the permissions of its folder.
pub fn stored_identity(path: &Path) -> io::Result<Identity> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return new_identity(path),
        Err(e) => return Err(e),
    };
    let mut bytes = Vec::new();
    // One more than a key, to tell a longer file from a key.
    file.take(33).read_to_end(&mut bytes)?;
    let private = <[u8; 32]>::try_from(bytes)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "a key file has 32 bytes"))?;
    Ok(Identity::from_private(private))
}

fn new_identity(path: &Path) -> io::Result<Identity> {
    let identity = Identity::generate().map_err(|e| io::Error::other(e.to_string()))?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path)?;
    file.write_all(identity.private())?;
    file.sync_all()?;
    Ok(identity)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_brings_a_key_back() {
        let key: PublicKey = std::array::from_fn(|i| i as u8 * 8);
        let text = key_to_text(&key);
        assert_eq!(key_from_text(&text), Some(key));
        assert_eq!(key_from_text(&text.to_uppercase()), Some(key));
        // The last two have 64 bytes, but not 64 digits.
        for bad in ["", &text[1..], &"+1".repeat(32), &"é".repeat(32)] {
            assert_eq!(key_from_text(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_stored_key_stays_and_other_files_are_left_alone() {
        let name = format!("velark-key-{}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let first = stored_identity(&path).unwrap().public();
        assert_eq!(stored_identity(&path).unwrap().public(), first);
        std::fs::write(&path, b"somebody's notes").unwrap();
        let refused = stored_identity(&path).err().map(|e| e.kind());
        let content = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(refused, Some(io::ErrorKind::InvalidData));
        assert_eq!(content, b"somebody's notes");
    }
}
