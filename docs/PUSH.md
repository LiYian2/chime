# 用 ntfy 接收手机离屏提醒

macOS 和 Ubuntu 版 Chime 可以把本机刚触发的一批提醒，合成一条 ntfy 通知。锁屏上只显示 **Chime** 和「2 条提醒待确认」或「1 档价位待确认」这样的摘要。定时、排队、HPC 预警共享提醒计数。默认关闭，演示工作区始终关闭。

ntfy 接收通知独立于[手机网页](MOBILE.md)。无需一直打开浏览器或 SSH 隧道。查看详情和确认仍需打开桌面端或连上手机网页。普通定时提醒由已配置推送的桌面端发送。价位提醒也可由已配置推送的 [Ubuntu 后台服务](SYNC.md#ubuntu-后台盯盘和同步)发送。

## 连接一次

1. 在手机安装 [ntfy 客户端](https://docs.ntfy.sh/subscribe/phone/)，使用 `https://ntfy.sh`，允许系统通知。Chime 固定使用该站点。通知优先级为 4，是否响铃、显示在锁屏或受专注模式限制，由手机决定。
2. 在桌面「设置 → 本机工作区」找到 `workspace.json` 所在的目录。退出 Chime，如有后台服务则先将其停止，再在终端进入该目录，运行下面的代码。它会创建新的 `push.json`，不会覆盖已有文件，也不会在终端打印密钥。
3. 使用可信的本机文本编辑器打开 `push.json`，把 `topic` 的值作为手机上的订阅主题。不要把 `sequence_key` 填到 ntfy 或发给其他人。若使用受保护主题，可在文件中改用已预留的长主题名，并增加 `token` 字段，值为有发布权限的 ntfy 专用访问令牌。
4. 双机使用时，请通过安全的私有通道把同一份配置放入第二台电脑的工作区目录，确认两份文件都只允许本人读写。若只有一台配置了推送，另一台负责通知时仍会在桌面提示，手机可能收不到。
5. 启动两台电脑上的 Chime，恢复之前停止的后台服务，查看「设置 → 手机推送」。可以设置一条几分钟后的普通提醒做验证。状态「摘要已送达服务」表示服务端回执已核对，手机的实际显示取决于网络、客户端和系统设置。

```sh
python3 -I - <<'PY'
import json
import os
import secrets
from pathlib import Path

if not Path("workspace.json").is_file():
    raise SystemExit("请先进入本机工作区目录")
if Path(".").stat().st_mode & 0o022:
    raise SystemExit("请检查工作区目录权限，不能允许组或其他用户写入")
fd = os.open("push.json", os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
with os.fdopen(fd, "w", encoding="utf-8") as out:
    json.dump({
        "enabled": True,
        "topic": secrets.token_hex(16),
        "sequence_key": secrets.token_hex(16),
    }, out, indent=2)
PY
```

**关闭或更换**　将两台电脑各自文件中的 `enabled` 改成 `false`，或移走配置，重启 Chime。更换主题、密钥或令牌也要重启。每次请求前还会复查本机文件，发现配置变化就停止发送。在途请求可能已经发出。更换主题或密钥后，旧主题上残留的消息需自行清理。

## 隐私和配置要求

- 没有访问控制的 ntfy 主题靠随机名称减少被猜中的风险。知道主题名的人可能订阅或冒发消息。建议使用有访问控制的主题。ntfy 会得到常规网络信息、主题、发送时间、类型、数量和不可读的批次编号，有权访问该主题的人也能看到摘要。服务和手机可能保留通知历史。请勿在截图、仓库、共享目录或公共剪贴板中存放配置。
- `topic` 允许 22 到 64 个 ASCII 字母、数字、短横线或下划线。建议直接使用随机生成的名称。`sequence_key` 是另外 32 个十六进制字符，在本机用于计算批次编号。`token` 可省略，填写时使用以 `tk_` 开头的令牌。令牌和主题通过系统 curl 的标准输入传入。Chime 不会把待办标题、代码、价格、分析、文件、剪贴板、会话、登录链接或确认操作放进推送。
- `push.json` 和 `push-state.json` 都只保存在本机工作区内，不经 Chime 同步。前者含明文凭据，后者只存匿名撤销索引。价位索引另含原触发时间，用于区分策略修改和新一轮提醒。该时间不随推送外发。这两个文件必须归当前用户所有，权限为 `0600`，不能用符号链接或多处硬链接。目录也必须归本人所有，不能允许组或其他用户写入。对专用个人目录可用 `chmod 700 .`，配置文件可用 `chmod 600 push.json`。若已存在状态文件，检查它的权限再启动。

## 双机、失败和确认

- 发送跟随[原有的双机判断](MARKET.md)。只在本机新触发并成功保存后发送。从另一台电脑同步来的未读项和重启前的已触发项不会再次推送。休眠后新触发的有效提醒仍沿用桌面端规则。
- 同一批逻辑事件使用相同的 [ntfy 序列号](https://docs.ntfy.sh/publish/#updating-notifications)。网络分区时，若两台电脑恰好独立发送，支持序列号的客户端可以合并。不同的分批方式、客户端限制和服务回执丢失都可能造成重复，无法保证每条只响一次。
- 掉线或服务暂时不可用时，在约 15 秒后重试一次，仍失败再等约 60 秒重试一次。最多三次请求，超过三分钟不再补发。已确认、已延后、已过期或被新一轮替代的事件不会继续催促。桌面提醒的原始记录仍可在 Chime 找到。
- 在任意一端点「知道了」或处理提醒，确认同步到发出端后生效。一批提醒全部处理完，Chime 才会请求 ntfy [标为已读并撤下通知](https://docs.ntfy.sh/publish/#clearing-notifications)。延后或到价升级产生独立批次。ntfy 官方文档明确列出 Android 和 Web 支持撤销，iOS 上请以 Chime 内的确认状态为准。仅在手机通知栏划掉消息不会修改 Chime 记录。

## 隔离验证

常规测试覆盖跨机去重、确认、策略修改、重试和撤销。Ubuntu 还可以用官方 [ntfy 2.39.0 的 Linux 服务端](https://github.com/binwiederhier/ntfy/releases/tag/v2.39.0) 检查真实协议。把下面的路径改为已校验的可执行文件，在 Chime 源码根目录运行。

```sh
CHIME_NTFY_TEST_BIN=/path/to/ntfy \
  cargo test --locked -p chime-desktop --bin chime-desktop official_ntfy -- --ignored
```

[测试](../crates/chime-desktop/src/push/tests.rs)创建临时目录，清空子进程环境，通过私有 Unix 套接字发送一档、更新为两档、再撤销。它检查服务实际返回的消息内容、优先级、主题、序列号和事件类型。测试使用虚构主题，不请求公网，不读取个人配置。手机通知权限、系统后台策略和公网送达需要另在自己的设备上核对。
