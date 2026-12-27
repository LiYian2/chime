# 待办的本机书签

在待办详情点 **添加书签**，选择文件或目录，也可直接粘贴地址。点 **保存书签** 只会保存引用。下次在详情或首页「接着上次」点 **接着干** 才会启动外部应用。首页的 **看待办** 保留查看步骤和进度的入口。首页按最近一次进展选任务，刚添加书签的待办可以先记一条进度。

| 内容 | 怎样填写 |
| --- | --- |
| 文件 | 用「选文件」或填绝对路径。支持 PDF、Markdown、文本、常用办公文档、图片和音视频。 |
| 本机 PDF | 另填从 1 开始的物理页码，例如 12。更新进度时可在「修改书签」同步调整页码。 |
| Git 工作区 | 点「选目录」选择仓库根目录，使用系统文件管理器打开。 |
| 网址 | 使用 HTTP 或 HTTPS，例如 `https://example.org/paper#figure-2`。 |
| arXiv | 输入 `2401.12345` 或 `arXiv:2401.12345v2` 打开[对应编号](https://info.arxiv.org/help/arxiv_identifier.html)的摘要页。 |
| Verre | 输入 `verre:codex:会话ID`，也可直接输入 `codex:会话ID`。按 [Verre 会话路径](https://github.com/EveningStudy/verre/blob/v0.8.7/apps/web/public/sw.js#L25-L39) 打开本机网页，使用当前在线连接的端口，未连接时使用 47600。请在浏览器里登录。 |

填了 PDF 页码时，macOS 优先使用「应用程序」目录下的 Chrome 或 Chromium，通过[本地文件网址的页码参数](https://chromium.googlesource.com/chromium/src/+/HEAD/chrome/browser/resources/pdf/open_pdf_params_parser.ts)定位。Ubuntu 尝试 [Papers](https://github.com/GNOME/papers/blob/main/shell/src/application.rs) 或 [Evince](https://github.com/GNOME/evince/blob/main/shell/main.c) 的 `--page-index`。找不到支持定位的阅读器时，Chime 请求默认应用打开文件并提示手动跳页。若浏览器禁用内置 PDF 查看器或页码超出文档范围，实际位置由阅读器决定。

## 数据边界

- 每个待办在每台电脑上最多一条本机书签。引用明文存入本机数据目录的 `bookmarks.json`，最长 4096 字节，总文件上限 4 MiB。macOS 和 Ubuntu 要求文件只允许当前用户访问。书签独立于待办内容、修改历史、CLI、手机网页、手动交换和双机同步。
- 正常使用时只在点击「接着干」后调用外部应用。保存时会核对本地路径和文件头，打开前再次校验。程序、脚本、应用包和危险网址会被拦截。不要粘贴带密码、令牌、签名或一次性授权的地址。Chime 会拒绝常见凭据链接，无法识别所有私密内容。浏览器历史和外部应用可能保留打开过的地址。
- 移动原文件后，请在「修改书签」中重新选择。点「移除书签」只删引用。完成待办会保留书签。删除待办后，桌面端收到删除记录时清除相应的本机引用。
