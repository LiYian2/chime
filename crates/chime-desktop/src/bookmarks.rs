//! A private, per-device link for a task. A workspace revision never carries it.
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
};

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Bookmark {
    pub target: String,
    pub page: Option<u32>,
}

pub struct Bookmarks {
    path: PathBuf,
    items: BTreeMap<String, Bookmark>,
}

const MAX_BYTES: usize = 4 * 1024 * 1024;
const PROTECTED: &str = "书签需保存在本机普通文件中。请检查 bookmarks.json 和访问权限";

fn read(path: &Path) -> Result<BTreeMap<String, Bookmark>, String> {
    use std::io::Read;
    match path.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Ok(meta) if meta.is_file() => {}
        _ => return Err(PROTECTED.into()),
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use rustix::fs::OFlags;
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32);
    }
    let file = options.open(path).map_err(|_| PROTECTED)?;
    let meta = file.metadata().map_err(|_| PROTECTED)?;
    if !meta.is_file() {
        return Err(PROTECTED.into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.mode() & 0o077 != 0
            || meta.nlink() != 1
            || meta.uid() != rustix::process::geteuid().as_raw()
        {
            return Err(
                "本机书签需单独保存且仅供当前用户访问，请检查 bookmarks.json 权限（600）".into(),
            );
        }
    }
    let mut data = Vec::new();
    file.take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut data)
        .map_err(|_| PROTECTED)?;
    if data.len() > MAX_BYTES {
        return Err("本机书签超过 4 MiB，已保留原文件".into());
    }
    serde_json::from_slice(&data).map_err(|_| "本机书签文件损坏，已保留原文件".into())
}

impl Bookmarks {
    pub fn load(dir: &Path) -> Result<Self, String> {
        let path = dir.join("bookmarks.json");
        let items = read(&path)?;
        Ok(Self { path, items })
    }
    pub fn get(&self, id: &str) -> Option<&Bookmark> {
        self.items.get(id)
    }
    pub fn set(&mut self, id: &str, target: &str, page: &str) -> Result<(), String> {
        let page = if page.is_empty() {
            None
        } else {
            Some(page.parse().map_err(|_| "请输入页码")?)
        };
        let next = Bookmark {
            target: target.into(),
            page,
        };
        next.destination(DEFAULT_VERRE_PORT)?;
        let mut items = self.items.clone();
        items.insert(id.into(), next);
        self.save(items)
    }
    pub fn clear(&mut self, id: &str) -> Result<(), String> {
        let mut items = self.items.clone();
        items.remove(id);
        self.save(items)
    }
    pub fn forget_deleted(&mut self, tasks: &chime_core::tasks::TaskBook) -> Result<(), String> {
        if self.items.is_empty() {
            return Ok(());
        }
        let mut items = None;
        for task in tasks
            .todos
            .iter()
            .filter(|t| t.deleted && self.items.contains_key(&t.id))
        {
            items
                .get_or_insert_with(|| self.items.clone())
                .remove(&task.id);
        }
        if let Some(items) = items {
            self.save(items)?;
        }
        Ok(())
    }
    fn save(&mut self, items: BTreeMap<String, Bookmark>) -> Result<(), String> {
        if read(&self.path)? != self.items {
            return Err("本机书签已被外部修改，请重新启动以读取新版本".into());
        }
        if serde_json::to_vec(&items).map_err(|_| PROTECTED)?.len() > MAX_BYTES {
            return Err("本机书签最多 4 MiB，请移除旧引用".into());
        }
        chime_core::local::write_json(&self.path, &items)
            .map_err(|_| "保存本机书签失败，请检查磁盘空间和权限")?;
        self.items = items;
        Ok(())
    }
}
mod destination;
mod launch;
pub use destination::{Destination, DEFAULT_VERRE_PORT};
pub use launch::{Launch, Viewer};
#[cfg(test)]
mod tests;
