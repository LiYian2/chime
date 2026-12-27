# 盯盘时段与休市日

两台电脑都按北京时间（UTC+8）判断交易日。更改电脑时区不会改变盯盘时段或每日提醒的日期。电脑时钟需要准确。

## 沪深北

| 北京时间 | Chime 的处理 |
| --- | --- |
| 周末、公告休市日、缺少日历的年份 | 暂停自动查询和触发。周末调休上班也休市 |
| 09:30 前 | 跳过开盘集合竞价和盘前报价。开启盘前简报时，若缺少上一交易日收盘参考，可在 09:09 至 09:25 前补查一次 |
| 09:30 至 11:30 | 接收早盘报价，含 11:30:00 这一秒 |
| 午休至 13:00 前 | 暂停查询，下午重新检查报价时间 |
| 13:00 至 14:57 前 | 接收午后报价 |
| 14:57 至 15:00 前 | 继续查询，可接收短暂延迟的连续竞价成交价。该时段标记的集合竞价参考价不触发提醒 |
| 15:00:00 至 15:00:44 | 核对收盘价，只接受这段时间戳的报价 |
| 15:00:45 起 | 停止当天的自动查询 |

Chime 要求报价时间与当前时段匹配。延迟超过 90 秒或领先本机超过 5 秒的报价不会触发提醒。收盘后的 45 秒是给行情源留出的传输时间。集合竞价期间请求连续失败时，退避最多等到 15:00。进入收盘核对窗口后，整批失败也会按约 10 秒的间隔重试。行情源如果更晚才提供收盘价，本轮可能没有提醒。日历无法预知临时停市或个股停牌。

时段依据见[上交所交易规则第 2.4 节](https://www.sse.com.cn/lawandrules/sselawsrules2025/trade/universal/c/c_20260424_10816492.shtml)、[深交所交易规则第 2.3 节](https://docs.static.szse.cn/www/lawrules/rule/trade/current/W020260424690713155663.pdf#page=7)和[北交所交易规则第 2.3 节](https://www.bse.cn/jygl_list/200028217.html)。

## 港股

Chime 按香港本地时间（UTC+8）单独判断港股时段。普通港币柜台的连续交易取 09:30 至 12:00 前、13:00 至 16:00 前。半日市只取上午。开市前、午休和收市竞价均不新触发。行情源可能显示参考价，收市竞价期间不会把它当作连续交易成交。香港和内地的节假日、午休及收盘时间都独立判断。

内置的[港股日历](../crates/chime-desktop/src/exchange-hk-calendar.json)采用港交所的[交易时间](https://www.hkex.com.hk/Services/Trading-hours-and-Severe-Weather-Arrangements/Trading-Hours/Securities-Market?sc_lang=en)、[2026 年假期和半日市](https://www.hkex.com.hk/-/media/HKEX-Market/Services/Circulars-and-Notices/Participant-and-Members-Circulars/SEHK/2025/cc_SEHK_CT_075_2025.pdf)及[2027 年假期和半日市](https://www.hkex.com.hk/-/media/HKEX-Market/Services/Circulars-and-Notices/Participant-and-Members-Circulars/SEHK/2026/cc_SEHK_CT_077_2026.pdf)。编译新版本时同步维护 `complete_years`、`closed` 和 `half_days`。下文的内地日历文件对港股无效。

## 休市展示

行情服务可能在收市后更新它的报价时间。Chime 只在最近结束的交易时段寻找参考值。午休取上午结束前后 90 秒。内地收盘后取最近交易日 15:00 至 17:00 发布的报价。香港取连续交易最后 90 秒至截止时刻，或同日收市后的第 8 至第 10 分钟内的报价，半日市从 12:00 算起。仍按来源显示原始时间。超出范围标过期。以上是 Chime 的展示规则，不延长盘中可触发的时间，也不将延后发布的数值写成收盘参考价。

## 更新内地休市日期

[内置日历](../crates/chime-desktop/src/exchange-calendar.json)只列出工作日休市日期。周六和周日自动排除。

有启用的价位且本机未暂停盯盘时，Chime 每年 12 月检查下一年是否已覆盖。当前年份缺失也会检查。缺少日历时在上海时间 09:00 至 20:00 前提示一次，按缺失年份在本机记住。打开「盯盘 → 微简报」仍能看到缺失提示。两台电脑可能使用不同的日历文件，需分别更新。

| 年份 | 上交所 | 深交所 | 北交所 |
| --- | --- | --- | --- |
| 2026 | [休市通知](https://www.sse.com.cn/disclosure/announcement/general/c/c_20251222_10802507.shtml) | [休市通知](https://www.szse.cn/disclosure/notice/t20251222_618087.html) | [休市公告](https://www.bse.cn/important_news/200027428.html) |
| 2027 | [休市通知](https://www.sse.com.cn/disclosure/announcement/general/c/c_20261223_10841920.shtml) | [交易日历](https://www.szse.cn/English/services/trading/calendar/) | [休市公告](https://www.bse.cn/important_news/200030305.html) |

如需扩展，请在**每台电脑**的 [workspace.json 所在目录](../README.md#local-files)中放置 UTF-8 编码的 `exchange-calendar.json`，然后重启应用。文件只追加休市日期，无法把周末或已公布的休市日改成开市日。没有这个文件时沿用内置日历。

- 对已支持的年份，使用 `{"closed":["2027-06-09"]}` 这样的格式即可。这个示例重复了一条已内置的日期。
- 对新年份，请先核对交易所全年公告，把当年所有工作日休市日期以 `YYYY-MM-DD` 格式加入 `closed`，并把年份数字加入 `complete_years` 数组。完整样例见内置日历。文件格式校验可以发现无效日期，无法判断你是否漏填了某个节假日。
- 看到「缺少交易日历」时，核对当前年份是否在完整年份列表内。如有格式错误，请修正文件并重启。
