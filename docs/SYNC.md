# 在 macOS 与 Ubuntu 之间同步

Chime 在每台电脑上各保存一份工作区。先保存到本机，然后交换缺少的修改。断网仍能记进度、改提醒、查看已有价位。重新连接时自动补齐。

| 连接方式 | 适用情况 | 一端离线时 |
| --- | --- | --- |
| Mac 通过 SSH 连接 Ubuntu | 已经能从 Mac 登录 Ubuntu，想把数据留在两台电脑上 | Ubuntu 开着但 Chime 已退出时，Mac 仍可把记录送达 Ubuntu。Ubuntu 整机离线时，Mac 先在本机积累修改。 |
| 两端各自连独立中转 | 两台电脑很少同时开机，另有可信的 Linux 账户 | 先上线的一端把变更放到中转，后上线的一端再读入。中转故障时两端都可继续本机工作。 |

正在使用旧开发版时，请先备份每台电脑的工作区并同时升级。可分别运行 `chime-desktop --version` 核对。旧版可能无法识别新增的微简报或异常标记。

## 第一次配对

同一组支持两台设备。各自启动一次 Chime，使用各自生成的设备标识。不要复制整份 `workspace.json` 到另一台电脑，也不要把两个工作区放在同一个同步目录中。**启用同步会合并两边已有的全部业务历史，包括删除前的内容。** 想试用时请用独立的 `--data-dir` 和新组名。

### 方案一　直接连接 Ubuntu

1. 在 Ubuntu 的发布包目录运行 `bash install-linux.sh`。从源码安装用 `bash scripts/install-linux.sh`。安装只涉及当前用户，在应用列表搜索 Chime 即可启动。命令行入口为 `~/.local/bin/chime-desktop`。
2. 在 Ubuntu 打开「设置 → 设置同步 → 本机接收」，填组名，例如 `main`，启用同步。首次配对时先等这里显示「等待配对」。
3. 在 Mac 上确认已配置的 SSH 别名能以同一个 Ubuntu 用户免交互登录。可用 `ssh -o BatchMode=yes -o StrictHostKeyChecking=yes my-ubuntu true` 检查。请自行核对服务器指纹。Chime 只使用系统已经信任的主机。
4. 在 Mac 打开「设置 → 设置同步 → 连接 Ubuntu」，填 SSH 别名和相同组名。两台都开着时，等两边显示「双方已同步」。

### 方案二　独立中转

先确认两台电脑都能用各自的 SSH 配置登录**同一个受信任的 Linux 账户**。两边的别名可以不同。建议用专用普通账户。服务端需要 Python 3.9 及以上版本、SQLite 和本机文件锁，无需安装图形库。

在任意一台已经能登录的电脑上，从项目根目录运行一次以下命令。若用发布包，请将最后的 `scripts/chime_relay.py` 换成 `chime_relay.py`。

```sh
ssh -o BatchMode=yes -o StrictHostKeyChecking=yes my-relay '
  set -eu
  umask 077
  mkdir -p "$HOME/.local/lib/chime"
  cd "$HOME/.local/lib/chime"
  tmp=$(mktemp .relay.XXXXXXXX)
  cat > "$tmp"
  python3 -I -c "import fcntl, sqlite3"
  mv "$tmp" chime_relay.py
' < scripts/chime_relay.py
```

两端各自在「设置 → 设置同步 → 独立中转」填写本机的 SSH 别名和同一组名。首次进入时自动创建该组。只有同步时才通过 SSH 启动脚本，无需开启新的网络端口或后台服务。

**隐私边界**　SSH 保护传输过程。中转账户和有权访问服务器文件的人可以读取 SQLite 中的内容。当前没有端到端加密。组名只起分类作用，同一服务器账户下的不同组共用访问权限。

| 直连 Ubuntu | 独立中转 |
| --- | --- |
| ![Mac 设置里连接 Ubuntu 的示例](screens/sync.png) | ![两端使用独立中转的示例](screens/relay.png) |

## 日常操作

- **「立即同步」** 会发起一次核对。正常连接时有修改就发送，空闲时约每 4 秒核对进度。连续失败时逐渐延长到约 60 秒。看到「已连接」时，另一台的工作区可能还没读入。只有对端报回已保存的进度，才会显示已同步。
- **「暂停同步」** 停止本机和中转的交换，保留已有连接和数据。已发出的内容可能到达。暂停期间继续记账，点击「继续同步」补齐。直连时，Ubuntu 端暂停读入仍允许 Mac 通过既有 SSH 权限把记录写入中转文件。
- **「更改连接」** 可更换别名或组。切换方案前尽量先让两端同步完成并备份。两端改到同一新组时，会从各自的完整历史开始合并。旧组的文件仍然保留。
- **「记录 → 修改记录」** 可以查看每次修改的来源、设备、时间和变更前后的内容。开启「仅看 CLI」可只看脚本和 Agent 提交的操作。具体调用见 [CLI 指南](CLI.md)。

### 无界面配对

管理命令需要退出对应工作区的 Chime，包括托盘。macOS 请把 `chime-desktop` 换成 `Chime.app/Contents/MacOS/chime-desktop` 的路径，或使用已安装的命令行入口。

```sh
# 直连时在 Ubuntu 执行
chime-desktop --sync-host main

# 直连时在 Mac 执行
chime-desktop --sync-ssh my-ubuntu main

# 若选独立中转，改用这条命令在两端分别配对
chime-desktop --sync-relay my-relay main

# 使用已存配置交换一次，完成后退出
chime-desktop --sync-once

# 暂停本机同步
chime-desktop --sync-off
```

配对命令先保存配置，再尝试首次交换。暂时连不上可在设置里重试。普通 `cli` 查询和写入可以在桌面运行时调用。配对信息只在各端本地保存，不要将自己的 SSH 别名、主机地址、私钥或工作区放进源码。

## Ubuntu 后台盯盘和同步

已配对的机器可以用 `chime-desktop --monitor` 在前台运行无界面进程。Linux 和 macOS 均支持该命令。Ubuntu 用以下用户服务常驻。先安装 Chime，在当前账户建立工作区、完成配对，并确保 SSH 在没有交互式终端和图形登录的情况下仍能正常连接。请勿把密码或密钥写进服务文件。

在源码根目录或 Linux 预览包解压目录执行。安装路径或数据目录不同，请先按实际位置调整[服务文件](../scripts/chime-monitor.service)。

```sh
test -x "$HOME/.local/lib/chime/chime-desktop"
test -f "$HOME/.local/share/chime/workspace.json"
install -d -m 0700 "$HOME/.config/systemd/user"
install -m 0600 scripts/chime-monitor.service "$HOME/.config/systemd/user/"
systemctl --user daemon-reload
systemctl --user enable --now chime-monitor.service
loginctl show-user "$USER" -p Linger
systemctl --user status chime-monitor.service --no-pager
chime-desktop cli price.list --defer-sync
```

若需要在开机后、登录前启动，确认该账户允许常驻，并在有权限时执行 `loginctl enable-linger "$USER"`。检查 `Linger=yes` 和服务的 `enabled`、`active`。无人登录时仍需能读到本机工作区和 SSH 配置。

- 同一工作区只有一个写入者。桌面打开时后台让位，退出桌面后后台接回。关掉窗口后桌面进程可能仍在托盘中。查 `monitor.owner` 区分 `headless` 和 `desktop`，再查 `monitor.sync` 是否在线和已确认。`idle` 只表示暂无有效档位。
- 后台负责行情、价位事件、已配置的价位推送和工作区同步。它不打开桌宠、剪贴板、Verre、Codex 接收器或手机网页。弹窗、简报、定时和 HPC 提醒由桌面处理。头一次启动桌面会检查遗漏。
- 若还要按研究库的主档自动换榜，请另行配置[自动前十](RESEARCH.md#自动前十)。停服务前先停自动榜。执行 `systemctl --user disable --now chime-monitor.service` 可退出后台并取消该项自启。保留工作区、配对信息和系统的 linger 设置。

## 哪些内容会同步

待办和收件箱、步骤、截止时间、逐日进度、问答、提醒计划、确认和延后、HPC 提醒模板、价位规则和事件确认、异常标记、当日触价与简报展示记录、操作人及修改历史都会传给另一台。进度按写入时的当地日期保留。提醒按同一绝对时刻触发。

桌宠和显示偏好、系统通知与快捷键开关、盯盘暂停状态、收盘参考、简报时间、日历补充文件、手机连接码、SSH 别名、凭据、Verre 和 Codex 状态、推送配置和任务书签留在本机。暂存架和剪贴板历史只在内存里。写进标题、备注、操作者名称或请求编号的文字属于共享内容，请勿在其中填入密钥。

两边离线补记的进展各自保留。修改待办不同字段时分别合并。同一字段同时修改时按确定顺序选取，并可在修改记录中查看另一版。删除的 ID 不复用。完成或删除待办时会取消关联提醒，包括另一台离线时才加上的提醒。详见[数据规则](SYNC_SCHEMA.md)。

## 哪台电脑发提醒

**定时和 HPC 提醒**　两个桌面运行时，Mac 优先。Ubuntu 观察到另一端在线会短暂等待对端的触发记录，通常最多约 8 秒。若 Mac 退出或连接已断开，Ubuntu 仍会检查本机计划。刚启动时允许约 2.5 秒核对先前已处理的提醒。确认后两边会清除对应的待处理状态。两边完全断联时仍可能各提醒一次。两个桌面都退出后，后台继续同步计划，提醒要等桌面恢复，下一次启动时检查遗漏。

**价位提醒**　两端独立查行情，同步规则、触发时的价格和时间、确认与历史。Mac 优先，Ubuntu 在线时通常最多等 24 秒，确认对端离线时约等 4 秒，断联时各自判断。普通报价不会逐笔同步。两端的桌面和后台服务都停止时不会监测价格。详情见[盯盘与去重](MARKET.md)。

**手机**　[手机网页](MOBILE.md)通过一台电脑读写，用该电脑的同步身份提交并标记操作者 `mobile`。手机不占第三个配对名额。独立中转只存储和转交变更，不会向手机推送、监测市场或登录集群。可选的 [ntfy 锁屏摘要](PUSH.md)由发出提醒的电脑发送，两台电脑需各自配置。

## 文件与排查

| 内容 | 路径 |
| --- | --- |
| 本机数据 | [各平台的工作区路径](../README.md#local-files) |
| Ubuntu 上的直连程序 | `~/.local/lib/chime/chime-desktop` |
| Ubuntu 直连中转 | `~/.local/share/chime/links/<组名>/relay.json` |
| Linux 独立中转 | `~/.local/share/chime/relay/<组名>/relay.sqlite3` |

- 组名允许 1 到 48 位英文字母、数字、下划线或短横线。别名只填写 SSH 配置中的主机名，用户名、端口和跳板机配置放在自己的 SSH 配置文件中。
- 显示组已绑定其他设备时，检查是否切换了工作区或重装过。保留原数据，新设备使用新组名配对。遇到同一设备历史分叉，请先保留两份原件，避免继续编辑同一设备 ID 的副本。
- 遇到数据损坏、版本错误或磁盘写入失败，先备份再检查。不要手动修改序号、删除历史或直接覆盖对方的工作区。当前历史一直保留，每次传输上限为 32 MiB。大量积压时请先保留两份文件。
