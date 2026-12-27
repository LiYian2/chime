# 盯盘时段与休市日

两台电脑都按北京时间（UTC+8）判断交易日。更改电脑时区不会改变盯盘时段或每日提醒的日期。电脑时钟需要准确。

| 北京时间 | Chime 的处理 |
| --- | --- |
| 周末、公告休市日、缺少日历的年份 | 暂停自动查询和触发。周末调休上班也休市 |
| 09:30 前 | 跳过开盘集合竞价及盘前报价 |
| 09:30 至 11:30 | 接收早盘报价，含 11:30:00 这一秒 |
| 午休至 13:00 前 | 暂停查询，下午重新检查报价时间 |
| 13:00 至 14:57 前 | 接收午后报价 |
| 14:57 至 15:00 前 | 继续查询，可接收短暂延迟的连续竞价成交价。该时段标记的集合竞价参考价不触发提醒 |
| 15:00:00 至 15:00:44 | 核对收盘价，只接受这段时间戳的报价 |
| 15:00:45 起 | 停止当天的自动查询 |

Chime 要求报价时间与当前时段匹配。延迟超过 90 秒或领先本机超过 5 秒的报价不会触发提醒。收盘后的 45 秒是给行情源留出的传输时间。行情源如果更晚才提供收盘价，本轮可能没有提醒。日历无法预知临时停市或个股停牌。

时段依据见[上交所交易规则第 2.4 节](https://www.sse.com.cn/lawandrules/sselawsrules2025/trade/universal/c/c_20260424_10816492.shtml)、[深交所交易规则第 2.3 节](https://docs.static.szse.cn/www/lawrules/rule/trade/current/W020260424690713155663.pdf#page=7)和[北交所交易规则第 2.3 节](https://www.bse.cn/jygl_list/200028217.html)。

## 更新休市日期

[内置日历](../crates/chime-desktop/src/exchange-calendar.json)只列出工作日休市日期。周六和周日自动排除。

| 年份 | 上交所 | 深交所 | 北交所 |
| --- | --- | --- | --- |
| 2026 | [休市通知](https://www.sse.com.cn/disclosure/announcement/general/c/c_20251222_10802507.shtml) | [休市通知](https://www.szse.cn/disclosure/notice/t20251222_618087.html) | [休市公告](https://www.bse.cn/important_news/200027428.html) |
| 2027 | [休市通知](https://www.sse.com.cn/disclosure/announcement/general/c/c_20261223_10841920.shtml) | [交易日历](https://www.szse.cn/English/services/trading/calendar/) | [休市公告](https://www.bse.cn/important_news/200030305.html) |

如需扩展，请在**每台电脑**的 [workspace.json 所在目录](../README.md#local-files)中放置 UTF-8 编码的 `exchange-calendar.json`，然后重启应用。文件只追加休市日期，无法把周末或已公布的休市日改成开市日。没有这个文件时沿用内置日历。

- 对已支持的年份，使用 `{"closed":["2027-06-09"]}` 这样的格式即可。这个示例重复了一条已内置的日期。
- 对新年份，请先核对交易所全年公告，把当年所有工作日休市日期以 `YYYY-MM-DD` 格式加入 `closed`，并把年份数字加入 `complete_years` 数组。完整样例见内置日历。文件格式校验可以发现无效日期，无法判断你是否漏填了某个节假日。
- 看到「缺少交易日历」时，核对当前年份是否在完整年份列表内。如有格式错误，请修正文件并重启。
