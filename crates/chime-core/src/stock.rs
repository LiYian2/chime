/// Five-digit HKD counters supported by both Hong Kong quote feeds.
/// In particular, RMB and USD counters must not turn into HKD prices.
pub fn is_hk_code(code: &str) -> bool {
    code.len() == 5 && code.starts_with('0') && code != "00000"
        && code.bytes().all(|b| b.is_ascii_digit())
        // HKEX Stock Code Allocation Plan, March 2026, page 2.
        && !("09000"..="09599").contains(&code)
        && !("09700"..="09849").contains(&code)
}

/// Normalizes mainland and Hong Kong codes into exchange-prefixed symbols
/// such as `sh600519`, `sh510300`, `sh520500`, `sz159915`, `bj832982`.
/// Tolerates spaces, dots, dashes, and prefix/suffix markets (`"sh 510300"`, `"510300.SH"`).
pub fn normalize_symbol(raw: &str) -> String {
    let compact: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    let digits: String = compact.chars().filter(|c| c.is_ascii_digit()).collect();
    if is_hk_code(&digits)
        && (compact == digits
            || compact.strip_prefix("hk") == Some(&digits)
            || compact.strip_suffix("hk") == Some(&digits))
    {
        return format!("hk{digits}");
    }
    if digits.len() != 6 {
        return compact;
    }

    for prefix in ["sh", "sz", "bj"] {
        if compact.starts_with(prefix) || compact.ends_with(prefix) {
            return format!("{prefix}{digits}");
        }
    }

    if digits.starts_with('6') || digits.starts_with('5') || digits.starts_with("900") {
        format!("sh{digits}")
    } else if digits.starts_with('4') || digits.starts_with('8') || digits.starts_with("920") {
        format!("bj{digits}")
    } else {
        format!("sz{digits}")
    }
}

/// Returns true for on-exchange ETF / LOF / REIT funds traded in 0.001 increments.
pub fn is_fund_or_etf(raw: &str) -> bool {
    let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() != 6 {
        return false;
    }
    const FUND_PREFIXES: &[&str] = &[
        "50", "51", "52", "53", "55", "56", "57", "58", "15", "16", "18",
    ];
    FUND_PREFIXES.iter().any(|p| digits.starts_with(p))
}

pub fn price_decimals(code: &str) -> usize {
    if is_hk_code(code.strip_prefix("hk").unwrap_or(code)) || is_fund_or_etf(code) {
        3
    } else {
        2
    }
}

pub fn format_price(price: f64, code: &str) -> String {
    format!("{price:.*}", price_decimals(code))
}

/// Zero-dependency extractor for 6-digit A-share & ETF codes in free text.
pub fn extract_candidate_codes(text: &str) -> Vec<String> {
    const VALID_PREFIXES: &[&str] = &[
        "60", "68", "50", "51", "52", "53", "55", "56", "57", "58", "00", "30", "15", "16", "18",
        "83", "87", "88", "92",
    ];
    let mut result = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;

    while i + 6 <= bytes.len() {
        let is_start_boundary = i == 0 || !bytes[i - 1].is_ascii_digit();
        let all_digits = bytes[i..i + 6].iter().all(|b| b.is_ascii_digit());
        let is_end_boundary = i + 6 == bytes.len() || !bytes[i + 6].is_ascii_digit();

        if is_start_boundary && all_digits && is_end_boundary {
            let candidate = &text[i..i + 6];
            if VALID_PREFIXES.iter().any(|p| candidate.starts_with(p))
                && !result.iter().any(|existing| existing == candidate)
            {
                result.push(candidate.to_string());
            }
            i += 6;
        } else {
            i += 1;
        }
    }
    result
}
