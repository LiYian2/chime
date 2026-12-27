# Chime 数据与同步协议

日常使用见[双机配对](SYNC.md)。程序读写请使用 [JSON CLI](CLI.md)。不要让脚本直接覆盖工作区，或把工作区当作交换文件。

## v2 双机增量同步

每个安装实例有一个固定 `device_id`。工作区保留当前的数据视图和不可变的修改序列。一次写入把业务结果、可选的重试回执和修改记录一起提交到临时文件，核对原文件没有被其他进程替换后再原子替换。同步关闭时也会保留历史。

### 修改序列与回执

| 字段 | 含义 |
| --- | --- |
| `writer`、`seq` | 设备 ID 和该设备从 1 开始的连续序号 |
| `id`、`prev` | 本次修改的 UUID 和该设备上一条修改的 UUID，首条的 `prev` 为空 |
| `clock` | 已知逻辑时钟的最大值加一，独立于两台电脑的系统时间 |
| `delta` | 受影响的 `tasks`、`alarms`、`prices`、`daily`、`hpc`，可含 `audit` 和 `retry` |
| `delta.audit` | 操作来源、操作者、时间、动作和变更。对修改只记录发生变化的字段，删除保留被删对象当时的内容 |
| `delta.retry` | 使用请求编号的 CLI 写入保留原参数和回执。无实际改动时也能识别重试 |

1. [同步端](../crates/chime-desktop/src/bridge.rs)先交换 `version`、`room`、`device` 和 `heads`，`heads` 是各写入者最近的序号与 UUID。首次请求的 `batch` 为空，随后仅交换缺失的修改。
2. 收到变更后在副本上检查版本、序号、前驱与记录内容。相同序号有不同内容、错误前驱或缺失记录时拒绝覆盖。按 `(clock, writer)` 排序后重建视图，保留本机偏好和连接设置。实现见[修改日志](../crates/chime-desktop/src/replica.rs)。
3. 本机成功提交后再向对端报告新进度。`confirmed` 表示对端给出的进度与中转一致。`online` 根据对端进程暂时持有的本地文件锁判断，连接和确认是两个维度。
4. 直连时 Ubuntu 的 `--sync-stdio` 只更新中转文件。独立中转通过 [Python 脚本](../scripts/chime_relay.py)在 SQLite 事务内更新设备和修改序列。两种路径都使用 SSH 标准输入输出。握手为 `CHIME/2\n`，之后每帧由 1 字节状态、4 字节大端长度和 UTF-8 内容构成。成功帧为 JSON，失败帧为错误文本。单个数据帧上限 32 MiB。

### 冲突与历史

- [待办](../crates/chime-core/src/task_delta.rs)按字段合并，每个步骤独立处理。已删除的任务和步骤保留删除标记，旧版本无法隐式复活。进度和回答拥有独立 ID，按原本地日期回顾。
- [提醒](../crates/chime-core/src/alarm_delta.rs)分别保留计划和每次触发。确认与延后冲突时确认优先，已释放或取消的资源不会因为旧计划重新触发。重放时发现关联任务已完成或删除，会自动取消仍活跃的计划。此类影响以 `automatic` 单独展示，原始操作者的变更内容保持原样。
- [价位](../crates/chime-core/src/price_delta.rs)按每档的稳定 ID 合并。编辑说明与调整目标分别处理。目标变化清除沿用的旧触发和确认，过时确认不能消费新事件。HPC 默认模板作为整体同步。
- 原始历史保留操作者当时看到的状态。断联后两端同时修改同一字段时，最后生效值按逻辑顺序确定。`prev` 仅用于识别历史分叉。拥有文件写权限的账户可以改动本机历史，不能把它当作不可篡改的审计凭证。

速记通过原有待办、提醒或价位增量同步。无法识别的原文会进入待办收件箱，和手动输入的标题一样会被共享。暂存架与剪贴板不生成增量。本机书签、授权、推送设置、日历补充文件及历史收盘参考均独立存放。

### 价位事件

每个价位记录的 `target_version` 是创建或变更证券、市场、方向、目标价时由写入端分配的 UUID。即使一个目标从 A 改到 B 又改回 A，旧 A 的确认也不能作用于新 A。未携带版本的同目标旧文件导入时沿用本机已知的版本。

`signal` 保存实际触发时的 `stage`（`near` 或 `reached`）、`price`、`source`、`quote_at_ms` 和从零起算的 `round`。`triggered_at_ms` 是提交提醒的时间，`acknowledged_at_ms` 是用户确认时间。桌面内存里的普通报价可以比触发价新，不生成修改。手机及 CLI 确认时必须带回所见的 `expected_triggered_at_ms`。

双端独立采样的时间可能不同。同一规则版本内，按北京时间交易日、是否启用了单独的到价阶段和轮次识别同一提醒。`once` 不区分日期，`every30_min` 的同日同阶段各轮共用确认。重连时合并重复触发，保留双方原始修改历史。旧文件没有 `signal` 时按触发时间匹配。详见[价位判断](../crates/chime-core/src/price_watch.rs)与[跨机回放](../crates/chime-desktop/src/market/tests.rs)。

可选的 `signal.review` 取值为 `large_move`、`opening_gap` 或 `reference_shift`，分别表示当前价大幅波动、开盘跳空或参考价变化。补到同一触发的异常提示时保留已有确认，不生成第二次通知。

### 当日微简报

`delta.daily` 在以下信息变化时写入。日期按上海时区计算。

| 字段 | 含义 |
| --- | --- |
| `day` | 年月日整数，例如 `20261225` |
| `reached` | 当天实际观察到的档位文本与异常标志，例如 `{"510300 ≤ 3.950":true}` |
| `delivered` | 已展示的简报类型集合，序列化为数组，可包含 `morning`、`focus` 和 `close` |

同日只追加新档位、补充异常标志、合并已展示的简报。相同代码、方向和价格合并为一行，任一端观察到异常就保留标记。跨日后当前视图只保留较新一天，过去的增量仍在历史中。进展从原有待办记录汇总。简报不交换逐笔报价，交付记录也不会确认价位提醒。实现见[简报聚合](../crates/chime-desktop/src/briefing.rs)。

### 验证入口

默认测试包含[两端离线重连](../crates/chime-desktop/src/bridge/journey.rs)、[桌面交互](../crates/chime-desktop/src/interaction.rs)和[多进程 CLI](../crates/chime-desktop/tests/cli.rs)。`real_desktop_step` 单独在真实设备或独立中转上执行，需要显式指定隔离目录和测试组。运行前请阅读该测试源码，避免把测试数据写入实际工作区。

## v1 显式文件交换

1. 用 `CHIME_SYNC_PATH` 指向独立的 JSON 文件。在「设置」里点「交换共享文件」才会开始交换。
2. 文件缺失时导出一份 v1 快照。文件存在时先读入并检查版本，合并后保存本机状态，再原子替换共享文件。读取或版本检查失败时保留原文件。
3. 文件交换保留任务的标题、说明、截止时间、步骤等 v1 字段。由另一端完成或删除的待办会取消本机关联提醒。历史进展仍留在本机。

共享文件没有分布式写锁，请避免同时写入。旧版 `remind_at_ms` 和 `snoozed_count` 字段仅随快照传递，不会加入本机调度。v1 只用于兼容单写者文件和手动导入，双向增量交换走上面的 v2 协议。

### v1 的合并规则

任务、步骤与价位记录各有稳定 `id`、毫秒时间戳 `updated_at_ms`、设备标识 `updated_by` 和软删除标志 `deleted`。任务与步骤优先保留删除标志，其余冲突按 `(updated_at_ms, updated_by)` 较大者取值，步骤按各自 ID 合并。价位导入会核对规则与确认，文件缺失的规则不会被推断为删除。使用[分析机示例](../examples/push_analysis_alert.py)时，为每一档指定稳定的 `--rule-id`。

### `SyncEnvelope` JSON 示例

```json
{
  "schema_version": 1,
  "device_id": "analysis-node",
  "exported_at_ms": 1798311300000,
  "todos": [
    {
      "id": "todo-001",
      "title": "盘前挂单检查",
      "notes": "关注沪深300ETF回调",
      "deadline_ms": 1798335000000,
      "remind_at_ms": null,
      "priority": "high",
      "is_pinned": true,
      "is_completed": false,
      "snoozed_count": 0,
      "source": "external_sync",
      "linked_alert_id": "alert-510300-buy",
      "steps": [
        {
          "id": "step-1",
          "title": "确认仓位上限",
          "is_done": false,
          "note": "",
          "updated_at_ms": 1798311300000,
          "updated_by": "analysis-node",
          "deleted": false
        }
      ],
      "updated_at_ms": 1798311300000,
      "updated_by": "analysis-node",
      "deleted": false
    }
  ],
  "stock_alerts": [
    {
      "id": "alert-510300-buy",
      "code": "510300",
      "market_symbol": "sh510300",
      "name": "CSI 300 ETF",
      "direction": "buy_below",
      "target_price": 3.95,
      "buffer_percent": 1.5,
      "planned_qty": "5000 shares",
      "thesis": "Support pullback entry",
      "tags": ["ETF", "buy"],
      "analysis_source": "analysis-node",
      "expires_at_ms": null,
      "repeat_policy": "daily_once",
      "notify_on_target": false,
      "is_enabled": true,
      "triggered_at_ms": null,
      "acknowledged_at_ms": null,
      "last_price": 3.978,
      "last_quote_at_ms": 1798311200000,
      "updated_at_ms": 1798311300000,
      "updated_by": "analysis-node",
      "deleted": false
    }
  ]
}
```
