use std::path::PathBuf;

#[derive(Default)]
pub(crate) struct Shelf {
    pub entries: Vec<File>,
}

pub(crate) struct File {
    pub path: PathBuf,
    pub selected: bool,
}

#[derive(Default)]
pub(crate) struct Counts {
    pub added: usize,
    pub repeated: usize,
    pub unavailable: usize,
}

impl Shelf {
    pub fn add(&mut self, paths: &[PathBuf]) -> Counts {
        let mut counts = Counts::default();
        let mut seen: std::collections::HashSet<_> = self
            .entries
            .iter()
            .map(|entry| entry.path.clone())
            .collect();
        for path in paths {
            if !path.is_absolute() || !path.is_file() {
                counts.unavailable += 1;
            } else if !seen.insert(path.clone()) {
                counts.repeated += 1;
            } else {
                counts.added += 1;
                self.entries.push(File {
                    path: path.clone(),
                    selected: false,
                });
            }
        }
        counts
    }

    pub fn selected(&self) -> usize {
        self.entries.iter().filter(|file| file.selected).count()
    }

    /// A drag or copy uses the selection, or the whole shelf when nothing is selected.
    pub fn batch(&self) -> Vec<PathBuf> {
        let all = self.selected() == 0;
        self.entries
            .iter()
            .filter(|file| all || file.selected)
            .map(|file| file.path.clone())
            .collect()
    }

    pub fn remove_selected(&mut self) {
        self.entries.retain(|file| !file.selected);
    }
}

#[cfg(any(target_os = "linux", all(test, unix)))]
pub(super) fn file_lists(paths: &[PathBuf]) -> Option<(String, String)> {
    use std::{fmt::Write, os::unix::ffi::OsStrExt};
    if paths.is_empty() {
        return None;
    }
    let mut urls = String::new();
    let mut gnome = String::from("copy");
    for path in paths {
        if !path.is_absolute() {
            return None;
        }
        let start = urls.len();
        urls.push_str("file://");
        for &byte in path.as_os_str().as_bytes() {
            if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
                urls.push(byte as char);
            } else {
                write!(urls, "%{byte:02X}").ok()?;
            }
        }
        gnome.push('\n');
        gnome.push_str(&urls[start..]);
        urls.push_str("\r\n");
        if urls.len() > 128 * 1024 {
            return None;
        }
    }
    Some((urls, gnome))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn linux_file_paste_preserves_spaces_unicode_and_file_boundaries() {
        let paths = [PathBuf::from("/a b/星#1"), PathBuf::from("/q/x\ny")];
        let (urls, gnome) = file_lists(&paths).unwrap();
        assert_eq!(urls, "file:///a%20b/%E6%98%9F%231\r\nfile:///q/x%0Ay\r\n");
        assert_eq!(gnome, "copy\nfile:///a%20b/%E6%98%9F%231\nfile:///q/x%0Ay");
        assert!(file_lists(&[]).is_none());
        assert!(file_lists(&[PathBuf::from("relative/file")]).is_none());
    }

    #[test]
    fn batches_keep_namesakes_but_count_each_path_once() {
        let root = tempfile::tempdir().unwrap();
        let first = root.path().join("notes.txt");
        let subdir = root.path().join("paper");
        let second = subdir.join("notes.txt");
        std::fs::create_dir(&subdir).unwrap();
        std::fs::write(&first, b"first").unwrap();
        std::fs::write(&second, b"second").unwrap();

        let mut shelf = Shelf::default();
        assert_eq!(shelf.add(std::slice::from_ref(&first)).added, 1);
        let counts = shelf.add(&[first.clone(), second.clone(), subdir.join("gone")]);
        assert_eq!(
            (counts.added, counts.repeated, counts.unavailable),
            (1, 1, 1)
        );
        assert_eq!(shelf.batch(), vec![first.clone(), second.clone()]);
        shelf.entries[1].selected = true;
        assert_eq!(shelf.batch(), vec![second.clone()]);
        shelf.remove_selected();
        assert_eq!(shelf.batch(), vec![first.clone()]);
        shelf.entries.clear();
        assert_eq!(std::fs::read(first).unwrap(), b"first");
        assert_eq!(std::fs::read(second).unwrap(), b"second");
    }
}
