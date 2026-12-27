//! A device's private working copy. Shared snapshots never double as local storage.
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    fs,
    hash::{DefaultHasher, Hasher},
    io::{self, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;
use uuid::Uuid;

const FORMAT: u32 = 1;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot<T> {
    local_format: u32,
    device_id: String,
    data: T,
}

pub struct LocalStore<T> {
    path: PathBuf,
    current: Snapshot<T>,
    revision: u64,
}

// A process-local stale-write check, in addition to the desktop instance lock.
// Hash the exact bytes read, so whitespace or same-length edits are detectable
// without retaining a second copy of a large journal between commands.
fn revision(bytes: &[u8]) -> u64 {
    let mut hash = DefaultHasher::new();
    hash.write(bytes);
    hash.finish()
}

impl<T: Clone + Default + DeserializeOwned + Serialize> LocalStore<T> {
    /// Only a new installation gets a device ID. Moving a sync file must never change it.
    pub fn open(path: impl Into<PathBuf>, initial_device: Option<&str>) -> io::Result<Self> {
        let path = path.into();
        let (current, revision) = match fs::read(&path) {
            Ok(bytes) => (serde_json::from_slice(&bytes)?, revision(&bytes)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let current = Snapshot {
                    local_format: FORMAT,
                    device_id: initial_device
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .unwrap_or_else(|| Uuid::new_v4().to_string()),
                    data: T::default(),
                };
                let bytes = serde_json::to_vec(&current)?;
                let temp = stage(&path, &bytes)?;
                temp.persist_noclobber(&path).map_err(|e| e.error)?;
                (current, revision(&bytes))
            }
            Err(e) => return Err(e),
        };
        if current.local_format != FORMAT || current.device_id.trim().is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "本机数据版本或设备标识无效",
            ));
        }
        Ok(Self {
            path,
            current,
            revision,
        })
    }

    pub fn data(&self) -> &T {
        &self.current.data
    }
    pub fn device_id(&self) -> &str {
        &self.current.device_id
    }
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Publish a command's effects only after the replacement file is durable.
    pub fn edit<R>(
        &mut self,
        change: impl FnOnce(&mut T) -> Result<R, String>,
    ) -> Result<R, String> {
        self.edit_with_previous(|_, next| change(next))
    }

    /// Compute a journal change and its materialized values in one transaction.
    pub fn edit_with_previous<R>(
        &mut self,
        change: impl FnOnce(&T, &mut T) -> Result<R, String>,
    ) -> Result<R, String> {
        let mut next = self.current.clone();
        let result = change(&self.current.data, &mut next.data)?;
        let saved = (|| -> io::Result<u64> {
            let bytes = serde_json::to_vec(&next)?;
            let temp = stage(&self.path, &bytes)?;
            if revision(&fs::read(&self.path)?) != self.revision {
                return Err(io::Error::other(
                    "本机文件已在外部更改，请重启 Chime 重新读取。",
                ));
            }
            temp.persist(&self.path).map_err(|e| e.error)?;
            Ok(revision(&bytes))
        })();
        self.revision = saved.map_err(|e| format!("无法保存到本机，改动未生效。{e}"))?;
        self.current = next;
        Ok(result)
    }
}

fn stage(path: &Path, bytes: &[u8]) -> io::Result<NamedTempFile> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let mut temp = NamedTempFile::new_in(parent)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    Ok(temp)
}

pub fn write_json(path: &Path, data: &impl Serialize) -> io::Result<()> {
    let temp = stage(path, &serde_json::to_vec(data)?)?;
    temp.persist(path).map_err(|e| e.error)?;
    Ok(())
}
