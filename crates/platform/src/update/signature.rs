// SPDX-License-Identifier: Apache-2.0
//! Every release has a file SIGNATURES beside its programs, a line for each: the Ed25519
//! signature in hex, two spaces, the name. scripts/sign-update.sh writes it.
//!
//! What is signed is the name, a line feed and the content. The name has the version in it, so
//! an old program cannot be passed off as a new one.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use ed25519_compact::{PublicKey, Signature};

/// The other half is a secret of the repository. HITPAD_UPDATE_KEY is for builds that try an update
/// out.
const KEY: [u8; 32] = hex(match option_env!("HITPAD_UPDATE_KEY") {
    Some(key) => key,
    None => include_str!("../../../../assets/update.pub"),
});

const fn hex(text: &str) -> [u8; 32] {
    const fn digit(byte: u8) -> u8 {
        match byte {
            b'0'..=b'9' => byte - b'0',
            b'a'..=b'f' => byte - b'a' + 10,
            _ => panic!("the key is 64 digits in lower case"),
        }
    }
    let text = text.as_bytes();
    let mut key = [0; 32];
    let mut at = 0;
    while at < 32 {
        key[at] = digit(text[2 * at]) << 4 | digit(text[2 * at + 1]);
        at += 1;
    }
    key
}

/// The signature of `name` in the text of SIGNATURES.
pub(super) fn find(signatures: &str, name: &str) -> Option<Signature> {
    let line = signatures.lines().find_map(|line| {
        let (signature, file) = line.split_once("  ")?;
        (file == name).then_some(signature)
    })?;
    let mut bytes = [0; 64];
    if line.len() != 128 || !line.is_ascii() {
        return None;
    }
    for (at, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&line[2 * at..2 * at + 2], 16).ok()?;
    }
    Some(Signature::new(bytes))
}

/// Whether hitpad has signed this file under this name.
pub(super) fn is_ours(file: &Path, name: &str, signature: &Signature) -> io::Result<bool> {
    check(file, name, signature, KEY)
}

fn check(file: &Path, name: &str, signature: &Signature, key: [u8; 32]) -> io::Result<bool> {
    let mut file = File::open(file)?;
    let Ok(mut state) = PublicKey::new(key).verify_incremental(signature) else { return Ok(false) };
    state.absorb(name);
    state.absorb("\n");
    // In parts: the whole program does not have to be in the memory for that.
    let mut chunk = vec![0; 1 << 16];
    loop {
        match file.read(&mut chunk) {
            Ok(0) => return Ok(state.verify().is_ok()),
            Ok(count) => state.absorb(&chunk[..count]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_compact::{KeyPair, Seed};

    #[test]
    fn only_the_same_file_under_the_same_name() {
        let pair = KeyPair::from_seed(Seed::new([7; 32]));
        let file = std::env::temp_dir().join(format!("hitpad-signature-{}", std::process::id()));
        let content = vec![42; 200_000];
        std::fs::write(&file, &content).unwrap();
        let name = "hitpad-0.2.0.dmg";
        let signature = pair.sk.sign([name.as_bytes(), b"\n", &content].concat(), None);
        let key = *pair.pk;
        assert!(check(&file, name, &signature, key).unwrap());
        assert!(!check(&file, "hitpad-0.3.0.dmg", &signature, key).unwrap());
        assert!(!check(&file, name, &signature, KEY).unwrap(), "not the key of hitpad");
        assert!(!check(&file, name, &Signature::new([0; 64]), key).unwrap());
        std::fs::write(&file, &content[1..]).unwrap();
        assert!(!check(&file, name, &signature, key).unwrap());
        std::fs::remove_file(&file).unwrap();
    }

    #[test]
    fn finds_the_line_of_the_name() {
        let good = "0a".repeat(64);
        let text =
            format!("{}  a.dmg\n{good}  b.dmg\nzz  c.dmg\n{}  d.dmg\n", "ff".repeat(64), "é".repeat(64));
        assert_eq!(*find(&text, "b.dmg").unwrap(), [10; 64]);
        for name in ["c.dmg", "d.dmg", "e.dmg", ""] {
            assert!(find(&text, name).is_none(), "{name}");
        }
    }
}
