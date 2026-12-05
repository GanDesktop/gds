# GDS 邮件服务商互操作记录

[English](../../providers.md)

2026-12-01 的个人 Gmail 实测使用 **GDS Mail 0.0.6（Linux）**。11 月 30 日的测试使用 0.0.5。前三行使用本机运行的服务器软件、独立账号和真实协议。公网服务商各行分别列出真实账户实测、端点检查和本地模拟结果。SMTP 接受、收件人实际收到、服务器只有一份已发送副本是三项独立结果。

| 服务及测试环境 | 认证 | 收信 / 发信 | 已发送副本 | 已知边界及依据 |
| --- | --- | --- | --- | --- |
| GreenMail 2.1.15，本机 | 测试账号口令，IMAP 与 SMTP 隐式 TLS | GDS 发出中文主题的纯文本和 HTML 双版本，由 IMAP 逐封取回；断网可重开原始 MIME | 选择客户端补副本后，独立 IMAP 会话逐字节比对 Sent。中断 APPEND 应答再核对，副本仍只有一份 | 两种协议均在认证前拒绝错域和过期证书。此版本测试服务器的 SMTP 空信封回执另有夹具限制。[收发](../../../../../examples/mail-reader/transport/README.md) · [副本测试](../../../../../bin/mail/tests/outbox.py) |
| maddy 0.9.6，本机 | 测试账号口令，IMAP LOGIN 与 SMTP AUTH 均先完成 STARTTLS | GDS 经 SMTP 提交，IMAP 收回同一封，断网重开 MIME | 本次未配置副本策略，SMTP 返回 250，发件箱归档状态仍待处理 | 只验所列 STARTTLS 配置。服务器无 STARTTLS 的拒绝另用回环测试验证。[maddy 夹具](../../../../../examples/mail-reader/transport/starttls.py) |
| Stalwart 0.15.5，本机 | 私有账号密码，JMAP Session 与 HTTP Basic，HTTP 仅用于回环 | 两个不同账号间以 EmailSubmission/set 投递。收件端取得原始 MIME；共享只读邮箱可读，拒绝提交 | 提交后核对 Sent 中原 Email 对象及 Message-ID；客户端按 JMAP 邮箱角色归档 | 已验多目录成员关系、游标失效重建和离线读取。该组覆盖 JMAP 通道。真实部署 HTTPS、令牌签发和跨源服务不在本次实测内。[Stalwart 夹具](../../../../../bin/mail/tests/jmap.py) |
| 个人 Gmail，2026-12-01 公网实测 | GDS 使用已保存的桌面 OAuth 授权，通过 imap.gmail.com:993 的 XOAUTH2 认证 | SMTP 465 在 TLS 握手时断开，587 在欢迎语前断开。同一发件项经 Gmail HTTPS 提交一次，返回 HTTP 200。按唯一主题另做 IMAP 查询并读取原文，核对了收发地址、纯文本正文及无附件状态 | 收件箱和服务端标为已发送的目录各 1 份。两份原文的 RFC Message-ID 相同，均为 Gmail 改写后的值。客户端用 HTTPS 回执中的 Gmail ID 做 IMAP 查询，两个目录均核对为 1 份 | 本次覆盖个人账户自发自收。跨服务商投递、Workspace 和撤销授权仍待实测。[Gmail 发件接口](https://developers.google.com/workspace/gmail/api/reference/rest/v1/users.messages/send) · [Gmail 的 IMAP 邮件标识](https://developers.google.com/workspace/gmail/imap/imap-extensions) |
| Google Workspace，待生产验收 | 注册桌面 OAuth，IMAP/SMTP 使用 XOAUTH2 和邮件范围。应用专用密码需开启两步验证且账号具备资格 | 内置 Google 预设；浏览器授权、令牌轮换和收发在私有签发器与 GreenMail 中验证。本地扩展服务与原生窗口验证默认归档移除收件箱标签，保留所有邮件及其他标签 | Google 说明经 Gmail SMTP 发送会自动保存。Google 新账户默认采用服务器保存，保留显式策略。隔离窗口测试核对自动留存及手动补存均为一份，生产账户待核 | Workspace 管理员可限制权限；目标组织账户仍待实测。[Google XOAUTH2](https://developers.google.com/workspace/gmail/imap/xoauth2-protocol) · [已发送设置](https://support.google.com/mail/answer/78892) · [应用专用密码](https://support.google.com/accounts/answer/185833) |
| Outlook.com 个人，待生产验收 | Microsoft 公共桌面客户端，选择 consumers；OAuth2。需在网页开启 IMAP | 预设 IMAP 为 outlook.office365.com:993（TLS），SMTP 为 smtp-mail.outlook.com:587（STARTTLS）；主机选择已做单测 | 实际 SMTP 发送后的自动保存及文件夹名称待核 | 官方将个人邮箱与组织邮箱的 SMTP 主机分开列出，登录、收信、发信需在个人账号分别验收。[Outlook.com 官方设置](https://support.microsoft.com/en-us/outlook/pop-imap-and-smtp-settings-for-outlook-com) |
| Microsoft 365 / Exchange Online 组织，待生产验收 | organizations 或租户 UUID。IMAP/SMTP OAuth 使用委托权限，SMTP AUTH 还受租户及邮箱策略控制 | 组织 SMTP 预设为 smtp.office365.com:587（STARTTLS）。另有 Graph v1.0 通道，收发、限流、共享邮箱及委托发送只在本地协议模拟器验证 | SMTP 实际副本待核；Graph 夹具已验证 202 与已发送副本，实际租户的共享邮箱副本归属待核 | Graph 202 表示请求已接受；最终投递要在收件端核对。GDS 当前 Graph 通道面向全球商业云，未验证本地 Exchange。[协议权限](https://learn.microsoft.com/en-us/exchange/client-developer/legacy-protocols/how-to-authenticate-an-imap-pop-smtp-application-by-using-oauth) · [SMTP AUTH 策略](https://learn.microsoft.com/en-us/exchange/clients-and-mobile-in-exchange-online/authenticated-client-smtp-submission) · [Graph 发信](https://learn.microsoft.com/en-us/graph/api/user-sendmail?view=graph-rest-1.0) |
| 本地 Exchange Server Subscription Edition，待生产验收 | 管理员已启用 IIS Basic 的 HTTPS EWS 端点 | 私有 SOAP 服务与正式窗口验证个人及共享文件夹、按文件夹增量同步、原始 MIME、已读状态和代理发送 | 私有服务验证 SendAndSaveCopy 后有一份已发送副本，独立收件端收到邮件 | 当前支持上述 Basic 配置。Windows 集成认证和混合现代认证待接入，目标服务器仍需实测委托权限与收发。[EWS 配置与验收](../../../../../bin/mail/README.md#本地-exchange-server-与-ews) |
| QQ 个人邮箱，待生产验收 | 在网页版开启第三方客户端协议，生成并填写 QQ 邮箱授权码 | 内置 imap.qq.com:993 与 smtp.qq.com:465，均为隐式 TLS。公网证书检查通过，账号投递待核。 | 文件夹映射、是否自动保存和副本数待核 | 已提供配置帮助及失效授权码排障；本次范围为个人 QQ 邮箱。[QQ 邮箱帮助](https://service.mail.qq.com/detail/0/75) · [第三方客户端配置示例](https://consumer.huawei.com/cn/support/content/zh-cn16108643/) · [预设来源](https://autoconfig.thunderbird.net/v1.1/qq.com) |
| 网易 163 个人邮箱，待生产验收 | 在网页设置开启协议并获取客户端授权密码 | 内置 imap.163.com:993 与 smtp.163.com:465，均为隐式 TLS。公网证书检查通过，账号投递待核。 | 文件夹映射和实际副本数待核 | 按 163 账号对应的官方服务器参数配置。[网易客户端设置](https://help.mail.126.com/faq.do?categoryID=90&m=list) · [授权密码](https://help.mail.126.com/faqDetail.do?code=d7a5dc8471cd0c0e8b4b8f4f8e49998b374173cfe9171305fa1ce630d7f67ac286624f309a1a7089) · [预设来源](https://autoconfig.thunderbird.net/v1.1/163.com) |
| 网易 126 个人邮箱，待生产验收 | 同一客户端授权密码机制，使用 126 账号 | 内置 imap.126.com:993 与 smtp.126.com:465，均为隐式 TLS。公网证书检查通过，账号投递待核。 | 文件夹映射和实际副本数待核 | 切换邮箱域名时按对应服务器参数配置。163 和 126 各自保留验收记录。[网易客户端设置](https://help.mail.126.com/faq.do?categoryID=90&m=list) · [预设来源](https://autoconfig.thunderbird.net/v1.1/126.com) |

## 公网端点与账号授权的验证范围

2026-11-30，正式客户端在 QQ、网易 163 和 126 的六个 IMAP/SMTP 端点完成 TLS 1.3 握手、证书链与主机名校验，过程无需账号。使用的端口见表。原有 HTTPS 配置和 DNS 发现从本机网络未获得这三个域的候选，新增的本地预设可直接给出邮箱地址对应的服务器。

同一网络下，Gmail 和 Outlook 的 IMAP 端点也通过 TLS 1.3 校验。Gmail 的 SMTP 465 端口、Microsoft 个人与组织邮箱的 SMTP 587 端口各尝试两次，均在验证 TLS 会话前超时。这些端点探测早于表中的个人 Gmail 账户测试。2026-12-01 用 Debian 0.0.6 安装版复核，outlook.office365.com:993 的证书和 TLS 1.3 验证通过，独立 IMAP CAPABILITY 查询返回 AUTH=XOAUTH2。安装版在两个 Microsoft 发件端点均超时；独立连接在 TCP 建连后、收到 SMTP 欢迎语前遇到 EOF。验证 SMTP AUTH 租户策略仍需能收到欢迎语的网络和获准的账户。

网易文档的示例在登录后用 IMAP ID 声明客户端。当服务端宣告 ID 时，GDS 发送产品名称与编译版本。在私有协议服务上验证了认证先后、TLS、能力变化、ID 被拒后继续读信，以及连接中断的处理。网易 163 和 126 仍需各自登录并核对收发。[网易客户端示例](https://help.mail.126.com/faqDetail.do?code=d7a5dc8471cd0c0e8b4b8f4f8e49998b374173cfe9171305fa1ce630d7f67ac2eda07326646e6eb0) · [RFC 2971](https://www.rfc-editor.org/rfc/rfc2971.txt)

Google 的主邮箱身份现在通过同一邮件访问权限核对，注册项目需要启用 Gmail API。Microsoft IMAP 登录会核对授权人、租户、nonce 和应用。已经保存过授权的账号还要匹配原主体。私有浏览器验证包含错选有委托权限的账号，以及选错后原登录仍可用。SMTP 专项测试验证组织或邮箱禁发时 IMAP 仍可读，草稿保留，策略恢复后只投递一次。[Google 资料接口](https://developers.google.com/workspace/gmail/api/reference/rest/v1/users/getProfile) · [Microsoft 身份声明](https://learn.microsoft.com/en-us/entra/identity-platform/id-token-claims-reference) · [账号绑定测试](../../../../../bin/mail/tests/oauth_binding.py) · [SMTP 策略测试](../../../../../bin/mail/tests/smtp_policy.py)

发行版配置公共桌面应用 ID 后，用户可以从「账户 → 添加账户 → 使用 Microsoft 登录」打开系统浏览器。标准入口使用 common 租户，取得授权后按已验证的租户选择个人或组织的 SMTP 主机。私有桌面已验证两类账户的 IMAPS、SMTP STARTTLS 及重新登录。发行方更换或移除注册文件后，已有账户沿用保存的客户端 ID。真实 Microsoft 账户同意、组织策略与投递仍待验收。[发行配置](../../release.md) · [原生窗口验证](../../../../../bin/mail/tests/microsoft_signin_gui.py)

Graph 支持把邮件文件夹单独共享给其他用户。私有测试仅授予收件箱及一个子目录的读取权限，并允许标记已读。受委托用户无法列出邮箱根目录，GDS 仍能显示两个可访问的文件夹，按文件夹读取 MIME 原文和标记已读。撤回收件箱权限后，下一次在线读取显示拒绝原因。[Microsoft 共享文件夹说明](https://learn.microsoft.com/en-us/graph/outlook-share-messages-folders) · [Graph 回归](../../../../../bin/mail/tests/graph.py)

私有 Graph 和 EWS 服务均复现了服务器收下邮件、网关随后返回 HTTP 503 的故障。客户端保留原发件项为「结果未知」，跨进程遵守退避期限。到期后按已发送副本核对，独立收件端只有一份。EWS 还能区分可以重试的 HTTP 429 和 SOAP 明确返回的繁忙错误。[Graph 服务不可用](https://learn.microsoft.com/en-us/graph/best-practices-concept) · [EWS 回归](../../../../../bin/mail/tests/ews.py)

私有 EWS 服务的会议通知、邀请、回复和取消邮件均可在客户端读取原始 MIME。邀请从 11:00 改为 11:30 后，日历详情、标题和搜索结果更新，本地标识与标签保留。Graph 和 EWS 都会在写入正文缓存前核对版本。如果原文下载失败，新摘要仍可见，下次在线时可以重试。[EWS 邮件类型](https://learn.microsoft.com/en-us/exchange/client-developer/web-service-reference/mimecontent) · [Exchange 测试](../../../../../bin/mail/tests/ews.py)

## 复跑本机组合

邮件及共享组件的变动可触发原生包工作流，从所选提交构建 Debian 包。安装版验收检查客户端可执行文件、源码版本和 Cargo 锁文件，在私有 Wayland 桌面打开通过回环邮箱投递的 HTML，核对唯一应用窗口中出现正文指定的两种颜色。运行 `bash bin/mail/tests/ci/protocol.sh` 可执行快速协议回归；追加与源码匹配的 Debian 包路径可运行安装版验收。[原生包工作流](../../../../../.github/workflows/mail-native.yml) · [协议工作流](../../../../../.github/workflows/mail-protocol.yml) · [安装版阅读器回归](../../../../../bin/mail/tests/ci/packaged_reader.py)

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

自动同步回归使一个账号断线，观察另一账号仍收到新信，再验证 IDLE 转轮询、断网退避、恢复后不重复通知。取消慢文件夹后游标停在 UID 21，恢复认证后补到 65。关闭私有 Secret Service 后重启时，两个账号均暂停在认证状态；打开原密钥环再重试，两者恢复且不重复通知。安装版的正文绘制有单独的桌面回归。[同步脚本](../../../../../bin/mail/tests/automatic_sync.py) · [已安装阅读器测量](../../performance.md)

仅复跑本地服务商模拟时，有 Firefox 的同一环境可运行下列命令。它们不会登录 Google 或 Microsoft。

```sh
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/oauth.py "$client"
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/oauth_binding.py "$client"
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/microsoft_signin_gui.py "$client"
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/diagnostics.py "$client"
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/smtp_policy.py "$client"
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/imap_id.py "$client"
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/gmail_archive.py "$client"
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/gmail_archive_gui.py "$client"
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/gmail_https_gui.py "$client"
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/outbox_observe.py "$client"
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/sent_copies.py "$client"
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/provider_delivery_fixture.py "$client"
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/labels.py "$client"
"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/graph.py "$client"
```

生产验收使用单独获准的测试邮箱。每一行记录客户端版本、账号类型、认证及 TLS 模式、收发两端的同一 Message-ID、网页端已发送目录中的副本数和失败发生的步骤。公开记录省略邮箱地址及凭据。

## 核对专用测试邮箱中的一次投递

个人 Gmail 自发自收可使用同一条发件记录。在发件箱选中邮件，点击「通过 Gmail HTTPS 发送」，或运行 `outbox submit-gmail <UUID>`。同一账户执行 `outbox observe <UUID>`，即可按 RFC Message-ID 只读统计收件箱和已发送文件夹中的副本。Gmail 已接受且改写邮件头时也可以凭回执中的服务商 ID 找回，邮件阅读状态会保留。测试跨服务商投递时请使用下方的双账户步骤。

选取已经提交的发件项，记下 UUID。指定两个不同的测试账户和发件方实际的已发送文件夹。命令分别分页核对收件方 INBOX 和发件方已发送目录，读取匹配的原始 MIME，检查两端均只有一份且 RFC Message-ID 一致。对于 Gmail HTTPS 已接受的邮件，工具会在发件方执行 `outbox observe-sent <UUID>`。如果 Gmail 改写了原始标识，就先用提交回执在发件方找到对应副本，再用该副本中的 RFC Message-ID 匹配收件原文。Gmail 资源 ID 只在发件方使用。报告提供副本数、标识是否改写和原始标识的哈希。核对可重复执行，远端只读。浏览器同意与撤权、网页版的副本数及共享邮箱归属需另行核对。[双账户回归](../../../../../bin/mail/tests/provider_delivery_fixture.py)

```sh
python3 -B bin/mail/tests/provider_delivery.py "$client" --data-home "$TEST_XDG_DATA_HOME" \
  --sender "$SENDER_UUID" --recipient "$RECIPIENT_UUID" --item "$OUTBOX_UUID" \
  --sent-folder "$SENT_FOLDER"
```
