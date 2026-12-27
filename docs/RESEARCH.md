# 私有研究库

这个可选服务让一台 Linux 主机维护版本，已配对的电脑和手机用浏览器查阅。每一档可以回到原表行列与当期报告。报价来自当期快照，实时盯盘仍在 [Chime 桌面端](MARKET.md) 独立运行。服务不收集桌面工作区、剪贴板、仓位或 SSH 私钥。

## 浏览与授权

- 先连接私有网络，再通过受信任的 HTTPS 地址访问。首页只含公开程序。主机执行 `chime-research pair Phone --code-only` 生成 16 位随机单次码，15 分钟后失效。给每台设备或每个浏览器单独发码，设备名可以自定。
- 选择是否保留本地副本。首次下载完成后，搜索名称或代码，按市场筛选。列表里的“距主档”按卖一快照除以主档再减一计算。缺失显示为横线。“查看出处”显示 CSV 文件、逻辑行号和列名。按“阅读报告”跳到当期小节。“历次修订”可以核对研究日、修改时间、变更原因和各档差异。
- 设备令牌使用 HTTPS 的 HttpOnly Cookie，最长 180 天。主机运行 `chime-research devices` 查看设备 ID、配对状态和到期时间，运行 `chime-research revoke DEVICE_ID` 撤销指定设备或作废未使用的码。网页退出会同时清除本地副本并撤销该授权。离线退出时，浏览器会在重新连接后完成主机确认。
- 开启副本后，研究记录和关联报告保存在该浏览器的 IndexedDB，浏览器清理、存储不足或无痕会话结束可能使副本丢失。缓存中的资料依赖系统用户账户和浏览器环境保护。设备离线时无法远程擦除。网页下次查询遇到授权失效时清理副本，已另存的文件不受影响。
- 主屏幕独立应用与普通标签页可能分别保存凭证。想用主屏幕访问时，建议先添加，再从主屏幕打开并配对。连接中断后可重试。如配对码已被使用而设备未收到登录 Cookie，需要重新发码。
- 只有主机可以发布。HTTP 没有提交研究记录、浏览服务器目录、直接下载整个 SQLite 文件或写入 Chime 正式规则的接口。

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

批量转换器可以在私有项目里生成 SQLite 输入，保留原表映射。公开仓库只提供通用导入器。输入文件应为 0600，至少包含下列三张表。

```sql
CREATE TABLE export_rows(seq INTEGER PRIMARY KEY, payload TEXT NOT NULL);
CREATE TABLE files(id INTEGER PRIMARY KEY, path TEXT UNIQUE, sha256 TEXT NOT NULL);
CREATE TABLE levels(seq INTEGER, key TEXT, file_id INTEGER, row_num INTEGER, column_name TEXT, price TEXT);
```

`seq` 从 1 连续递增。每个 payload 对应上述数组中的一个对象。完整文件指纹按原始字节计算，SQLite 的每档来源按 levels 表校验。主库采用 [catalog.sql](../research/catalog.sql)，可在主机只读查询 `latest`、`target_levels`、`current_levels`。数据库备份保留研究历史和原始资料，设备授权单独存放。恢复研究库时不要回滚设备授权库。

## 部署到 Linux 用户服务

选一张专用虚拟网卡、静态私有 IPv4、该网卡的内网段和未占用端口。不要将服务反向代理到公网。下面使用环境变量 `BIND_IP`、`VPN_INTERFACE`、`READ_NETWORK`，按实际网络设置。Linux 需要允许该用户首次将新套接字绑定到指定设备。服务启动会同时约束网卡、监听地址、访问网段和 HTTP Host。

首次安装示例在源码根目录执行。用 `python3` 安装或使用已有的 `cryptography` 以便签发测试所需的站点证书。普通服务运行依赖在 [requirements.txt](../research/requirements.txt)。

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
cp -R research "$base/releases/initial/"
ln -s releases/initial "$base/current"
install -m 0700 research/deploy/chime-research "$HOME/.local/bin/"
install -m 0600 research/deploy/chime-research.service "$HOME/.config/systemd/user/"
python3 -B research/issue.py "$BIND_IP" "$cfg/tls"
printf '%s\n' "BIND_IP=$BIND_IP" "BIND_PORT=8443" "VPN_INTERFACE=$VPN_INTERFACE" \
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

## 与桌面端联动及测试

`chime-research preview MARKET CODE LEVEL_KEY` 生成最新有效档位的最小化 Chime 参数。支持的市场、代码和报价精度以桌面端为准。研究正文和原始路径不会进入试跑请求。停用、撤回、过期、未通过成交假设、港股和情景档会被拒绝。

`simulate` 还需要 `--revision`、`--binary` 及 `--profile`。它只写入本用户独占的全新试跑目录或已由此工具标记的同一试跑目录，拒绝正式数据或已配置同步路径。重试同一版本会沿用审计回执，人工修改或删除后不覆盖。服务不会自动生成正式盯盘规则。

```sh
CHIME_TEST_BIN="$PWD/target/debug/chime-desktop" "$py" -m unittest discover -s research/tests
python3 research/tests/check_tls.py
# Linux 上用 HTTPS 回环服务模拟虚拟网卡重建，约半分钟
"$py" -m research.tests.check_reconnect
# 下面两项可选，需要已安装 Playwright 和 Chromium
python3 research/tests/check_layout.py
python3 -m research.tests.check_browser
```

浏览器测试只使用临时配置、回环服务和合成数据。测试环境只接受临时回环证书对应的公钥。生产代码没有跳过证书验证的选项。
