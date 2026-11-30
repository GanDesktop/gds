# GDS 邮件服务商互操作记录

[English](../../providers.md)

2026-11-30 核对，Linux 客户端版本为 **GDS Mail 0.0.5**。前三行使用本机运行的服务器软件、独立账号和真实协议。其余行列出内置配置、服务商要求和已有模拟测试，生产账号均待验。SMTP 接受、收件人实际收到、服务器只有一份已发送副本是三项独立结果。

| 服务及测试环境 | 认证 | 收信 / 发信 | 已发送副本 | 已知边界及依据 |
| --- | --- | --- | --- | --- |
| GreenMail 2.1.15，本机 | 测试账号口令，IMAP 与 SMTP 隐式 TLS | GDS 发出中文主题的纯文本和 HTML 双版本，由 IMAP 逐封取回；断网可重开原始 MIME | 选择客户端补副本后，独立 IMAP 会话逐字节比对 Sent。中断 APPEND 应答再核对，副本仍只有一份 | 两种协议均在认证前拒绝错域和过期证书。此版本测试服务器的 SMTP 空信封回执另有夹具限制。[收发](../../../../../examples/mail-reader/transport/README.md) · [副本测试](../../../../../bin/mail/tests/outbox.py) |
| maddy 0.9.6，本机 | 测试账号口令，IMAP LOGIN 与 SMTP AUTH 均先完成 STARTTLS | GDS 经 SMTP 提交，IMAP 收回同一封，断网重开 MIME | 本次未配置副本策略，SMTP 返回 250，发件箱归档状态仍待处理 | 只验所列 STARTTLS 配置。服务器无 STARTTLS 的拒绝另用回环测试验证。[maddy 夹具](../../../../../examples/mail-reader/transport/starttls.py) |
| Stalwart 0.15.5，本机 | 私有账号密码，JMAP Session 与 HTTP Basic，HTTP 仅用于回环 | 两个不同账号间以 EmailSubmission/set 投递。收件端取得原始 MIME；共享只读邮箱可读，拒绝提交 | 提交后核对 Sent 中原 Email 对象及 Message-ID；客户端按 JMAP 邮箱角色归档 | 已验多目录成员关系、游标失效重建和离线读取。该组覆盖 JMAP 通道。真实部署 HTTPS、令牌签发和跨源服务不在本次实测内。[Stalwart 夹具](../../../../../bin/mail/tests/jmap.py) |
| Gmail 个人 / Google Workspace，待生产验收 | 注册桌面 OAuth，IMAP/SMTP 使用 XOAUTH2 和邮件范围。应用专用密码需开启两步验证且账号具备资格 | 内置 Google 预设；浏览器授权、令牌轮换和收发在私有签发器与 GreenMail 中验证。本地扩展服务与原生窗口验证默认归档移除收件箱标签，保留所有邮件及其他标签 | Google 说明经 Gmail SMTP 发送会自动保存。Google 新账户默认采用服务器保存，保留显式策略。隔离窗口测试核对自动留存及手动补存均为一份，生产账户待核 | Workspace 管理员可限制权限；个人与组织要分别验收。[Google XOAUTH2](https://developers.google.com/workspace/gmail/imap/xoauth2-protocol) · [已发送设置](https://support.google.com/mail/answer/78892) · [应用专用密码](https://support.google.com/accounts/answer/185833) |
| Outlook.com 个人，待生产验收 | Microsoft 公共桌面客户端，选择 consumers；OAuth2。需在网页开启 IMAP | 预设 IMAP 为 outlook.office365.com:993（TLS），SMTP 为 smtp-mail.outlook.com:587（STARTTLS）；主机选择已做单测 | 实际 SMTP 发送后的自动保存及文件夹名称待核 | 官方将个人邮箱与组织邮箱的 SMTP 主机分开列出，登录、收信、发信需在个人账号分别验收。[Outlook.com 官方设置](https://support.microsoft.com/en-us/outlook/pop-imap-and-smtp-settings-for-outlook-com) |
| Microsoft 365 / Exchange Online 组织，待生产验收 | organizations 或租户 UUID。IMAP/SMTP OAuth 使用委托权限，SMTP AUTH 还受租户及邮箱策略控制 | 组织 SMTP 预设为 smtp.office365.com:587（STARTTLS）。另有 Graph v1.0 通道，收发、限流、共享邮箱及委托发送只在本地协议模拟器验证 | SMTP 实际副本待核；Graph 夹具已验证 202 与已发送副本，实际租户的共享邮箱副本归属待核 | Graph 202 表示请求已接受；最终投递要在收件端核对。GDS 当前 Graph 通道面向全球商业云，未验证本地 Exchange。[协议权限](https://learn.microsoft.com/en-us/exchange/client-developer/legacy-protocols/how-to-authenticate-an-imap-pop-smtp-application-by-using-oauth) · [SMTP AUTH 策略](https://learn.microsoft.com/en-us/exchange/clients-and-mobile-in-exchange-online/authenticated-client-smtp-submission) · [Graph 发信](https://learn.microsoft.com/en-us/graph/api/user-sendmail?view=graph-rest-1.0) |
| 本地 Exchange Server Subscription Edition，待生产验收 | 管理员已启用 IIS Basic 的 HTTPS EWS 端点 | 私有 SOAP 服务与正式窗口验证个人及共享文件夹、按文件夹增量同步、原始 MIME、已读状态和代理发送 | 私有服务验证 SendAndSaveCopy 后有一份已发送副本，独立收件端收到邮件 | 当前支持上述 Basic 配置。Windows 集成认证和混合现代认证待接入，目标服务器仍需实测委托权限与收发。[EWS 配置与验收](../../../../../bin/mail/README.md#本地-exchange-server-与-ews) |
| QQ 个人邮箱，待生产验收 | 在网页版开启第三方客户端协议，生成并填写 QQ 邮箱授权码 | 内置 imap.qq.com:993 与 smtp.qq.com:465，均为隐式 TLS。公网证书检查通过，账号投递待核。 | 文件夹映射、是否自动保存和副本数待核 | 已提供配置帮助及失效授权码排障；本次范围为个人 QQ 邮箱。[QQ 邮箱帮助](https://service.mail.qq.com/detail/0/75) · [第三方客户端配置示例](https://consumer.huawei.com/cn/support/content/zh-cn16108643/) · [预设来源](https://autoconfig.thunderbird.net/v1.1/qq.com) |
| 网易 163 个人邮箱，待生产验收 | 在网页设置开启协议并获取客户端授权密码 | 内置 imap.163.com:993 与 smtp.163.com:465，均为隐式 TLS。公网证书检查通过，账号投递待核。 | 文件夹映射和实际副本数待核 | 按 163 账号对应的官方服务器参数配置。[网易客户端设置](https://help.mail.126.com/faq.do?categoryID=90&m=list) · [授权密码](https://help.mail.126.com/faqDetail.do?code=d7a5dc8471cd0c0e8b4b8f4f8e49998b374173cfe9171305fa1ce630d7f67ac286624f309a1a7089) · [预设来源](https://autoconfig.thunderbird.net/v1.1/163.com) |
| 网易 126 个人邮箱，待生产验收 | 同一客户端授权密码机制，使用 126 账号 | 内置 imap.126.com:993 与 smtp.126.com:465，均为隐式 TLS。公网证书检查通过，账号投递待核。 | 文件夹映射和实际副本数待核 | 切换邮箱域名时按对应服务器参数配置。163 和 126 各自保留验收记录。[网易客户端设置](https://help.mail.126.com/faq.do?categoryID=90&m=list) · [预设来源](https://autoconfig.thunderbird.net/v1.1/126.com) |

## 公网端点与账号授权的验证范围

2026-11-30，正式客户端在 QQ、网易 163 和 126 的六个 IMAP/SMTP 端点完成 TLS 1.3 握手、证书链与主机名校验，过程无需账号。使用的端口见表。原有 HTTPS 配置和 DNS 发现从本机网络未获得这三个域的候选，新增的本地预设可直接给出邮箱地址对应的服务器。

同一网络下，Gmail 和 Outlook 的 IMAP 端点也通过 TLS 1.3 校验。Gmail 的 SMTP 465 端口、Microsoft 个人与组织邮箱的 SMTP 587 端口各尝试两次，均在验证 TLS 会话前超时。这是本次网络的观测结果，账户认证和租户策略仍待单独测试。

网易文档的示例在登录后用 IMAP ID 声明客户端。当服务端宣告 ID 时，GDS 发送产品名称与编译版本。在私有协议服务上验证了认证先后、TLS、能力变化、ID 被拒后继续读信，以及连接中断的处理。网易 163 和 126 仍需各自登录并核对收发。[网易客户端示例](https://help.mail.126.com/faqDetail.do?code=d7a5dc8471cd0c0e8b4b8f4f8e49998b374173cfe9171305fa1ce630d7f67ac2eda07326646e6eb0) · [RFC 2971](https://www.rfc-editor.org/rfc/rfc2971.txt)

Google 的主邮箱身份现在通过同一邮件访问权限核对，注册项目需要启用 Gmail API。Microsoft IMAP 登录会核对授权人、租户、nonce 和应用。已经保存过授权的账号还要匹配原主体。私有浏览器验证包含错选有委托权限的账号，以及选错后原登录仍可用。SMTP 专项测试验证组织或邮箱禁发时 IMAP 仍可读，草稿保留，策略恢复后只投递一次。[Google 资料接口](https://developers.google.com/workspace/gmail/api/reference/rest/v1/users/getProfile) · [Microsoft 身份声明](https://learn.microsoft.com/en-us/entra/identity-platform/id-token-claims-reference) · [账号绑定测试](../../../../../bin/mail/tests/oauth_binding.py) · [SMTP 策略测试](../../../../../bin/mail/tests/smtp_policy.py)

私有 Exchange 测试分别复现了两种故障。Graph 在提交后遇到 HTTP 503 时按 Retry-After 等待，重启仍遵守期限。到期后按已发送副本核对，独立收件端只收到一次。EWS 同时识别 HTTP 500 SOAP Fault 和常规响应里的错误码，服务器忙时等待，明确拒绝代发时发件箱保留失败原因。[Graph 服务不可用](https://learn.microsoft.com/en-us/graph/best-practices-concept) · [EWS 流量控制](https://learn.microsoft.com/en-us/exchange/client-developer/exchange-web-services/ews-throttling-in-exchange)

## 复跑本机组合

邮件相关 PR 会运行 GreenMail 和 maddy 的快速回归。原生包工作流还覆盖共享 UI、依赖和打包改动。这些 PR、主分支对应推送和手动运行都会从选定提交构建客户端与 Servo，再由独立任务安装同一份包，核对两个可执行文件和 Cargo 锁文件。测试会向回环邮箱投递 HTML，在私有 Wayland 桌面检查仅有一个应用窗口、Servo 子进程存在、正文中的两种指定颜色实际可见。本地运行 `bash bin/mail/tests/ci/protocol.sh` 可执行快速回归，追加匹配当前源码的 Debian 包路径可运行安装版回归。[原生包工作流](../../../../../.github/workflows/mail-native.yml) · [协议工作流](../../../../../.github/workflows/mail-protocol.yml) · [安装版阅读器回归](../../../../../bin/mail/tests/ci/packaged_reader.py)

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
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/oauth_binding.py "$client"
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/smtp_policy.py "$client"
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/imap_id.py "$client"
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/gmail_archive.py "$client"
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/gmail_archive_gui.py "$client"
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/sent_copies.py "$client"
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/provider_delivery_fixture.py "$client"
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/labels.py "$client"
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/graph.py "$client"
```

生产验收使用单独获准的测试邮箱。每一行记录客户端版本、账号类型、认证及 TLS 模式、收发两端的同一 Message-ID、网页端已发送目录中的副本数和失败发生的步骤。公开记录省略邮箱地址及凭据。

## 核对专用测试邮箱中的一次投递

从发件箱选取已经提交的测试项，记下它的 UUID。使用两个已获授权且启用的测试资料，指定发件账号实际的已发送文件夹。命令分别分页核对收件方 INBOX 和发件方的已发送目录，以队列内的 Message-ID 匹配，再读取原始 MIME 校验。可重复执行，命令只读取远端邮件，报告省略邮箱地址、主题、原文和凭据。账号登录、撤权、网页端已发送目录和共享邮箱副本归属单独核对。

```sh
python3 -B bin/mail/tests/provider_delivery.py "$client" --data-home "$TEST_XDG_DATA_HOME" \
  --sender "$SENDER_UUID" --recipient "$RECIPIENT_UUID" --item "$OUTBOX_UUID" \
  --sent-folder "$SENT_FOLDER"
```
