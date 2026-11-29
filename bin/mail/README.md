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

连接自己的账户时，在启动前设置 IMAP、SMTP 主机、登录名、凭据及连接方式。收发服务器分别支持隐式 TLS 和 STARTTLS。目前每个进程读取一套账户配置。刷新、SMTP 登录及首次联网均由显式配置触发。[账户环境变量及本地协议验证](../../examples/mail-reader/transport/README.md)

## 已经接通的功能

- **邮箱窗口**。宽窗从左到右依次显示文件夹、邮件列表和正文；缩窄窗口后，点一封邮件进入正文，用顶部返回键回到列表。列表可按发件人或主题筛选当前页。点击「草稿」继续编辑已保存的邮件。
- **收件与离线阅读**。打开邮箱时先读本地原始 MIME，再向 IMAP 查询最新 20 封。单封下载上限 8 MiB，每次刷新最多下载 16 MiB。已保存的历史可在列表底部翻页。用同样的主机、端口和登录名加 `--offline` 启动即可阅读缓存；可在需要时手动收信。
- **本地身份**。SQLite 在一次事务中写入账户、文件夹、UIDVALIDITY、UID 与原始字节。同一封邮件重复刷新得到同一条记录；相同 Message-ID 的不同投递各自保留。UIDVALIDITY 变化会替换该文件夹的旧缓存，成功读到空箱会清空该箱，连接失败会保留上次快照。当前维护最近下载窗口，逐封远端删除的完整增量同步仍在开发清单中。
- **撰写**。每个收发账户组合保存一份当前草稿，未配账户时另存本地草稿。收件人、抄送、密送、主题、正文自动保存。退回阅读或重启后点「写信」继续。填写多个地址使用英文逗号。回复优先使用对方的 Reply-To。
- **发送**。桌面正文会生成纯文本和 HTML 两种 MIME 表达；命令行也接受单独提供的 HTML。SMTP 信封包含密送地址，邮件头只包含公开的收件人和抄送。服务器确认整封提交后清除该版本草稿，后续编辑保留。提交状态不明或部分收件人遭拒时，界面给出反馈，草稿可重新编辑。
- **阅读**。原文使用应用生命周期内的 Servo，支持内嵌图片、文本选择与复制。辅助程序异常退出时自动切到简版，点「原文」可重新启动阅读器。用户可切换简版和文本，HTTP(S) 链接交给默认浏览器，mailto 链接打开撰写区。远程图片按封授权。[渲染样本与竞品实测](../../examples/mail-reader/parity/README.md)

数据默认保存在 `$XDG_DATA_HOME/gds-mail/`，典型路径是 `~/.local/share/gds-mail/`。收件缓存位于 `inbox.sqlite3`，草稿在独立的 `drafts/` 下。账户密码不参与缓存或草稿的标识。

```sh
bin/mail/run.sh path/to/message.eml
bin/mail/run.sh --offline
bin/mail/run.sh receive > newest.eml
bin/mail/run.sh receive --cached > saved.eml
bin/mail/run.sh send --to 'first@example.org, second@example.org' \
  --cc copy@example.org --bcc private@example.org --subject '周报' --body-file report.txt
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
```
