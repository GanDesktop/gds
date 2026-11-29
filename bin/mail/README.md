# GDS 邮件

GDS Mail 是 Linux 上的原生 Rust/zgui 邮件客户端。收件箱、写信和 Servo 正文阅读器在同一个窗口中工作。开发和运行环境已在 x86-64 Linux 上验证。

## 运行

在仓库根目录执行，也可用 `just dev mail`。首次启动会构建原生客户端及独立的 Servo 辅助程序。

```sh
bin/mail/run.sh
```

未配置账户时会打开空邮箱。要体验完整的收发流程，可启动脚本提供的临时本机邮箱，在客户端给 `reader@localhost` 发信后点「收信」。关闭应用后，此次体验的账号、邮件和客户端缓存随测试环境一同清理。

```sh
examples/mail-reader/transport/local-demo.sh -- bin/mail/run.sh
```

连接自己的账户时，可以在账户设置中添加多个配置，分别填写 IMAP 和 SMTP 的主机、端口、TLS 模式、登录名和密码。各配置拥有独立的收信缓存、发件身份和草稿。密码交给桌面的 Secret Service，应用配置库只保存密钥环引用。已配置的环境变量仍可启动临时邮箱；显式传入 `--account <UUID>` 可选择某个已保存账户。[账户环境变量及本地协议验证](../../examples/mail-reader/transport/README.md)

### 命令行管理账户

`gds-mail accounts list` 以 JSON 显示账户及默认选择。添加时，`--settings` 指向下面结构的 JSON 文件。加密模式可以是 `tls` 或 `starttls`；本机测试服务器还可以选择 `plain-local`。

```json
{
  "name": "工作邮箱",
  "from": "reader@example.org",
  "imap": {"host": "imap.example.org", "port": 993, "security": "tls", "user": "reader@example.org"},
  "smtp": {"host": "smtp.example.org", "port": 587, "security": "starttls", "user": "reader@example.org"}
}
```

`gds-mail accounts add --settings settings.json` 从标准输入读取包含 `imap` 和 `smtp` 两个字符串字段的密码 JSON。可以用密码管理器将内容直接管道传入。新增、编辑命令都返回包含账户 UUID 的资料。轮换密码时使用 `gds-mail accounts edit <UUID> --passwords-stdin`，仅提供待更新协议的字段。修改该协议的主机、登录名、端口或加密方式时需要重新提供密码。

```sh
gds-mail accounts test <UUID> imap
gds-mail accounts test <UUID> smtp
gds-mail accounts select <UUID>
gds-mail --account <UUID> headers --cached
gds-mail accounts disable <UUID>
gds-mail accounts enable <UUID>
```

`accounts remove <UUID>` 删除账户设置及密钥环凭据。加 `--clear-received-cache` 会一并删除此账户的本地已收邮件、头部与搜索记录。两种选择均保留本地草稿、发件箱和服务器端邮件。若删除时未能解锁密钥环，可在解锁后运行 `accounts cleanup`。已保留的收件缓存可随后执行 `accounts cleanup --clear-received-cache <已移除账户的 UUID>` 清理。

## 已经接通的功能

- **邮箱窗口**。窗口沿用 GDS 文件与 GDS 图片的侧栏和工具栏。侧栏顶部写信，中部切换收件箱、草稿、发件箱和服务器文件夹，底部切换与管理账户。宽窗并排显示列表和正文，窄窗点邮件进入正文，点顶部返回键回到列表。列表标题旁的筛选按钮只筛当前页。
- **文件夹与离线阅读**。客户端从 IMAP 发现文件夹，保存服务器名称和层级分隔符。选择文件夹时先显示本地邮件，再读取最新 20 封。单封原文最多 8 MiB，每次同步最多预取 16 MiB 正文。列表底部可继续读取远端历史邮件头，点击其中一封即可单独下载正文。用相同的主机、端口和登录名加 `--offline` 启动可以浏览已保存的文件夹、邮件头和已下载的原文。点击「收信」恢复联网。
- **订阅与缓存管理**。应用菜单的「文件夹订阅」列出服务器的订阅状态，可在联网时订阅或退订。退订后仍可进入原文件夹、阅读已保存的邮件。「清理已下载的正文」只清理当前账户选中文件夹的原文，保留头部和草稿。
- **本地身份与删除**。SQLite 按账户、文件夹、UIDVALIDITY 和 UID 保存邮件头与原始 MIME。同一 Message-ID 的多次投递分别保留。刷新时核对已缓存 UID 的存在和标记。重连时按照持久化的 UID 游标分批补齐新增邮件头，即使两次收信之间的新增量超过一页也能续传。远端删除会移除对应旧邮件，UIDVALIDITY 改变会替换该文件夹的旧一代。成功同步空箱会清空该箱，连接失败时保留上次成功结果。
- **撰写**。点击「写信」建立新草稿，在「草稿」中切换或恢复已保存的邮件。每份草稿分别保存收件人、抄送、密送、主题、正文和附件快照。填写多个地址用英文逗号。回复优先使用 Reply-To，「回复全部」去重己方和重复地址，「转发」会引用原信内容。
- **离线搜索**。在顶部搜索框输入发件人、主题或正文关键词，按回车搜索已下载邮件，支持中文短词。Ctrl+K 可直接聚焦搜索框。默认搜索当前账户的全部文件夹，点范围按钮可切到当前文件夹。结果标明文件夹和命中片段，点击跳转到原信。仅下载邮件头的结果会单独标识。
- **邮件头与附件**。阅读区可列出附件，另存文件或用系统应用打开。通过更多菜单查看完整邮件头、原始 MIME，或按原始字节另存 EML。通过应用菜单可直接打开本地 EML。
- **发送**。桌面正文会生成纯文本和 HTML 两种 MIME 表达；命令行也接受单独提供的 HTML。SMTP 信封包含密送地址，邮件头只包含公开的收件人和抄送。服务器确认整封提交后清除该版本草稿，后续编辑保留。提交状态不明或部分收件人遭拒时，界面给出反馈，草稿可重新编辑。
- **阅读**。原文使用应用生命周期内的 Servo，支持内嵌图片、文本选择与复制。辅助程序异常退出时自动切到简版，在邮件的「更多邮件操作」→「阅读模式」中选「原文」可重新启动阅读器。这里也可切换简版和文本。HTTP(S) 链接交给默认浏览器，mailto 链接打开撰写区。远程图片按封授权。[渲染样本与竞品实测](../../examples/mail-reader/parity/README.md)

数据默认保存在 `$XDG_DATA_HOME/gds-mail/`，典型路径是 `~/.local/share/gds-mail/`。收件缓存位于 `inbox.sqlite3`，草稿在独立的 `drafts/` 下。账户密码不参与缓存或草稿的标识。

```sh
bin/mail/run.sh path/to/message.eml
bin/mail/run.sh --offline
bin/mail/run.sh search 报销
bin/mail/run.sh search 报销 --folder INBOX --rebuild
bin/mail/run.sh receive > newest.eml
bin/mail/run.sh receive --cached > saved.eml
bin/mail/run.sh folders --cached
bin/mail/run.sh subscribe --folder Archive
bin/mail/run.sh unsubscribe --folder Archive
bin/mail/run.sh clear-bodies --folder Archive
bin/mail/run.sh headers --folder Archive
# 用上一页 JSON 中的 before、uid_validity 和目标 uid 继续翻页或下载原文。
bin/mail/run.sh headers --folder Archive --before 120
bin/mail/run.sh receive --folder Archive --uid-validity 42 --uid 113 > archived.eml
bin/mail/run.sh send --to 'first@example.org, second@example.org' \
  --cc copy@example.org --bcc private@example.org --subject '周报' --body-file report.txt
```

## 发件箱与已发送副本

点击「发送」时会先在 `outbox/queue.sqlite3` 保存 MIME 原文、发件人及含密送的收件人信封。离线时可退出应用，联网打开账户或点击「收信」后继续处理。发件箱显示每个收件人的状态、回复码和各次提交或归档的记录。某些地址被永久拒绝时可以手动重试这些地址。重新连接会自动处理临时拒绝的地址。已被服务器接受的收件人不会收到重投。

保存账户的 `sent_mode` 和 `sent_folder` 可以指定已发送副本策略。使用环境变量配置时，对应 `GDS_MAIL_SENT_MODE` 与 `GDS_MAIL_SENT_FOLDER`。`server` 用于服务商自动留存，只查询目标文件夹。`append` 用于客户端补存，先查精确的 Message-ID，缺失时追加同一份 MIME；未指定文件夹时，服务器必须声明唯一的 `\Sent` 文件夹。尚未选择策略时，已接受邮件会显示待归档。

SMTP DATA 的最终回执或 IMAP APPEND 确认丢失时，打开该项并点「核对已发送邮箱」。找不到已发送副本会保持结果不明。查到服务商自动保存的副本后，会单独显示已通过副本核对，并保留缺少 SMTP 回执的事实。APPEND 中断后只查证，避免重复追加。

```sh
bin/mail/run.sh send --queue --to reader@example.org --subject 周报 --body-file report.txt --attach report.pdf
bin/mail/run.sh outbox list
bin/mail/run.sh outbox show <发件项UUID>
bin/mail/run.sh outbox flush
bin/mail/run.sh outbox retry <发件项UUID>
bin/mail/run.sh outbox archive <发件项UUID>
bin/mail/run.sh outbox check <发件项UUID>
```

后续功能与验收条件见[开发任务清单](../../docs/apps/mail/tasks.md)。

## 开发入口

Cargo 目标为 `gds-mail`，构建特性为 `mail`，Wayland 应用标识为 `io.github.GanDesktop.Mail`。Servo 辅助程序有独立的 Cargo 工作区和锁文件；入口脚本会配置其路径。旧的 `mail-reader` example 共享同一套实现，在没有账户时装入示例 EML。

| FSD 层 | 职责 |
| --- | --- |
| app | 命令行、窗口、应用生命周期与 Servo 进程 |
| pages/mailbox | 邮件选择、翻页、撰写交互以及阅读器事件 |
| widgets/message_body | 简版邮件和纯文本组件 |
| features | IMAP/SMTP、缓存同步、草稿保存、Servo 阅读会话 |
| entities | 邮件、MIME 正文与收件箱存储模型 |
| shared | 应用数据路径、剪贴板、翻译、渲染进程协议 |

运行包含真实 Servo 的目标测试，再运行隔离的 SMTP–IMAP 往返验证。

```sh
nix develop --impure --expr 'import ./bin/mail/servo-view/shell.nix' -c bash -c '
  CARGO_TARGET_DIR="$PWD/target/servo-view" cargo build --locked --manifest-path bin/mail/servo-view/Cargo.toml &&
  GDS_MAIL_SERVO_VIEW="$PWD/target/servo-view/debug/gds-mail-servo-view" cargo test --locked --bin gds-mail --features mail -- --include-ignored'
examples/mail-reader/transport/local-demo.sh --check -- bin/mail/run.sh
# 与上面的回环验证一样，需要 Java 运行本机临时 GreenMail。
python3 bin/mail/tests/imap_folders.py target/debug/gds-mail
python3 bin/mail/tests/outbox.py target/debug/gds-mail
# 同时需要 dbus-run-session、gdbus 和 gnome-keyring-daemon。使用独立临时会话和密钥环。
python3 bin/mail/tests/accounts.py target/debug/gds-mail
```
