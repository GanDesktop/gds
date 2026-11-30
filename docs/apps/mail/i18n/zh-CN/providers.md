# GDS 邮件服务商互操作记录

[English](../../providers.md)

2026-11-30 核对，Linux 客户端版本为 **GDS Mail 0.0.5**。前三行使用本机运行的服务器软件、独立账号和真实协议。其余行列出内置配置、服务商要求和已有模拟测试，生产账号均待验。SMTP 接受、收件人实际收到、服务器只有一份已发送副本是三项独立结果。

| 服务及测试环境 | 认证 | 收信 / 发信 | 已发送副本 | 已知边界及依据 |
| --- | --- | --- | --- | --- |
| GreenMail 2.1.15，本机 | 测试账号口令，IMAP 与 SMTP 隐式 TLS | GDS 发出中文主题的纯文本和 HTML 双版本，由 IMAP 逐封取回；断网可重开原始 MIME | 选择客户端补副本后，独立 IMAP 会话逐字节比对 Sent。中断 APPEND 应答再核对，副本仍只有一份 | 两种协议均在认证前拒绝错域和过期证书。此版本测试服务器的 SMTP 空信封回执另有夹具限制。[收发](../../../../../examples/mail-reader/transport/README.md) · [副本测试](../../../../../bin/mail/tests/outbox.py) |
| maddy 0.9.6，本机 | 测试账号口令，IMAP LOGIN 与 SMTP AUTH 均先完成 STARTTLS | GDS 经 SMTP 提交，IMAP 收回同一封，断网重开 MIME | 本次未配置副本策略，SMTP 返回 250，发件箱归档状态仍待处理 | 只验所列 STARTTLS 配置。服务器无 STARTTLS 的拒绝另用回环测试验证。[maddy 夹具](../../../../../examples/mail-reader/transport/starttls.py) |
| Stalwart 0.15.5，本机 | 私有账号密码，JMAP Session 与 HTTP Basic，HTTP 仅用于回环 | 两个不同账号间以 EmailSubmission/set 投递。收件端取得原始 MIME；共享只读邮箱可读，拒绝提交 | 提交后核对 Sent 中原 Email 对象及 Message-ID；客户端按 JMAP 邮箱角色归档 | 已验多目录成员关系、游标失效重建和离线读取。该组覆盖 JMAP 通道。真实部署 HTTPS、令牌签发和跨源服务不在本次实测内。[Stalwart 夹具](../../../../../bin/mail/tests/jmap.py) |
| Gmail 个人 / Google Workspace，待生产验收 | 注册桌面 OAuth，IMAP/SMTP 使用 XOAUTH2 和邮件范围。应用专用密码需开启两步验证且账号具备资格 | 内置 Google 预设；浏览器授权、令牌轮换和收发在私有签发器与 GreenMail 中验证。Gmail 标签通过本地扩展模拟器验证 | Google 说明经 Gmail SMTP 发送会自动保存。客户端可选「服务器保存」，实际副本数待核 | Workspace 管理员可限制权限；个人与组织要分别验收。[Google XOAUTH2](https://developers.google.com/workspace/gmail/imap/xoauth2-protocol) · [已发送设置](https://support.google.com/mail/answer/78892) · [应用专用密码](https://support.google.com/accounts/answer/185833) |
| Outlook.com 个人，待生产验收 | Microsoft 公共桌面客户端，选择 consumers；OAuth2。需在网页开启 IMAP | 预设 IMAP 为 outlook.office365.com:993（TLS），SMTP 为 smtp-mail.outlook.com:587（STARTTLS）；主机选择已做单测 | 实际 SMTP 发送后的自动保存及文件夹名称待核 | 官方将个人邮箱与组织邮箱的 SMTP 主机分开列出，登录、收信、发信需在个人账号分别验收。[Outlook.com 官方设置](https://support.microsoft.com/en-us/outlook/pop-imap-and-smtp-settings-for-outlook-com) |
| Microsoft 365 / Exchange Online 组织，待生产验收 | organizations 或租户 UUID。IMAP/SMTP OAuth 使用委托权限，SMTP AUTH 还受租户及邮箱策略控制 | 组织 SMTP 预设为 smtp.office365.com:587（STARTTLS）。另有 Graph v1.0 通道，收发、限流、共享邮箱及委托发送只在本地协议模拟器验证 | SMTP 实际副本待核；Graph 夹具已验证 202 与已发送副本，实际租户的共享邮箱副本归属待核 | Graph 202 表示请求已接受；最终投递要在收件端核对。GDS 当前 Graph 通道面向全球商业云，未验证本地 Exchange。[协议权限](https://learn.microsoft.com/en-us/exchange/client-developer/legacy-protocols/how-to-authenticate-an-imap-pop-smtp-application-by-using-oauth) · [SMTP AUTH 策略](https://learn.microsoft.com/en-us/exchange/clients-and-mobile-in-exchange-online/authenticated-client-smtp-submission) · [Graph 发信](https://learn.microsoft.com/en-us/graph/api/user-sendmail?view=graph-rest-1.0) |
| 本地 Exchange Server Subscription Edition，待生产验收 | 管理员已启用 IIS Basic 的 HTTPS EWS 端点 | 私有 SOAP 服务与正式窗口验证个人及共享文件夹、按文件夹增量同步、原始 MIME、已读状态和代理发送 | 私有服务验证 SendAndSaveCopy 后有一份已发送副本，独立收件端收到邮件 | 当前支持上述 Basic 配置。Windows 集成认证和混合现代认证待接入，目标服务器仍需实测委托权限与收发。[EWS 配置与验收](../../../../../bin/mail/README.md#本地-exchange-server-与-ews) |
| QQ 个人邮箱，待生产验收 | 在网页版开启第三方客户端协议，生成并填写 QQ 邮箱授权码 | 通用 IMAP/SMTP；授权码登录、双向实际投递均待核 | 文件夹映射、是否自动保存和副本数待核 | 已提供配置帮助及失效授权码排障；本次范围为个人 QQ 邮箱。[QQ 邮箱帮助](https://service.mail.qq.com/detail/0/75) · [第三方客户端配置示例](https://consumer.huawei.com/cn/support/content/zh-cn16108643/) |
| 网易 163 个人邮箱，待生产验收 | 在网页设置开启协议并获取客户端授权密码 | 通用 IMAP/SMTP；163 账号的实际登录、收发及登录限制待核 | 文件夹映射和实际副本数待核 | 按 163 账号对应的官方服务器参数配置。[网易客户端设置](https://help.mail.126.com/faq.do?categoryID=90&m=list) · [授权密码](https://help.mail.126.com/faqDetail.do?code=d7a5dc8471cd0c0e8b4b8f4f8e49998b374173cfe9171305fa1ce630d7f67ac286624f309a1a7089) |
| 网易 126 个人邮箱，待生产验收 | 同一客户端授权密码机制，使用 126 账号 | 通用 IMAP/SMTP；126 账号单独进行实际收发验收 | 文件夹映射和实际副本数待核 | 切换邮箱域名时按对应服务器参数配置。163 和 126 各自保留验收记录。[网易客户端设置](https://help.mail.126.com/faq.do?categoryID=90&m=list) |

## 复跑本机组合

在仓库根目录进入邮件桌面测试环境。下列命令均使用临时资料与回环邮箱，可通过 `GDS_MAIL_GREENMAIL_JAR` 指向已下载的 GreenMail 2.1.15。常规发行版也可将 `client` 改成已安装的可执行文件。

```sh
nix develop --impure --expr 'import ./bin/mail/tests/desktop-shell.nix'
cargo build --locked --features mail --bin gds-mail
client="$(realpath "${CARGO_TARGET_DIR:-target}/debug/gds-mail")"

examples/mail-reader/transport/local-demo.sh --check -- "$client"
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/outbox.py "$client"
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/automatic_sync.py "$client"

# 将 Stalwart 0.15.5 放入 PATH，或设置 STALWART_BIN 为该版本程序的路径。
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/jmap.py "$client"
```

自动同步回归使一个账号断线，观察另一账号仍收到新信，再验证 IDLE 转轮询、断网退避、恢复后不重复通知。取消慢文件夹后游标停在 UID 21，恢复认证后补到 65。关闭私有 Secret Service 后重启时，两个账号均暂停在认证状态；打开原密钥环再重试，两者恢复且不重复通知。原生 GUI 与发行版 Servo 正文绘制另有独立回归。[同步脚本](../../../../../bin/mail/tests/automatic_sync.py) · [已安装阅读器测量](../../performance.md)

仅复跑本地服务商模拟时，有 Firefox 的同一环境可运行下列命令。它们不会登录 Google 或 Microsoft。

```sh
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/oauth.py "$client"
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/labels.py "$client"
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/graph.py "$client"
```

生产验收使用单独获准的测试邮箱。每一行记录客户端版本、账号类型、认证及 TLS 模式、收发两端的同一 Message-ID、网页端已发送目录中的副本数和失败发生的步骤。公开记录省略邮箱地址及凭据。
