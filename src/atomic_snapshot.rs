//! Install one local JSON snapshot without deleting the last known-good file.
use std::{
    fs::OpenOptions,
    io::{self, Write},
    path::Path,
};

pub(crate) fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    let mut entropy = [0u8; 16];
    getrandom::getrandom(&mut entropy)
        .map_err(|_| io::Error::other("snapshot nonce unavailable"))?;
    let tmp = path.with_extension(format!("tmp.{:032x}", u128::from_le_bytes(entropy)));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&tmp)?;
    let written = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);
    // rename replaces an existing file directly on Linux and Windows.
    // If the destination is locked, leave it untouched.
    if let Err(err) = written.and_then(|_| std::fs::rename(&tmp, path)) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replaces_existing_file_with_private_snapshot() -> io::Result<()> {
        let mut nonce = [0u8; 16];
        getrandom::getrandom(&mut nonce).unwrap();
        let dir =
            std::env::temp_dir().join(format!("snapshot-test-{:x}", u128::from_le_bytes(nonce)));
        std::fs::create_dir(&dir)?;
        let path = dir.join("one.json");
        replace(&path, b"old")?;
        replace(&path, b"new")?;
        assert_eq!(std::fs::read(&path)?, b"new");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path)?.permissions().mode() & 0o777,
                0o600
            );
        }
        std::fs::remove_file(&path)?;
        std::fs::remove_dir(dir)
    }
}
