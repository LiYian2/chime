use chime_core::*;
use std::path::PathBuf;

#[test]
fn lww_merge_handles_conflicts_tombstones_and_steps() {
    let mut local = SyncEnvelope::new("desktop-mac", 1000);
    local.todos.push(TodoRecord {
        id: "t1".into(),
        title: "整理周报".into(),
        notes: "old".into(),
        deadline_ms: None,
        remind_at_ms: None,
        priority: TodoPriority::Normal,
        is_pinned: false,
        is_completed: false,
        snoozed_count: 0,
        source: TodoSource::Manual,
        linked_alert_id: None,
        steps: vec![
            TodoStepRecord {
                id: "s1".into(),
                title: "拉数据".into(),
                is_done: true,
                note: "done on mac".into(),
                updated_at_ms: 1200,
                updated_by: "desktop-mac".into(),
                deleted: false,
            },
            TodoStepRecord {
                id: "s2".into(),
                title: "写结论".into(),
                is_done: false,
                note: "".into(),
                updated_at_ms: 1000,
                updated_by: "desktop-mac".into(),
                deleted: false,
            },
        ],
        updated_at_ms: 1000,
        updated_by: "desktop-mac".into(),
        deleted: false,
    });

    local.stock_alerts.push(StockAlertRecord {
        id: "a1".into(),
        code: "510300".into(),
        market_symbol: "sh510300".into(),
        name: "沪深300ETF".into(),
        direction: AlertDirection::BuyBelow,
        target_price: 3.950,
        buffer_percent: 1.5,
        planned_qty: "5000份".into(),
        thesis: "old thesis".into(),
        tags: vec!["ETF".into()],
        analysis_source: "analysis-pc".into(),
        expires_at_ms: None,
        target_version: None,
        notify_on_target: false,
        signal: None,
        repeat_policy: AlertRepeatPolicy::Every30Min,
        is_enabled: true,
        auto_selected: None,
        triggered_at_ms: None,
        acknowledged_at_ms: None,
        last_price: None,
        last_quote_at_ms: None,
        updated_at_ms: 1000,
        updated_by: "desktop-mac".into(),
        deleted: false,
    });

    let mut remote = SyncEnvelope::new("analysis-pc", 1500);
    remote.todos.push(TodoRecord {
        id: "t1".into(),
        title: "整理周报（已更新）".into(),
        notes: "edited on mobile".into(),
        deadline_ms: None,
        remind_at_ms: None,
        priority: TodoPriority::High,
        is_pinned: true,
        is_completed: false,
        snoozed_count: 0,
        source: TodoSource::ExternalSync,
        linked_alert_id: None,
        steps: vec![
            TodoStepRecord {
                id: "s1".into(),
                title: "拉数据".into(),
                is_done: false, // stale compared to 1200!
                note: "stale".into(),
                updated_at_ms: 900,
                updated_by: "analysis-pc".into(),
                deleted: false,
            },
            TodoStepRecord {
                id: "s2".into(),
                title: "写结论".into(),
                is_done: true, // newer than 1000!
                note: "done on phone".into(),
                updated_at_ms: 1500,
                updated_by: "phone-pwa".into(),
                deleted: false,
            },
        ],
        updated_at_ms: 1500,
        updated_by: "phone-pwa".into(),
        deleted: false,
    });

    // Remote tombstones a1 at newer timestamp
    let mut tombstoned = local.stock_alerts[0].clone();
    tombstoned.deleted = true;
    tombstoned.updated_at_ms = 1600;
    tombstoned.updated_by = "analysis-pc".into();
    remote.stock_alerts.push(tombstoned);

    // Remote adds new alert pushed by analysis machine
    remote.stock_alerts.push(StockAlertRecord {
        id: "a2".into(),
        code: "159915".into(),
        market_symbol: "sz159915".into(),
        name: "创业板ETF".into(),
        direction: AlertDirection::BuyBelow,
        target_price: 2.150,
        buffer_percent: 1.0,
        planned_qty: "10000份".into(),
        thesis: "回踩前低".into(),
        tags: vec!["低吸".into()],
        analysis_source: "analysis-pc".into(),
        expires_at_ms: None,
        target_version: None,
        notify_on_target: false,
        signal: None,
        repeat_policy: AlertRepeatPolicy::DailyOnce,
        is_enabled: true,
        auto_selected: None,
        triggered_at_ms: None,
        acknowledged_at_ms: None,
        last_price: None,
        last_quote_at_ms: None,
        updated_at_ms: 1700,
        updated_by: "analysis-pc".into(),
        deleted: false,
    });

    let (merged, stats) = merge_envelopes(&local, &remote, "desktop-mac", 2000);
    assert_eq!(stats.todos_updated, 1);
    assert_eq!(stats.alerts_updated, 1);
    assert_eq!(stats.alerts_added, 1);

    let t1 = merged.todos.iter().find(|t| t.id == "t1").unwrap();
    assert_eq!(t1.title, "整理周报（已更新）");
    assert_eq!(t1.priority, TodoPriority::High);
    // Per-step LWW kept s1=done (1200) and accepted s2=done (1500)
    assert!(t1.steps.iter().find(|s| s.id == "s1").unwrap().is_done);
    assert!(t1.steps.iter().find(|s| s.id == "s2").unwrap().is_done);

    assert!(
        merged
            .stock_alerts
            .iter()
            .find(|a| a.id == "a1")
            .unwrap()
            .deleted
    );
    assert_eq!(
        merged
            .stock_alerts
            .iter()
            .find(|a| a.id == "a2")
            .unwrap()
            .code,
        "159915"
    );
}

#[test]
fn stock_and_etf_helpers_cover_all_prefixes() {
    assert_eq!(normalize_symbol("sh 510300"), "sh510300");
    assert_eq!(normalize_symbol("510300.SH"), "sh510300");
    assert_eq!(normalize_symbol("520500"), "sh520500");
    assert_eq!(normalize_symbol("SZ-159915"), "sz159915");
    assert_eq!(normalize_symbol("600519"), "sh600519");
    assert!(is_fund_or_etf("510300"));
    assert!(is_fund_or_etf("520500"));
    assert!(is_fund_or_etf("159915"));
    assert!(is_fund_or_etf("501018"));
    assert!(!is_fund_or_etf("600519"));
    assert_eq!(format_price(3.978, "510300"), "3.978");
    assert_eq!(format_price(1531.49, "600519"), "1531.49");

    let codes = extract_candidate_codes(
        "看 sh 510300、520500.SH、501018、159915、184801、600519，忽略 1234567",
    );
    assert_eq!(
        codes,
        vec!["510300", "520500", "501018", "159915", "184801", "600519"]
    );
}

#[test]
fn hk_dollar_watch_does_not_accept_usd_or_renminbi_counters() {
    for code in ["09000", "09599", "09700", "09849", "80700", "90001"] {
        assert!(!chime_core::stock::is_hk_code(code), "{code}");
    }
    for code in ["00001", "08999", "09600", "09699", "09850", "09999"] {
        assert_eq!(normalize_symbol(code), format!("hk{code}"));
    }
}

#[test]
fn hk_codes_keep_leading_zeros_and_three_decimal_places_without_clipboard_detection() {
    assert_eq!(normalize_symbol("00700"), "hk00700");
    assert_eq!(normalize_symbol("00386.HK"), "hk00386");
    assert_eq!(normalize_symbol("HK 00005"), "hk00005");
    assert_eq!(normalize_symbol("000700"), "sz000700");
    assert_eq!(format_price(4.645, "00386"), "4.645");
    assert_eq!(format_price(4.64, "hk00386"), "4.640");
    assert_eq!(format_price(4.64, "600028"), "4.64");
    assert!(!is_fund_or_etf("00386"));
    assert!(extract_candidate_codes("编号 00386").is_empty());
}

#[test]
fn local_file_sync_roundtrip() {
    let dir = std::env::temp_dir().join("chime_sync_test");
    let file = dir.join("sync_state.json");
    let _ = std::fs::remove_file(&file);

    let transport = LocalFileSyncTransport::new(&file);
    assert!(transport.pull().unwrap().is_none());

    let mut env = SyncEnvelope::new("analysis-pc", 12345);
    env.stock_alerts.push(StockAlertRecord {
        id: "alert-demo".into(),
        code: "588000".into(),
        market_symbol: "sh588000".into(),
        name: "科创50ETF".into(),
        direction: AlertDirection::BuyBelow,
        target_price: 1.280,
        buffer_percent: 1.5,
        planned_qty: "20000份".into(),
        thesis: "网格下沿".into(),
        tags: vec!["网格".into()],
        analysis_source: "quant-box".into(),
        expires_at_ms: None,
        target_version: None,
        notify_on_target: false,
        signal: None,
        repeat_policy: AlertRepeatPolicy::Every30Min,
        is_enabled: true,
        auto_selected: None,
        triggered_at_ms: None,
        acknowledged_at_ms: None,
        last_price: Some(1.309),
        last_quote_at_ms: Some(12340),
        updated_at_ms: 12345,
        updated_by: "analysis-pc".into(),
        deleted: false,
    });
    transport.push(&env).unwrap();

    let loaded = transport.pull().unwrap().unwrap();
    assert_eq!(loaded, env);
    let _ = std::fs::remove_file(&file);
}

#[test]
fn discovers_local_petdex_packs_if_present() {
    let home = std::env::var("HOME").unwrap_or_default();
    let root = PathBuf::from(home).join(".petdex/pets");
    if root.exists() {
        let packs = discover_petdex_packs(&[root]);
        assert!(!packs.is_empty());
    }
}
