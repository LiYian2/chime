//! Blocking A-share snapshots. The caller separately checks the exchange
//! session and freshness before an observed quote can trigger an alert.
use chrono::{FixedOffset, NaiveDate, NaiveDateTime};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    io::Read,
    process::{Command, Stdio},
};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Quote {
    pub symbol: String,
    pub name: String,
    pub price: f64,
    pub open: f64,
    /// May be adjusted by the exchange. Never substitute the current trade.
    pub previous_close: Option<f64>,
    pub at_ms: i64,
    pub source: String,
}

impl Quote {
    pub fn source_name(&self) -> &str {
        match self.source.as_str() {
            "tencent" => "腾讯",
            "sina" => "新浪",
            other => other,
        }
    }
}

/// Send at most 50 unique symbols, in one batch per provider. Pass the
/// exchange session and freshness check for live monitoring, or |_| true
/// for a historical lookup. If neither provider has a usable quote, retain
/// the latest stamped observation for display only. Absent or suspended
/// symbols are never filled with a close.
pub fn fetch(symbols: &[String], usable: impl Fn(i64) -> bool) -> Result<Vec<Quote>, String> {
    fetch_with(symbols, usable, request)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Provider {
    Tencent,
    Sina,
}

fn symbol_ok(s: &str) -> bool {
    s.len() == 8
        && matches!(s.get(..2), Some("sh" | "sz" | "bj"))
        && s[2..].bytes().all(|b| b.is_ascii_digit())
}

fn positive(s: &str) -> Option<f64> {
    let n = s.parse::<f64>().ok()?;
    (n.is_finite() && n > 0.0 && s.bytes().all(|b| b.is_ascii_digit() || b == b'.')).then_some(n)
}

fn timestamp(raw: &str, fmt: &str) -> Option<i64> {
    let at = NaiveDateTime::parse_from_str(raw, fmt).ok()?;
    if raw.ends_with("60") || at.format(fmt).to_string() != raw {
        return None;
    }
    Some(
        at.and_local_timezone(FixedOffset::east_opt(8 * 3600)?)
            .single()?
            .timestamp_millis(),
    )
}

impl Provider {
    fn parse(self, raw: &[u8], latest_ms: i64) -> Option<Quote> {
        if raw.len() > 4096 {
            return None;
        }
        let text = match std::str::from_utf8(raw) {
            Ok(s) => std::borrow::Cow::Borrowed(s),
            Err(_) => encoding_rs::GBK.decode_without_bom_handling_and_without_replacement(raw)?,
        };
        let (left, right) = text.trim().split_once("=\"")?;
        let payload = right.strip_suffix('"')?;
        let (symbol, name, price, open, previous_close, at_ms, source) = match self {
            Self::Tencent => {
                let symbol = left.strip_prefix("v_")?;
                let f: Vec<_> = payload.split('~').collect();
                if f.len() < 41
                    || !matches!(
                        (symbol.get(..2)?, f[0]),
                        ("sh", "1") | ("sz", "51") | ("bj", "62")
                    )
                    || symbol.get(2..) != Some(f[2])
                    || !f[40].trim().is_empty()
                {
                    return None;
                }
                positive(f[6])?;
                (
                    symbol,
                    f[1],
                    f[3],
                    positive(f[5])?,
                    positive(f[4]),
                    timestamp(f[30], "%Y%m%d%H%M%S")?,
                    "tencent",
                )
            }
            Self::Sina => {
                let symbol = left.strip_prefix("var hq_str_")?;
                let f: Vec<_> = payload.split(',').collect();
                if f.len() < 33 || f[32] != "00" {
                    return None;
                }
                positive(f[8])?;
                let at_ms = timestamp(&format!("{} {}", f[30], f[31]), "%Y-%m-%d %H:%M:%S")?;
                (
                    symbol,
                    f[0],
                    f[3],
                    positive(f[1])?,
                    positive(f[2]),
                    at_ms,
                    "sina",
                )
            }
        };
        let name = name.trim();
        if !symbol_ok(symbol)
            || at_ms > latest_ms
            || name.is_empty()
            || name.len() > 128
            || name.chars().any(char::is_control)
        {
            return None;
        }
        Some(Quote {
            symbol: symbol.into(),
            name: name.into(),
            price: positive(price)?,
            open,
            previous_close,
            at_ms,
            source: source.into(),
        })
    }
}

fn fetch_with(
    symbols: &[String],
    usable: impl Fn(i64) -> bool,
    mut get: impl FnMut(Provider, &[&str]) -> Result<Vec<u8>, &'static str>,
) -> Result<Vec<Quote>, String> {
    let mut batch = Vec::new();
    for symbol in symbols {
        if !symbol_ok(symbol) {
            return Err("需要 sh、sz 或 bj 和 6 位数字".into());
        }
        if !batch.contains(&symbol.as_str()) {
            batch.push(symbol.as_str());
        }
        if batch.len() > 50 {
            return Err("每批最多查询 50 个标的".into());
        }
    }
    if batch.is_empty() {
        return Ok(Vec::new());
    }
    let mut book = BTreeMap::<String, (bool, Quote)>::new();
    let mut failure = None;
    let mut pending = batch.clone();
    for provider in [Provider::Tencent, Provider::Sina] {
        let body = match get(provider, &pending) {
            Ok(body) => body,
            Err(message) => {
                failure.get_or_insert(message);
                continue;
            }
        };
        let latest = chrono::Utc::now().timestamp_millis() + 10_000;
        for q in body
            .split(|&b| b == b';')
            .filter_map(|row| provider.parse(row, latest))
        {
            if !pending.contains(&q.symbol.as_str()) {
                continue;
            }
            // A provider's clock may run ahead. Rank usable snapshots first,
            // then prefer the newest timestamp within that class.
            let valid = usable(q.at_ms);
            if book
                .get(&q.symbol)
                .is_none_or(|(ok, prev)| (*ok, prev.at_ms) < (valid, q.at_ms))
            {
                book.insert(q.symbol.clone(), (valid, q));
            }
        }
        pending.retain(|s| book.get(*s).is_none_or(|(ok, _)| !ok));
        if pending.is_empty() {
            break;
        }
    }
    if book.is_empty() {
        return Err(failure
            .unwrap_or("暂未取得有效报价，可能停牌或代码无效")
            .into());
    }
    Ok(batch
        .into_iter()
        .filter_map(|s| book.remove(s).map(|(_, q)| q))
        .collect())
}

/// Historical bars and live ticks must remain different types. In particular,
/// a provider's last update time after 15:00 is not an exchange print time.
pub(crate) fn fetch_close(symbol: &str, day: NaiveDate) -> Option<f64> {
    if !symbol_ok(symbol) {
        return None;
    }
    let url = format!(
        "https://web.ifzq.gtimg.cn/appstock/app/kline/kline?param={symbol},day,{day},{day},1"
    );
    let raw = get(&url, "https://gu.qq.com/").ok()?;
    daily_price(&raw, symbol, day)
}

fn daily_price(raw: &[u8], symbol: &str, day: NaiveDate) -> Option<f64> {
    let data: serde_json::Value = serde_json::from_slice(raw).ok()?;
    if data["code"].as_i64() != Some(0) {
        return None;
    }
    // Only the unadjusted day array, never qfqday or hfqday.
    let date = day.to_string();
    let mut rows = data["data"][symbol]["day"]
        .as_array()?
        .iter()
        .filter(|r| r[0].as_str() == Some(&date));
    let row = rows.next()?.as_array()?;
    if rows.next().is_some() {
        return None;
    }
    let field = |index: usize| positive(row.get(index)?.as_str()?);
    let (open, close, high, low) = (field(1)?, field(2)?, field(3)?, field(4)?);
    field(5)?; // reported volume, reject suspended or empty days
    let range = low..=high;
    (range.contains(&open) && range.contains(&close)).then_some(close)
}

fn request(provider: Provider, symbols: &[&str]) -> Result<Vec<u8>, &'static str> {
    let (url, referer) = match provider {
        Provider::Tencent => ("https://qt.gtimg.cn/q=", "https://gu.qq.com/"),
        Provider::Sina => ("https://hq.sinajs.cn/list=", "https://finance.sina.com.cn/"),
    };
    get(&format!("{url}{}", symbols.join(",")), referer)
}

fn get(url: &str, referer: &str) -> Result<Vec<u8>, &'static str> {
    const LIMIT: usize = 128 * 1024;
    const FAILED: &str = "行情连接失败，请检查网络或稍后重试";
    const OVERSIZE: &str = "行情响应过大";
    if !cfg!(unix) {
        return Err("当前系统暂不支持行情查询");
    }
    let mut child = Command::new("/usr/bin/curl")
        // -q must come first. Never use an implicit curlrc or follow redirects.
        .args([
            "-q",
            "--silent",
            "--fail",
            "--proto",
            "=https",
            "--connect-timeout",
            "2",
            "--max-time",
            "5",
            "--max-filesize",
            &LIMIT.to_string(),
            "--write-out",
            "%{http_code}",
            "--referer",
            referer,
            "--url",
            url,
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|_| "无法启动行情客户端，请检查 /usr/bin/curl")?;
    // Also bound the pipe for chunked responses on older curl builds.
    // The last three bytes on success are the status from --write-out.
    let mut bytes = Vec::new();
    let read = child
        .stdout
        .take()
        .expect("piped stdout")
        .take((LIMIT + 4) as u64)
        .read_to_end(&mut bytes);
    let oversized = bytes.len() > LIMIT + 3;
    if oversized || read.is_err() {
        let _ = child.kill();
    }
    let status = child.wait().map_err(|_| FAILED)?;
    if oversized || status.code() == Some(63) {
        return Err(OVERSIZE);
    }
    if status.code() == Some(28) {
        return Err("行情查询超时");
    }
    if read.is_err() || !status.success() || !bytes.ends_with(b"200") {
        return Err(FAILED);
    }
    bytes.truncate(bytes.len() - 3);
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: i64 = 1_717_640_430_000;
    const ETF: &str = r#"v_sh510300="1~沪深300ETF~510300~3.978~4.006~4.002~9364673~4~5~3.978~6~3.977~7~3.976~8~3.975~9~3.974~6~3.979~2~3.980~7~3.981~3~3.982~8~3.983~6~~20240606102030~-0.028~-0.70~4.026~3.978~~1~2~3~~~";"#;
    const SINA: &str = r#"var hq_str_sz159915="创业板,2.247,2.255,2.206,2.265,2.206,2.206,2.207,10,120,100,2.206,2,2.205,3,2.204,4,2.203,5,2.202,6,2.207,7,2.208,8,2.209,9,2.210,100,2.211,2024-06-06,10:20:30,00,D";"#;

    #[cfg(unix)]
    #[test]
    #[ignore = "requires HTTPS access to both quote providers"]
    fn public_exchange_snapshots() {
        let symbols = ["sh510300".into(), "sz159915".into(), "bj920001".into()];
        for provider in [Provider::Tencent, Provider::Sina] {
            let quotes = fetch_with(
                &symbols,
                |_| true,
                |current, batch| {
                    if current == provider {
                        request(current, batch)
                    } else {
                        Err("single provider check")
                    }
                },
            )
            .unwrap();
            assert_eq!(quotes.len(), symbols.len());
            for (quote, symbol) in quotes.iter().zip(&symbols) {
                assert_eq!(quote.symbol, *symbol);
                assert!(quote.price > 0.0 && quote.at_ms > 0);
                assert!(!quote.name.is_ascii());
                println!("{} {} {}", quote.source_name(), symbol, quote.at_ms);
            }
        }
    }

    #[test]
    fn only_unique_exchange_symbols_can_enter_the_url() {
        let no_request = |_, _: &[&str]| panic!("unexpected network access");
        for bad in [
            "sh510300,sz159915",
            "sh5103 0",
            "sh٥١٠٣٠٠",
            "sh5103/1",
            "沪50000",
            "sh1234&5",
            "HK00700",
            "AAPL",
        ] {
            assert!(fetch_with(&["sh510300".into(), bad.into()], |_| true, no_request).is_err());
        }
        let too_many: Vec<_> = (1..=51).map(|i| format!("sh{i:06}")).collect();
        assert!(fetch_with(&too_many, |_| true, no_request).is_err());
        assert_eq!(fetch(&[], |_| true), Ok(Vec::new()));
    }

    #[test]
    fn malformed_paused_and_untimed_rows_cannot_create_notifications() {
        let query = ["sh510300".into()];
        for bad in [
            ETF.replace("~3.978~4.006", "~0~4.006"),
            ETF.replace("~3.978~4.006", "~~4.006"),
            ETF.replace("~3.978~4.006", "~NaN~4.006"),
            ETF.replace("~3.978~4.006", "~1e22~4.006"),
            ETF.replace("~4.002~", "~0~"),
            ETF.replace("~9364673~", "~0~"),
            ETF.replace("~~~", "~~S~"),
            ETF.replace("~~~", "~~D~"),
            ETF.replace("20240606", "20240230"),
            ETF.replace("20240606", "20990607"),
            ETF.replace("102030", "25"),
            ETF.replace("102030", "102060"),
            ETF.replace("~510300~", "~510500~"),
            ETF.replace("sh510300", "sz510300"),
            ETF.replace("=\"1~", "=\"51~"),
            "bad response".into(),
            "v_sh510300=\"\";".into(),
        ] {
            assert!(
                fetch_with(&query, |_| true, |_, _| Ok(bad.as_bytes().to_vec())).is_err(),
                "{bad}"
            );
        }
        let query = ["sz159915".into()];
        for bad in [
            SINA.replace(",00,D", ",03,D"),
            SINA.replace(",00,D", ",-3,D"),
            SINA.replace(",2.255,2.206", ",2.255,0"),
            SINA.replace(",10,120", ",0,120"),
            SINA.replace("2024-06-06", "2024-02-30"),
            SINA.replace("10:20:30", ""),
        ] {
            assert!(
                fetch_with(&query, |_| true, |_, _| Ok(bad.as_bytes().to_vec())).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn fallback_gets_only_missing_or_stale_symbols_and_preserves_order() {
        let symbols = ["sz159915".into(), "sh510300".into(), "bj920001".into()];
        let stale = ETF
            .replace("sh510300", "sz159915")
            .replace("~510300~", "~159915~")
            .replace("=\"1~", "=\"51~")
            .replace("102030", "102010");
        let mut calls = 0;
        let result = fetch_with(
            &symbols,
            |ms| ms >= AT,
            |_, batch| {
                calls += 1;
                if calls == 1 {
                    assert_eq!(batch, ["sz159915", "sh510300", "bj920001"]);
                    return Ok(format!("{stale}\n{ETF}").into_bytes());
                }
                assert_eq!(batch, ["sz159915", "bj920001"]);
                let other = SINA.replace("sz159915", "bj920001");
                let extra = SINA.replace("sz159915", "sh510300");
                Ok(format!("{other}\r\n{SINA}\n{extra}").into_bytes())
            },
        )
        .unwrap();
        assert_eq!(calls, 2);
        assert_eq!(result.len(), 3);
        assert_eq!(result[0].symbol, "sz159915");
        assert_eq!(result[0].source, "sina");
        assert_eq!(result[0].price, 2.206);
        assert_eq!(result[0].name, "创业板");
        assert_eq!(result[0].at_ms, AT);
        assert_eq!(result[1].price, 3.978);
        assert_eq!(result[1].source, "tencent");
        assert_eq!(result[2].symbol, "bj920001");
    }

    #[test]
    fn closing_auction_snapshot_cannot_hide_a_valid_closing_trade() {
        // Shanghai 2024-06-06 15:00:00.
        const CLOSE: i64 = 1_717_657_200_000;
        let quotes = fetch_with(
            &["sh510300".into()],
            |ms| (CLOSE..=CLOSE + 30_000).contains(&ms),
            |provider, _| {
                Ok(match provider {
                    Provider::Tencent => ETF.replace("102030", "145959"),
                    Provider::Sina => SINA
                        .replace("sz159915", "sh510300")
                        .replace("10:20:30", "15:00:10"),
                }
                .into_bytes())
            },
        )
        .unwrap();
        assert_eq!(quotes[0].source, "sina");
        assert_eq!(quotes[0].at_ms, CLOSE + 10_000);
    }

    #[test]
    fn an_earlier_valid_quote_beats_a_primary_clock_ahead_of_the_allowed_skew() {
        let quotes = fetch_with(
            &["sh510300".into()],
            |ms| (AT - 60_000..=AT + 5_000).contains(&ms),
            |provider, _| {
                Ok(match provider {
                    Provider::Tencent => ETF.replace("102030", "102038"),
                    Provider::Sina => SINA.replace("sz159915", "sh510300"),
                }
                .into_bytes())
            },
        )
        .unwrap();
        assert_eq!(quotes[0].source, "sina");
        assert_eq!(quotes[0].at_ms, AT);
    }

    #[test]
    fn when_both_quotes_are_unusable_the_newer_display_time_survives() {
        let quotes = fetch_with(
            &["sh510300".into()],
            |_| false,
            |provider, _| {
                Ok(match provider {
                    Provider::Tencent => ETF.replace("102030", "102029"),
                    Provider::Sina => SINA.replace("sz159915", "sh510300"),
                }
                .into_bytes())
            },
        )
        .unwrap();
        assert_eq!(quotes[0].source, "sina");
        assert_eq!(quotes[0].at_ms, AT);
    }

    #[test]
    fn an_unavailable_feed_never_refreshes_an_old_observation() {
        let query = ["sz159915".into()];
        let q = fetch_with(
            &query,
            |ms| ms >= AT,
            |provider, _| match provider {
                Provider::Tencent => Err("主源暂不可用"),
                Provider::Sina => Ok(encoding_rs::GBK.encode(SINA).0.into_owned()),
            },
        )
        .unwrap();
        assert_eq!(q.len(), 1);
        assert_eq!(q[0].source_name(), "新浪");
        assert_eq!(q[0].name, "创业板");
        assert_eq!(q[0].at_ms, AT);

        let query = ["sh510300".into()];
        let stale = SINA
            .replace("sz159915", "sh510300")
            .replace("10:20:30", "10:20:29");
        for fallback in [Err("备用源暂不可用"), Ok(stale.into_bytes())] {
            let q = fetch_with(
                &query,
                |ms| ms > AT,
                |provider, _| match provider {
                    Provider::Tencent => Ok(ETF.as_bytes().to_vec()),
                    Provider::Sina => fallback.clone(),
                },
            )
            .unwrap();
            assert_eq!(q.len(), 1);
            assert_eq!(q[0].source_name(), "腾讯");
            assert_eq!(q[0].price, 3.978);
            assert_eq!(q[0].at_ms, AT);
        }
        assert!(fetch_with(&query, |_| true, |_, _| Err("超时")).is_err());
    }

    #[test]
    fn both_sources_preserve_open_and_reference_without_fabricating_a_missing_close() {
        for (p, raw, open, reference) in [
            (Provider::Tencent, ETF, 4.002, 4.006),
            (Provider::Sina, SINA, 2.247, 2.255),
        ] {
            let symbols = if p == Provider::Tencent {
                "sh510300"
            } else {
                "sz159915"
            };
            let read = |s: &str| {
                fetch_with(
                    &[symbols.into()],
                    |_| true,
                    |provider, _| {
                        Ok(if provider == p {
                            s.as_bytes().to_vec()
                        } else {
                            vec![]
                        })
                    },
                )
                .unwrap()
                .remove(0)
            };
            let q = read(raw);
            let row = serde_json::to_value(&q).unwrap();
            assert_eq!(row["open"], open);
            assert_eq!(row["previous_close"], reference);
            assert!(
                serde_json::to_value(read(&raw.replace(&reference.to_string(), "0"))).unwrap()
                    ["previous_close"]
                    .is_null()
            );
        }
    }

    #[test]
    fn a_valid_batch_preserves_provider_time_price_and_chinese_name() {
        let symbols = ["sh510300".to_string(), "sh510300".to_string()];
        let (encoded, _, _) = encoding_rs::GBK.encode(ETF);
        let result = fetch_with(
            &symbols,
            |ms| ms >= AT,
            |provider, symbols| {
                assert_eq!(provider, Provider::Tencent);
                assert_eq!(symbols, ["sh510300"]);
                Ok(encoded.to_vec())
            },
        );
        assert_eq!(
            result,
            Ok(vec![Quote {
                symbol: "sh510300".into(),
                name: "沪深300ETF".into(),
                price: 3.978,
                open: 4.002,
                previous_close: Some(4.006),
                at_ms: AT,
                source: "tencent".into(),
            }])
        );
    }
}

#[cfg(test)]
mod daily_tests {
    use super::*;
    use chrono::NaiveDate;
    use serde_json::json;
    #[test]
    fn only_an_unadjusted_daily_bar_for_the_requested_date_and_symbol_can_fill_a_close() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 25).unwrap();
        let row = json!([
            "2026-12-25",
            "4.002",
            "3.978",
            "4.026",
            "3.978",
            "9364673.000"
        ]);
        let base = json!({"code":0,"data":{"sh510300":{"day":[["2026-12-24"],row],"qfqday":[["2026-12-25","4.001","3.977"]]}}});
        let parse =
            |x: &serde_json::Value| daily_price(&serde_json::to_vec(x).unwrap(), "sh510300", day);
        assert_eq!(parse(&base), Some(3.978));
        for (i, v) in [
            (0, "2026-12-24"),
            (0, "2026-12-28"),
            (1, "4.099"),
            (2, "3.000"),
            (2, "NaN"),
            (3, "3.001"),
            (4, "4.010"),
            (5, "0"),
        ] {
            let mut bad = base.clone();
            bad["data"]["sh510300"]["day"][1][i] = json!(v);
            assert!(parse(&bad).is_none(), "{bad}");
        }
        for bad in [
            json!({"code":1,"data":{"sh510300":{"day":[row]}}}),
            json!({"code":0,"data":{"sh510300":{"qfqday":[row]}}}),
            json!({"code":0,"data":{"sz159915":{"day":[row]}}}),
            json!({"code":0,"data":{"sh510300":{"day":[row,row]}}}),
        ] {
            assert_eq!(parse(&bad), None);
        }
    }
}
