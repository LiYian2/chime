//! One request per process. `cli -` takes the whole request from stdin so
//! scripts can keep titles and notes out of process listings and shell history.
use super::{catalog, ipc, Error, Request};
use crate::workspace::Profile;
use serde_json::{json, Value};
use std::{
    env,
    ffi::OsString,
    io::{self, Read},
};

fn usage() -> Error {
    Error::invalid("请使用 cli help、cli 操作名 [参数 JSON] 或 cli - 从标准输入读取请求")
}
fn input(s: &str, reader: impl Read) -> Result<Vec<u8>, Error> {
    if s == "-" {
        ipc::read_input(reader)
    } else {
        ipc::read_input(s.as_bytes())
    }
}

enum Command {
    Help,
    Execute(Request, bool),
}
fn decode(args: &[OsString], reader: impl Read, actor: Option<String>) -> Result<Command, Error> {
    let mut args = args.iter().map(|a| a.to_str().ok_or_else(usage));
    let (mut who, mut key, mut version, mut local) = (None, None, None, false);
    let mut positional = Vec::new();
    while let Some(arg) = args.next() {
        let next = |arg: Option<Result<&str, Error>>| -> Result<String, Error> {
            arg.ok_or_else(usage)?.and_then(|s| {
                if s.starts_with("--") {
                    Err(usage())
                } else {
                    Ok(s.into())
                }
            })
        };
        match arg? {
            "--actor" if who.is_none() => who = Some(next(args.next())?),
            "--request-id" if key.is_none() => key = Some(next(args.next())?),
            "--if-version" if version.is_none() => version = Some(next(args.next())?),
            "--defer-sync" if !local => local = true,
            "--help" if positional.is_empty() => positional.push("help"),
            flag if flag.starts_with("--") => return Err(usage()),
            s => positional.push(s),
        }
    }
    let bad = |error: serde_json::Error| Error::invalid(format!("JSON 格式不正确。{error}"));
    let mut req = match positional.as_slice() {
        [] | ["help"] => return Ok(Command::Help),
        ["-"] if who.is_none() && key.is_none() && version.is_none() => {
            let data = ipc::read_input(reader)?;
            if data.iter().find(|c| !c.is_ascii_whitespace()) != Some(&b'{') {
                return Err(usage());
            }
            serde_json::from_slice::<Request>(&data).map_err(bad)?
        }
        [action, ..] if *action != "-" && positional.len() <= 2 => {
            let params = match positional.get(1) {
                Some(s) => {
                    serde_json::from_slice::<super::Params>(&input(s, reader)?)
                        .map_err(bad)?
                        .0
                }
                None => json!({}),
            };
            Request {
                action: (*action).into(),
                params,
                actor: who,
                request_id: key,
                if_version: version,
                deadline_ms: None,
            }
        }
        _ => return Err(usage()),
    };
    req.actor = req.actor.or(actor);
    req.validate()?;
    if serde_json::to_vec(&req).map_err(bad)?.len() as u64 > ipc::LIMIT {
        return Err(Error::invalid("单次 CLI 请求不能超过 256 KiB"));
    }
    Ok(Command::Execute(req, local))
}

fn invoke(args: &[OsString]) -> Result<Value, Error> {
    let command = decode(args, io::stdin().lock(), env::var("CHIME_ACTOR").ok())?;
    match command {
        Command::Help => Ok(json!({"ok":true,"protocol":1,
            "usage":"chime-desktop [--data-dir DIR] cli ACTION [JSON|-] [--actor NAME] [--request-id KEY] [--if-version VERSION] [--defer-sync]",
            "stdin":"chime-desktop cli -",
            "example":{"action":"todo.add","params":{"title":"读附录"},"actor":"notebook","request_id":"book-31"},
            "actions":catalog()})),
        Command::Execute(req, local) => {
            let profile = Profile::load().map_err(|e| Error::new("workspace", e))?;
            if req.action == "price.sessions" {
                if req.params != json!({}) {
                    return Err(Error::invalid("查询交易时段无需参数"));
                }
                let calendar =
                    crate::market::calendar(&profile.dir).map_err(|e| Error::new("calendar", e))?;
                let now = crate::calendar::now_ms();
                let venue = |symbol: &str| {
                    let day = calendar.for_symbol(symbol);
                    json!({"open":day.open(now), "continuous":day.continuous(now),
                        "status":day.status(now), "next_open_ms":day.next_open_ms(now)})
                };
                let mainland = venue("sh");
                return Ok(json!({"action":"price.sessions","ok":true,
                    "changed":false,"version":null,"audit_id":null,"replayed":false,
                    "sync":{"state":"local"},"result":{"checked_at_ms":now,"markets":{
                    "XSHG":mainland,"XSHE":mainland,"XBSE":mainland,"XHKG":venue("hk")
                }}}));
            }
            if req.action == "price.quote" {
                return super::prices::lookup(req.params, &profile.dir);
            }
            ipc::submit(&profile, req, local)
        }
    }
}

/// Process options in front of the subcommand before interpreting its payload.
/// Invalid combinations must not silently launch the GUI or use a default path.
pub fn handle(args: &[OsString]) -> bool {
    let mut rest = args;
    let mut invalid = false;
    if let [prefix, dir, tail @ ..] = rest {
        if prefix == "--data-dir" {
            invalid = dir.is_empty() || dir.to_string_lossy().starts_with("--");
            rest = tail;
        }
    }
    let [name, tail @ ..] = rest else {
        return false;
    };
    if name != "cli" {
        return false;
    }
    let result = if invalid { Err(usage()) } else { invoke(tail) }.unwrap_or_else(Error::json);
    println!("{result}");
    if result["ok"] != true {
        std::process::exit(1);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    fn parse(args: &[&str], incoming: &str) -> Result<Request, Error> {
        let args = args.iter().map(OsString::from).collect::<Vec<_>>();
        match decode(&args, incoming.as_bytes(), None)? {
            Command::Help => Err(usage()),
            Command::Execute(req, _) => Ok(req),
        }
    }
    #[test]
    fn batch_price_fields_must_be_unambiguous_in_both_input_modes() {
        let batch = r#"{"rules":[{"code":"00700","target_price":430,"target_price":340}]}"#;
        assert!(parse(&["price.add_many", batch, "--actor", "test"], "").is_err());
        assert!(parse(
            &["-"],
            &format!(r#"{{"action":"price.add_many","params":{batch},"actor":"test"}}"#)
        )
        .is_err());
    }
    #[test]
    fn duplicate_parameters_cannot_choose_a_different_deletion_target() {
        assert!(parse(
            &["todo.delete", r#"{"id":"a","id":"b"}"#, "--actor", "tester"],
            ""
        )
        .is_err());
        assert!(parse(
            &["-"],
            r#"{"action":"todo.delete","actor":"tester","params":{"id":"a","id":"b"}}"#
        )
        .is_err());
    }
    #[test]
    fn arguments_and_private_standard_input_have_the_same_meaning() {
        let data = r#"{"title":"图 1 和 2"}"#;
        let a = parse(
            &["todo.add", data, "--actor", "book", "--request-id", "a"],
            "",
        )
        .unwrap();
        let b = parse(
            &["--actor", "book", "--request-id", "a", "todo.add", "-"],
            data,
        )
        .unwrap();
        let c=parse(&["-"],r#"{"action":"todo.add","params":{"title":"图 1 和 2"},"actor":"book","request_id":"a"}"#).unwrap();
        assert_eq!(json!(a), json!(b));
        assert_eq!(json!(b), json!(c));
        assert_eq!(parse(&["todo.list"], "").unwrap().params, json!({}));
    }
    #[test]
    fn invalid_flags_extra_fields_and_anonymous_mutations_do_not_open_a_profile() {
        for args in [
            &["todo.add"][..],
            &["todo.list", "--demo"],
            &["--actor", "--data-dir", "todo.add"],
            &["todo.list", "--actor", "a", "--actor", "b"],
            &["--actor", "a", "-"],
            &["todo.list", "{"],
            &["todo.list", "[]"],
            &["--sync-off"],
            &["todo.delete", "--data-dir", "bad"],
        ] {
            assert!(parse(args, "{}").is_err());
        }
        for body in [
            r#"{"action":"todo.list","unknown":true}"#,
            r#"["todo.list"]"#,
            r#"{"action":"todo.delete","params":{"id":"example"}}"#,
        ] {
            assert!(parse(&["-"], body).is_err());
        }
        assert!(parse(&["-"], &"x".repeat(ipc::LIMIT as usize + 1)).is_err());
    }
}
