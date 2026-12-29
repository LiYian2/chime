use super::*;
use crate::{
    agent::prices,
    calendar::{full, DAY},
    floating,
    market::{self, Role},
    notice, panel_options, price_notice, AppControl, Window,
};
use chime_core::{
    format_price, AlertDirection as Direction, AlertRepeatPolicy as Repeat, PriceStage,
    StockAlertRecord as Rule,
};
use serde_json::{json, Value};

#[derive(Clone, Copy, PartialEq)]
enum Confirmation {
    Delete,
    Pin,
}

#[derive(Default)]
pub(super) struct View {
    draft: Option<Form>,
    hidden: Option<Form>,
    confirm: Option<(Rule, Confirmation)>,
}
impl View {
    pub(super) fn draft_for_code(&mut self, code: &str) -> Result<(), String> {
        if self.draft.is_some() || self.hidden.is_some() {
            return Err("盯盘里有未保存的草稿，请先处理".into());
        }
        self.confirm = None;
        self.draft = Some(Form {
            code: code.into(),
            ..Form::new(None)
        });
        Ok(())
    }
    pub(super) fn editing(&self) -> bool {
        self.draft.is_some()
    }
    pub(super) fn interrupt(&mut self) {
        if self.draft.is_some() {
            self.hidden = self.draft.take();
        }
        self.confirm = None;
    }
}
struct Form {
    original: Option<Rule>,
    code: String,
    name: String,
    target: String,
    buffer: String,
    direction: Direction,
    repeat: Repeat,
    escalate: bool,
    thesis: String,
    expires: Option<Moment>,
}
impl Form {
    fn new(r: Option<&Rule>) -> Self {
        Self {
            original: r.cloned(),
            code: r.map(|v| v.code.clone()).unwrap_or_default(),
            name: r.map(|v| v.name.clone()).unwrap_or_default(),
            target: r.map(|v| v.target_price.to_string()).unwrap_or_default(),
            buffer: r
                .map(|v| v.buffer_percent.to_string())
                .unwrap_or_else(|| "1.5".into()),
            direction: r.map_or(Direction::BuyBelow, |v| v.direction),
            repeat: r.map_or(Repeat::DailyOnce, |v| v.repeat_policy),
            escalate: r.is_some_and(|v| v.notify_on_target),
            thesis: r.map(|v| v.thesis.clone()).unwrap_or_default(),
            expires: r.and_then(|v| v.expires_at_ms).map(Moment::from_ms),
        }
    }
    fn params(&self) -> Result<Value, String> {
        let target = self
            .target
            .trim()
            .parse::<f64>()
            .map_err(|_| "请填写有效目标价")?;
        if !target.is_finite() || target <= 0.0 {
            return Err("目标价必须大于 0".into());
        }
        let buffer = self
            .buffer
            .trim()
            .parse::<f64>()
            .map_err(|_| "请填写接近范围的百分比")?;
        if !buffer.is_finite() || buffer < 0.0 {
            return Err("接近范围应为非负数".into());
        }
        let mut out = json!({
            "code":self.code.trim(),"name":self.name.trim(),"target_price":target,"direction":self.direction,
            "buffer_percent":buffer,"repeat_policy":self.repeat,"thesis":self.thesis.trim(),
            "notify_on_target":self.escalate,
            "expires_at_ms":self.expires.map(Moment::to_ms).transpose()?,
        });
        if let Some(r) = &self.original {
            out["id"] = json!(r.id);
            // A minute-resolution editor should leave seconds untouched when the field didn't change.
            if r.expires_at_ms.map(Moment::from_ms) == self.expires {
                out["expires_at_ms"] = json!(r.expires_at_ms);
            }
            if self.code.trim() == r.code {
                out.as_object_mut().unwrap().remove("code");
            }
        }
        Ok(out)
    }
}

fn label(ui: &mut Ui<'_>, name: &str, v: &mut String, hint: &str) {
    ui.column().gap(4).w_fill().children(|ui| {
        ui.text(name).text_sm().font_medium();
        ui.text_input(v).aria_label(name).placeholder(hint).w_fill();
    });
}
fn direction(r: &Rule) -> &'static str {
    match r.direction {
        Direction::BuyBelow => "向下",
        Direction::SellAbove => "向上",
    }
}
// The first valid tick must lie inside the range. Nearest rounding
// could otherwise promise a notification a tick too early.
fn threshold(t: f64, percent: f64, code: &str, down: bool) -> String {
    let ticks = if chime_core::stock::price_decimals(code.trim()) == 3 {
        1000.0
    } else {
        100.0
    };
    let at = t
        * ticks
        * (1.0
            + if down {
                percent / 100.0
            } else {
                -percent / 100.0
            });
    let fuzz = at.abs() * 4.0 * f64::EPSILON;
    let boundary = if down {
        (at + fuzz).floor()
    } else {
        (at - fuzz).ceil().max(1.0)
    };
    format_price(boundary / ticks, code.trim())
}
fn policy(p: Repeat) -> &'static str {
    match p {
        Repeat::DailyOnce => "每日一次",
        Repeat::Once => "只提醒一次",
        Repeat::Every30Min => "每 30 分钟",
    }
}
fn stamp(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|| "时间未知".into())
}

impl Chime {
    pub(crate) fn check_market(&mut self, app: &mut AppControl<'_>, now: i64) -> Option<i64> {
        if self.profile.is_demo() {
            return None;
        }
        let (notice, next) =
            self.market
                .tick(&mut self.desk, &mut self.background, app.waker(), now);
        let Some(platform) = self.platform.as_ref() else {
            return next;
        };
        if self.market.notice.as_ref().is_some_and(|n| {
            !self
                .desk
                .data()
                .alerts
                .iter()
                .any(|r| r.outstanding(now) && n.ids.contains(&r.id))
        }) {
            self.market.notice = None;
            platform.clear(market::SYSTEM_ID);
            if app.windows().contains(&price_notice()) {
                app.close_window(price_notice());
            }
        }
        if let Some(n) = notice {
            #[cfg(unix)]
            self.push.prices(self.desk.data(), &n, now);
            let mut popup = true;
            if self.desk.data().preferences.notifications {
                match platform.notify(market::SYSTEM_ID, &n.title, &n.body) {
                    Ok(()) => popup = false,
                    Err(e) => self.panel.error(format!("{e}。已切换到桌面提示。")),
                }
            }
            self.market.notice = Some(n);
            if popup {
                self.price_until = Some(now + 15_000);
                if !app.windows().contains(&price_notice()) {
                    app.open_window(price_notice(), floating("Chime 价位提醒", 352., 124.));
                }
            }
        }
        next
    }
    pub(crate) fn price_notice_ui(&mut self, ui: &mut Ui<'_>) {
        let now = now_ms();
        let Some((n, end)) = self
            .market
            .notice
            .as_ref()
            .zip(self.price_until.filter(|t| *t > now))
        else {
            ui.close_window();
            return;
        };
        if let Some(screen) = ui.window_monitor() {
            let a = screen.work_area;
            ui.set_window_position(
                a.x + a.w - 376.,
                a.y + if ui.is_window_open(notice()) {
                    150.
                } else {
                    24.
                },
            );
        }
        ui.request_repaint_after(Duration::from_millis((end - now) as u64));
        let (_, hit) = ui.card().fill().p(14).gap(7).children_with_response(|ui| {
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                let accent = ui.theme().accent;
                ui.icon(IconName::Wallet).text_color(accent);
                ui.text("Chime  ·  价位提醒").text_sm().muted();
                ui.spacer();
                if icon_button(ui, "收起价位提示", IconName::Close) {
                    ui.close_window();
                }
            });
            ui.text(&n.title).font_semibold().truncate().w_fill();
            ui.text(&n.body).text_sm().truncate().w_fill();
        });
        if clicked(ui, hit) {
            self.panel.show_market();
            ui.open_window(Window::MAIN, panel_options());
            ui.close_window();
        }
    }

    fn price_edit(&mut self, ui: &mut Ui<'_>, now: i64) {
        let Some(f) = &mut self.panel.watch.draft else {
            return;
        };
        let mut cancel = false;
        ui.row().w_fill().items_center().children(|ui| {
            section(
                ui,
                if f.original.is_some() {
                    "编辑价位"
                } else {
                    "添加价位"
                },
            );
            ui.spacer();
            cancel = ui.button("取消").ghost().small().clicked();
        });
        ui.card().w_fill().p(14).gap(10).children(|ui| {
            ui.row().w_fill().gap(12).children(|ui| {
                label(ui, "证券代码", &mut f.code, "沪深北 6 位，港股 5 位");
                label(ui, "名称（可选）", &mut f.name, "留空取行情名称");
            });
            ui.segmented(&mut f.direction).w_fill().children(|g| {
                g.item(Direction::BuyBelow, "向下接近");
                g.item(Direction::SellAbove, "向上接近");
            });
            ui.row().w_fill().gap(12).children(|ui| {
                label(ui, "目标价", &mut f.target, "例如 3.950");
                label(ui, "接近范围（%）", &mut f.buffer, "填 0 仅到价提醒");
            });
            if let (Ok(t), Ok(b)) = (
                f.target.trim().parse::<f64>(),
                f.buffer.trim().parse::<f64>(),
            ) {
                if t.is_finite() && t > 0.0 && b.is_finite() && b >= 0.0 {
                    let down = f.direction == Direction::BuyBelow;
                    ui.text(format!(
                        "{} {} 时提醒，越过目标也会提醒。",
                        if down {
                            "降至或低于"
                        } else {
                            "升至或高于"
                        },
                        threshold(t, b, &f.code, down)
                    ))
                    .text_sm()
                    .muted();
                }
            }
            ui.segmented(&mut f.repeat).w_fill().children(|g| {
                for p in [Repeat::Once, Repeat::DailyOnce, Repeat::Every30Min] {
                    g.item(p, policy(p));
                }
            });
            ui.switch(&mut f.escalate, "接近后，到价再提醒一次");
            let mut expires = f.expires.is_some();
            if ui.switch(&mut expires, "设置失效时间").changed() {
                f.expires = expires.then(|| Moment::from_ms(now + 7 * DAY));
            }
            if let Some(t) = &mut f.expires {
                ui.row().w_fill().gap(8).children(|ui| date_time(ui, t));
            }
            label(ui, "价位备注", &mut f.thesis, "选填");
        });
        ui.text("同一证券可以添加多档。行情源只接收市场代码，目标价和备注随工作区同步。")
            .text_sm()
            .muted();
        if cancel {
            self.panel.watch.draft = None;
            self.panel.error = None;
            ui.request_repaint();
        }
    }

    pub(super) fn submit_price(&mut self, ui: &mut Ui<'_>, now: i64) {
        let Some(f) = &self.panel.watch.draft else {
            return;
        };
        let result = self.desk.save(now, |w, s| {
            if let Some(before) = &f.original {
                if !w.alerts.iter().any(|r| r == before) {
                    return Err("价位已更新，请取消后重新打开，避免覆盖新记录。".into());
                }
            }
            let action = if f.original.is_some() {
                "price.update"
            } else {
                "price.add"
            };
            prices::write(action, f.params()?, w, s)
        });
        if self.panel.result(ui, result, "价位已保存").is_some() {
            self.panel.watch.draft = None
        }
    }
}

impl Chime {
    pub(super) fn market_ui(&mut self, ui: &mut Ui<'_>, now: i64) {
        if self.panel.watch.editing() {
            self.price_edit(ui, now);
            return;
        }
        if let Some(slot) = self.panel.brief {
            self.brief_panel(ui, now, slot);
            return;
        }
        let caution = amber(ui);
        let mut paused = self.desk.data().preferences.market_paused;
        let demo = self.profile.is_demo();
        let total = self
            .desk
            .data()
            .alerts
            .iter()
            .filter(|r| r.active_at(now))
            .count();
        let pending = self
            .desk
            .data()
            .alerts
            .iter()
            .filter(|r| r.outstanding(now))
            .count();
        ui.row().w_fill().gap(9).items_center().children(|ui| {
            section(ui, if demo { "示例盯盘" } else { "价位提醒" });
            if pending > 0 {
                ui.badge(format!("{pending} 档待确认")).warning();
            }
            ui.spacer();
            if ui.button("微简报").outline().small().clicked() {
                self.panel.show_brief(crate::briefing::Slot::current(now));
                ui.request_repaint()
            }
            if self.panel.watch.hidden.is_some() {
                if ui.button("继续编辑").outline().small().clicked() {
                    self.panel.watch.draft = self.panel.watch.hidden.take();
                    ui.request_repaint();
                }
            } else if ui
                .button("添加价位")
                .icon(IconName::Plus)
                .primary()
                .small()
                .clicked()
            {
                self.panel.watch.draft = Some(Form::new(None));
                ui.request_repaint();
            }
        });
        if !demo {
            let bg = mint(ui);
            ui.column()
                .w_fill()
                .p(13)
                .gap(6)
                .rounded(10)
                .bg(bg)
                .children(|ui| {
                    ui.row().w_fill().items_center().gap(7).children(|ui| {
                        ui.text(if paused {
                            "本机已暂停"
                        } else {
                            self.market.status(now)
                        })
                        .font_semibold();
                        ui.text(format!("{total} 档启用")).muted().text_sm();
                        ui.spacer();
                        if ui
                            .button(if self.market.loading() {
                                "查询中"
                            } else {
                                "刷新报价"
                            })
                            .disabled(
                                paused
                                    || total == 0
                                    || self.market.loading()
                                    || self.market.session.is_err(),
                            )
                            .ghost()
                            .small()
                            .clicked()
                        {
                            self.market.refresh();
                            ui.waker().wake();
                        }
                        if ui
                            .button(if paused {
                                "恢复盯盘"
                            } else {
                                "暂停盯盘"
                            })
                            .small()
                            .outline()
                            .clicked()
                        {
                            paused = !paused;
                            let result = self.desk.save(now, |w, _| {
                                w.preferences.market_paused = paused;
                                Ok(())
                            });
                            self.panel.result(
                                ui,
                                result,
                                if paused {
                                    "已暂停本机行情查询"
                                } else {
                                    "已恢复本机盯盘"
                                },
                            );
                        }
                    });
                    let role = match self.background.market_role(&self.desk, now) {
                        Role::Primary => "本机优先提醒",
                        Role::Backup => "等待对端，必要时接替",
                        Role::Local => "本机独立提醒",
                        Role::Connecting
                            if self.background.report.as_ref().is_some_and(|r| !r.online) =>
                        {
                            "对端离线，本机接替"
                        }
                        Role::Connecting => "正在核对对端记录",
                    };
                    if !paused {
                        let detail = if total == 0 {
                            "添加启用的价位后开始查询".to_string()
                        } else if self.market.session.as_ref().is_ok_and(|c| {
                            c.any_open(
                                self.desk
                                    .data()
                                    .alerts
                                    .iter()
                                    .filter(|r| r.active_at(now))
                                    .map(|r| r.market_symbol.as_str()),
                                now,
                            )
                        }) {
                            format!("约 10 秒更新一次  ·  {role}")
                        } else {
                            if self.desk.data().preferences.brief.morning {
                                format!("盘前按需补查昨收  ·  {role}")
                            } else {
                                format!("非交易时段仅手动查询  ·  {role}")
                            }
                        };
                        ui.text(detail).text_sm().muted();
                    }
                });
            if let Some(e) = self
                .market
                .session
                .as_ref()
                .err()
                .or(self.market.error.as_ref())
            {
                ui.text(e).text_color(caution).text_sm();
            }
            if let Some(t) = self.market.checked {
                ui.text(format!("上次查询 {}  ·  报价时间按本地时区显示", stamp(t)))
                    .text_sm()
                    .muted();
            }
        }
        let mut ordered = self
            .desk
            .data()
            .alerts
            .iter()
            .filter(|r| !r.deleted && (r.auto_selected != Some(false) || r.outstanding(now)))
            .collect::<Vec<_>>();
        ordered.sort_by_key(|r| (!r.outstanding(now), !r.active_at(now), &r.code));
        if ordered.is_empty() {
            ui.card().p(18).gap(9).w_fill().children(|ui| {
                section(ui, "想关注哪一个价位？");
                ui.text(
                    "输入沪深北六位代码，或港币计价的五位港股代码。每档可分别设置接近范围与提醒频率。",
                )
                .muted();
                ui.text("行情来自腾讯和新浪，可能延迟。只发送证券代码，不会下单。")
                    .muted()
                    .text_sm();
            });
        }
        let mut action = None;
        for r in ordered {
            let q = self.desk.quotes.get(&r.market_symbol);
            let missing = self.market.missing.contains(&r.market_symbol);
            let fresh = q.is_some_and(|v| self.market.fresh_for(&r.market_symbol, now, v.at_ms))
                && !paused
                && !missing;
            let name = if r.name.trim().is_empty() {
                q.map(|v| v.name.as_str()).unwrap_or("未命名")
            } else {
                &r.name
            };
            ui.key(&r.id, |ui| {
                ui.card().w_fill().p(14).gap(8).children(|ui| {
                    ui.row().w_fill().gap(7).items_center().children(|ui| {
                        ui.text(name)
                            .text_size(16)
                            .font_semibold()
                            .truncate()
                            .w_fill();
                        if r.market_symbol.starts_with("hk") {
                            ui.text(format!("港 {} · HKD", r.code))
                                .tabular_nums(true)
                                .muted();
                        } else {
                            ui.text(&r.code).tabular_nums(true).muted();
                        }
                        if r.auto_selected==Some(false) {
                            ui.badge("已离榜 · 待确认").warning();
                        } else if !r.is_enabled {
                            ui.badge("已停用");
                        } else if !r.active_at(now) {
                            ui.badge("已失效");
                        } else if r.outstanding(now) {
                            ui.badge("待确认").warning();
                        } else if r.acknowledged_at_ms.is_some() {
                            ui.badge("已确认").success();
                        }
                    });
                    ui.row().w_fill().items_center().gap(9).children(|ui| {
                        ui.text(format!(
                            "{}  {}",
                            direction(r),
                            format_price(r.target_price, &r.code)
                        ))
                        .text_size(18)
                        .font_semibold()
                        .tabular_nums(true);
                        ui.text(format!("范围 {}%", r.buffer_percent))
                            .muted()
                            .text_sm();
                        ui.spacer();
                        ui.text(policy(r.repeat_policy)).muted().text_sm();
                    });
                    if let Some(q) = q {
                        let label = match self.market.session.as_ref() {
                            Ok(cal) if !paused && !missing => match prices::quote_state(
                                cal.for_symbol(&r.market_symbol),
                                now,
                                q.at_ms,
                            ) {
                                "live" => "现价",
                                "delayed" => "延迟报价",
                                "closed" => "休市报价",
                                _ => "过期报价",
                            },
                            _ => "上次报价",
                        };
                        ui.text(format!(
                            "{} {}   ·   {}   ·   {}",
                            label,
                            format_price(q.price, &r.code),
                            stamp(q.at_ms),
                            q.source_name()
                        ))
                        .text_sm()
                        .tabular_nums(true);
                    } else if let (Some(p), Some(t)) = (r.last_price, r.last_quote_at_ms) {
                        ui.text(format!(
                            "记录价 {}   ·   {}",
                            format_price(p, &r.code),
                            stamp(t)
                        ))
                        .muted()
                        .text_sm();
                    }
                    if r.active_at(now) && !paused && !demo {
                        if missing {
                            ui.text("本次未取得有效报价").text_color(caution).text_sm();
                        } else if !fresh
                            && self
                                .market
                                .session
                                .as_ref()
                                .is_ok_and(|c| c.for_symbol(&r.market_symbol).open(now))
                        {
                            ui.text(if q.is_none() {
                                "等待有效报价"
                            } else {
                                "报价不在有效时段，暂不触发"
                            })
                            .text_sm()
                            .muted();
                        }
                    }
                    if let Some(fired) = r.triggered_at_ms {
                        if let Some(reason) = r.signal.as_ref().and_then(|s| s.review) {
                            use chime_core::PriceReview::*;
                            let color = amber(ui);
                            ui.text(market::REVIEW).font_semibold().text_color(color);
                            ui.text(match reason {
                                ReferenceShift => "昨收参考与本机上个交易日收盘价相差至少 1%",
                                OpeningGap => "开盘价与昨收参考相差至少 5%",
                                LargeMove => "触发价与昨收参考相差至少 5%",
                            })
                            .text_sm()
                            .muted();
                        }
                        let label = r.signal.as_ref().map_or("外部提醒".into(), |s| {
                            format!(
                                "{}  {}",
                                if s.review.is_some() {
                                    "触发参考"
                                } else if s.stage == PriceStage::Near {
                                    "接近"
                                } else {
                                    "已到价"
                                },
                                format_price(s.price, &r.code)
                            )
                        });
                        ui.text(format!("{label}  ·  {}", full(fired)))
                            .text_sm()
                            .muted();
                    }
                    if let Some(end) = r.expires_at_ms {
                        ui.text(format!("有效至 {}", full(end))).text_sm().muted();
                    }
                    if r.notify_on_target {
                        ui.text("到价时单独提醒").text_sm().muted();
                    }
                    let source = if r.auto_selected.is_some() {
                        "研究库 · 自动前十"
                    } else if r.analysis_source.starts_with("research:") {
                        "研究库 · 手动"
                    } else {
                        &r.analysis_source
                    };
                    for (title, detail) in [
                        ("", r.thesis.as_str()),
                        ("来源  ·  ", source),
                        ("计划数量  ·  ", r.planned_qty.as_str()),
                    ] {
                        if !detail.is_empty() {
                            ui.text(format!("{title}{detail}")).muted().text_sm();
                        }
                    }
                    ui.row().w_fill().gap(6).items_center().children(|ui| {
                        if let Some((pin, unchanged)) = self.panel.watch.confirm.as_ref()
                            .filter(|(v,_)| v.id==r.id)
                            .map(|(v,kind)|(*kind==Confirmation::Pin, v==r)) {
                            ui.text(if pin {
                                "落榜后仍保留此档"
                            } else if r.auto_selected.is_some() {
                                "此档将不再自动加入"
                            } else {
                                "删除后保留历史"
                            }).text_sm().muted();
                            ui.spacer();
                            if ui.button("取消").ghost().small().clicked() {
                                self.panel.watch.confirm = None;
                            }
                            let confirmed = if pin {
                                ui.button("确认固定").small().primary().clicked()
                            } else {
                                ui.button("确认删除").small().danger().clicked()
                            };
                            if confirmed {
                                if !unchanged {
                                    self.panel.error("价位已更新，请重新确认。".into());
                                } else if pin {
                                    let row=json!({
                                        "code":r.code,"market_symbol":r.market_symbol,"name":r.name,
                                        "target_price":r.target_price,"direction":r.direction,
                                        "buffer_percent":r.buffer_percent,"expires_at_ms":r.expires_at_ms,
                                        "repeat_policy":r.repeat_policy,"notify_on_target":r.notify_on_target,
                                        "analysis_source":r.analysis_source
                                    });
                                    action=Some(("price.add_many",json!({"rules":[row]}),"已固定为手动档"));
                                } else {
                                    action =
                                        Some(("price.delete", json!({"id":r.id}), "价位已删除"));
                                }
                                self.panel.watch.confirm = None;
                            }
                            return;
                        }
                        if r.outstanding(now) && ui.button("知道了").primary().small().clicked()
                        {
                            action = Some((
                                "price.ack",
                                json!({"id":r.id,"expected_triggered_at_ms":r.triggered_at_ms}),
                                "已确认价位提醒",
                            ));
                        }
                        ui.spacer();
                        if r.auto_selected.is_none() && ui
                            .button(if r.is_enabled { "停用" } else { "启用" })
                            .small()
                            .ghost()
                            .clicked()
                        {
                            action = Some((
                                "price.update",
                                json!({"id":r.id,"is_enabled":!r.is_enabled}),
                                "价位已更新",
                            ));
                        }
                        if r.auto_selected.is_some() {
                            if ui.button("固定为手动").small().outline().clicked() {
                                self.panel.watch.confirm=Some((r.clone(),Confirmation::Pin));
                            }
                        } else if ui
                            .button("编辑价位")
                            .disabled(self.panel.watch.hidden.is_some())
                            .small()
                            .outline()
                            .clicked()
                        {
                            self.panel.watch.draft = Some(Form::new(Some(r)));
                            ui.request_repaint();
                        }
                        if icon_button(ui, "删除价位", IconName::Trash) {
                            self.panel.watch.confirm = Some((r.clone(),Confirmation::Delete));
                        }
                    });
                });
            });
        }
        if let Some((a, p, msg)) = action {
            let result = self.desk.save(now, |w, s| prices::write(a, p, w, s));
            self.panel.result(ui, result, msg);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::threshold;
    #[test]
    fn preview_points_to_the_first_tick_that_would_actually_fire() {
        assert_eq!(threshold(2.05, 1.5, "159915", true), "2.080");
        assert_eq!(threshold(3.95, 1.0, "510300", true), "3.989");
        assert_eq!(threshold(3.95, 1.0, "510300", false), "3.911");
        assert_eq!(threshold(10.0, 1.0, "600000", true), "10.10");
        assert_eq!(threshold(4.645, 0.0, "00386", true), "4.645");
        assert_eq!(threshold(4.645, 0.0, "00386", false), "4.645");
    }
}
