//! Последняя удачная домашняя сеть нужна только для подсказки в списке.
//! Ни разрешение Windows, ни согласие на показ не восстанавливаются из файла.

use std::fs;
use std::io::{self, Write};
use std::os::windows::fs::MetadataExt;
use std::path::Path;

use ipnet::Ipv4Net;
use screen_bridge_core::windows_network::private_network;
use sha2::{Digest, Sha256};

const NAME: &str = "home-network.bin";

pub(super) fn fingerprint(network: Ipv4Net, id: &str) -> [u8; 64] {
    let mut result = [0; 64];
    result[..32].copy_from_slice(&Sha256::digest(network.to_string()));
    result[32..].copy_from_slice(&Sha256::digest(id));
    result
}

fn read(path: &Path) -> Option<[u8; 64]> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.file_attributes() & 0x400 != 0 || meta.len() != 64 {
        return None;
    }
    fs::read(path).ok()?.try_into().ok()
}

pub(super) fn load(dir: &Path) -> Option<Ipv4Net> {
    let saved = read(&dir.join(NAME))?;
    let (_, candidate) = screen_bridge_portable::interfaces()
        .ok()?
        .into_iter()
        .find(|(_, net)| !net.addr().is_loopback() && fingerprint(*net, "")[..32] == saved[..32])?;
    let now = private_network(candidate.addr()).ok()?;
    (now.prefix == candidate.prefix_len() && fingerprint(candidate, &now.id) == saved)
        .then_some(candidate)
}

pub(super) fn save(dir: &Path, digest: &[u8; 64]) -> io::Result<()> {
    let path = dir.join(NAME);
    if path.try_exists()? && read(&path).is_none() {
        return Ok(());
    }
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(digest)?;
    file.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_address_on_a_different_network_does_not_match() {
        let dir = tempfile::tempdir().unwrap();
        let net = "192.168.10.4/23".parse().unwrap();
        let choice = fingerprint(net, "adapter-network-1");
        assert_ne!(choice, fingerprint(net, "adapter-network-2"));
        assert_ne!(
            choice,
            fingerprint("192.168.10.4/24".parse().unwrap(), "adapter-network-1")
        );
        save(dir.path(), &choice).unwrap();
        let path = dir.path().join(NAME);
        assert_eq!(read(&path), Some(choice));
        fs::write(&path, "invalid").unwrap();
        save(dir.path(), &choice).unwrap();
        assert_eq!(fs::read(path).unwrap(), b"invalid");
    }
}
