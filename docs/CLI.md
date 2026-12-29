# 让 Agent 使用 Chime

命令名是 `chime-desktop`。macOS 应用包里的程序位于 `Chime.app/Contents/MacOS/chime-desktop`，Ubuntu 安装后位于 `~/.local/bin/chime-desktop`。下文假设该命令已经在 `PATH` 中。

```sh
chime-desktop cli help
chime-desktop cli todo.list '{"is_completed":false}'
chime-desktop cli audit.list '{"actor":"reader","limit":5}'
```

`cli help` 返回机器可读的操作目录。每条命令输出一个 JSON 对象。可以在 macOS 或 Ubuntu 桌面版或[后台盯盘服务](SYNC.md#ubuntu-后台盯盘和同步)运行时调用，请求会交给工作区的当前写入者。两者都关闭时，命令会自行打开本机工作区、完成操作并退出。无需图形会话。

## 读取今日微简报

`chime-desktop cli brief.get '{"slot":"morning"}'` 只读上一个交易日的本机收盘参考、即将到期的规则和待确认提醒。传入 `"focus"` 查看新鲜的尾盘参考，传入 `"close"` 查看今天已观察到的触及档位和待办进展。均按北京时间归日。离线命令没有实时行情缓存，缺失档位单列在 `missing`。查询不会联网、确认提醒或修改发送记录。

## 一行速记

桌面、托盘和 `chime-desktop --quick` 打开同一个输入框。Agent 可以通过 `quick.add` 直接写入。

```sh
chime-desktop cli quick.add '{"text":"明天14:00 检查实验 #论文"}' --actor assistant --request-id experiment-1
chime-desktop cli quick.add '{"text":"510300 <= 3.920 回踩前低"}' --actor assistant --request-id watch-1
```

返回 `result.id` 和 `result.kind`。定时提醒为 `reminder`，附带解析后的 `due_ms`。价位规则为 `price`。其他字句为 `inbox`，可用 `todo.get` 读取。请检查返回的种类，特别是输入过期或模糊时间时。跨午夜重试同一笔写入时复用请求编号，避免把「明天」又向后移一天。速记会进入修改历史和已开启的双机同步，请勿用来存放口令。

## 从一次阅读记录开始

写入必须声明 `actor`，例如 `reader`，可以通过 `--actor`、请求体或环境变量 `CHIME_ACTOR` 设置。使用稳定的 `request_id` 时，相同操作重试会返回原来的 ID。以下命令会在当前工作区创建一件待办。

```sh
chime-desktop cli todo.add '{"title":"读论文","notes":"先看方法部分"}' --actor reader --request-id paper-42
```

脚本推荐使用 `cli -`，将整条请求通过标准输入传入，避免笔记出现在命令行历史中。下面的 Python 示例创建一个**临时工作区**，演示读取、补进度、带版本检查修改、删除和查历史。脚本结束即清理临时目录。使用正式工作区时去掉 `--data-dir` 和它的路径参数。

```python
import json
import os
import subprocess
import tempfile

def call(directory, action, params, **options):
    command = [os.environ.get("CHIME_BIN", "chime-desktop"),
               "--data-dir", directory, "cli", "-"]
    body = {"action": action, "params": params, **options}
    proc = subprocess.run(command, input=json.dumps(body), text=True,
                          encoding="utf-8", capture_output=True, check=False)
    reply = json.loads(proc.stdout)
    if not reply["ok"]:
        raise RuntimeError(reply["error"])
    return reply

with tempfile.TemporaryDirectory() as folder:
    added = call(folder, "todo.add", {"title": "读论文"},
                 actor="reader", request_id="paper-42")
    task = added["result"]["id"]
    call(folder, "progress.add", {"todo_id": task, "position": "第 12 页",
         "question": "式 4 的条件是什么？", "next_action": "查阅附录 B"},
         actor="reader", request_id="paper-42-page-12")
    current = call(folder, "todo.get", {"id": task})
    print(current["result"]["resume"])
    edited = call(folder, "todo.update", {"id": task, "notes": "先看附录"},
                  actor="reader", request_id="paper-42-notes",
                  if_version=current["version"])
    removed = call(folder, "todo.delete", {"id": task}, actor="reader",
                   request_id="paper-42-close", if_version=edited["version"])
    print(call(folder, "audit.get", {"id": removed["audit_id"]})["result"])
    print(call(folder, "audit.list", {"record_id": task})["result"])
```

## 请求和结果

用 `cli 操作名` 时可省略空参数对象，或把单个 `-` 放在操作名后，仅从标准输入读取参数对象。用 `cli -` 时请发送下面这种完整对象。所有时间点均为 Unix 毫秒整数，`leads_ms` 是提前量的毫秒数。

```json
{
  "action": "todo.add",
  "params": {"title": "读论文"},
  "actor": "reader",
  "request_id": "paper-42"
}
```

- 成功时退出码为 0，`ok` 为 `true`。`result` 是查询结果或写入对象的 ID 等信息。`version` 是当前共享数据的版本。`changed` 表示本次是否产生实际修改，`audit_id` 可用于 `audit.get`，`replayed` 表示复用了之前的回执。
- 写入时可传 `--if-version` 或 `if_version`。版本覆盖整个工作区的业务变更，若读取后有其他写入，会返回 `version_conflict`。此时应重新读取，核对差异后再提交。
- `actor` 和 `request_id` 各允许 1 至 128 个 UTF-8 字节。重试时保持操作者、操作名、参数和请求编号一致。相同操作者用原编号换参数会得到 `request_conflict`。没有实际变化的带编号写入也会保留回执，不计入修改次数。
- 另一台设备收到该回执后也能识别重试。两台完全断联时，重试应针对原设备。若在两端离线分别执行相同编号，重连时保留双方的实际写入，后续重试会报告冲突。用 `audit.list` 按 `actor` 和 `request_id` 核对。
- 失败时退出码非零，检查 `error.code` 和 `error.message`。`invalid_request` 表示请求或查询无效，`write_failed` 表示修改没有提交，`workspace` 或 `busy` 表示本机工作区不可用。若为 `unconfirmed`，客户端未收到回执，请先查历史或使用原编号重试。单次请求上限 256 KiB。操作名、参数名和大小写必须匹配，拒绝重复字段。
- 默认查询读本机已保存状态。`sync.state` 的 `off`、`paused`、`background` 分别表示关闭同步、暂停、由桌面或常驻服务处理。无界面写入保存后会尝试一次交换。`waiting` 表示已送到中转，`confirmed` 表示对方已读入，`pending` 表示本机已保存、联网后需再次同步。`local` 表示只做了本机操作。`--defer-sync` 可跳过无界面写入后的即时交换，之后的后台同步仍会发送这次修改。
- 无界面时想先拉取最新记录，可以先运行 `chime-desktop --sync-once`。该命令会双向交换。持续定时提醒需要至少一个桌面端正在运行。

## 操作目录

### 待办、步骤和进度

| 操作 | 参数和行为 |
| --- | --- |
| `todo.list` | 可选 `is_completed`、`include_deleted`，默认隐藏已删任务及步骤 |
| `todo.get` | `id`，可选 `include_deleted`。返回步骤、`resume` 和 `open_questions` |
| `todo.add` | `title`，可选 `notes`、`deadline_ms` |
| `todo.update` | `id`，按需修改 `title`、`notes`、`deadline_ms`、`is_completed`。`deadline_ms` 用 `null` 清空 |
| `todo.delete` | `id`。删除和完成均会取消关联提醒 |
| `step.add` | `todo_id`、`title` |
| `step.update` | `todo_id`、步骤 `id`，按需修改 `title`、`is_done` |
| `step.delete` | `todo_id`、步骤 `id` |
| `progress.list` | 可选 `todo_id`、`day`（当地日期 `YYYY-MM-DD`）。保留已删任务的进度 |
| `progress.add` | `todo_id`，可选 `step_id`。从 `position`、`note`、`question`、`next_action` 中至少填一项 |
| `progress.answer` | `todo_id`、问题记录的 `id`、`answer`。返回答案 ID 和原问题 ID |

### 提醒和 HPC

| 操作 | 参数和行为 |
| --- | --- |
| `reminder.list` | 可选 `todo_id`、`include_history`。默认返回有效计划及其待提醒或待确认的 `occurrences` |
| `reminder.get` | 计划 `id`，含该计划的全部触发历史 |
| `reminder.add` | `title`、未来的 `due_ms`，可选未完成的 `todo_id` |
| `reminder.update` | 计划 `id`，可改 `title` 或 `due_ms`，用于定时提醒或排队检查 |
| `reminder.delete` | 计划 `id`，取消计划并保留历史 |
| `reminder.ack` | `occurrence_id`，从 `occurrences` 中取状态为 `fired` 的那条 ID |
| `reminder.snooze` | `occurrence_id`、未来的 `until_ms` |
| `hpc.get` | 查看默认模板 |
| `hpc.update` | 可改 `days`、`hours` 和 `leads_ms`。模板可选提前量为 `86400000`、`7200000`、`900000`、`60000` |
| `hpc.queue` | `due_ms`，可选 `title` |
| `hpc.allocate` | 可填 `id`、`title`、`start_ms`、`expires_at_ms`、`leads_ms`。省略 ID 新建，有 ID 时获批或续期。新计划默认使用模板 |
| `hpc.release` | 已分配计划的 `id`。只结束 Chime 提醒，不操作集群 |

### 价位和修改记录

```sh
chime-desktop cli price.sessions
chime-desktop cli price.quote '{"codes":["510300","159915","00700"]}'
chime-desktop cli price.list '{"code":"510300"}'
chime-desktop cli audit.list '{"actor":"mobile"}'
```

`price.quote` 由当前命令进程联网查询，无需启动桌面端。它不修改工作区、写历史或触发提醒，`version` 为 `null`。每行包含 `symbol`、`name`、`currency`、`price`、`source`、原始报价时间 `at_ms`、北京时间日期 `trading_date`（整数 YYYYMMDD）、`market` 和 `state`。顶层提供 `checked_at_ms`、各市场概况和未取得报价的 `missing`。没有可返回的报价时返回 `quotes` 错误，日历读取失败则返回 `calendar` 错误。

每个市场单独判定 `live`、`delayed`、`stale` 或 `closed`。只有实时且时段匹配的价格才有 `fresh=true` 和有效截止时间 `valid_until_ms`。休市时如能确定下次开盘时间则给出 `next_open_ms`。沪深北按六位、支持的港币柜台按五位数字字符串传入，保留前导零。不要对比不同币种的目标价。

`price.refresh` 让正在运行的桌面端或后台服务异步刷新全部启用的档位，与面板里的「刷新报价」相同。已有查询时合并请求，`result.coalesced` 为 `true`。请用 `price.list` 检查 `monitor.loading`、`checked_at_ms` 和缺失项。暂停、没有启用档位或没有运行中的监测进程时会拒绝刷新。刷新不会单独修改规则，交易时段内取得的新报价仍走正常提醒判断。

`price.list` 和 `price.get` 不主动请求行情。监测进程运行时会把内存中的较新报价合并到返回值的 `last_price`、`last_quote_at_ms` 和 `quote_source`，也会为无名称的标的补上名称。`signal.price` 始终表示上次触发时的报价。顶层 `monitor.state` 可为 `active`（交易时段已启用）、`closed`、`paused`、`idle`（没有有效规则）、`unavailable`（日历异常）或 `stopped`（当前没有运行监测进程）。检查时还应核对报价时间和 `monitor.missing`。

有有效规则且处于休市时，`monitor.next_open_ms` 为下一次日历允许查询的时刻，未知时是 `null`。减去 `monitor.server_ms` 即桌面判断的剩余毫秒数，方便手机或脚本安排下次读取。

| 操作 | 参数和行为 |
| --- | --- |
| `price.sessions` | 无参数。只读本机交易日历，返回 `checked_at_ms` 和四个市场各自的 `open`、`continuous`、`status` 与 `next_open_ms`，不建工作区、不查行情 |
| `price.quote` | `codes`，含 1 至 50 个代码字符串的数组。只读，单独联网 |
| `price.list` | 可选 `code`、`include_deleted` 与 `include_dormant`。监测进程运行时可查 `monitor.quote_states` 中各证券的状态 |
| `price.refresh` | 无参数。在 macOS 或 Ubuntu 请求监测进程刷新已启用的档位 |
| `price.get` | 规则 `id` |
| `price.add` | 字符串 `code`、`direction`（`buy_below` 或 `sell_above`）、正数 `target_price`。可自定非重复 `id`，每档一个 |
| `price.add_many` | `rules` 数组，每项使用 `price.add` 参数。1 至 24 档一并提交，任何冲突整批取消，返回 `result.ids` 和一份审计回执 |
| `price.reconcile` | 研究主机专用。以 `rules` 中的 0 至 10 个不同标的主档更新自动集合。返回 `ids` 与 `skipped`，不会改删手动规则 |
| `price.update` | `id` 和要改的字段。支持证券代码、`market_symbol`、方向、目标价、`name`、`buffer_percent`、`planned_qty`、`thesis`、`tags`、`analysis_source`、`expires_at_ms`、`repeat_policy`、`notify_on_target`、`is_enabled`。修改证券、目标价或方向会清除旧触发和确认 |
| `price.delete` | `id`，保留删除记录且不复用旧 ID |
| `price.ack` | `id`、`expected_triggered_at_ms`。使用当前规则的 `triggered_at_ms`，防止误确认另一条新事件 |
| `audit.list` | 可按 `record_id`、`actor`、`request_id`、`action` 过滤。默认最近 30 条，`limit` 为 1 至 200。翻页用 `before` 传上页最后的修改 ID |
| `audit.get` | 用修改记录的 `id` 查看来源、操作者、设备、时间和每项改动的 `before` 与 `after` |

新增价位默认 `buffer_percent=1.5`、`repeat_policy="daily_once"`、`notify_on_target=false`。可选 `once` 或 `every30_min`，到价时需要再提醒一次可将 `notify_on_target` 设为 `true`。单独暂停一档用 `is_enabled=false`。[盯盘指南](MARKET.md)包含多档示例和提醒时机。

批量写入可通过 `cli -` 在请求顶层设置 `deadline_ms`（Unix 毫秒）。队列超过期限时拒绝新写入，返回 `deadline_elapsed`。同一操作者和请求编号的成功回执仍可查询。研究库手动选档会携带工作区版本、请求编号和截止时间，采用到价、缓冲 0%、每日一次。

运行中的监测进程会在 `monitor.owner` 报告 `desktop` 或 `headless`。可通过 `monitor.sync` 核对同步运行情况，`online` 反映连接，`confirmed` 表示对端已确认读入。价位为空时 `monitor.state` 为 `idle`，同步仍可正常运行。

### 研究主机自动档

手动档省略 `auto_selected`，自动档为 `true`（当前纳入）或 `false`（已退出）。`price.list` 默认隐藏没有待确认事件的落榜档位，设 `include_dormant: true` 查看。包含删除记录时也会列出落榜档位。自动档不接受 `price.update`，可在桌面固定为手动，或删除该自动档以排除同一目标。

`price.reconcile` 由[主机自动榜](RESEARCH.md#自动前十)调用，要求 `actor` 为 `research-top10`，同时传入 `if_version` 和 `deadline_ms`，不接受 `request_id`。操作者标签用于审计，本机权限仍由操作系统账户控制。每档必须有 `id`（`auto-` 加 UUID）、`analysis_source`（`research:` 加 UUID）、`market_symbol`、`code`、`direction`、`target_price`、`buffer_percent`（0）和 `expires_at_ms`（可为 null），可选 `name`。空集合会退出全部自动档。只有实际变更才新增修改记录。浏览器不能直接调用此接口。

进度和修改记录只追加。`changes` 记录写入当时看到的差异。若离线新增的提醒在合并时因待办关闭而自动撤销，`automatic` 单独标记这个结果。普通查询、失败写入和无变化重试不产生虚假修改记录。

![桌面端可按 CLI 来源筛选，展开查看前后值](screens/audit.png)

## 访问边界

CLI 使用本机账户的文件权限。正在运行的 macOS 或 Ubuntu 客户端通过本机私有 Unix 套接字接收请求。`actor` 是调用者声明的标签，不验证真实身份。此功能用于个人回溯，不能防止拥有工作区文件写权限的人篡改记录。

启用[设备同步](SYNC.md)后，修改记录、删前内容和带编号写入的参数及结果会随历史同步。请勿把密码、令牌等填进参数或请求编号。CLI 不提供清除审计记录、获取 SSH 凭据、执行系统命令、读取剪贴板或交易的接口。[手机连接](MOBILE.md)通过 `--phone` 显式启动，只允许一部分 CLI 操作。
