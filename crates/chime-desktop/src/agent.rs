//! The same request runs against the live GUI writer or a headless exclusive
//! workspace. The result and optional retry receipt refer to the local commit.
pub mod cli;
pub mod ipc;
pub(crate) mod prices;
pub(crate) mod quick;
mod reminders;
mod tasks;
#[cfg(test)]
mod tests;

use crate::{
    calendar::stamp,
    replica::{audit::Audit, Retry},
    workspace::{Desk, Workspace},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

type Op = (&'static str, bool, &'static str);
const READ_OPS: &[Op] = &[
    ("brief.get",false,"按北京时间读取今日微简报，slot 为 morning、focus 或 close。只读，不触发行情查询或提醒"),
    ("audit.list",false,"按新到旧列出修改记录，可选 record_id、actor、request_id、action、limit（1 到 200）、before（上一页最后一条修改 ID）"),
    ("audit.get",false,"传入修改记录 id，读取修改前后的内容"),
];

fn operations() -> impl Iterator<Item = &'static Op> {
    [
        tasks::OPS,
        reminders::OPS,
        prices::OPS,
        quick::OPS,
        READ_OPS,
    ]
    .into_iter()
    .flatten()
}
pub fn catalog() -> Value {
    Value::Array(
        operations()
            .map(|(name, write, usage)| json!({"action":name,"write":write,"usage":usage}))
            .collect(),
    )
}

fn parse<T: serde::de::DeserializeOwned>(params: Value) -> Result<T, String> {
    serde_json::from_value(params).map_err(|e| format!("参数不正确。{e}"))
}

/// A duplicated field can silently change which record a delete addresses.
/// The batch operation also accepts an array of rule objects. Decode each
/// with the same field checks before serde_json::Value can collapse keys.
struct Params(Value);
impl<'de> Deserialize<'de> for Params {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Unique;
        impl<'de> serde::de::Visitor<'de> for Unique {
            type Value = Params;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("JSON 参数对象")
            }
            fn visit_map<M: serde::de::MapAccess<'de>>(
                self,
                mut map: M,
            ) -> Result<Self::Value, M::Error> {
                let mut fields = serde_json::Map::new();
                while let Some(key) = map.next_key::<String>()? {
                    let value = if key == "rules" {
                        let rules = map.next_value::<Vec<Params>>()?;
                        Value::Array(rules.into_iter().map(|row| row.0).collect())
                    } else {
                        map.next_value::<Value>()?
                    };
                    if fields.insert(key, value).is_some() {
                        return Err(serde::de::Error::custom("参数名称不可重复"));
                    }
                }
                Ok(Params(Value::Object(fields)))
            }
        }
        d.deserialize_map(Unique)
    }
}
fn params<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Value, D::Error> {
    Ok(Params::deserialize(d)?.0)
}
fn empty() -> Value {
    json!({})
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub action: String,
    #[serde(default = "empty", deserialize_with = "params")]
    pub params: Value,
    pub actor: Option<String>,
    pub request_id: Option<String>,
    pub if_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deadline_ms: Option<i64>,
}

#[derive(Debug, Serialize)]
pub struct Error {
    pub code: &'static str,
    pub message: String,
}
impl Error {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new("invalid_request", message)
    }
    pub fn json(self) -> Value {
        json!({"ok":false,"error":self})
    }
}

impl Request {
    pub fn validate(&self) -> Result<bool, Error> {
        let (_, write, _) = operations()
            .find(|(name, _, _)| *name == self.action)
            .ok_or_else(|| Error::invalid("不支持此操作，请用 cli help 查看所有命令"))?;
        if !self.params.is_object() {
            return Err(Error::invalid("params 必须是 JSON 对象"));
        }
        for value in [&self.actor, &self.request_id].into_iter().flatten() {
            if value.trim() != value
                || value.is_empty()
                || value.len() > 128
                || value.chars().any(char::is_control)
            {
                return Err(Error::invalid(
                    "actor 和 request_id 应为 1 至 128 字节，不能有控制字符或首尾空白",
                ));
            }
        }
        if *write && self.actor.is_none() {
            return Err(Error::invalid(
                "写操作需要 --actor 名称或 CHIME_ACTOR，便于追溯",
            ));
        }
        if !*write && (self.request_id.is_some() || self.if_version.is_some()) {
            return Err(Error::invalid("仅写操作支持 request_id 和 if_version"));
        }
        // This is a versioned replacement, not a retriable series of edits.
        // Never journal repeated scans of an unchanged list as retry records.
        if self.action == "price.reconcile"
            && (self.actor.as_deref() != Some("research-top10")
                || self.if_version.is_none()
                || self.deadline_ms.is_none()
                || self.request_id.is_some())
        {
            return Err(Error::invalid(
                "自动盯盘需要 research-top10 操作者、当前版本和截止时间，不接受请求编号",
            ));
        }
        if self.deadline_ms.is_some()
            && !matches!(self.action.as_str(), "price.add_many" | "price.reconcile")
        {
            return Err(Error::invalid("仅批量新增与自动对账支持 deadline_ms"));
        }
        Ok(*write)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Filter {
    actor: Option<String>,
    request_id: Option<String>,
    action: Option<String>,
    record_id: Option<String>,
    before: Option<String>,
    limit: Option<usize>,
}

fn history(action: &str, params: Value, w: &Workspace) -> Result<Value, String> {
    let all = w.history();
    if action == "audit.get" {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Detail {
            id: String,
        }
        let p: Detail = parse(params)?;
        return Ok(json!(all
            .iter()
            .find(|r| r.id == p.id)
            .ok_or("找不到修改记录")?));
    }
    let p: Filter = parse(params)?;
    let count = p.limit.unwrap_or(30);
    if !(1..=200).contains(&count) {
        return Err("limit 需为 1 至 200".into());
    }
    let start = match p.before {
        None => 0,
        Some(id) => {
            all.iter()
                .position(|r| r.id == id)
                .ok_or("分页记录不存在，请刷新列表")?
                + 1
        }
    };
    let result = all
        .into_iter()
        .skip(start)
        .filter(|r| {
            let a = r.audit;
            p.actor.as_ref().is_none_or(|v| v == &a.actor)
                && p.action.as_ref().is_none_or(|v| v == &a.action)
                && p.request_id
                    .as_ref()
                    .is_none_or(|v| Some(v) == a.request_id.as_ref())
                && p.record_id.as_ref().is_none_or(|v| {
                    a.changes
                        .iter()
                        .chain(r.automatic)
                        .any(|c| v == &c.id || Some(v) == c.parent_id.as_ref())
                })
        })
        .take(count)
        .collect::<Vec<_>>();
    Ok(json!(result))
}

pub fn execute(desk: &mut Desk, req: Request, now: i64) -> Result<Value, Error> {
    let write = req.validate()?;
    let book = &desk.data().journal;
    let action = req.action.as_str();
    let domain = action.split('.').next().unwrap_or_default();
    let success = |result: Value, version: String, revision: Option<&str>, replayed: bool| {
        json!({"ok":true,"action":action,"result":result,"version":version,
            "changed":revision.is_some() && !replayed,"audit_id":revision,"replayed":replayed})
    };
    if !write {
        let data = desk.data();
        let mut result = match domain {
            "brief" => crate::briefing::read(desk, req.params, now),
            "audit" => history(action, req.params, data),
            "price" => prices::read(action, req.params, data),
            "reminder" | "hpc" => reminders::read(action, req.params, data),
            _ => tasks::read(action, req.params, data),
        }
        .map_err(Error::invalid)?;
        if domain == "price" {
            prices::overlay(&mut result, &desk.quotes);
        }
        return Ok(success(result, book.version(), None, false));
    }
    let actor = req.actor.expect("validated actor");
    if let Some(key) = &req.request_id {
        let mut matching = book.receipts(&actor, key);
        if let Some((id, op, previous)) = matching.next() {
            if matching.next().is_some() {
                return Err(Error::new(
                    "request_conflict",
                    "两端离线时使用了相同的请求编号，请查看修改记录并核对结果",
                ));
            }
            if op != action || previous.params != req.params {
                return Err(Error::new(
                    "request_conflict",
                    "此操作者已经用同一请求编号执行了不同操作",
                ));
            }
            return Ok(success(previous.result.clone(), book.version(), id, true));
        }
    }
    // The caller may already have timed out while the GUI was busy. This
    // check belongs at execution, after a read-only retry of a saved receipt.
    if req.deadline_ms.is_some_and(|end| now >= end) {
        return Err(Error::new("deadline_elapsed", "新增确认已超时，请重新核对"));
    }
    if req.if_version.is_some_and(|v| v != book.version()) {
        return Err(Error::new(
            "version_conflict",
            "数据已更改，请重新读取后再提交",
        ));
    }
    let at = stamp(now, desk.device_id());
    let audit = Audit {
        source: "cli".into(),
        actor,
        at_ms: now,
        action: action.into(),
        request_id: req.request_id.clone(),
        changes: vec![],
    };
    let (result, id) = desk
        .write_as(audit, |w| {
            let retry = req.request_id.map(|_| req.params.clone());
            let result = match domain {
                "quick" => quick::write(req.params, w, &at),
                "price" => prices::write(action, req.params, w, &at),
                "reminder" | "hpc" => reminders::write(action, req.params, w, &at),
                _ => tasks::write(action, req.params, w, &at),
            }?;
            let receipt = retry.map(|params| Retry {
                params,
                result: result.clone(),
            });
            Ok((result, receipt))
        })
        .map_err(|e| Error::new("write_failed", e))?;
    Ok(success(
        result,
        desk.data().journal.version(),
        id.as_deref(),
        false,
    ))
}
