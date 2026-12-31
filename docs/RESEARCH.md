# 私有研究库

一台 Linux 主机维护研究版本。已配对的电脑和手机都可以看报价、比较各档目标价、追溯原表和报告。浏览器默认只读。主机可以给某台设备单独开启**仅新增盯盘**，选档并确认后才写入 Ubuntu 的 Chime。Mac 与 Ubuntu 上的[盯盘进程](MARKET.md)独立获取行情。可另行启用[自动前十](#自动前十)。

## 浏览与授权

- 先连接私有网络，再通过受信任的 HTTPS 地址访问。首页只含公开程序。主机执行 `chime-research pair Phone --code-only` 生成 16 位随机单次码，15 分钟后失效。给每台设备或每个浏览器单独发码，设备名可以自定。
- 选择是否保留本地副本。首次下载完成后，搜索名称或代码，按市场筛选。“查看出处”显示表名、逻辑行号和列名。“阅读报告”跳到当期小节。“历次修订”可以核对研究日、修改时间、变更原因和各档差异。
- 设备令牌使用 HTTPS 的 HttpOnly Cookie，最长 180 天。主机运行 `chime-research devices` 查看设备 ID、配对状态和到期时间，运行 `chime-research revoke DEVICE_ID` 撤销指定设备或作废未使用的码。网页退出会同时清除本地副本并撤销该授权。离线退出时，浏览器会在重新连接后完成主机确认。
- 开启副本后，研究记录和关联报告保存在该浏览器的 IndexedDB，浏览器清理、存储不足或无痕会话结束可能使副本丢失。缓存中的资料依赖系统用户账户和浏览器环境保护。设备离线时无法远程擦除。网页下次查询遇到授权失效时清理副本，已另存的文件不受影响。
- 主屏幕独立应用与普通标签页可能分别保存凭证。想用主屏幕访问时，建议先添加，再从主屏幕打开并配对。连接中断后可重试。如配对码已被使用而设备未收到登录 Cookie，需要重新发码。
- 只有主机可以发布研究记录。网页无法改删旧盯盘规则、代为确认提醒、浏览主机目录或下载数据库文件。授予新增权限不会改变研究库的只读范围。

## 看行情和逐档价差

列表显示最新报价和距主档百分比。点开标的查看其余档位。价差百分比为 **（最新价 − 目标价）÷ 目标价 × 100%**，另列达到目标还需涨跌的金额。小于等于目标的提醒与大于等于目标的提醒分别判断。“距主档近”会分批核对筛选结果并按差距绝对值排序，过期和缺价置后。为避免选档时列表跳动，排序完成后保持位置，重新同步可重排。

- 最新版同时标出来源、原始报价时间（北京时间）和状态。盘中只有在匹配市场时段且满足新鲜度要求时才标为实时。延迟、过期和休市价用于对照，不触发提醒。缺价或离线不计算当前价差。历史版本保留当时卖一和收盘快照，价差按当时卖一计算。
- 沪深北用 CNY，香港用 HKD。港股保留五位代码和三位小数。按[港交所证券代码分配](https://www.hkex.com.hk/-/media/HKEX-Market/Products/Securities/Stock-Code-Allocation-Plan/scap.pdf#page=2)，此版仅接入以 0 开头的港币柜台，排除 00000、09000 至 09599、09700 至 09849。不会把美元或人民币柜台当作港元比较。
- 每批最多 50 个研究库内的标的。可见区域通常约 10 秒刷新，页面隐藏时暂停。相同代码的并发请求合并。主机短暂保留内存缓存，盘中最多 8 秒，休市最多 3 分钟。查看报价仅向行情源发送代码和常规网络请求信息。报价、选择和确认凭证不会写入研究库、离线副本或 Service Worker 缓存。已确认的 Chime 规则、审计和实际触发事件按桌面规则保存和同步。

## 从研究库挑选盯盘档位

1. 搜索标的，选择最新版中可用的主档或备选档。可跨标的多选，一次最多 24 档。只读设备也可选档、查看清单，没有提交入口。情景档只用于比较。
2. 到“设备与同步”核对设备名称、编号和权限。主机对该浏览器授权后点“立即同步”。打开“核对加入”检查方向、目标价、币种和档位。点击“确认加入正式盯盘”才会新增。默认到价提醒、缓冲 0%、每日一次，继承研究记录的有效期，按北京时间到该日结束。
3. 主机按最新研究版本重新计算提交内容。预览 120 秒后失效。期间若撤权、更新研究版或工作区变化，重新核对。同标的、同方向、同价格的现有手动档或已使用的规则 ID 会阻止重复新增。任一冲突整批取消，已删除档位不会被网页重新启用。后续修订不会自动修改旧规则。
4. 写入成功后，Ubuntu 的 Chime 记录一条含设备和研究版本来源的审计。网页写入只提交到 Ubuntu 本地，由[后台服务](SYNC.md#ubuntu-后台盯盘和同步)或桌面端持续盯盘并通过现有同步连接发送变更。确认界面超时可重新核对已有状态，离线不会排队补交。另一台已收到规则的桌面可以独立盯盘。

## 自动前十

“负值优先”按带符号的主档价差率升序排列当前筛选结果。例如 −8%、−1%、0%、+2% 依次排开。“距主档近”仍按绝对值排序。这两种浏览排序都可以用有时间标记的休市或延迟报价。刷新后重排。

“自动前十”显示主机最近一次的盘中结果，独立于网页筛选。点开后可查看核对时间、有效报价数、各标的最新价差并跳到研究详情。行情会刷新，榜单顺序以当次核对为准。要保留某档，获授权的设备可按上面的流程确认手动加入，也可在 Chime 盯盘页选择“固定为手动”。

| 主机观察到的情况 | 处理 |
| --- | --- |
| 连续交易时段 | 每轮结束约 60 秒后再查。只取当前交易市场最新、有效、可提交的主档。用未舍入的价差率排序，同率按市场和代码稳定排序 |
| 正常换榜 | 选最前面的至多 10 只，每只一个主档。已手动持有、手动停用或明确排除的同价同向档位不重复纳入，不用第 11 名递补。落榜后退出自动盯盘，保留回执 |
| **恰有十个入榜且全部严格小于零** | 退出全部自动档，同步一条“主档前十现价均低于目标价，请查看研究库”。每天按北京时间最多创建一次，不重复提醒同日再次全负。手动档照常工作。第十名等于零时正常换榜 |
| 内地收盘竞价与最后成交核对 | 按 Chime 的[行情日历](CALENDAR.md)，内地交易日 14:57 至 15:00:44 保留现有自动档，等内地收盘成交，不因港股仍在交易而提前换掉内地档位。此时网页收起旧榜并显示“内地收盘核对”。核对结束后，若港股仍在连续交易，下一轮按港股实时价恢复排名 |
| 休市、暂停、整批缺少有效报价，或候选至少 10 个但实时价不足 10 个 | 暂不换榜，不新建全负提醒。延迟、过期、缺失的价位不参与自动排序。若全部候选不足十个，只按有效报价纳入，不判全负 |

排名用行情只在内存里比较。运行目录的私有 `summary.json` 只含时间、版本、状态、计数和标的代号。授权浏览器通过报价接口取得经校验的摘要。研究版本变化或结果失效后隐藏旧榜，离线副本不存自动榜。实际选中的档位、对应研究版本、变更审计和提醒按原有 Chime 规则保存与同步。

## 快速试用

在项目根目录执行。示例为合成资料，使用全新临时目录。主机建议使用 Linux、Python 3.12 以上、SQLite 3.42 以上、可用的 UTF-8 环境。真实部署时将程序和数据保存在当前用户独占的目录，避免置于同步盘或代码仓库。

```sh
umask 077
demo=$(mktemp -d)
python3 -m venv "$demo/venv"
py="$demo/venv/bin/python"
"$py" -m pip install -r research/requirements.txt
mkdir "$demo/source"
printf '代码,主档\n000001,12.30\n' > "$demo/source/table.csv"
printf '# 合成报告\n\n## 复核依据\n\n此处为合成示例。\n' > "$demo/source/note.md"
cat > "$demo/batch.json" <<'JSON'
[{
  "market":"XSHE","code":"000001","currency":"CNY","name":"合成标的",
  "as_of":"2025-01-02","edition":"示例","status":"review",
  "method":"双条件","channel":"示例通路","quote_date":"2025-01-02",
  "ask":"13.00","close":"12.99","eligible":true,"valid_until":null,
  "summary":"仅供测试","conditions":"核对来源","invalidation":"依据改变时撤回",
  "reason":"首次收录",
  "levels":[{"key":"base","label":"主档","price":"12.30","role":"primary",
             "direction":"buy_below","note":"仅测试",
             "source":{"path":"table.csv","row":2,"column":"主档"}}],
  "sources":[{"path":"table.csv","row":2,"columns":["代码","主档"]}],
  "reports":[{"path":"note.md","anchor":"","heading":"复核依据","label":"复核说明"}]
}]
JSON
"$py" -m research --data "$demo/store" publish --root "$demo/source" --input "$demo/batch.json" --actor reviewer
```

核对预览结果，设置 `PLAN` 为刚才打印的完整 `plan` 值，再执行确认。批次会校验输入、原始报告、操作者与发布库头部版本。

```sh
"$py" -m research --data "$demo/store" publish --root "$demo/source" --input "$demo/batch.json" --actor reviewer --confirm "$PLAN"
"$py" -m research --data "$demo/store" history XSHE 000001
"$py" -m research --data "$demo/store" draft XSHE 000001 --out "$demo/next.json"
"$py" -m research --data "$demo/store" audit
"$py" -m research --data "$demo/store" verify
"$py" -m research --data "$demo/store" backup "$demo/backup/history.sqlite3"
```

## 版本与来源

| 项目 | 约定 |
| --- | --- |
| 标的 | 市场和字符串代码共同标识证券。沪深北六位、香港五位，保留前导零。A/H 独立记录，币种按报价市场。 |
| 时间 | `as_of` 表示研究日，`quote_date` 表示报价日。版本入库时间 `recorded_at` 和原文件修改时间 `file_modified_at` 由主机以 UTC 记录，网页按北京时间显示。最新版本按研究日再按递增序号选取。 |
| 状态 | `review` 为研究中，`inactive` 为停用，`withdrawn` 表示撤回。撤回同样追加一个版本。成交假设 `eligible` 可为 true、false 或 null。 |
| 价位 | 最多 24 档。每档 `key` 是跨版本稳定的语义键。一个主档或无主档，其他档位分备选与情景。使用正十进制字符串，最多 8 位小数。缺档保留为空。 |
| 表格 | 最多 20 个来源，表头为第 1 个 CSV 逻辑行。所选列中必须含代码。建议每档明确列出来源路径、行和列。原表值必须与目标价字面一致。 |
| 报告 | 最多 8 份、每份 4 MiB 以内的 UTF-8 Markdown。使用相对路径，拒绝越界、隐藏文件、软链接和硬链接。锚点优先，回退到唯一精确标题。无专节可使用综合报告并注明对应的行列。 |
| 留痕 | `detail REVISION_ID` 输出操作者、批次、原表选取的值、来源指纹和报告位置。写入时的 `previous` 与按当前历史计算的 `chronological_previous` 分开保留。 |

草稿可以从当前记录导出。下一期应完整核对研究日期、报价日、档位、报告和失效条件。出现旧版本重放或恢复同日撤回的情况，需要复核后显式传入 `--allow-restore`。完全相同的重导会跳过，其他标的同表修改不会仅因文件摘要改变而产生新版本。新旧报告即使使用同一路径，仍按原始字节的 SHA-256 分开归档。数据库触发器阻止常规 SQL 覆盖历史，具有主机文件控制权的用户仍应保护程序和备份。

## 数据库结构

源码和三个桌面下载包都提供四份可独立执行的 SQLite 建库脚本。主机程序用其中前三份初始化各自的数据库，正常部署无需手动建表。每份脚本只用于一个新文件。所有路径、标的、价位、报告、授权和审计记录均由使用者自行提供或在使用时产生。

| 文件 | 用途 | 初始内容 |
| --- | --- | --- |
| [catalog.sql](../research/catalog.sql) | 研究主库。保存证券、发布批次、研究版本、不可变报告和原表定位。12 个触发器阻止更新或删除已发布记录 | 每次新建生成一个随机库标识 |
| [access.sql](../research/access.sql) | 设备配对、会话摘要和授权审计 | 无设备、无凭据 |
| [rights.sql](../research/rights.sql) | 记录每次授予或撤回某个会话的新增盯盘权限 | 无授权 |
| [import.sql](../research/import.sql) | 供私有转换器生成一次导入的中间库。保留原始文件摘要、数据行和目标价列的映射 | 三张空表 |

可在仓库或解压目录中创建一个临时空库，检查数据结构。使用支持 JSON 的 SQLite 3.42 或以上。后续自行建立连接时也应启用外键。

```sh
umask 077
scratch="$(mktemp -d)"
sqlite3 -bail "$scratch/catalog.sqlite3" < research/catalog.sql
sqlite3 -readonly "$scratch/catalog.sqlite3" 'SELECT count(*) FROM current_levels'
```

空库应返回 0。发布后可以查询 `latest` 看各证券的最新版本，查 `target_levels` 看历次档位，查 `current_levels` 只看最新档位。研究日期 `as_of`、主机记录时间 `recorded_at` 和来源文件的修改时间各自独立。实时行情不写进研究主库。

私有转换器写入 `export_rows` 时，`seq` 从 1 连续递增。每个 `payload` 对应上面 JSON 数组中的一个对象。`files` 记录文件的相对路径和原始字节的 SHA-256。`levels` 中的每一档都要对应来源文件、行、列和价格。输入文件权限设为 0600。

数据库文件、报告、原表、证书、主机环境文件和备份应保存在仓库外。恢复研究历史时不要回滚设备授权库。

## 部署到 Linux 用户服务

选一张专用虚拟网卡、静态私有 IPv4、该网卡的内网段和未占用端口。不要将服务反向代理到公网。下面使用环境变量 `BIND_IP`、`VPN_INTERFACE`、`READ_NETWORK`，按实际网络设置。Linux 需要允许该用户首次将新套接字绑定到指定设备。服务启动会同时约束网卡、监听地址、访问网段和 HTTP Host。

首次安装示例在源码根目录或 Linux 预览包解压目录执行。用 `python3` 安装或使用已有的 `cryptography` 以便签发测试所需的站点证书。普通服务运行依赖在 [requirements.txt](../research/requirements.txt)。复制脚本仅选取运行所需的源码、建表脚本和部署模板。

```sh
set -eu
: "${BIND_IP:?set BIND_IP}" "${VPN_INTERFACE:?set VPN_INTERFACE}" "${READ_NETWORK:?set READ_NETWORK}"
umask 077
base="$HOME/.local/share/chime-research"
cfg="$HOME/.config/chime-research"
mkdir -p "$base/releases/initial" "$cfg" "$HOME/.local/bin" "$HOME/.config/systemd/user"
test ! -e "$base/current"
test ! -e "$cfg/server.env"
python3 -m venv "$base/.venv"
"$base/.venv/bin/python" -m pip install -r research/requirements.txt
bash research/deploy/copy-runtime.sh "$base/releases/initial"
ln -s releases/initial "$base/current"
install -m 0700 research/deploy/chime-research "$HOME/.local/bin/"
install -m 0600 research/deploy/chime-research.service "$HOME/.config/systemd/user/"
python3 -B research/issue.py "$BIND_IP" "$cfg/tls"
printf '%s\n' "BIND_IP=$BIND_IP" "BIND_PORT=${BIND_PORT:-8443}" "VPN_INTERFACE=$VPN_INTERFACE" \
    "READ_NETWORK=$READ_NETWORK" "TLS_DIR=$cfg/tls" > "$cfg/server.env"
export PATH="$HOME/.local/bin:$PATH"
```

在默认专用库创建首个发布批次后再启动。下面的 `SOURCE_DB` 是前述私有转换器生成的 SQLite 文件或带来源的 JSON 数组，`REPORT_ROOT` 是对应的可信只读材料根目录。

```sh
chime-research publish --input "$SOURCE_DB" --root "$REPORT_ROOT" --actor reviewer
# 核对预览，填写这个新库自己的 PLAN
chime-research publish --input "$SOURCE_DB" --root "$REPORT_ROOT" --actor reviewer --confirm "$PLAN"
chime-research verify
systemctl --user daemon-reload
systemctl --user enable --now chime-research.service
systemctl --user status chime-research.service --no-pager
```

- 需要在无人登录时运行，请核对该用户的 systemd linger 状态。主机离线不妨碍设备查看已保存副本，也不会影响桌面行情监控。
- 监听进程每 30 秒向 Linux 核对虚拟网卡的编号。网卡消失或同名重建后，进程会关闭旧监听，用户服务每 15 秒尝试重新绑定。若网卡改名或地址变更，应先核对配置与证书。服务不会自动切换到其他网卡。
- `server.key` 只能保存在主机。`server.cer` 是站点证书，`mobile.cer` 是专用签发证书。签发工具只为一个 IP 签发站点证书，不保存签发用的私钥。通过已验证的通道传输公开证书，再比对 SHA-256。证书到期前在新目录重新签发，逐台更换信任并复验。
- macOS 可在当前用户的 SSL 信任设置中同时指定站点证书和主机 IP，在 Safari 进行验证。部分浏览器不支持这种按主机名限定的系统设置。请保留 TLS 校验，避免扩大系统信任。移动设备可能需要手动安装专用签发证书，先了解对该设备的影响。可参考 [Apple 的说明](https://support.apple.com/zh-cn/102390) 和 [Android 证书管理说明](https://support.google.com/pixelphone/answer/2844832?hl=zh-Hans)。
- 接口通过 HTTPS 提供 `POST /api/pair`、`GET /api/sync`、`GET /api/reports/{sha256}` 和 `POST /api/logout`。网页用 `library`、`after`、上一记录的 `last` 和本批上界 `until` 增量拉取。单页上限 128，库标识或游标不匹配时重新获取全部版本。缓存只保存公开界面，私有副本在全部报告成功获取后一次性提交。

## 为服务启用行情和新增盯盘

先把同步组内的 macOS 和 Ubuntu 都升级至支持 `price.add_many`、`price.reconcile` 和港股的版本。打开一次 Ubuntu 的 Chime，核对已建立的本机工作区和同步设置。示例使用默认安装路径。未安装以下配置时，原服务仍可独立提供研究资料。

```sh
set -eu
umask 077
unit="$HOME/.config/systemd/user"
deploy="$HOME/.local/share/chime-research/current/research/deploy"
test -x "$HOME/.local/lib/chime/chime-desktop"
test -f "$HOME/.local/share/chime/workspace.json"
chime-research watch-devices
install -d -m 0700 "$unit/chime-research.service.d"
install -m 0600 "$deploy/live.conf" "$unit/chime-research.service.d/"
install -m 0600 "$deploy/chime-research-watch.service" "$unit/"
systemctl --user daemon-reload
systemctl --user enable --now chime-research-watch.service
systemctl --user restart chime-research.service
systemctl --user status chime-research.service chime-research-watch.service --no-pager
```

只需要行情时，可只安装 `live.conf` 并重启 HTTPS 服务。行情通过专用的 `price.quote` 调用，使用程序内置日历，不读取个人工作区的日历覆盖项。未启动新增服务时，已配对设备仍可看行情。公开发行时只分发通用配置示例。

### 在主机启用自动榜

此项会写入正式工作区，独立于浏览器权限。只在一台研究主机上启用。先按[后台服务说明](SYNC.md#ubuntu-后台盯盘和同步)配置 `chime-monitor.service`，从网页服务配置段安装 `live.conf`。下面第一行可独立试跑，只在终端显示预览，输出可能包含价差，请勿公开。

```sh
chime-research top-scan --binary "$HOME/.local/lib/chime/chime-desktop"
unit="$HOME/.config/systemd/user"
deploy="$HOME/.local/share/chime-research/current/research/deploy"
install -m 0600 "$deploy/chime-research-top.service" "$unit/"
systemctl --user daemon-reload
systemctl --user enable --now chime-research-top.service
systemctl --user status chime-monitor.service chime-research-top.service --no-pager
```

主机执行 `price.sessions` 检查市场时段，按每批最多 50 个代码向行情源取价。休市期间只检查日历。提交前复核研究版本、行情有效期和工作区版本。真正变更才记录 `research-top10` 的 `price.reconcile`。全负提醒使用普通的 `reminder.add`，由桌面显示，桌面未运行时等下次打开核对。查看最近的轮换可用 `chime-desktop cli audit.list '{"actor":"research-top10","limit":10}'`。

如果在退出自动档和新增提醒之间发生同步写入，主机会核对当天的回执、盯盘开关和工作区版本，只重试一次。已出现的提醒在确认或删除后也不会因再次全负而重建。行情过期或持续冲突时等下一次有效排名，不拿旧榜补发。

执行 `systemctl --user disable --now chime-research-top.service` 可以停止自动换榜，已有档位保留原状态。要同时暂停本机的行情检查，在 Chime 里选择“暂停盯盘”。另一台已同步的电脑仍可独立查询。

| 主机命令 | 作用 |
| --- | --- |
| `chime-research watch-devices` | 列出已配对且有效的设备及新增权限。首次使用会建立独立权限库 |
| `chime-research watch-grant DEVICE_ID` | 仅对已核对的完整设备 ID 开启新增权限，网页点击“立即同步”后生效 |
| `chime-research watch-revoke DEVICE_ID` | 立即使未提交的确认失效，保留研究与报价读取权限 |
| `chime-research watch-audit` | 查看授权及撤销历史，不显示设备令牌 |

权限以浏览器会话为单位，重新配对不会继承。恢复研究资料时同时停止网页、确认新增和自动榜服务，保留 `store/access.sqlite3` 与 `authority/watch.sqlite3` 的当前版本。两者分别记录读取和新增权限。桌面审计用 `price.add_many` 和设备标识记录实际新增。停止 `chime-research-watch.service` 可暂停新增而不影响读者。

浏览器向同源 `POST /api/quotes` 发送 `symbols`，例如 `["XSHG.510300","XHKG.00700"]`。已授权设备用 `POST /api/watch/inspect` 逐档核对已有规则，不生成确认凭证。同一标的存在多个同方向、同价位的研究档时，可以任选一个。网页核对清单时，`POST /api/watch/preview` 按整批查重，重复选择时需移除多余档位。两者只接受由 `revision` 和 `key` 组成的 `items`。`POST /api/watch/add` 另需同一会话、相同顺序的短期 `plan`。主机经私有 Unix 套接字独立复核身份、最新研究版和工作区版本。浏览器无法调用任意 CLI、传递自选价格或更改已有规则。

## 单档试跑和测试

`chime-research preview MARKET CODE LEVEL_KEY` 生成最新有效档位的最小化 Chime 参数。支持的市场、代码和报价精度以桌面端为准。研究正文和原始路径不会进入试跑请求。停用、撤回、过期、未通过成交假设、非支持币种和情景档会被拒绝。

`simulate` 还需要 `--revision`、`--binary` 及 `--profile`。它只写入本用户独占的全新试跑目录或已由此工具标记的同一试跑目录，拒绝正式数据或已配置同步路径。重试同一版本会沿用审计回执，人工修改或删除后不覆盖。服务不会自动生成正式盯盘规则。

```sh
CHIME_TEST_BIN="$PWD/target/debug/chime-desktop" "$py" -m unittest discover -s research/tests
python3 research/tests/check_tls.py
# Linux 上用 HTTPS 回环服务模拟虚拟网卡重建，约半分钟
"$py" -m research.tests.check_reconnect
# 以下浏览器测试需要已安装 Playwright 和 Chromium
python3 research/tests/check_layout.py
python3 -m research.tests.check_browser
python3 -m research.tests.check_live_ui
CHIME_TEST_BIN="$PWD/target/debug/chime-desktop" python3 -m research.tests.check_watch_browser
```

浏览器测试只使用临时配置、回环服务和合成数据。测试环境只接受临时回环证书对应的公钥。生产代码没有跳过证书验证的选项。
