use super::*;
use crate::{
    calendar::full,
    replica::audit::{Change, Record},
    workspace::Desk,
};
use serde_json::Value;

#[derive(Default)]
pub(super) struct History {
    pub show: bool,
    open: Option<String>,
    extra: usize,
    cli_only: bool,
}
impl History {
    pub fn render(&mut self, ui: &mut Ui<'_>, desk: &Desk) {
        let mut records = desk.data().history();
        if records.is_empty() && !self.cli_only {
            ui.text("还没有修改记录").font_semibold();
            ui.text("这里会记录待办、进度、提醒和价位规则的更改。")
                .muted()
                .text_sm();
            return;
        }
        if self.cli_only {
            records.retain(|r| r.audit.source == "cli");
        }
        let limit = 20 + self.extra;
        ui.row().w_fill().items_center().gap(8).children(|ui| {
            section(ui, &format!("共 {} 次修改", records.len()));
            ui.spacer();
            if ui.switch(&mut self.cli_only, "仅看 CLI").changed() {
                self.open = None;
                self.extra = 0;
                ui.request_repaint();
            }
        });
        if records.is_empty() {
            ui.text("还没有通过 CLI 提交的修改。").text_sm().muted();
        }
        for r in records.iter().take(limit) {
            let Some(first) = r.audit.changes.first() else {
                continue;
            };
            let open = self.open.as_deref() == Some(r.id);
            ui.key(r.id, |ui| {
                ui.card().w_fill().p(14).gap(8).children(|ui| {
                    ui.row().w_fill().items_center().gap(8).children(|ui| {
                        let label = change_label(first);
                        match first.op.as_str() {
                            "delete" => {
                                ui.badge(label).warning();
                            }
                            "add" => {
                                ui.badge(label).success();
                            }
                            _ => {
                                ui.badge(label).primary();
                            }
                        }
                        ui.text(&first.title).font_semibold().w_fill().truncate();
                        let button = if open { "收起改动" } else { "查看改动" };
                        if ui.button(button).small().ghost().clicked() {
                            self.open = (!open).then(|| r.id.to_string());
                        }
                    });
                    ui.row().w_fill().items_center().gap(7).children(|ui| {
                        let place = if desk.device_id() == r.device_id {
                            "本机"
                        } else {
                            "另一台设备"
                        };
                        let who = match r.audit.source.as_str() {
                            "cli" if r.audit.actor == "research-top10" => {
                                "研究库 · 自动前十".to_owned()
                            }
                            "cli" => format!("CLI · {}", r.audit.actor),
                            "market" => "行情提醒".into(),
                            "timer" => "计时器".into(),
                            "import" => "文件导入".into(),
                            _ => "桌面操作".into(),
                        };
                        ui.text(format!("{who}  ·  {place}"))
                            .w_fill()
                            .truncate()
                            .text_sm()
                            .muted();
                        ui.text(full(r.audit.at_ms))
                            .muted()
                            .text_sm()
                            .tabular_nums(true);
                    });
                    if open {
                        detail(ui, r);
                    }
                });
            });
        }
        if records.len() > limit && ui.button("查看更多修改").outline().w_fill().clicked() {
            self.extra += 20;
        }
    }
}
fn change_label(c: &Change) -> String {
    if c.kind == "reminder" && c.op == "delete" {
        return "取消提醒".into();
    }
    let action = match c.op.as_str() {
        "delete" => "删除",
        "add" => "新增",
        _ => "修改",
    };
    let kind = match c.kind.as_str() {
        "todo" => "待办",
        "step" => "步骤",
        "progress" => "进度",
        "reminder" => "提醒计划",
        "occurrence" => "提醒状态",
        "price" => "价位规则",
        "hpc" => "HPC 模板",
        _ => "记录",
    };
    format!("{action}{kind}")
}
fn detail(ui: &mut Ui<'_>, r: &Record<'_>) {
    for (index, change) in r.audit.changes.iter().chain(r.automatic).enumerate() {
        ui.separator();
        if index == r.audit.changes.len() {
            ui.text("同步时因关联待办已关闭，自动取消提醒")
                .muted()
                .text_sm();
        }
        if index > 0 {
            ui.text(format!("{}  ·  {}", change_label(change), change.title))
                .font_semibold()
                .text_sm();
        }
        let fields = if change.op == "delete" {
            &change.before
        } else {
            &change.after
        };
        if let Some(fields) = fields.as_object() {
            for (name, value) in fields {
                if matches!(
                    name.as_str(),
                    "stamp" | "target_version" | "deleted" | "todo_id" | "reminder_id" | "step_id"
                ) {
                    continue;
                }
                if change.op != "update"
                    && (value.is_null()
                        || value == ""
                        || value == false
                        || value.as_array().is_some_and(Vec::is_empty))
                {
                    continue;
                }
                let label = match name.as_str() {
                    "title" => "标题",
                    "notes" | "note" => "说明",
                    "deadline_ms" => "截止时间",
                    "is_done" | "is_completed" => "已完成",
                    "due_ms" => "提醒时间",
                    "scheduled_ms" => "原定时间",
                    "status" => "状态",
                    "kind" => "内容",
                    "notify_on_target" => "到价再提醒",
                    "signal" => "触发报价",
                    "target_price" => "目标价",
                    "market_symbol" => "市场代码",
                    "direction" => "方向",
                    "priority" => "优先级",
                    "source" => "来源",
                    "snoozed_count" => "延后次数",
                    "linked_alert_id" => "关联价位",
                    "is_pinned" => "置顶",
                    "leads" => "提前量",
                    "repeat_policy" => "重复提醒",
                    "last_price" => "记录价格",
                    "last_quote_at_ms" => "记录价格时间",
                    "analysis_source" => "分析来源",
                    "thesis" => "说明",
                    "planned_qty" => "计划数量",
                    "tags" => "标签",
                    "triggered_at_ms" => "触发时间",
                    "acknowledged_at_ms" => "确认时间",
                    "expires_at_ms" => "到期时间",
                    "ended_at_ms" => "结束时间",
                    "remind_at_ms" => "提醒时间",
                    "code" => "代码",
                    "name" => "名称",
                    "fired_at_ms" => "触发时间",
                    "resolved_at_ms" => "处理时间",
                    "days" => "天数",
                    "hours" => "小时数",
                    "todo_title" => "待办",
                    "step_title" => "步骤",
                    "is_enabled" => "启用",
                    "auto_selected" => "研究库自动入选",
                    "buffer_percent" => "接近范围（%）",
                    _ => name.as_str(),
                };
                let next = display(name, value);
                let text = if change.op == "update" {
                    format!(
                        "{label}  ·  {}  →  {next}",
                        display(name, &change.before[name])
                    )
                } else {
                    format!("{label}  ·  {next}")
                };
                ui.text(text).text_sm().selectable();
            }
        }
    }
    ui.separator();
    if let Some(key) = &r.audit.request_id {
        ui.text(format!("请求  ·  {key}"))
            .muted()
            .text_sm()
            .selectable();
    }
    ui.text(format!("设备  ·  {}", r.device_id))
        .text_sm()
        .muted()
        .selectable();
    ui.text(format!("修改编号  ·  {}", r.id))
        .text_sm()
        .muted()
        .selectable();
}
fn display(name: &str, value: &Value) -> String {
    match value {
        Value::Null => "未设置".into(),
        Value::Bool(b) => if *b { "是" } else { "否" }.into(),
        Value::Number(n) if name.ends_with("_ms") && n.is_i64() => full(n.as_i64().unwrap()),
        Value::String(s) => match (name, s.as_str()) {
            (_, "") => "未填写",
            ("status", "fired") => "待确认",
            ("status", "acknowledged") => "已确认",
            ("status", "active") => "进行中",
            ("status", "completed") => "已完成",
            ("status", "cancelled") => "已取消",
            ("status", "released") => "已释放",
            ("status", "expired") => "已过期",
            ("status", "pending") => "待提醒",
            ("status", "missed") => "已错过",
            ("status", "snoozed") => "已延后",
            ("kind", "once") => "定时提醒",
            ("kind", "hpc_queue") => "HPC 排队",
            ("repeat_policy", "once") => "一次",
            ("repeat_policy", "daily_once") => "每天一次",
            ("repeat_policy", "every30_min") => "每 30 分钟",
            ("priority", "normal") => "普通",
            ("priority", "high") => "高",
            ("source", "manual") => "手动添加",
            ("source", "inbox") => "速记收件箱",
            ("source", "external_sync") => "外部导入",
            ("source", "clipboard") => "剪贴板",
            ("source", "stock_alert") => "价位提醒",
            ("direction", "buy_below") => "向下关注",
            ("direction", "sell_above") => "向上关注",
            _ => s,
        }
        .into(),
        Value::Object(_) if name == "signal" => format!(
            "{} · {} · {}",
            if value["review"].is_string() {
                "需核对目标价"
            } else if value["stage"] == "reached" {
                "到价"
            } else {
                "接近"
            },
            value["price"],
            value["source"].as_str().unwrap_or("")
        ),
        Value::Object(_) if name == "kind" => kind(value),
        Value::Array(items) if name == "leads" => leads(items),
        Value::Array(items) => items
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join("、"),
        _ => value.to_string(),
    }
}

fn leads(items: &[Value]) -> String {
    use crate::calendar::{DAY, HOUR};
    items
        .iter()
        .filter_map(Value::as_i64)
        .map(|d| {
            for (unit, name) in [
                (DAY, "天"),
                (HOUR, "小时"),
                (MINUTE, "分钟"),
                (1000, "秒"),
                (1, "毫秒"),
            ] {
                if d % unit == 0 {
                    return format!("{} {name}", d / unit);
                }
            }
            unreachable!()
        })
        .collect::<Vec<_>>()
        .join("、")
}
fn kind(v: &Value) -> String {
    if let Some(h) = v.get("hpc_allocation") {
        return format!(
            "HPC 资源  {} 至 {}，提前 {}",
            display("start_ms", &h["start_ms"]),
            display("expires_at_ms", &h["expires_at_ms"]),
            leads(h["leads_ms"].as_array().map_or(&[], Vec::as_slice))
        );
    }
    if let Some(p) = v.get("progress") {
        return [
            ("position", "位置"),
            ("note", "进展"),
            ("question", "问题"),
            ("next_action", "下一步"),
        ]
        .into_iter()
        .filter_map(|(key, label)| {
            p[key]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(|s| format!("{label}  {s}"))
        })
        .collect::<Vec<_>>()
        .join("\n");
    }
    if let Some(a) = v.get("answer") {
        return format!("回答  {}", display("answer", &a["answer"]));
    }
    if let Some(done) = v.get("step_completed") {
        return if done == true {
            "完成步骤"
        } else {
            "撤销完成步骤"
        }
        .into();
    }
    if let Some(done) = v.get("todo_completed") {
        return if done == true {
            "完成待办"
        } else {
            "重新打开待办"
        }
        .into();
    }
    v.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn human_readable_fields_do_not_leak_machine_syntax() {
        let progress = json!({"progress":{"position":"第 7 页","question":"原因？","next_action":"查附录","note":""}});
        let text = display("kind", &progress);
        assert!(text.contains("第 7 页") && text.contains("原因？") && !text.contains('{'));
        let grant = json!({"hpc_allocation":{"start_ms":1_800_000_000_000i64,"expires_at_ms":1_800_604_800_000i64,"leads_ms":[86_400_000,7_200_000]}});
        let text = display("kind", &grant);
        assert!(text.contains("1 天") && text.contains("2 小时") && !text.contains("ms"));
        assert_eq!(display("repeat_policy", &json!("daily_once")), "每天一次");
    }
}
