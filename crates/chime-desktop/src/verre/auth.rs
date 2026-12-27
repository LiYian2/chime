use serde::{Deserialize, Serialize};

// No Debug for either type. Only the exchanged session may be stored.
pub(super) enum Access {
    Launch { port: u16, token: String },
    Local(Session),
}

#[derive(Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields)]
pub(super) struct Session {
    pub port: u16,
    pub session: String,
}

pub(super) fn valid(secret: &str) -> bool {
    secret.len() == 64
        && secret
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

impl Access {
    pub fn parse(input: &str) -> Result<Self, ()> {
        let input = input.trim();
        if valid(input) {
            return Ok(Self::Local(Session {
                port: 47600,
                session: input.into(),
            }));
        }
        let (host, token) = input
            .strip_prefix("http://")
            .and_then(|s| s.split_once("/#token="))
            .ok_or(())?;
        let (name, port) = host.split_once(':').ok_or(())?;
        if !matches!(name, "127.0.0.1" | "localhost")
            || !port.bytes().all(|b| b.is_ascii_digit())
            || !valid(token)
        {
            return Err(());
        }
        let port = port.parse::<u16>().ok().filter(|&n| n > 0).ok_or(())?;
        Ok(Self::Launch {
            port,
            token: token.into(),
        })
    }

    pub fn port(&self) -> u16 {
        match self {
            Self::Local(s) => s.port,
            Self::Launch { port, .. } => *port,
        }
    }
}

#[cfg(unix)]
pub(super) use saved::{forget, load, save};

#[cfg(unix)]
mod saved {
    use super::{valid, Session};
    use rustix::{fs::OFlags, process::geteuid};
    use std::{
        fs::{self, Metadata, OpenOptions},
        io::{Error, ErrorKind, Read, Result, Write},
        os::unix::fs::{MetadataExt, OpenOptionsExt},
        path::Path,
    };

    const FILE: &str = "verre.session";

    fn permissions(ok: bool) -> Result<()> {
        ok.then_some(())
            .ok_or_else(|| ErrorKind::PermissionDenied.into())
    }

    fn private_dir(dir: &Path) -> Result<()> {
        let meta = dir.symlink_metadata()?;
        permissions(meta.is_dir() && meta.uid() == geteuid().as_raw() && meta.mode() & 0o022 == 0)
    }

    fn own_file(meta: &Metadata) -> Result<()> {
        permissions(meta.is_file() && meta.uid() == geteuid().as_raw() && meta.nlink() == 1)
    }

    pub(crate) fn load(dir: &Path) -> Result<Option<Session>> {
        let path = dir.join(FILE);
        match path.symlink_metadata() {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            meta => own_file(&meta?)?,
        }
        private_dir(dir)?;
        let file = OpenOptions::new()
            .read(true)
            .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
            .open(path)?;
        let meta = file.metadata()?;
        own_file(&meta)?;
        permissions(meta.mode() & 0o7777 == 0o600 && meta.len() <= 512)?;
        let mut bytes = Vec::new();
        file.take(513).read_to_end(&mut bytes)?;
        let session: Session =
            serde_json::from_slice(&bytes).map_err(|_| Error::from(ErrorKind::InvalidData))?;
        permissions(bytes.len() <= 512 && session.port != 0 && valid(&session.session))?;
        Ok(Some(session))
    }

    pub(crate) fn save(dir: &Path, session: &Session) -> Result<()> {
        private_dir(dir)?;
        permissions(session.port != 0 && valid(&session.session))?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        permissions(file.as_file().metadata()?.mode() & 0o7777 == 0o600)?;
        file.write_all(&serde_json::to_vec(session)?)?;
        file.persist_noclobber(dir.join(FILE))
            .map_err(|e| e.error)?;
        Ok(())
    }

    pub(crate) fn forget(dir: &Path) -> Result<()> {
        let path = dir.join(FILE);
        match path.symlink_metadata() {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
            meta => own_file(&meta?)?,
        }
        private_dir(dir)?;
        fs::remove_file(path)
    }
}

#[cfg(all(test, unix))]
pub(super) fn private_test_dir() -> tempfile::TempDir {
    use std::{fs::Permissions, os::unix::fs::PermissionsExt};
    tempfile::Builder::new()
        .permissions(Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn group_writable_directories_block_saving_loading_and_forgetting() {
        use std::{fs, io::ErrorKind, os::unix::fs::PermissionsExt};
        let temp = private_test_dir();
        let dir = temp.path();
        let path = dir.join("verre.session");
        let session = Session {
            port: 47601,
            session: "a".repeat(64),
        };
        fs::set_permissions(dir, fs::Permissions::from_mode(0o770)).unwrap();
        assert_eq!(
            save(dir, &session).unwrap_err().kind(),
            ErrorKind::PermissionDenied
        );
        assert!(!path.exists());
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
        save(dir, &session).unwrap();
        fs::set_permissions(dir, fs::Permissions::from_mode(0o770)).unwrap();
        assert!(matches!(load(dir), Err(e) if e.kind() == ErrorKind::PermissionDenied));
        assert_eq!(forget(dir).unwrap_err().kind(), ErrorKind::PermissionDenied);
        assert!(path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn remembering_is_local_private_non_clobbering_and_reversible() {
        use std::fs;
        use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
        let temp = private_test_dir();
        let dir = temp.path();
        let path = dir.join("verre.session");
        let local = Session {
            port: 47601,
            session: "a".repeat(64),
        };
        assert!(load(dir).unwrap().is_none());
        save(dir, &local).unwrap();
        assert!(save(dir, &local).is_err());
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        let session = load(dir).unwrap().unwrap();
        assert_eq!(session.port, local.port);
        assert!(session.session == local.session);
        let link = dir.join("other");
        fs::hard_link(&path, &link).unwrap();
        assert!(load(dir).is_err());
        fs::remove_file(&link).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(load(dir).is_err());
        forget(dir).unwrap();
        assert!(!path.exists());
        fs::write(&link, b"untouched").unwrap();
        symlink(&link, &path).unwrap();
        assert!(load(dir).is_err());
        assert!(save(dir, &local).is_err());
        assert!(forget(dir).is_err());
        assert_eq!(fs::read(&link).unwrap(), b"untouched");
    }

    #[test]
    fn only_an_explicit_local_launch_link_or_local_session_can_start_a_connection() {
        let secret = "a".repeat(64);
        for host in ["127.0.0.1", "localhost"] {
            let input = format!("http://{host}:49000/#token={secret}");
            assert_eq!(Access::parse(&input).unwrap().port(), 49000);
        }
        assert_eq!(Access::parse(&secret).unwrap().port(), 47600);
        for target in [
            "remote.test:47600",
            "localhost@remote.test:47600",
            "127.0.0.1:0",
            "127.0.0.1:65536",
            "127.0.0.1:47600/redirect",
            "127.0.0.1:47600?user",
        ] {
            assert!(Access::parse(&format!("http://{target}/#token={secret}")).is_err());
        }
        for bad in ["", "123456", &"z".repeat(64), &format!("{secret}&more")] {
            assert!(Access::parse(bad).is_err());
        }
    }
}
