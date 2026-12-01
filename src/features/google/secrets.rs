//! Sealed values in the `secrets` table: ChaCha20-Poly1305 with a random nonce per value
//! and the key in `data/secret.key`. The secret's name is the associated data, so a
//! ciphertext copied under another name does not open. Nothing here logs a value.

use std::io::{Read, Write};
use std::path::Path;

use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{ChaCha20Poly1305, Key, KeyInit, Nonce};
use rusqlite::{Connection, OptionalExtension};

pub const KEY_LEN: usize = 32;
const NONCE_LEN: usize = 12;

/// Reads `secret.key`, creating it (mode 0600, 32 random bytes) on first use.
pub fn load_key(path: &Path) -> std::io::Result<[u8; KEY_LEN]> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    match opts.open(path) {
        Ok(mut f) => {
            let mut key = [0u8; KEY_LEN];
            rand::fill(&mut key);
            f.write_all(&key)?;
            f.sync_all()?;
            Ok(key)
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => read_key(path),
        Err(e) => Err(e),
    }
}

fn read_key(path: &Path) -> std::io::Result<[u8; KEY_LEN]> {
    // Another thread or process may still be writing the file it just created.
    for _ in 0..50 {
        let mut bytes = Vec::new();
        std::fs::File::open(path)?.read_to_end(&mut bytes)?;
        if bytes.len() == KEY_LEN {
            let mut key = [0u8; KEY_LEN];
            key.copy_from_slice(&bytes);
            return Ok(key);
        }
        if !bytes.is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    Err(std::io::Error::other("secret.key is not 32 bytes"))
}

/// Encrypts `plain`; returns `(nonce, ciphertext)`.
pub fn seal(key: &[u8; KEY_LEN], name: &str, plain: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let mut nonce = [0u8; NONCE_LEN];
    rand::fill(&mut nonce);
    let cipher = ChaCha20Poly1305::new(&Key::from(*key));
    let ct = cipher
        .encrypt(
            &Nonce::from(nonce),
            Payload {
                msg: plain,
                aad: name.as_bytes(),
            },
        )
        .expect("chacha20poly1305 encryption cannot fail for in-memory input");
    (nonce.to_vec(), ct)
}

/// Decrypts; `None` when the nonce is malformed or the ciphertext, name or key is wrong.
pub fn open(key: &[u8; KEY_LEN], name: &str, nonce: &[u8], ct: &[u8]) -> Option<Vec<u8>> {
    let nonce: [u8; NONCE_LEN] = nonce.try_into().ok()?;
    ChaCha20Poly1305::new(&Key::from(*key))
        .decrypt(
            &Nonce::from(nonce),
            Payload {
                msg: ct,
                aad: name.as_bytes(),
            },
        )
        .ok()
}

pub fn put(
    conn: &Connection,
    key: &[u8; KEY_LEN],
    name: &str,
    value: &str,
) -> rusqlite::Result<()> {
    let (nonce, ct) = seal(key, name, value.as_bytes());
    conn.execute(
        "INSERT INTO secrets (name, nonce, ciphertext) VALUES (?1, ?2, ?3)
         ON CONFLICT(name) DO UPDATE SET nonce = excluded.nonce, ciphertext = excluded.ciphertext",
        (name, nonce, ct),
    )?;
    Ok(())
}

pub fn get(conn: &Connection, key: &[u8; KEY_LEN], name: &str) -> Option<String> {
    let (nonce, ct): (Vec<u8>, Vec<u8>) = conn
        .query_row(
            "SELECT nonce, ciphertext FROM secrets WHERE name = ?1",
            [name],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .ok()??;
    String::from_utf8(open(key, name, &nonce, &ct)?).ok()
}

pub fn exists(conn: &Connection, name: &str) -> bool {
    conn.query_row("SELECT 1 FROM secrets WHERE name = ?1", [name], |_| Ok(()))
        .optional()
        .ok()
        .flatten()
        .is_some()
}

pub fn delete(conn: &Connection, name: &str) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM secrets WHERE name = ?1", [name])?;
    Ok(())
}
