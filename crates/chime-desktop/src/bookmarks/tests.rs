use super::*;
use crate::workspace::Profile;

#[test]
fn save_change_and_forget_a_local_bookmark_without_editing_task_or_sync_journal() {
    let temp = tempfile::tempdir().unwrap();
    let profile = Profile::local(temp.path().into());
    let mut desk = profile.open(0).unwrap();
    let id = desk
        .save(1, |w, at| Ok(w.tasks.create("Read paper", at)?))
        .unwrap();
    let before = serde_json::to_vec(desk.data()).unwrap();
    let open = || Bookmarks::load(&profile.dir).unwrap();
    let mut bookmarks = open();
    assert!(bookmarks.get(&id).is_none());
    bookmarks
        .set(&id, "https://example.org/reading", "")
        .unwrap();
    assert_eq!(
        open().get(&id).unwrap().target,
        "https://example.org/reading"
    );
    assert!(open().get("another").is_none());
    bookmarks
        .set(&id, "https://example.org/review", "")
        .unwrap();
    assert_eq!(
        open().get(&id).unwrap().target,
        "https://example.org/review"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = profile
            .dir
            .join("bookmarks.json")
            .metadata()
            .unwrap()
            .permissions();
        assert_eq!(perms.mode() & 0o777, 0o600);
    }
    assert_eq!(
        serde_json::to_vec(profile.open(2).unwrap().data()).unwrap(),
        before
    );
    bookmarks.clear(&id).unwrap();
    assert!(open().get(&id).is_none());
    assert_eq!(
        serde_json::to_vec(profile.open(3).unwrap().data()).unwrap(),
        before
    );
}

#[test]
fn bookmark_resolves_articles_web_and_verre_with_one_encoded_conversation_segment() {
    let temp = tempfile::tempdir().unwrap();
    let mut b = Bookmarks::load(temp.path()).unwrap();
    for (input, expected) in [
        (
            "https://example.org/article#figure-2",
            "https://example.org/article#figure-2",
        ),
        (
            "http://127.0.0.1:8000/notes?p=2",
            "http://127.0.0.1:8000/notes?p=2",
        ),
        ("arXiv:2401.12345v2", "https://arxiv.org/abs/2401.12345v2"),
        ("2301.00001", "https://arxiv.org/abs/2301.00001"),
        (
            "arXiv:hep-th/9901001",
            "https://arxiv.org/abs/hep-th/9901001",
        ),
        (
            "verre:codex:root/a?b#c",
            "http://127.0.0.1:47001/t/codex%3Aroot%2Fa%3Fb%23c",
        ),
        (
            "claude:local-id",
            "http://127.0.0.1:47001/t/claude%3Alocal-id",
        ),
    ] {
        b.set("paper", input, "").unwrap();
        assert_eq!(
            b.get("paper").unwrap().destination(47001).unwrap(),
            Destination::Web(expected.into())
        );
    }
}

#[test]
fn unsafe_or_invalid_bookmarks_are_rejected_before_saving_and_before_opening() {
    let temp = tempfile::tempdir().unwrap();
    let mut b = Bookmarks::load(temp.path()).unwrap();
    b.set("a", "https://example.org/reading", "").unwrap();
    for invalid in [
        "",
        " ",
        "file:///tmp/program",
        "javascript:doSomething()",
        "data:text/html,hi",
        "mailto:user@example.org",
        "https://user:pass@example.org",
        "https://example.org?api_key=key",
        "http://localhost:47600/#token=x",
        "https://example.org#access_token=abc",
        "https://example.org/#TOKEN%3Dabc",
        "https://a/path?%74oken=abc",
        "https://a/?url=http%3A%2F%2Fu%3Ap%40example.org",
        "https://a/%0D%0A",
        "https://a/ok\nx",
        "https://",
        "https://host:99999",
        "https://host:bad",
        "https://\\",
        "https://host?x-amz-signature=xyz",
        "--new-window",
        "relative/file",
        "verre:bad",
        "verre:codex:",
        "verre:codex:abc?token=secret",
        "arXiv:../paper",
        "2300.01234",
        "arxiv:2402.1234",
        "arxiv:2402.00000",
        "arxiv:2402.12345v0",
    ] {
        assert!(b.set("a", invalid, "").is_err(), "accepted {invalid:?}");
        let untrusted: Bookmark =
            serde_json::from_value(serde_json::json!({"target":invalid,"page":null})).unwrap();
        assert!(
            untrusted.destination(47600).is_err(),
            "would open {invalid:?}"
        );
    }
    assert!(b.set("a", "https://example.org/reading", "1").is_err());
    assert_eq!(
        Bookmarks::load(temp.path())
            .unwrap()
            .get("a")
            .unwrap()
            .target,
        "https://example.org/reading"
    );
}

#[test]
fn bookmark_file_pdf_page_and_git_folder_reopen_locally_and_moved_files_report_an_error() {
    let temp = tempfile::tempdir().unwrap();
    let mut b = Bookmarks::load(temp.path()).unwrap();
    let root = temp.path().canonicalize().unwrap();
    let git = root.join("分析 项目");
    std::fs::create_dir_all(git.join(".git")).unwrap();
    let article = git.join("paper ' & #.PDF");
    std::fs::write(&article, b"%PDF-1.7\n").unwrap();
    let notes = git.join("notes.txt");
    std::fs::write(&notes, b"hello").unwrap();
    for (path, page, want) in [
        (&git, "", None),
        (&article, "12", Some(12)),
        (&notes, "", None),
    ] {
        b.set("a", path.to_str().unwrap(), page).unwrap();
        let item = Bookmarks::load(temp.path()).unwrap();
        assert_eq!(
            item.get("a").unwrap().destination(47600).unwrap(),
            Destination::Local {
                path: path.clone(),
                page: want
            }
        );
    }
    std::fs::rename(notes, git.join("other.txt")).unwrap();
    assert!(b.get("a").unwrap().destination(47600).is_err());
}

#[test]
fn bookmark_cannot_launch_executables_scripts_packages_links_or_non_pdf_pages() {
    let temp = tempfile::tempdir().unwrap();
    let mut b = Bookmarks::load(temp.path()).unwrap();
    let root = temp.path().canonicalize().unwrap();
    for name in ["malicious.app", "bad.workflow", "sample.bundle"] {
        let p = root.join(name);
        std::fs::create_dir(&p).unwrap();
        assert!(b.set("a", p.to_str().unwrap(), "").is_err());
    }
    for (name, data, page) in [
        ("run.command", "text", ""),
        ("run.bat", "text", ""),
        ("invoke.sh", "text", ""),
        ("open.desktop", "[Desktop Entry]", ""),
        ("program.exe", "MZ", ""),
        ("link.lnk", "text", ""),
        ("a.md", "text", "1"),
        ("a.pdf", "%PDF-1.7", "0"),
        ("a.pdf", "not a PDF", "1"),
        ("a.pdf", "%PDF-1.7", "-1"),
        ("a.pdf", "%PDF-1.7", "9999999999999999999"),
        ("a.md", "#!/bin/sh\n", ""),
        ("fake.txt", "MZ\u{90}\u{00}", ""),
        ("file.url", "text", ""),
    ] {
        let p = root.join(name);
        std::fs::write(&p, data).unwrap();
        assert!(
            b.set("a", p.to_str().unwrap(), page).is_err(),
            "{name} {page}"
        );
    }
    #[cfg(unix)]
    {
        use std::os::unix::{fs::symlink, fs::PermissionsExt};
        let p = root.join("notes.txt");
        std::fs::write(&p, "hello").unwrap();
        b.set("b", p.to_str().unwrap(), "").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(b.get("b").unwrap().destination(47600).is_err());
        symlink(root.join("run.command"), root.join("book.md")).unwrap();
        assert!(b
            .set("b", root.join("book.md").to_str().unwrap(), "")
            .is_err());
        assert!(b.set("a", "/dev/null", "").is_err());
    }
}

#[test]
fn bookmark_page_opens_as_a_single_encoded_file_url_or_a_gnome_argument_and_explains_fallback() {
    let destination = Destination::Local {
        path: PathBuf::from("/资料/--report & #1.pdf"),
        page: Some(12),
    };
    let mac = destination.plan(Some(Viewer::Chromium("/chrome"))).unwrap();
    assert_eq!(mac.program, "/chrome");
    assert_eq!(
        mac.args,
        ["file:///%E8%B5%84%E6%96%99/--report%20%26%20%231.pdf#page=12"]
    );
    let ubuntu = destination
        .plan(Some(Viewer::Gnome("/usr/bin/papers")))
        .unwrap();
    assert_eq!(ubuntu.program, "/usr/bin/papers");
    assert_eq!(ubuntu.args, ["--page-index=12", "/资料/--report & #1.pdf"]);
    let fallback = destination.plan(None).unwrap();
    assert!(fallback.message.contains("手动") && fallback.message.contains("12"));
    assert_eq!(fallback.args.last().unwrap(), "/资料/--report & #1.pdf");
    let website = Destination::Web("https://example.org/p?a=1&b=2".into())
        .plan(None)
        .unwrap();
    assert_eq!(
        website.args.last().unwrap(),
        "https://example.org/p?a=1&b=2"
    );
}

#[test]
fn bookmark_file_corruption_or_untrusted_permissions_never_replaces_the_original() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("bookmarks.json");
    let mut b = Bookmarks::load(temp.path()).unwrap();
    b.set("good", "https://example.org", "").unwrap();
    #[cfg(unix)]
    let valid = std::fs::read(&path).unwrap();
    std::fs::write(&path, b"{").unwrap();
    assert!(Bookmarks::load(temp.path()).is_err());
    assert!(b.clear("good").is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"{");
    assert!(b.get("good").is_some());
    #[cfg(unix)]
    {
        use std::os::unix::fs::{symlink, PermissionsExt};
        std::fs::write(&path, &valid).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(Bookmarks::load(temp.path()).is_err());
        let other = temp.path().join("other");
        std::fs::rename(&path, &other).unwrap();
        std::fs::set_permissions(&other, std::fs::Permissions::from_mode(0o600)).unwrap();
        symlink(&other, &path).unwrap();
        assert!(Bookmarks::load(temp.path()).is_err());
        assert!(b.clear("good").is_err());
        assert_eq!(std::fs::read(&other).unwrap(), valid);
    }
}

#[test]
fn bookmark_is_preserved_on_completion_and_removed_on_a_synced_task_deletion() {
    let temp = tempfile::tempdir().unwrap();
    let mut a = Profile::local(temp.path().join("a")).open(0).unwrap();
    let profile = Profile::local(temp.path().join("b"));
    let mut b = profile.open(0).unwrap();
    let id = a.save(1, |w, at| Ok(w.tasks.create("book", at)?)).unwrap();
    let sync = |a: &crate::workspace::Desk, b: &mut crate::workspace::Desk| {
        b.receive(&a.data().journal.since(&b.data().journal.heads()).unwrap())
            .unwrap();
    };
    sync(&a, &mut b);
    let mut links = Bookmarks::load(&profile.dir).unwrap();
    links.set(&id, "arxiv:2401.12345", "").unwrap();
    a.complete(&id, true, 2).unwrap();
    sync(&a, &mut b);
    links.forget_deleted(&b.data().tasks).unwrap();
    assert!(links.get(&id).is_some());
    a.delete(&id, 3).unwrap();
    sync(&a, &mut b);
    links.forget_deleted(&b.data().tasks).unwrap();
    assert!(Bookmarks::load(&profile.dir).unwrap().get(&id).is_none());
}
