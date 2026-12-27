//! CPUI offscreen frames with synthetic inputs only. Do not run a native event loop.
use super::*;

#[test]
fn dropping_files_opens_the_shelf_from_any_page_and_keeps_originals() {
    let root = tempfile::tempdir().unwrap();
    let first = root.path().join("first.pdf");
    let second = root.path().join("second.md");
    std::fs::write(&first, b"a").unwrap();
    std::fs::write(&second, b"b").unwrap();
    let mut panel = PanelTest::new(demo(), 470., 650., ui::dark());
    panel.click("工具");
    panel.click("剪贴板");
    assert!(panel.labels().contains("记录复制的文本"));
    panel.click("待办");
    panel.ctx.input.dropped = vec![first.clone()];
    panel.draw();
    panel.ctx.input.dropped = vec![second.clone(), first.clone()];
    panel.draw();
    panel.draw();
    assert!(panel.labels().contains("first.pdf"));
    assert!(panel.labels().contains("second.md"));
    panel.snapshot("shelf");
    panel.click("选择 first.pdf");
    panel.click("移除所选");
    assert!(!panel.labels().contains("first.pdf"));
    assert!(panel.labels().contains("second.md"));
    panel.click("清空暂存架");
    assert!(panel.labels().contains("拖到桌宠"));
    assert_eq!(std::fs::read(first).unwrap(), b"a");
    assert_eq!(std::fs::read(second).unwrap(), b"b");
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn dragging_the_handle_exports_only_selected_files() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("one.txt");
    let second = dir.path().join("two.txt");
    std::fs::write(&first, b"first").unwrap();
    std::fs::write(&second, b"second").unwrap();
    for only_second in [false, true] {
        let mut panel = PanelTest::new(demo(), 470., 550., ui::light());
        let before = serde_json::to_string(panel.app.desk.data()).unwrap();
        panel.ctx.input.dropped = vec![first.clone(), second.clone()];
        panel.draw();
        panel.draw();
        let (label, expected) = if only_second {
            panel.click("选择 two.txt");
            ("拖出所选 1 项", vec![second.clone()])
        } else {
            ("拖出全部 2 项", vec![first.clone(), second.clone()])
        };
        let (x, y) = panel.point(label).unwrap();
        panel.ctx.input.pointer = Some((x, y));
        panel.ctx.input.pressed = true;
        panel.ctx.input.down = true;
        panel.draw();
        panel.ctx.input.pointer = Some((x + 20., y + 15.));
        let frame = panel.ctx.frame(&mut panel.target, &mut panel.app);
        assert_eq!(frame.drag_out.unwrap().as_files(), expected);
        assert_eq!(
            before,
            serde_json::to_string(panel.app.desk.data()).unwrap()
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn linux_drag_copy_and_remove_are_reachable_on_narrow_panels() {
    let dir = tempfile::tempdir().unwrap();
    let mut panel = PanelTest::new(demo(), 470., 650., ui::light());
    for n in 0..12 {
        let path = dir.path().join(format!("paper {n}.pdf"));
        std::fs::write(&path, b"synthetic").unwrap();
        panel.ctx.input.dropped.push(path);
    }
    panel.draw();
    panel.draw();
    panel.click("选择 paper 0.pdf");
    let tree = panel.ctx.accessibility();
    let mut right = 0.;
    for name in ["拖出所选 1 项", "复制所选 1 项", "复制路径", "移除所选"] {
        let b = tree
            .nodes
            .iter()
            .find(|(_, n)| n.label() == Some(name))
            .unwrap()
            .1
            .bounds()
            .unwrap();
        assert!(b.x0 >= right && b.x1 <= 450., "{name} 不可见 {b:?}");
        right = b.x1;
    }
}

#[cfg(target_os = "linux")]
#[test]
fn linux_drag_stays_local_until_an_explicit_outside_release() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("夏天 1.txt");
    std::fs::write(&path, b"kept").unwrap();
    let mut panel = PanelTest::new(demo(), 470., 550., ui::light());
    let before = serde_json::to_string(panel.app.desk.data()).unwrap();
    panel.ctx.input.dropped = vec![path.clone()];
    panel.draw();
    panel.draw();
    assert!(panel.point("复制全部 1 项").is_some());
    for escape in [true, false] {
        let (x, y) = panel.point("拖出全部 1 项").expect("Linux 抓手");
        panel.ctx.input.pointer = Some((x, y));
        panel.ctx.input.pressed = true;
        panel.ctx.input.down = true;
        panel.draw();
        panel.ctx.input.pointer = Some((x + 20., y + 12.));
        panel.draw();
        panel.ctx.input.pointer = Some((650., y + 12.));
        panel.draw();
        if escape {
            panel.ctx.input.keys.push(cpui::Key::Escape);
            panel.draw();
        }
        panel.ctx.input.down = false;
        panel.ctx.input.released = true;
        let result = panel.ctx.frame(&mut panel.target, &mut panel.app);
        assert!(result.clipboard.is_none());
        panel.draw();
        assert_eq!(panel.labels().contains("无法拖出"), !escape);
    }
    assert_eq!(std::fs::read(path).unwrap(), b"kept");
    assert_eq!(
        before,
        serde_json::to_string(panel.app.desk.data()).unwrap()
    );
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn clipboard_frames_and_workspace_never_contain_masked_originals() {
    let mut panel = PanelTest::new(demo(), 470., 690., ui::light());
    panel.click("工具");
    panel.click("剪贴板");
    let before = serde_json::to_string(panel.app.desk.data()).unwrap();
    let secret = "  OTP 510300 for simulated_account  ";
    {
        // Inject directly into volatile state, without starting any native adapter.
        let mut session = panel.app.tools.clipboard.session();
        assert_eq!(session.status, crate::tools::Status::Off);
        session.status = crate::tools::Status::Watching;
        session
            .history
            .record(std::time::SystemTime::now(), secret.to_owned());
    }
    panel.draw();
    panel.draw();
    assert!(panel.labels().contains("已打码"));
    for private in ["OTP", "510300", "simulated_account", "填入价位"] {
        assert!(!panel.labels().contains(private));
    }
    let position = panel.point("复制原文").unwrap();
    panel.ctx.input.pointer = Some(position);
    panel.ctx.input.down = true;
    panel.ctx.input.pressed = true;
    panel.draw();
    panel.ctx.input.down = false;
    panel.ctx.input.released = true;
    let frame = panel.ctx.frame(&mut panel.target, &mut panel.app);
    assert_eq!(frame.clipboard.as_deref(), Some(secret));
    assert_eq!(
        before,
        serde_json::to_string(panel.app.desk.data()).unwrap()
    );
    panel
        .app
        .tools
        .clipboard
        .session()
        .history
        .record(std::time::SystemTime::now(), "ETF 510300".into());
    panel.draw();
    panel.draw();
    panel.snapshot("clipboard");
    panel.click("填入价位");
    assert!(panel
        .ctx
        .accessibility()
        .nodes
        .iter()
        .any(|(_, node)| node.label() == Some("证券代码") && node.value() == Some("510300")));
    assert!(panel.labels().contains("保存价位"));
    assert_eq!(
        before,
        serde_json::to_string(panel.app.desk.data()).unwrap()
    );
    panel.click("工具");
    panel.click("记录复制的文本");
    assert_eq!(
        panel.app.tools.clipboard.session().status,
        crate::tools::Status::Off
    );
    assert!(!panel.labels().contains("已打码"));
}
