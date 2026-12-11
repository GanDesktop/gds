# GDS 邮件

[Debian 安装、升级、卸载和发行包验收](../../docs/apps/mail/release.md) · [服务商互操作、已发送副本及复验](../../docs/apps/mail/i18n/zh-CN/providers.md)

启动自己的邮箱用 `bin/mail/run.sh`。想先看界面，可运行 `examples/mail-reader/transport/local-demo.sh`。它在独立的正式客户端窗口打开临时邮箱，内含五封通过本机 SMTP 投递的示例邮件，可直接读信、回复和搜索。

GDS Mail 是 Linux 上的原生 Rust/zgui 邮件客户端。Blitz 在 Mail 进程内绘制 HTML 正文，支持滚动、拖选复制和点击链接。开发和运行环境已在 x86-64 Linux 上验证。

## 窗口与导航

侧栏顶部按当前账户列出服务器文件夹。展开侧栏可折叠或展开父文件夹，收起为图标时仍可直接选择子文件夹。「本机」包含草稿、发件箱和本地文件夹。「资料库」可打开通讯录。接入收信账户后，还可打开统一收件箱、关注的会话、本地日历和邮件提醒。

窗口底栏左侧的人形按钮打开「账户设置」。侧栏收起时只显示图标，悬停可查看当前账户。底栏中间显示邮箱状态，有收信账户时右侧可打开「同步活动」。

邮箱主界面的左上角是「邮件菜单」。其中「邮箱管理」包含收信规则、服务器收信规则（Sieve）、垃圾邮件过滤、管理文件夹和文件夹订阅。「下载与存储」包含存储与修复、离线下载和清理已下载的正文。

邮箱采用 GDS 文件的窗口工具栏、侧栏和列表选中样式。默认随窗口宽度调整。宽屏并排显示文件夹、邮件列表和正文，列表每行先显示发件人和时间，再显示主题和可用的摘要。缩小后可在全宽表格中按主题、发件人和日期浏览。窄窗显示紧凑列表，点击邮件后在原窗口阅读，顶栏返回键回到原列表。顶栏可写信和搜索，Ctrl+K 聚焦搜索框，Ctrl+F 查找正在阅读的邮件。

### 用键盘收发邮件

按 **F5** 收信。按 **F6** 将焦点移到当前邮件行，上下键只移动选择，**Enter** 在当前窗口打开，**Esc** 回到刚读的那一行。用 **Alt+↑ / Alt+↓** 直接读上一封或下一封。**Ctrl+K** 聚焦邮箱搜索，按 Enter 搜索，再按 F6 聚焦首条结果。从结果阅读后按 Esc 可回到同一条结果。**Ctrl+F** 查找当前正文。

在阅读区按 **F7** 可逐段阅读。包含 HTML 的邮件会按原文顺序提供标题、段落、表格内容、引文、图片替代文字及链接目的地。纯文本邮件按行阅读。**↑ / ↓** 移动，**Home / End** 到首段或末段，**Enter** 打开当前链接。**F6** 返回当前邮件行。从本地文件夹打开的邮件也支持逐段阅读，**F6** 或 **Esc** 回到原档案行。也可以在阅读器的「更多 → 阅读模式」或工作区的默认阅读模式中选择「逐段阅读」。

按 **Ctrl+N** 写新邮件，**Ctrl+R** 回复，**Ctrl+Shift+R** 全部回复。**Ctrl+Enter** 会走与「立即发送」相同的检查和投递流程。列表或阅读区有焦点时，**A** 归档，**Delete** 移入映射的废纸篓。在编辑框中，Delete 编辑文字。从应用菜单进入「帮助 → 键盘快捷键」，或按 **F1** 直接查看。

可复跑的桌面测试使用独立 Wayland 窗口、临时邮箱和 IMAP 检查实际移动及投递结果。

```sh
nix develop --impure --expr 'import ./bin/mail/tests/desktop-shell.nix' -c \
  bash -c '"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/desktop_open.py target/debug/gds-mail --keyboard'
```

用 Orca 在私有桌面复验读信、打开链接、回复和投递。运行时会启动独立的语音服务，声音输出到虚拟设备。

```sh
nix develop --impure --expr 'import ./bin/mail/tests/accessibility-shell.nix' -c \
  bash -c '"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/screen_reader.py target/debug/gds-mail'
```

### 工作区设置

从邮箱左上角的邮件菜单打开「设置」，或按 **Ctrl+,**。侧栏可切换「外观」「工作区与阅读」「通知」和「账户」。用 **Ctrl+Tab** 和 **Ctrl+Shift+Tab** 可以前后切换分类。设置、帮助和通讯录都在当前窗口打开，左上角变为返回按钮，邮件菜单移到右上角的「⋯」。在账户表单按 **Esc** 或点左上角会退回账户列表。在设置中按 **F1** 查阅快捷键，再返回可继续当前设置。打开下拉菜单时，**Esc** 先关闭菜单。

在「工作区与阅读」可选择「随窗口调整」「全宽列表」或「列表与正文并排」。自动布局从 1200 像素起并排阅读，820 至 1199 像素使用全宽表格。宽度至少 820 像素时，也可以通过顶栏右侧按钮指定布局。已有账户沿用之前保存的选择。全宽表格可调节主题与发件人占用的比例和日期列宽，点击列头排序，再点可反转顺序。并排模式可拖动分隔线，也可聚焦后按左右方向键调整栏宽，重启后恢复比例。

默认阅读模式可选原文、简版、文本或逐段阅读，原文缩放沿用阅读器的 50% 至 300% 范围。默认手动标记已读。也可以在明确打开正文时立即标记，或连续停留 1 至 300 秒后标记。自动同步、预取正文、只让列表行获得焦点和启动时自动选中的邮件均不会触发自动已读。打开另一封信或返回列表会取消上一封的等待。到期时若有应用内模态对话框覆盖正文，该信会保持未读，可关闭弹窗后重新打开邮件。只切换桌面工作区且邮件仍打开时，计时会继续。离线阅读已缓存的正文时，已读操作先进入当前账号的持久队列，重连后以文件夹代际和 UID 核对并同步。

「本账户的通知」可分别开关新邮件的桌面通知，以及关注会话回复和邮件提醒的应用内通知。关闭通知仍会收信和更新提醒列表，再开启后从后续事件开始提示。工作区布局、列宽和阅读偏好在同一设备上的各账号共用。

用私有 Sway 桌面与回环 GreenMail 复验布局重启和 IMAP 已读状态，将末尾参数换成已构建的客户端路径。

```sh
nix develop --impure --expr 'import ./bin/mail/tests/desktop-shell.nix' -c \
  bash -c '"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/workspace_settings.py target/debug/gds-mail'
```

### 桌面新邮件通知

在「设置 → 通知 → 本账户的通知」切换「新邮件」。正在运行的客户端会监控已启用账户的 IMAP 收件箱。首次同步为现有邮件建立基线，之后每个账户各自合并新增的未读邮件。断网期间积压的邮件在恢复后合为一条，同一批邮件的重复刷新、查看历史页和收件箱代次重置均保持安静。已读邮件与静音会话会从新邮件提醒中排除，关注会话的回复沿用其独立的应用内提醒。

桌面卡片仅使用通用标题，解锁时可显示合并的邮件数。发件人、账户名、主题和正文只在邮件窗口中显示。客户端从当前会话的 ScreenSaver 和 logind 查询锁定状态。任一服务报告锁定，或无法确定状态时，卡片也隐藏计数。点击后会聚焦当前邮件窗口，必要时切换到账户，并打开这一批中最新的可通知邮件。目标已移除、收件箱代次已变或本地点击令牌已超过 30 天时，会提示目标不可用。

支持点击的原生通知服务使用 freedesktop 的默认动作及 Wayland 激活令牌。原生卡片的点击由运行中的邮件进程处理。无法使用原生通知服务时，客户端会尝试 XDG Notification portal，通过应用的 `open-arrival` 动作定位。通知服务器和桌面环境决定卡片的最终显示位置与系统勿扰行为。[桌面通知协议](https://specifications.freedesktop.org/notification/latest/protocol.html) · [XDG Notification portal](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Notification.html)

下列回归启动独立的 Sway、Mako、D-Bus、系统密钥环和两套回环 GreenMail。可选环境变量 `H04_SCREENSHOT` 指定私有窗口截图的输出路径。

```sh
nix develop --impure --expr 'import ./bin/mail/tests/notification-shell.nix' -c \
  bash -c '"$GDS_MAIL_NOTIFICATION_PYTHON" -B bin/mail/tests/notifications.py target/native-mail/debug/gds-mail'
```

### 关闭窗口、后台收信与退出

命令行操作按子命令打开所需服务。桌面启动先确定 D-Bus 单实例归属。已有主实例时，启动器把 EML、`mailto:` 或激活请求交给它处理，再退出。此时邮箱窗口、草稿和阅读会话由原进程管理。并发启动时，接收方完成初始化后才确认请求。[启动入口](src/app.rs) · [桌面请求](src/app/desktop.rs)

| 生命周期 | 资源及释放时机 |
|---|---|
| 桌面进程 | `MailProcess` 持有 GDS 的 `ProcessResources`、账户收信监控和草稿检查点。退出时停止接收后台任务，等待收信线程与受管任务结束，再完成待写草稿。 |
| 应用界面 | 邮箱窗口和单独打开的 EML 窗口共享显示偏好与隐私规则变更通知。每个窗口单独管理阅读状态和窗口订阅。 |
| 收信任务与邮件 | 取消信号、进度跟随具体收信任务。日历和 TNEF 的延迟解析缓存由所属邮件持有，随邮件释放。 |

[邮件进程实现](src/app/gui.rs) · [GDS 与 Files 的资源生命周期约定](../../docs/development/files-and-shared-resource-lifetimes.md)

默认关闭最后一个窗口会退出 GDS 邮件。在「设置 → 通知」打开「关闭最后一个窗口后继续收信」，主实例会在零窗口时继续按原账户的同步与通知偏好检查 IMAP 收件箱，发送到期的定时邮件；手动离线时暂停网络工作。点击新邮件通知可重开阅读窗口，运行应用启动器可回到邮箱。只有持有桌面 D-Bus 应用名称并已打开邮箱的实例才可留在后台。单独打开本地 EML 或用 `--new-instance` 启动的独立进程会在最后一个窗口关闭时退出。

选择「应用菜单 → 退出 GDS 邮件」或按 `Ctrl+Q` 会结束本次运行。关闭窗口及退出前，客户端会等待已排队的本地草稿写入。写入错误会显示在窗口中，仍可修正后再关窗。发件箱的 MIME 和投递状态都保存在 SQLite 中，下次在线启动时继续处理。XDG Inhibit v3 发出注销查询时，应用保存草稿并应答；只有进入结束状态才退出。后台进程也处理桌面发送的终止和挂断信号。若合成器直接断开 Wayland，平台会记录连接中断；邮件在运行循环返回时再次等待本地写入完成。客户端随当前桌面会话结束，后台选项不会设置下次登录自启。[XDG 会话监控协议](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Inhibit.html#statechanged)

运行下列命令可在独立的 Sway、Mako、D-Bus 和回环 GreenMail 中复测。环境变量 `J23_EVIDENCE` 可指定截图与测试日志目录。

```sh
nix develop --impure --expr 'import ./bin/mail/tests/notification-shell.nix' -c \
  bash -c '"$GDS_MAIL_NOTIFICATION_PYTHON" -B bin/mail/tests/lifecycle.py target/native-mail/debug/gds-mail'
```

### 外观、语言与显示时区

从左上角邮件菜单进入「设置 → 外观」。界面语言可跟随系统，也可选择简体中文或 English。区域格式可单独选择中国或美国，例如保留英文菜单，同时按年月日显示时间。字号可在 12 至 24 像素之间调整，主题可选择跟随系统、浅色、深色或高对比度。设置立即应用于打开的邮箱，正在撰写的草稿可继续编辑。

日期可显示为相对时间或日历日期。显示时区留空时跟随系统，也可填写 `Asia/Shanghai` 或 `America/New_York` 等 IANA 名称并点击「应用」。在阅读窗展开信头，可查看带 UTC 偏移的精确时间，区分夏令时回拨时先后两次出现的 01:30。显示设置作用于本机视图，邮件仍保留发件人写入的日期，定时发送沿用排程时选定的时区。要单独调整原始 HTML 正文的大小，可在「阅读模式」里设置原文缩放。

```sh
nix develop --impure --expr 'import ./bin/mail/tests/desktop-shell.nix' -c \
  bash -c '"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/display_settings.py target/debug/gds-mail'
```

## 运行

在仓库根目录执行，也可用 `just dev mail`。首次启动会构建包含 Blitz 阅读器的原生客户端。

```sh
bin/mail/run.sh
```

普通启动会激活桌面上已运行的 GDS 邮件。要并排查看新编译的版本，可以使用 `--new-instance`。未配置账户时会打开空邮箱。下面的命令打开一个独立窗口并配好临时本机邮箱，在客户端给 `reader@localhost` 发信后点「收信」。关闭应用后，此次体验的账号、邮件和客户端缓存随测试环境一同清理。

```sh
examples/mail-reader/transport/local-demo.sh -- bin/mail/run.sh --new-instance
```

连接自己的账户时，在「账户设置 → 添加账户」填写邮箱地址，可点击「查找此地址的服务器」获取建议，也可展开「连接设置」，在「收信 · IMAP」和「发信 · SMTP」分别填写主机、端口、TLS 模式、登录名和密码。各配置拥有独立的收信缓存、发件身份和草稿。密码交给桌面的 Secret Service，应用配置库只保存密钥环引用。已配置的环境变量仍可启动临时邮箱；显式传入 `--account <UUID>` 可选择某个已保存账户。[账户环境变量及本地协议验证](../../examples/mail-reader/transport/README.md)

### Exchange Online 与 Microsoft Graph

在「账户 → 添加账户 → 连接设置 → 浏览器登录」选择「Exchange Online · Microsoft Graph」，填写登录人的邮箱、Microsoft Entra 组织租户 UUID 和公共桌面应用的客户端 ID。按表单显示的返回路径注册环回重定向。可分别选择允许修改邮件、申请发件，并为共享邮箱填写其 UPN。登录通过系统浏览器和 PKCE 完成，访问与刷新令牌存入桌面密钥环。此入口连接全球商业云的 Graph v1.0，支持委托用户令牌。[原生桌面授权码流程](https://learn.microsoft.com/en-us/entra/identity-platform/v2-oauth2-auth-code-flow)

| 用户操作 | Graph 委托权限及行为 |
| --- | --- |
| 阅读与离线同步 | 申请 `User.Read` 核对实际登录人，个人邮箱使用 `Mail.Read`，共享邮箱使用 `Mail.Read.Shared`。勾选允许修改后改为相应的 `Mail.ReadWrite` 或 `Mail.ReadWrite.Shared`。每个文件夹分别保存 deltaLink，完成所有 nextLink 页再提交。遇到 HTTP 410 重新建立该文件夹的快照。请求使用 ImmutableId，在同一邮箱中移动后保留本机邮件身份。[差量同步](https://learn.microsoft.com/en-us/graph/delta-query-messages) · [稳定标识](https://learn.microsoft.com/en-us/graph/outlook-immutable-id) |
| 以自己的邮箱发件 | 申请 `Mail.Send`；使用 `/me/sendMail` 提交包含附件的 MIME，将密送地址补入提交副本。HTTP 202 表示服务器接受处理，发件箱随后通过 Sent Items 独立核对。应答不明时保留「结果未知」。[sendMail](https://learn.microsoft.com/en-us/graph/api/user-sendmail?view=graph-rest-1.0) |
| 对共享邮箱操作 | 使用 `/users/{UPN}`，按需申请 `Mail.Send.Shared`。管理员还需授予相应的邮箱权限，此提交路径需要 Full Access 以及 Send As 或 Send on Behalf。发送效果由 Exchange 的实际委托决定。Graph 无法枚举登录人对其他邮箱的代发权，账户页显示获授应用范围，提交时呈现服务器拒绝原因。[共享邮箱与代理发件](https://learn.microsoft.com/en-us/graph/outlook-send-mail-from-other-user) |

使用 `gds-mail --account <UUID> graph-session` 检查已验证的邮箱、读写与发件授权范围。正式窗口、`folders`、`headers`、`receive`、`actions`、`send` 和发件箱复用同一份配置。Graph 返回 HTTP 429 或 503 时，同一账户各进程都按 Retry-After 等待，支持秒数与 HTTP 日期。若 sendMail 已经发出而网关返回 503，发件箱保留为结果待核对。待服务恢复，可点「核对已发送邮箱」按 Message-ID 查证。已下载的原文在断网或授权失效时仍可阅读。重新授权可在账户设置完成。[Graph 请求限流](https://learn.microsoft.com/en-us/graph/throttling) · [Graph 错误与恢复](https://learn.microsoft.com/en-us/graph/best-practices-concept#handling-expected-errors)

本机实测使用私有 HTTP 合同服务、系统 Firefox、密钥环和无头 Sway，涵盖共享邮箱差量、授权缩减与撤销、服务端拒绝代理发件及正式窗口收发。真实 Microsoft 365 租户仍待授权验证。此 Graph 通道尚未接入主权云、仅应用令牌、联机存档及大附件分段上传。微软已于 2023 年 7 月停止通过混合 REST 访问本地邮箱。[微软的部署说明](https://learn.microsoft.com/en-us/graph/hybrid-rest-support) · [可复跑验证](tests/graph.py)

### 本地 Exchange Server 与 EWS

在「账户 → 添加账户 → 连接设置 → EWS」填写管理员提供的 HTTPS 服务地址（通常为 `https://<服务器>/EWS/Exchange.asmx`）、IIS 登录名及密码。上方发件地址填写本人的 SMTP 邮箱。访问共享邮箱时单独填写共享邮箱 SMTP 地址。本通道面向已启用 HTTPS 和 IIS Basic 的 Exchange Server Subscription Edition，SOAP 请求使用 `Exchange2013_SP1` 架构版本。支持账户专用 CA，证书仍须匹配目标主机。修改服务地址、登录人或目标邮箱须重新提供该账户的 Exchange 密码。Windows 集成认证（NTLM/Kerberos）、AD FS、混合现代认证和应用模拟身份未接入。[EWS 虚拟目录配置与适用版本](https://learn.microsoft.com/en-us/powershell/module/exchangepowershell/set-webservicesvirtualdirectory?view=exchange-ps) · [委托访问](https://learn.microsoft.com/en-us/exchange/client-developer/exchange-web-services/delegate-access-and-ews-in-exchange)

正式工作区和 `folders`、`headers`、`receive` 使用同一份收件缓存。每个文件夹保存独立的 `SyncFolderItems` 游标，全部分页成功后才更新；过期后重建该文件夹并保留尚存在邮件的本机标识。已下载的邮件保留 Exchange 通过 `GetItem` 生成的 MIME。设置页或 `ews-session` 可检查目标邮箱和有效读写权限。打开「允许修改邮箱」后可按 ChangeKey 设置已读、未读，其他整理操作暂未接入 EWS。[文件夹差量](https://learn.microsoft.com/en-us/exchange/client-developer/web-service-reference/syncfolderitems-operation) · [有效权限](https://learn.microsoft.com/en-us/exchange/client-developer/web-service-reference/effectiverights) · [Exchange 的 MIME 表示](https://learn.microsoft.com/en-us/exchange/client-developer/exchange-web-services/how-to-export-items-by-using-ews-in-exchange)

打开「允许通过 EWS 发件」后，写信窗口和 `send` 通过 `CreateItem / SendAndSaveCopy` 提交冻结的 MIME，密送地址仅交给服务器。共享邮箱使用显示的发件邮箱，Exchange 在提交时核对代理发件权。客户端核对已发送文件夹中的 Message-ID，持久记录服务器的退避时间。私有 HTTPS SOAP 服务验证了收件、提交、权限撤销和真实窗口操作；目标 Exchange Server 安装上的互操作仍待验证。[创建与提交邮件](https://learn.microsoft.com/en-us/exchange/client-developer/web-service-reference/createitem-operation) · [可复跑的私有端到端测试](tests/ews.py)

EWS 邮箱支持接收会议通知、邀请、回复与取消邮件。打开邀请可查看时间与受邀人。Graph 和 EWS 均会检查邮件版本，服务器修改标题或会议时间后，下一次同步更新同一条记录并保留本地标签。已按账户策略缓存的新版原文可以离线打开。若原文暂时无法下载，客户端保留新版摘要，到下次在线获取时再补齐。[EWS 邮件类型](https://learn.microsoft.com/en-us/exchange/client-developer/web-service-reference/mimecontent) · [服务商验收记录](../../docs/apps/mail/i18n/zh-CN/providers.md)

如果已保存的 Graph 授权缺少发件权限，或 EWS 账户关闭了发件，撰写窗口会说明恢复发送所需的设置。此时可以撰写和保存回复。即时发送、稍后发送和发送快捷键会在发件权限可用时启用。[发件权限与草稿验证](tests/delegated_compose_gui.py)

### JMAP 收件与发件

在「账户 → 添加账户 → 连接设置 → JMAP」填写会话网址、用户名和口令。使用已有访问令牌时，将验证方式切换成「访问令牌」。秘密保存在系统密钥环。共享邮箱可另填服务器给出的 accountId；留空使用此用户的主邮箱。表单可分别测试收信和提交权限。连接使用 HTTPS；隔离测试可用数字回环地址的 HTTP。会话、API 和文件服务目前须同源。[JMAP Core](https://www.rfc-editor.org/rfc/rfc8620.html) · [JMAP Mail 与 Submission](https://www.rfc-editor.org/rfc/rfc8621.html)

`gds-mail --account <UUID> jmap-session` 输出选中的服务器账户、有效只读状态和提交能力。`folders`、`headers`、`receive`、`send`、`actions apply move` 与原生窗口使用同一套收件缓存和发件队列。同步用不透明的 Email/changes 游标；游标被拒绝时重新分页枚举，保留幸存对象身份。复制或移动只修改这封邮件的指定成员关系。同一封信在多个邮箱中拥有相同的本机身份。后台按间隔轮询；阅读使用服务器的原始 MIME。完整源文件的单次读取上限为 64 MiB。

发件先检查 Submission、邮箱写权限和发件人 Identity，把现有草稿冻结成 MIME，再上传、导入并提交；需要可写的 Drafts 和 Sent 邮箱。提交请求丢失应答时，发件箱保留「结果未知」。Sent 中的原始 Email 对象和 Message-ID 用来核对副本。IMAP IDLE、服务端草稿副本及 IMAP 服务器搜索沿用各自的协议范围。临时账号可设置 `GDS_MAIL_JMAP_URL`、`GDS_MAIL_JMAP_USER`、`GDS_MAIL_JMAP_PASSWORD`、`GDS_MAIL_FROM`；令牌模式另设 `GDS_MAIL_JMAP_AUTH=bearer`，共享邮箱另设 `GDS_MAIL_JMAP_ACCOUNT`。[双账户 Stalwart 验收](tests/jmap.py) · [过期游标与中断回归](tests/jmap_changes.py)

### 在系统浏览器登录

在「账户 → 添加账户」填写邮箱地址。Gmail 和 Google Workspace 选择「使用 Google 登录」并使用主邮箱地址。Outlook.com 和 Microsoft 365 选择「使用 Microsoft 登录」，在系统浏览器选择个人、工作或学校账户。客户端使用发行版的桌面注册，收到回调后核对授权人并验证收件箱，再保存账户。Microsoft 登录依据返回的租户选择个人或组织的 SMTP 服务器，因此也适用于自定义邮箱域名。浏览器可拒绝授权，邮件窗口可取消。组织专用注册、自建服务和 Graph 可在「连接设置 → 浏览器登录」配置。

发行维护者用 GDS 的 Google Cloud 项目启用 Gmail API、创建 Desktop app 注册，并为公开分发完成相应的 Google OAuth 审核。构建 Debian 包时向 `scripts/build-linux-package.py debian --component mail` 传入 `--google-oauth-client /path/to/desktop.json`。安装包从 `/usr/share/gds-mail/google-oauth.json` 提供应用级注册。桌面应用分发的注册信息可由安装者读取；用户同意后产生的访问和刷新令牌单独保存在该用户的桌面密钥环。开发时可设置环境变量 `GDS_MAIL_GOOGLE_OAUTH_FILE` 指向自己的 Google Desktop app JSON，再运行 `bin/mail/run.sh`。个人测试项目只用于获准的账号。[Google 桌面授权](https://developers.google.com/identity/protocols/oauth2/native-app) · [Google 受限权限审核](https://developers.google.com/identity/protocols/oauth2/production-readiness/restricted-scope-verification)

发行维护者可同时传入 `--microsoft-oauth-client /path/to/microsoft-desktop.json`。文件只含 Entra 公共桌面应用的 `client_id`。开发环境可用 `GDS_MAIL_MICROSOFT_OAUTH_FILE` 指向该文件。普通用户只需使用自己的 Microsoft 账户同意授权。已配置的账户重新登录时沿用原来的客户端 ID。[发行配置及回调地址](../../docs/apps/mail/release.md)

| 服务 | 注册及权限 |
| --- | --- |
| Gmail / Google Workspace | 在 Google Cloud 项目中启用 Gmail API，创建桌面应用类型的 OAuth 客户端，配置同意屏幕、测试用户和邮件访问权限 `https://mail.google.com/`。注册若附带客户端密钥，在表单的专用字段填写。返回路径为 `/`。客户端使用同一权限向 users/me/profile 核对主邮箱地址，发件别名可单独配置。组织可限制受限权限。[Google 邮箱资料](https://developers.google.com/workspace/gmail/api/reference/rest/v1/users/getProfile) · [Google 桌面 OAuth](https://developers.google.com/identity/protocols/oauth2/native-app) · [Gmail XOAUTH2](https://developers.google.com/workspace/gmail/imap/xoauth2-protocol) |
| Microsoft 365 / Outlook.com | 注册公共桌面客户端，配置账户类型及表单显示的回环返回地址。租户可填 `consumers`（个人）、`organizations`（工作或学校）、`common` 或租户 UUID。委托权限使用 Outlook 的 `IMAP.AccessAsUser.All`、`SMTP.Send` 和 `offline_access`。登录申请 `openid profile`，校验登录 UPN、租户和主体；旧版尚未绑定主体的 Microsoft IMAP 资料需重新授权一次。可在收信、发信页分别测试。SMTP AUTH 仍受租户和邮箱策略控制。 [Microsoft 协议权限](https://learn.microsoft.com/en-us/exchange/client-developer/legacy-protocols/how-to-authenticate-an-imap-pop-smtp-application-by-using-oauth) · [租户及登录范围](https://learn.microsoft.com/en-us/entra/identity-platform/v2-protocols-oidc) |
| 自定义签发服务 | 填写 issuer 和服务商要求的 scope，并在 IMAP/SMTP 页填写对应服务器和登录名。程序从 issuer 的 `/.well-known/openid-configuration` 读取端点。客户端注册须允许界面显示的回环路径及动态端口。生产使用 HTTPS，本地测试支持字面回环 IP 上的 HTTP。 |

账户库只存公开注册资料和密钥环引用。访问令牌、刷新令牌及可选注册密钥由 Secret Service 保存。应用按有效期刷新令牌，刷新授权已经失效时会停用该账户，回到账户设置再次登录即可恢复。断开会停用账户并清理本机令牌，保留邮件和草稿。Google 和提供撤销端点的签发服务会收到撤销请求。Microsoft 需在服务商的应用权限页面撤回同意。界面分别显示「服务商已接受」「仅本机断开」或「服务商尚未确认」。[原生应用授权](https://www.rfc-editor.org/rfc/rfc8252) · [PKCE](https://www.rfc-editor.org/rfc/rfc7636) · [令牌撤销](https://www.rfc-editor.org/rfc/rfc7009)

命令行使用同一份账户设置 JSON，额外增加公开的 `oauth` 字段。例如自建服务使用 `{"provider":"custom","issuer":"https://id.example.org","client_id":"gds-desktop","scope":"mail offline_access"}`，Google 使用 `{"provider":"google","client_id":"…"}`，Microsoft 使用 `{"provider":"microsoft","tenant":"organizations","client_id":"…"}`。注册密钥可用 `--client-secret-stdin` 传入 JSON 字符串。授权完成后可以通过 `accounts select` 或 `--account` 指定这个配置。

```sh
gds-mail accounts authorize --settings account.json
gds-mail accounts test ACCOUNT_UUID
gds-mail accounts authorize --settings account.json --id ACCOUNT_UUID
gds-mail accounts disconnect ACCOUNT_UUID
```

可用已安装的 Firefox 和本机 GreenMail 在独立 D-Bus、密钥环及用户目录复验。测试通过 XOAUTH2 网关连接 GreenMail，核对实际发件队列、IMAP 读回、刷新轮换、撤销后连接计数和诊断脱敏。Firefox 需位于测试进程的 PATH。个人 Gmail 已在公网验证 IMAP 登录和 HTTPS 自发自收；Workspace 和 Microsoft 个人及组织账户的公网验收仍待进行。[服务商实测记录](../../docs/apps/mail/i18n/zh-CN/providers.md)

```sh
nix develop --impure --expr 'import ./bin/mail/tests/desktop-shell.nix' -c \
  bash -c '"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/oauth.py target/native-mail/debug/gds-mail'
```

### 企业代理与受信任的证书

打开「账户 → 编辑账户 → 网络」。新账户和此前保存的账户默认使用「系统代理设置」。可以只为一个账户选择直接连接、HTTP CONNECT、HTTPS CONNECT 或 SOCKS5。手动代理填写主机和端口，由代理连接目标邮件服务。选择 HTTPS CONNECT 时会分别验证代理和目标服务的 TLS 证书。「附加信任的 CA 证书文件」可选择组织提供的 PEM 证书包，系统根证书和主机名验证仍然有效。保存后，从收信、发信标签分别测试连接。

| 连接 | 适用设置 |
| --- | --- |
| IMAP、SMTP、ManageSieve | 随邮件账户，包括后台收信、发送队列、服务器搜索和同步。临时环境账户使用系统设置。 |
| CardDAV、OAuth 后台请求、账户配置发现和证书检查、经确认的邮件列表一键退订 | 使用对应账户的线路。独立运行的配置发现、证书检查命令及 POP3 本地导入使用系统设置。 |
| 系统服务及邮件正文 | 配置发现所用的 DNS SRV 和签名验证所用的 DNS TXT 交给系统解析器。浏览器登录页、用户交由浏览器打开的链接使用浏览器的网络设置。Blitz 阅读正文时只读取准备好的内嵌图片数据，包括来自当前 MIME 的 CID 图片。 |

系统模式依次查找会话中的 `HTTPS_PROXY`、`ALL_PROXY`、`HTTP_PROXY`（兼容小写变量），其后查询桌面 GIO 代理解析器。回环地址和 `NO_PROXY` 匹配的目标直接连接。显式账户代理优先于会话环境。HTTP CONNECT 的代理认证使用 Basic；SOCKS5 支持用户名和密码。需要保护到代理的认证链路时可选择 HTTPS CONNECT。[GIO 代理解析](https://docs.gtk.org/gio/iface.ProxyResolver.html) · [HTTP CONNECT](https://www.rfc-editor.org/rfc/rfc9110.html#name-connect) · [SOCKS5](https://www.rfc-editor.org/rfc/rfc1928.html)

手动代理的用户名和密码一同保存到桌面 Secret Service。编辑同一代理时两项留空沿用已有凭据，变更代理类型、主机或端口后须为新端点填写。命令行账户 JSON 的公开字段支持 `"network": {"mode":"https","host":"proxy.example.org","port":8443,"authenticated":true,"ca_file":"/etc/company/roots.pem"}`。用 `accounts add` 的标准输入或 `accounts edit <UUID> --passwords-stdin` 的 `proxy` 对象提供 `user` 和 `password`。代理密码、代理用户名均不进入账户列表或诊断导出。

在「隐私与诊断」执行连接检查，可区分 DNS 名称解析失败、网络连接失败、代理拒绝连接、代理拒绝认证、TLS 验证失败以及邮箱登录被拒。先核对相应的代理口令、目标主机名或组织 CA，再重新收信。回归夹具用私有 Secret Service、三种可控代理和真实 GreenMail 逐一送达、读取邮件，并验证代理切换、GNOME 系统代理、绕过规则、恢复及脱敏。

```sh
nix develop --impure --expr 'import ./bin/mail/tests/desktop-shell.nix' -c \
  bash -c '"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/network_routes.py target/native-mail/debug/gds-mail'
```

### 从桌面打开邮件

运行 `just install-dev mail` 会安装「GDS 邮件」开发版桌面入口。可在桌面的「默认应用」中选择邮件客户端，也可在文件管理器里将 GDS 邮件选为 EML 文件的默认打开方式。这两个关联分别对应 `x-scheme-handler/mailto` 和 `message/rfc822`。开发版可用 `just uninstall-dev mail` 移除。发行包构建可用 `packaging/linux/install.py ROOT BINARIES --component mail` 安装客户端、图标和桌面入口。

打开 `mailto:` 会建立独立的可编辑草稿，保留当前草稿，支持收件人、抄送、密送、主题和多行正文。地址中的 `+` 保留原义，空格写作 `%20`。中文标题和正文采用 UTF-8 百分号编码。用户点击「立即发送」后才投递；外部链接提供的附件路径和发件身份会被忽略。打开 EML 会在同一应用进程显示本地原文。已有会话时沿用打开的邮箱，单次也可传多个文件与链接。[桌面文件参数](https://specifications.freedesktop.org/desktop-entry/latest/exec-variables.html) · [默认应用关联](https://specifications.freedesktop.org/mime-apps/latest/default.html) · [mailto URI](https://www.rfc-editor.org/rfc/rfc6068.html)

```sh
gds-mail -- ./archive.eml 'mailto:reader@example.org?subject=%E8%AF%84%E5%AE%A1&body=Line%201%0D%0ALine%202'
```

验证桌面关联可在已构建客户端后运行以下命令。夹具启动独立 Sway、会话总线、Thunar 和本机 GreenMail，两个默认关联只写入一次性的用户目录。运行期间会从文件管理器打开 EML，并在撰写器点击发送，校验实际收到的原信。

```sh
nix develop --impure --expr 'import ./bin/mail/tests/desktop-shell.nix' -c \
  bash -c '"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/desktop_open.py target/debug/gds-mail'
```

### 离线帮助与故障自助

从应用菜单的「帮助」或首次启动页的「打开帮助」可在当前窗口查看中英文离线说明。侧栏按「使用邮件」「按症状排查」「服务商登录与设置」和「键盘快捷键」组织内容。窄窗也可从正文上方的「帮助分类」切换。遇到连接错误时，也可从「隐私与诊断」点「连接故障帮助」。分别核对收信与发信测试结果，可以区分凭据或密钥环问题、只影响 SMTP 的失败，以及证书名称、有效期或信任链错误。帮助页可直接进入当前账户设置、连接诊断、图片隐私、离线下载或本地文件夹。

「存储与修复」可备份并恢复全部本机邮件资料。恢复后按账户重新授权，并逐封核对发件箱。本地文件夹也可单独备份和合并。服务商页说明 QQ 和网易授权码、Google 应用专用密码的资格与撤销条件，以及 Outlook.com 的 OAuth2 要求和 Exchange Online 的 SMTP AUTH 策略。外部资料只在点击后交给浏览器。[QQ 邮箱官方帮助](https://service.mail.qq.com/detail/0/75) · [网易客户端授权说明](https://help.mail.126.com/faqDetail.do?code=d7a5dc8471cd0c0e8b4b8f4f8e49998b374173cfe9171305fa1ce630d7f67ac217accc876718fdc1) · [Google 应用专用密码](https://support.google.com/accounts/answer/185833) · [Outlook.com 协议设置](https://support.microsoft.com/en-us/outlook/pop-imap-and-smtp-settings-for-outlook-com) · [Exchange Online 发信策略](https://learn.microsoft.com/en-us/exchange/clients-and-mobile-in-exchange-online/authenticated-client-smtp-submission)

在仓库根目录的邮件开发环境运行 `cargo test --locked --features mail --bin gds-mail mailbox::guide` 可复验错误分类和两种语言的帮助内容。

### 隐私与诊断

从应用菜单选择「隐私与诊断」。本机默认保存最近 48 条以内的 IMAP、SMTP 错误分类。选择「连接活动」也保留成功结果。切回「仅错误」将移除成功记录，关闭记录会清除历史。可在同一窗口进入当前账户的远程图片隐私设置。

「测试连接」使用当前账户登录 IMAP 和 SMTP，并检查收件箱配额，不读取或发送邮件。结果可区分认证或密钥环错误、网络不可达、TLS 失败、配额已满、服务器错误及不支持配额。离线时仍能预览和保存已有记录。「预览报告」显示将保存的完整 JSON。点「保存报告」后才会打开文件选择器。报告仅含固定的协议和结果类别、应用版本及日志档位，排除地址、主题、正文、服务器名称、回复原文、附件路径和凭据。历史涵盖本机各账户，文件不含账户标识。

```sh
gds-mail diagnostics level
gds-mail diagnostics level errors
gds-mail diagnostics preview
gds-mail --account "$PROFILE_ID" diagnostics preview --check
gds-mail diagnostics clear
```

在邮件 Nix 开发环境中运行 `python3 -B bin/mail/tests/diagnostics.py target/debug/gds-mail` 可在一次性的 GreenMail 检查带标记的邮件、待发附件及凭据。要复验同一个 GNOME Keyring 服务进程的锁定、解锁与恢复认证，可执行：

```sh
nix develop --impure --expr 'import ./bin/mail/tests/desktop-shell.nix' -c \
  bash -c '"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/accounts.py target/debug/gds-mail --live-unlock'
```

### 从邮箱地址查找服务器

个人 Gmail 可用应用专用密码直接登录 IMAP。在「账户 → 添加账户」填入完整邮箱地址，点「查找此地址的服务器」。`gmail.com` 和 `googlemail.com` 均会填入 `imap.gmail.com:993` 和 `smtp.gmail.com:465`，使用隐式 TLS。在「收信 · IMAP」填入 Google 生成的 16 位应用专用密码，去掉分组空格，点「测试 IMAP 连接」并确认。单独测试收信只需填收信密码。要保存账户，再填账户名称，并在「发信 · SMTP」填入应用专用密码。生成密码需要先启用 Google 两步验证，部分组织账户或启用高级保护的账户无法使用此方式。[Google 应用专用密码](https://support.google.com/accounts/answer/185833) · [Gmail 服务器设置](https://developers.google.com/workspace/gmail/imap/imap-smtp)

QQ、网易 163 和 126 的个人邮箱地址也可直接查到隐式 TLS 设置。收信端口为 993，发信端口为 465，登录名使用完整邮箱地址。这三个域名的配置来源于 Thunderbird ISPDB，仍可手动修改。其他域名按以下方式查找。[QQ 配置](https://autoconfig.thunderbird.net/v1.1/qq.com) · [163 配置](https://autoconfig.thunderbird.net/v1.1/163.com) · [126 配置](https://autoconfig.thunderbird.net/v1.1/126.com)

新建网易 163 或 126 账户时，按完整邮箱地址和上述 TLS 设置测试收信后，可以直接保存。确认页会显示对应的 SMTP 主机、端口和登录名；发信密码留空时，可在此确认使用同一个网易授权码。自定义发信服务器或使用其他登录名时，请在「发信 · SMTP」填写对应凭据。

在添加账户页面填写发件地址，点击「查找此地址的服务器」。收信和发信各有候选列表，显示配置来源。选择候选会填入主机、端口、TLS 模式和登录名，各字段均可手动修改。某一侧没有候选时可直接手填。点击「查看证书」会校验证书链和主机名并显示主体、签发者、到期时间、TLS 版本和 SHA-256 指纹。独立测试或保存新的登录端点时，窗口会列出主机、端口、加密方式和登录名供确认。

自动配置先用 HTTPS 请求域名的 `autoconfig` 子域和 `.well-known/autoconfig` 路径。支持 Thunderbird 1.1 XML 的 IMAP、SMTP、密码登录、隐式 TLS 和 STARTTLS，用户名支持邮箱全址、本地部分和域名占位符。请求只使用域名，完整邮箱地址在本机代入。此实现只读取域方直接提供的 HTTPS 文档，不跟随重定向，不查询第三方配置库。[Thunderbird 托管说明](https://github.com/thunderbird/autoconfig/wiki/The-autoconfig-file) · [XML 字段参考](https://github.com/thunderbird/autoconfig/wiki/Autoconfig-file-reference)

缺少配置的一侧会继续查询 DNS SRV。收信用 `_imaps`、`_imap`，发信用 `_submissions`、`_submission`，均为 TCP。其中，`_imap` 和 `_submission` 强制升级至 TLS；登录名预填完整地址。DNS 来自 Linux 系统解析器，应用不自行验证 DNSSEC 签名。外部托管域的登录目标也需要确认。POP、OAuth2 专用服务以及 MX 推测未接入此流程。[RFC 6186](https://www.rfc-editor.org/rfc/rfc6186.html) · [RFC 8314 §5.1](https://www.rfc-editor.org/rfc/rfc8314.html#section-5.1)

命令行可用 `gds-mail accounts discover reader@example.org` 查看候选，或用 `gds-mail accounts certificate smtp smtp.example.org 587 --starttls` 查看证书。两个命令均独立于账户凭据。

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

### IMAP 整理与断线恢复

归档、垃圾和回收站按账户保存，改名文件夹时其下级映射也会更新。命令行与邮箱窗口共用这份设置。先运行 `gds-mail folders` 获取目录，再运行 `gds-mail actions roles` 查看配置及当前生效的目标。用 `gds-mail actions map archive "工作归档"` 指定归档文件夹，或用 `gds-mail actions map archive --automatic` 恢复自动识别。可用的角色为 `archive`、`junk`、`trash`、`drafts`、`sent`。JMAP、Graph 和 EWS 的已发送副本由服务管理。

Gmail 宣告扩展且只有一个“所有邮件”文件夹时，默认归档会移除收件箱标签，保留正文及其他标签。即使两个文件夹里的 UID 不同，客户端也会用 Gmail 的全局邮件 ID 核对同一封信。归档回执中断后，重连先查证结果。显式指定其他归档文件夹时仍按普通移动处理。[Google 的归档说明](https://support.google.com/mail/answer/6576) · [Gmail IMAP 扩展](https://developers.google.com/workspace/gmail/imap/imap-extensions)


从 `gds-mail headers --folder INBOX` 取得本次选中的 `uid_validity` 和各封信的 UID。下面的 `42` 是示例代际，应替换为该文件夹实际返回的值。

```sh
gds-mail actions apply read --folder INBOX --epoch 42 --uid 7,11 --queue
gds-mail actions list
gds-mail actions flush
gds-mail actions create "项目"
gds-mail actions apply copy --folder INBOX --epoch 42 --uid 7 --to "项目"
gds-mail actions rename "项目" "项目归档"
gds-mail actions apply trash --folder INBOX --epoch 42 --uid 11 --to Trash
```

已读、未读、星标和取消星标可离线排队。普通收信会重放该账户的待办；`actions list` 保留逐封结果。移动或复制会记录目标文件夹新的 UID。要还原本客户端移入回收站的邮件，请对当前回收站内的代际和 UID 执行 `actions apply restore`。遇到文件夹重建或其他客户端移走邮件，记录会显示冲突。服务器明确拒绝后可用 `actions retry <操作号>` 重试；传输结果不明时需先在源、目标两处核对，再用 `actions acknowledge <操作号>` 确认检查结果，允许后续针对该 UID 的动作继续。

移动要求服务器支持 MOVE，复制和精确定向清除要求 UIDPLUS，IMAP4rev2 也可提供这些能力。`actions snapshot <回收站名称>` 可取得整箱的代际和确切 UID。永久清除要求显式的 `--confirm`，例如 `actions apply purge --folder Trash --epoch 42 --uid 3,8 --confirm`。服务器只会清除这两个指定 UID。对整箱快照使用 `actions apply empty-trash` 并显式提供该快照的代际、UID 和 `--confirm`，操作记录会保留整箱清空这一原因。普通回收和恢复均通过文件夹移动完成。[IMAP MOVE](https://www.rfc-editor.org/rfc/rfc6851.html) · [IMAP UIDPLUS](https://www.rfc-editor.org/rfc/rfc4315.html)

## 已经接通的功能

- **邮箱窗口**。顶栏提供写信、搜索、收信和并排阅读。侧栏按当前账户、「本机」与「资料库」分组，窗口底栏左侧可打开账户设置。点击列标题即可排序，文件夹标题右侧的筛选按钮只筛当前页。并排阅读和窄窗的紧凑列表显示发件人、主题和可用的正文摘要。阅读页的「邮件详情」可展开发件人、收件人和完整时间。回复地址与发件人不同时，信头直接列出回复地址。
- **收件列表排序**。点击 IMAP 文件夹的日期、主题或发件人列头，可在升序和降序之间切换。排序和分页覆盖该文件夹全部已缓存的邮件头。「下载更早邮件头」会把更多服务器历史加入列表。切换排序会定位到当前邮件，窄窗从阅读返回时保留原页和滚动位置。
- **文件夹与离线阅读**。客户端从 IMAP 发现文件夹，保存服务器名称和层级分隔符。选择文件夹时先显示本地邮件，再读取最新 20 封。单封原文最多 8 MiB，每次同步最多预取 16 MiB 正文。列表底部可继续读取远端历史邮件头，点击其中一封即可单独下载正文。用相同的主机、端口和登录名加 `--offline` 启动可以浏览已保存的文件夹、邮件头和已下载的原文。点击「收信」恢复联网。
- **订阅与缓存管理**。「邮件菜单 → 邮箱管理 → 文件夹订阅」列出服务器的订阅状态，可在联网时订阅或退订。退订后仍可进入原文件夹、阅读已保存的邮件。「邮件菜单 → 下载与存储 → 清理已下载的正文…」只清理当前账户选中文件夹的原文，保留头部和草稿。
- **本地身份与删除**。SQLite 按账户、文件夹、UIDVALIDITY 和 UID 保存邮件头与原始 MIME。同一 Message-ID 的多次投递分别保留。刷新时核对已缓存 UID 的存在和标记。重连时按照持久化的 UID 游标分批补齐新增邮件头，即使两次收信之间的新增量超过一页也能续传。远端删除会移除对应旧邮件，UIDVALIDITY 改变会替换该文件夹的旧一代。成功同步空箱会清空该箱，连接失败时保留上次成功结果。
- **撰写**。点击「写信」建立新草稿，在「草稿」中切换或恢复已保存的邮件。每份草稿分别保存收件人、抄送、密送、主题、正文和附件快照。填写多个地址用英文逗号。回复优先使用 Reply-To，「回复全部」去重己方和重复地址，「转发」会引用原信内容。
- **离线搜索**。在顶部搜索框输入发件人、主题或正文关键词，按回车搜索已下载邮件，支持中文短词。Ctrl+K 可直接聚焦搜索框。默认搜索当前账户的全部文件夹，点范围按钮可切到当前文件夹。结果标明文件夹和命中片段，点击跳转到原信。仅下载邮件头的结果会单独标识。
- **邮件头与附件**。阅读区的附件列表显示文件名、类型、大小和 MIME 部件号，用部件号可区分同名文件。点下载图标另存，点打开图标选择系统应用。仅缓存邮件头的混合多段邮件可点「查看服务器附件」，单独下载所需部件，或点「下载邮件」读取全信。服务器列表显示编码后的估计传输量，本地附件显示解码后的文件大小。窗口下方显示传输进度，可随时取消正在传输的任务。覆写已有文件需确认，传输中途取消会保留原件。通过更多菜单查看完整邮件头、原始 MIME，或按原始字节另存 EML。通过应用菜单可直接打开本地 EML。
- **发件身份**。从「账户」或写信页的「发件身份」进入，为当前账户设置别名、回复地址、SMTP 信封发件人和签名。写信可切换身份并预览签名；回复依次匹配原始投递地址、投递邮箱及 To/Cc/Bcc 中的已登记身份。SMTP 保持使用本账户凭据，服务器拒绝代发时可继续编辑草稿。已进入发件箱的邮件使用入队时保存的身份和签名。
- **发送**。桌面和命令行都默认从正文生成纯文本和 HTML 两种 MIME 表达。两种表达保留空行、缩进和逐层引用，HTML 中的 HTTP(S) 地址可点击。附件与双版本正文一同发送，命令行也接受单独提供的 HTML。SMTP 信封包含密送地址，邮件头只包含公开的收件人和抄送。服务器确认整封提交后清除该版本草稿，后续编辑保留。提交状态不明或部分收件人遭拒时，界面给出反馈，草稿可重新编辑。
- **阅读**。Blitz 在当前窗格按邮件排版显示原文，支持 CID 内嵌图片、滚动、拖选复制与缩放。可在「更多邮件操作 → 阅读模式」切换原文、简版和文本。简版跟随桌面主题，支持查看内嵌大图。文本视图标明正文来自纯文本备选还是从 HTML 提取。在原文按 Ctrl+F 会转到简版查找，Enter 和 Shift+Enter 循环定位。在原文按 Ctrl++、Ctrl+- 或 Ctrl+0 可放大、缩小或恢复字号。HTTP(S) 链接交给默认浏览器，若域名存在歧义或目标含登录信息会先显示地址。mailto 链接打开撰写区。原文只加载内嵌图片数据，外部图片保持未加载。[正式阅读窗复验](../../docs/apps/mail/reader-verification.md) · [渲染样本与竞品测量](../../examples/mail-reader/parity/README.md)
- **发件人和图片隐私**。阅读菜单可核对 From、实际回复目标、接收端报告及正文直接引用的外部图片来源。已有发件地址与域名例外可在账户设置中查看和移除。首次使用前向收件管理员取得接收端签名标识、选择器和公钥。原文阅读器只显示已内嵌的图片，CLI 的 `--export-html` 始终生成离线 HTML。[接收端配置与本地复验](../../docs/apps/mail/sender-privacy.md)

首次启动可从「迁移邮件与联系人」导入以前的邮件和通讯录。已经配置账户时，从窗口左上角的应用菜单进入同一界面。

### 打印邮件和会话

在阅读窗的更多操作中选「打印邮件…」，或在会话标题栏点「打印会话…」。会话按回复顺序排列，每封从新页开始，同一封在收件箱和归档中的副本只排印一次。点击会话中的主题可读信，点击文件夹名称可直接打开该处的副本。

预览显示实际的 A4 分页。可以翻页、按宽度放大、另存为可搜索的 PDF，或打开系统打印对话框。三种操作使用同一份 PDF。信头、段落、引文、表格、链接地址及附件名按黑白版式排印，支持的 MIME 内嵌图片取自邮件本身，外链图片只显示替代文字。离线时需要缓存完整正文，在线时会补取缺少的原信。

开发环境已包含 WeasyPrint 和 Poppler。其他 Linux 运行环境需要支持 `--allowed-protocols` 的 WeasyPrint、Poppler 工具，以及提供 Print 接口的桌面门户。已在 GTK 系统对话框中验证「打印到文件」。[WeasyPrint 命令行](https://doc.courtbouillon.org/weasyprint/stable/api_reference.html#command-line-api) · [桌面打印接口](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Print.html)

### 在阅读窗处理报告、订阅和邀请

**送达报告与已读回执。** 打开部分退信后，可按收件人查看失败、延迟或已送达状态及 SMTP 诊断。点「报告原始字段」可核对服务器提供的内容。收到对方发来的阅读回执时，阅读窗会显示其报告的处置状态。原信若请求阅读回执，在接收账户打开后会显示回执目的地址和拟使用的发件身份。只有点「同意并发送回执」才会进入发件箱，离线可先排队。拒绝决定按接收账户、发件身份和请求保存，重开同一封可见原决定。单独打开外部 EML 可阅读请求提示。[送达报告格式](https://www.rfc-editor.org/rfc/rfc3464.html) · [阅读回执格式](https://www.rfc-editor.org/rfc/rfc8098.html)

**邮件列表。** 阅读窗显示邮件提供的 List-ID。「订阅选项」列出 List-Subscribe 和 List-Unsubscribe 中可用的网页和邮件地址。确认网页方式会打开系统浏览器，确认邮件方式会生成可编辑的指令草稿。选择「一键退订」需要单一 HTTPS 退订入口和通过验证、同时覆盖两个退订头的 DKIM 签名。确认后只向显示的地址提交一次，界面分别显示服务器接受、其他 HTTP 状态或结果不明。这里操作的是邮件发行方的成员订阅，「邮件菜单 → 邮箱管理 → 文件夹订阅」管理 IMAP 文件夹。[邮件列表命令](https://www.rfc-editor.org/rfc/rfc2369.html) · [一键退订](https://www.rfc-editor.org/rfc/rfc8058.html)

**会议邀请。** 阅读窗识别 `text/calendar` 及 `.ics` 附件，显示活动时间、地点和组织者。带时区的邀请并列显示本地时间和发送方的时间，起止时刻分别使用当时的偏移量。全天活动显示实际占用的日历日期，浮动时间保留原钟点。多项活动可翻页。「保存文件」保留整份原始 ICS，「用日历打开」将其交给默认日历。损坏的 ICS 仍可另存或交给系统应用。如果连 MIME 传输编码也无法解码，可保存原始编码数据。可在接手的日历应用中继续导入活动。[iCalendar 时间与时区](https://www.rfc-editor.org/rfc/rfc5545.html#section-3.3.5)

**Outlook 的 winmail.dat。** 阅读窗中点「Outlook 封装」解包。邮件自身的 MIME 纯文本直接可读；展开后分别列出普通附件、RTF 正文和会议元数据。可预览 PDF、另存普通附件或将完整的 `message.rtf` 交给系统应用打开。会议显示类名、主题、UTC 起止和地点。点「另存原始封装」可以保留整个文件，包括 OLE、嵌套 MAPI 对象和未解释的 Outlook 属性。封装截断或校验失败时仍可另存；若 MIME 传输编码损坏，则可保存带 `.encoded` 后缀的原始编码数据。仅缓存邮件头时先下载正文，再展开封装。[微软 TNEF 规范](https://learn.microsoft.com/en-us/openspecs/exchange_server_protocols/ms-oxtnef/c27c89ec-7f8b-48d3-9e27-dc7600d23854) · [RTF 压缩规范](https://learn.microsoft.com/en-us/openspecs/exchange_server_protocols/ms-oxrtfcp/)

### 答复邀请并保存到本地日历

从收件账户打开会议邀请。卡片列出获邀地址、组织者、原时区和本地时间。首次答复时填写目标日历名称，然后选择「参加」「暂定」或「拒绝」。GDS 将选择保存到本账户的本地日历，并向组织者发送 iTIP `REPLY`。若一个邀请同时列出本账户的多个地址，先在卡片中选择实际参加的身份。侧栏「本地日历」可查看保存的会议、所属日历及参与状态，关闭日程窗即可回到邮件。

改期邀请沿用原日历。客户端以 UID 及单次会议的 RECURRENCE-ID 区分事件，按 SEQUENCE 和 DTSTAMP 判断修订先后；旧版本或内容冲突会提示。同一版本重复选择相同答复只会引用已保存的结果。收到取消通知后点「应用会议取消」，保留上次已知的时间和地点并标为已取消。取消操作和单纯阅读均不会投递邮件。离线答复保存在发件箱，可在恢复后点「发送待投递回复」。结果未知时先在发件箱核对服务器状态。[iTIP 修订次序](https://www.rfc-editor.org/rfc/rfc5546.html#section-2.1.5) · [iMIP 邮件封装](https://www.rfc-editor.org/rfc/rfc6047.html#section-2.4)

只有从当前收件账户打开、含匹配 MIME 方法、组织者地址与唯一 From 地址相符，且能匹配本账户获邀身份的 REQUEST 或 CANCEL 才提供操作。省略 ATTENDEE 的取消通知可匹配已有事件。这里的地址比对不提供密码学身份验证。独立 EML、转交他人代办的邀请和不支持的范围更新仍可预览或保存原件。RSVP 保存在选定的本地日历。下面的服务器日历另行连接，双方不会自动复制会议邀请。

```sh
gds-mail headers --folder INBOX
gds-mail meetings show --folder INBOX --epoch 42 --uid 7
gds-mail meetings respond --folder INBOX --epoch 42 --uid 7 accept --calendar 工作
gds-mail meetings list
```

`--epoch` 对应 `headers` 返回的 `uid_validity`，`--event` 选择同一封信里的第几个活动（从 1 开始）。多身份加 `--identity`，仅加入发件箱加 `--queue-only`，待投递或已明确失败的回复可用 `meetings retry` 加相同的文件夹、代际和 UID 再试。独立回归可在仓库根目录运行。

```sh
nix develop --impure --expr 'import ./bin/mail/tests/desktop-shell.nix' -c \
  bash -c '"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/meetings.py target/native-mail/debug/gds-mail'
nix develop --impure --expr 'import ./bin/mail/tests/desktop-shell.nix' -c \
  bash -c '"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/desktop_open.py target/native-mail/debug/gds-mail --meetings'
```

### 在日程中连接 CalDAV 日历

从侧栏打开「本地日历」，选择「服务器日历 → 连接日历」。输入供自己识别的名称、服务商提供的具体日历集合 URL、用户名和密码。团队日历和个人日历可以分别连接。每个集合归属于当前收件账户，密码保存在桌面密钥环。使用 HTTPS；回环测试服务可用 HTTP。服务器可通过账户已配置的代理和证书信任设置连接。

打开一个日历可浏览未来 90 天的日程，也保留前一天供错过的提醒使用。「编辑本次日程」可调整开始时间、设置提前 0 至 10080 分钟的显示提醒，或确认取消选中的一次。对于有时区的日程，编辑框使用带 UTC 偏移的时间。对于全天日程，输入日期。服务器上的重复规则、原始单次标识和相邻日期保留。多人会议由组织者及邮件邀请流程处理；针对「本次及所有后续」的系列在此只读。遇到其他客户端已修改的版本，请先刷新核对，再提交自己的修改。[CalDAV 条件写入](https://www.rfc-editor.org/rfc/rfc4791.html#section-5.3.4) · [iCalendar 单次标识](https://www.rfc-editor.org/rfc/rfc5545.html#section-3.8.4.4)

收件工作区打开且在线时，日历约每五分钟同步一次，也可用「刷新」立即查看变更。失去写权限后仍可读，失去读权限时保留上次快照、暂停同步与提醒。恢复读权限后点击刷新，密码有变动时选「更新密码」。断开日历会移除本机缓存与凭据，服务器保留原记录。离线模式可阅览缓存。

到期时，在线客户端先核对服务器，避免为其他设备刚取消的日程提醒；暂时连不上时稍后重试。显式离线时按最近缓存提醒。相同发生时间的提醒跨窗口和重启最多提示一次，最长补发过去 24 小时。「设置 → 通知」中的提醒开关控制显示。桌面守护进程收到通用的日程提醒，具体名称只出现在应用内。退出所有邮件窗口后不运行后台提醒服务。[iCalendar 显示提醒](https://www.rfc-editor.org/rfc/rfc5545.html#section-3.6.6)

命令行入口为 `gds-mail meetings calendars --help`，可用 `list` 查看已连接集合，`events ID` 查阅缓存，`sync ID` 立即同步。`add` 和 `reconnect` 从标准输入读取密码。以下回归只使用临时用户目录与私有桌面会话，图形测试沿用上文的本地 GreenMail 夹具。

```sh
nix develop --impure --expr 'import ./bin/mail/tests/desktop-shell.nix' -c \
  python3 -B bin/mail/tests/caldav.py target/native-mail/debug/gds-mail
nix develop --impure --expr 'import ./bin/mail/tests/notification-shell.nix' -c \
  python3 -B bin/mail/tests/caldav_gui.py target/native-mail/debug/gds-mail
```

### 统一收件箱和已保存搜索

侧栏的「统一收件箱」按日期合并所有已启用账户的已缓存收件箱。每行显示账户、真实文件夹和发件人。点击后可在所属账户回复、移动或归档，顶部的「返回结果列表」会恢复原来的范围和页码。点击右上角的收信按钮会刷新当前范围。

在顶部输入关键词并按回车，或留空后按回车设置字段筛选。范围可以选当前文件夹、当前账户或全部已启用账户。发件人、收件人、主题、日期、未读和附件条件可以叠加。开始时间包含端点，截止时间排除端点；日期用 UTC 零点，带时间可指定时区。附件筛选只计普通 MIME 附件，只有头部且尚未确定附件状态的邮件会留待正文下载后再判定。书签按钮把条件和账户范围保存到侧栏。结果页会显示当前范围内只有邮件头的数量及上次同步时的缓存缺口。重新打开会按当前缓存重新计算结果，修改后可再次保存，也可以用旁边的移除按钮删除该查询。

点结果页的「搜索服务器」会把 IMAP `UID SEARCH` 的命中与缓存结果合并。选择账户或全部账户时会查询相应账户上可选的文件夹，包括未订阅的目录。关键词可匹配服务器索引的信头或正文，也可按发件人、收件人、主题、未读和发件时间筛选。中文查询使用 UTF-8，实际可搜的正文由服务器决定。附件条件只检查本地已解析的 MIME。结果按账户、文件夹、UIDVALIDITY 和 UID 去重，命中行标有「服务器命中」。搜索只下载摘要，点开时才按需取原文。[IMAP 搜索与 UID](https://www.rfc-editor.org/rfc/rfc3501.html#section-6.4.8)

每个文件夹默认取最新 200 个候选 UID 的摘要。「加载更多服务器结果」可逐步增加到每文件夹 2,000 个。仍超出时会显示省略数，可缩小范围继续检索。离线或服务器拒绝查询时保留本地结果，页面列明范围和失败的文件夹。离线时点收信，恢复连接后会用原条件再查。CLI 默认输出本地结果数组，加 `--server` 后输出含 `hits` 及 `server` 的 JSON 对象，`server.searched`、`failures` 和 `truncated` 记录实际查询范围、失败与截断。

数据默认保存在 `$XDG_DATA_HOME/gds-mail/`，典型路径是 `~/.local/share/gds-mail/`。收件缓存位于 `inbox.sqlite3`，草稿在独立的 `drafts/` 下。账户密码不参与缓存或草稿的标识。

```sh
bin/mail/run.sh path/to/message.eml
bin/mail/run.sh --offline
bin/mail/run.sh search 报销
bin/mail/run.sh search 报销 --folder INBOX --rebuild
bin/mail/run.sh unified
bin/mail/run.sh search --all-accounts --recipient finance --unread --has-attachment
bin/mail/run.sh search 报销 --since 2026-11-01 --before 2026-12-01
bin/mail/run.sh search 报销 --server --folder INBOX --server-limit 500
bin/mail/run.sh search 报销 --server --cached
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

## 用 POP3 收取到本地归档

在「账户 → POP3 账户」中添加接收来源，只需 POP3 主机、端口、用户名和密码。默认使用端口 995 的 TLS；支持 STLS 的服务器也可从端口 110 升级。两种方式均校验证书和主机名，升级失败就结束连接。明文选项仅供本机回环测试。每个来源的密码单独存入桌面密钥环，可在「编辑设置」中更换。更换服务器或登录名时添加独立来源，原账户的下载记录和归档继续保留。[POP 隐式 TLS](https://www.rfc-editor.org/rfc/rfc8314.html#section-3.1)

点「下载邮件」将服务器列出的未归档邮件写入该来源的本地文件夹，优先选择编号较大的邮件。默认每次 50 封，可设为 1 至 1000；再次点击会继续下载其余邮件。「打开本地归档文件夹」可阅读原文，也可使用现有 EML 或 mbox 导出。重复收取按来源和 UIDL 去重。服务器须提供稳定、可区分的 UIDL。[POP3 UIDL](https://www.rfc-editor.org/rfc/rfc1939.html#page-12)

保留天数留空表示永久保留服务器副本；设为 7 表示每封邮件在本地归档满七天后才有资格删除；设为 0 表示归档后即可列入预览。下载操作会保留服务器副本。点「预览服务器删除范围」核对数量、主题、UIDL 和字节数，再确认删除。新到的邮件不会加入已有预览，修改保留策略后需要重新预览。服务器的最终确认中断时重新预览可核对当前状态。删除服务器副本或移除 POP3 账户后，本地原件仍可阅读。[POP3 更新状态与 QUIT](https://www.rfc-editor.org/rfc/rfc1939.html#section-6)

命令行使用 `pop3 add` 返回的来源 UUID。下面的 `POP3_PASSWORD_FILE` 指向已有的密码输入文件，`SOURCE` 与 `TOKEN` 分别替换为来源和预览的 UUID。

```sh
bin/mail/run.sh pop3 add --name 旧邮箱 --host pop.example.org --user reader@example.org \
  --window 50 --keep-days 7 < "$POP3_PASSWORD_FILE"
bin/mail/run.sh pop3 list
bin/mail/run.sh pop3 sync "$SOURCE"
bin/mail/run.sh pop3 preview "$SOURCE"
bin/mail/run.sh pop3 apply "$SOURCE" --token "$TOKEN"
bin/mail/run.sh pop3 configure "$SOURCE" --keep-forever
```

## 文件夹与邮件整理

列表标题的选择按钮进入多选模式。按 Ctrl 点击可增减单封，按 Shift 点击可选中两个位置之间当前可见的邮件，在列表行上按 Ctrl+A 可选中本页筛选结果。标题的更多按钮可批量设为已读、未读、加星、移动、复制、归档、标为垃圾或移到回收站。阅读区的更多菜单提供相同的单封操作。离线修改会保留到下次收信。打开「邮箱操作记录」可核对每个原始 UID，以及失败、冲突和未取得明确回执的操作；已确定失败的项目可以单独重试。

从「邮件菜单 → 邮箱管理 → 管理文件夹」可以新建文件夹、重命名当前文件夹，及指定本账户的归档、垃圾邮件和回收站。默认采用服务器声明的特殊用途，服务器没有给出唯一文件夹时可手动选择。在垃圾文件夹选中误判的邮件，使用「不是垃圾邮件 · 纠正分类」回到已确认的来源文件夹。来源未知时移回收件箱。客户端曾移入回收站的邮件可根据已确认的来源恢复到原文件夹。若是其他客户端移入且没有来源记录，可选择目标文件夹移回。

回收站内可以永久删除选中邮件，也可在「管理文件夹」选择清空。清空需要联网读取当前回收站的全部 UID；确认框会列出账户、文件夹和固定的邮件数量，之后到达的邮件会保留。回收站保留期限由服务器决定。逐封永久删除需要服务器支持 UIDPLUS 或 IMAP4rev2 的按 UID 清除。

### 为邮件添加标签或更改颜色

在 IMAP 文件夹中，打开单封邮件的更多菜单，选择「整理邮件」中的「标签」。批量操作时，先在列表标题处点「选择邮件」，选好邮件后打开「整理邮件」。标签窗口列出每个已有标签在选中邮件中的数量。点已有标签可带入它的名称、范围和颜色，也可以输入新名称。选好后点「应用标签」或「移除标签」。一封邮件可带多个标签，列表、阅读窗及统一收件箱会在同一行或同一封原信中显示它们。

| 保存范围 | 行为与适用条件 |
| --- | --- |
| 仅此设备 | 标签与本机缓存中的邮件关联，可以离线添加或移除。 |
| IMAP 关键字 | 作用于当前文件夹中的这封邮件。可写文件夹声明 `PERMANENTFLAGS` 的 `\*` 时可创建新关键字，声明固定名单时可写入其中列出的关键字。名称须为单个 IMAP ASCII 原子，匹配时忽略大小写。 |
| Gmail 标签 | 服务器声明 `X-GM-EXT-1` 且文件夹可写时，可同步多个用户标签，支持中文和空格。客户端用 `X-GM-MSGID` 关联同账户中同一封信的不同文件夹记录，用 `X-GM-LABELS` 读写标签。这里编辑的是用户标签，Gmail 系统标签由服务商管理。 |

「本机颜色」有灰、红、橙、黄、绿、蓝、紫七种。要改已有标签的颜色，选中一封已带该标签的邮件，点已有标签，选新颜色并点「应用标签」。同一收信账户中、同一保存范围和名称的标签都会采用新颜色。颜色只存在这台设备，其他客户端可以看到服务器标签的名称。

选择服务器范围后，若文件夹只读或不支持该标签，客户端会在本机保留，并在阅读窗标明「仅此设备」。离线时可先按该文件夹上次同步的能力编辑，等待同步的远端变更以省略号标出。重连后重新核对文件夹代次和服务器能力。名称、颜色和待同步操作按收信账户隔离。写入服务器沿用该账户的 IMAP 连接与凭据，本地标签和颜色操作可离线完成。Gmail 扩展也使用上述 IMAP 凭据。[IMAP 文件夹状态](https://www.rfc-editor.org/rfc/rfc9051.html#section-6.3.2) · [Gmail IMAP 扩展](https://developers.google.com/workspace/gmail/imap/imap-extensions)

下面的 `42` 和 `7,11` 分别替换为 `gds-mail headers --folder INBOX` 返回的 `uid_validity` 和实际 UID。多账户时可在各命令的 `actions` 前加 `--account <UUID>`。用 `--queue` 先记录远端操作，随后在同一账户运行 `actions flush`。

```sh
gds-mail actions labels --folder INBOX --epoch 42 --uid 7,11
gds-mail actions label --folder INBOX --epoch 42 --uid 7,11 --scope local --name 回访 --color purple
gds-mail actions label --folder INBOX --epoch 42 --uid 7 --scope keyword --name Project --color green --queue
gds-mail actions flush
gds-mail actions label --folder INBOX --epoch 42 --uid 7 --scope keyword --name Project --remove
```

### 训练本地垃圾邮件过滤

先在「管理文件夹」确认当前 IMAP 账户的垃圾文件夹，再从「邮件菜单 → 邮箱管理 → 垃圾邮件过滤」开启自动隔离。默认关闭。列表或阅读器里的「标为垃圾邮件」会训练并隔离选中邮件。「不是垃圾邮件 · 纠正分类」会替换旧判定，在垃圾文件夹内还会恢复原信。两种训练均按账户保存，手工操作可离线排队。

过滤器检查首次同步之后新到收件箱的邮件。它只读信头，按确切的 From 邮箱和主题中的词或中日韩相邻字组合计算训练票数。相同样本重复标记只算一次，自动分类不会成为训练样本。明确允许的发件地址优先于学习结果。地址匹配区分邮箱本地部分的大小写，域名忽略大小写；它匹配的是邮件声明的 From。用户已有的移动规则优先，隔离动作会在重放前重新核对学习判定和白名单。

移动前会保存完整 MIME 和附件。30 天内可在「垃圾邮件过滤」点「找回到本地文件夹」取回独立副本，即使服务器已删除原信。已确认的隔离移动从服务器确认时间起算；期满后的同步或查看清单会清理本机恢复副本。服务器垃圾文件夹和用户已找回的本地邮件按各自的保留设置处理。如果下载原文失败，原信留在服务器原位置，修复问题后可从邮箱操作记录重试。

```bash
bin/mail/run.sh junk status
bin/mail/run.sh junk enable
bin/mail/run.sh junk allow payroll@example.test
bin/mail/run.sh junk train good --folder Quarantine --epoch "$EPOCH" --uid "$UID_NUMBER"
bin/mail/run.sh junk recover "$ACTION_ID" --folder "找回的邮件"
```

### 本地收信规则

从「邮件菜单 → 邮箱管理 → 收信规则」打开规则列表。规则按账号保存，可新增、编辑、上下移动、停用或删除。发件人、收件人（To 和 Cc）、主题均按解码后的文字进行不区分大小写的包含匹配。多个已填条件可选「符合全部」或「符合任一」。每条规则可以添加一个本机标签，或将邮件移动到指定 IMAP 文件夹。标签后可以继续或停止。移动是该封邮件的最后一项规则。先标签再移动时，请把标签规则放在前面。

在 IMAP 收件箱建好首次同步基线后，前台刷新与后台收取都会处理新到的 UID，包括离线期间超过一页的积压邮件。首次收取、文件夹 UIDVALIDITY 更换和翻阅旧页时，将已存在的邮件交给手动预览。手动预览以当前文件夹已缓存的邮件头为范围，可离线查看每封信的主题、动作和既有执行记录。确认只处理这份预览中的邮件。规则或文件夹代际已变时须重新预览。预览有效期为七天。

```sh
gds-mail rules save --name '账单分类' --subject '账单' --tag '财务'
gds-mail rules save --name '账单归档' --sender 'billing@' --subject '账单' --move-to 'Invoices'
gds-mail rules list
gds-mail rules position RULE_ID 1
gds-mail rules preview --folder INBOX
gds-mail rules apply PREVIEW_ID --queue
gds-mail rules history
```

本机标签立即生效。离线确认的移动进入账号的持久 IMAP 队列，下次连接时发送。执行记录区分新邮件和手动运行，并显示排队、成功、失败或确认状态未知。接收检查点、动作和执行记录在同一数据库事务中保存。相同规则对同一本地邮件身份执行过的同一动作会被跳过，服务器确认的移动和副本沿用稳定身份。服务器未确认的移动可在操作记录中核查。此入口面向 IMAP 文件夹。POP3 导入及独立本地归档未接入规则。

### 服务器收信规则（Sieve）

从「邮件菜单 → 邮箱管理 → 服务器收信规则（Sieve）」打开连接设置。默认建议使用当前 IMAP 主机的 4190 端口。核对服务器、端口和连接方式后，点「使用本账户登录并连接」。客户端复用当前收信账户的登录方式和网络设置。密码账户需要服务器声明 SASL PLAIN，委托登录需要 XOAUTH2 和服务商接受该令牌。支持强制 STARTTLS 与直接 TLS，均校验证书及主机名。明文连接仅允许回环地址。打开连接设置和 CLI 的 `sieve configure` 只读取或记录地址。

连上后可查看活动脚本、服务器实现、协议版本及 Sieve 扩展。选择已有脚本或「新建脚本」可打开编辑器，支持 UTF-8 文本，容量上限为 1 MiB。「检查语法」使用服务器的 CHECKSCRIPT，编辑与启用需要服务器声明 ManageSieve 1.x。服务器会指出错误行，原文可继续修改。「检查并启用」先校验，再将改过的内容存为新版本并启用。服务器按活动脚本处理之后投递的新邮件，邮件应用可关闭。[ManageSieve RFC 5804](https://www.rfc-editor.org/rfc/rfc5804.html) · [Sieve RFC 5228](https://www.rfc-editor.org/rfc/rfc5228.html)

每次切换前，客户端会给旧活动源保存一份本机回退副本，按收信账户与 ManageSieve 端点分别记录。「回退到前一规则」会恢复上一个活动脚本或最初的无活动状态。如果旧脚本被其他编辑器改写或移除，客户端会以上一份源新建恢复版本。遇到其他编辑器修改了活动版本，会要求重载。协议没有跨客户端的比较并交换操作，客户端会在切换前复核名称与 SHA-256，切换后再次核对结果。服务器保留的非活动版本仍可从清单打开。

```sh
gds-mail sieve configure sieve.example.org --port 4190 --security starttls
gds-mail sieve list
gds-mail sieve check ./orders.sieve
expected=$(gds-mail sieve list | jq -r .token)
gds-mail sieve publish ./orders.sieve --name '订单' --expected "$expected"
expected=$(gds-mail sieve list | jq -r .token)
gds-mail sieve rollback --expected "$expected"
```

在仓库根目录运行以下回归会启动临时的非特权 Dovecot 2.3 与 Pigeonhole。它用独立 IMAP 核对经 LMTP 投递的邮件、错误脚本后的继续分拣及版本回退。程序路径可换成自己的构建产物。

```sh
nix develop --impure --expr 'import ./bin/mail/tests/sieve-shell.nix' -c \
  python3 -B bin/mail/tests/sieve_rules.py target/native-mail/debug/gds-mail
```

### 稍后阅读与跟进提醒

在阅读窗的更多操作中选择「设置邮件提醒」，填写唤回时间。「稍后阅读」会暂时在文件夹列表与统一收件箱中收起邮件，到期后重新显示。期间仍可通过搜索或侧栏「邮件提醒」打开原信。「跟进」会保留邮件的正常显示，收件箱同步到引用这封邮件的新回复时自动结束。没有可用 Message-ID 的跟进可以手工完成。设置前已有的回复和后来翻出的旧邮件不会提前结束跟进。

侧栏「邮件提醒」可以查看原文件夹和到期时间，打开原信、改期或完成。确认的 IMAP 移动会迁移提醒的位置，并保留原文件夹记录。远端删除同步到本机，或文件夹代际更换后，对应提醒会清除。其他窗口已改期或完成的提醒需要重新打开清单才能编辑。

提醒保存在本机。客户端处于运行状态时领取到期通知，唤醒或再次启动后会补查错过的时刻。多个客户端进程共享数据库时，每个到期版本最多被领取一次。普通清单刷新会消除新回复对应的跟进，并将到期通知留给通知处理程序。

```sh
gds-mail reminders set later --folder INBOX --epoch 7 --uid 42 --at '2027-01-08 09:30'
gds-mail reminders list
gds-mail reminders set follow-up --folder INBOX --epoch 7 --uid 42 --at '2027-01-09T09:30:00+08:00' --if-revision REVISION
gds-mail reminders dismiss REVISION
```

## 用服务器草稿在两台设备间继续写信

打开侧栏「草稿」。客户端先保存在本机，停止输入约三秒、返回草稿列表或恢复联网时同步。也可以点「同步服务器草稿」读取另一设备刚保存的版本。应用识别唯一的 IMAP `\Drafts` 特殊文件夹。如果服务器没有标明、存在多个候选，或你想使用其他文件夹，请在「管理文件夹」中指定该账户的「草稿」目的地。离线时仍可编辑正文、富文本、抄送、密送以及附件。

列表里的「比较版本」可查看本机和服务器内容。两台设备各自改动时，可以保留本机、选择一份服务器版本，或将各版本分别存成独立草稿。服务器已删除而另一台设备上仍有未同步更改时，可保留本机稿或接受删除。关闭比较框或从编辑器返回列表会保留草稿。只有确认「丢弃草稿」或 SMTP 接受对应的待发快照后，才会清理对应服务器副本。确认状态不明期间可以重新同步。

GDS 草稿使用标准 MIME 正文、CID 图片和附件，另附编辑器元数据，供另一台设备恢复精确格式。第三方草稿可导入普通正文、可识别的 HTML 样式和 MIME 附件。导入的发件地址只有匹配本账户已配置的发件身份才可直接发送。其他客户端若在另一个文件夹或没有稳定标识的消息上重新建稿，可能出现独立草稿。服务器版本按文件夹、UIDVALIDITY 和 UID 核对，支持 UIDPLUS 时仅定向清除确认过的 UID，其他服务器只设置删除标记。实际投递的邮件保留收件人正文和附件，草稿专用数据仅用于服务器草稿夹。[特殊文件夹](https://www.rfc-editor.org/rfc/rfc6154.html) · [按 UID 清除](https://www.rfc-editor.org/rfc/rfc4315.html)

```sh
gds-mail folders
gds-mail actions map drafts 'Working Drafts'
gds-mail server-drafts sync
gds-mail server-drafts list
gds-mail server-drafts show "$draft_id"
gds-mail server-drafts resolve "$draft_id" both --if-match "$comparison_tag"
gds-mail server-drafts sync
```

`show` 在存在冲突时输出 `comparison_tag`。`--if-match` 会在内容或服务器版本发生变化时保留现状。普通草稿的本地保存、发送及确认丢弃命令见 `gds-mail server-drafts --help`。

## 撰写富文本和插图

在「写信 → 格式」中，选中文字可设为粗体或斜体，选择若干行可切换项目符号或编号。在已有链接内放置光标点「编辑链接」可以更换显示文字和地址，或移除链接。目的地支持 HTTP、HTTPS 和 mailto。正文仍使用原生文字输入和输入法，「格式预览」展示排版及图片。

展开格式工具后按 Ctrl+V，或点「粘贴格式化内容」，可从系统剪贴板导入网页文字、强调、列表和链接。仅将直接声明的粗体与斜体转为编辑器格式，其余样式、脚本、表单及本机链接会被过滤，外图只保留替代文字。点「插入内嵌图片」选取本地 PNG、JPEG、GIF 或 WebP，每张最多 4 MiB、约 840 万像素，任一边最长 8192 像素。正文用方括号中的文件名标出图片位置，预览显示实际图片；图片行可替换或移除。草稿保存图片原始字节，移动源文件后可继续编辑和投递。

收件方的纯文本版本包含可读列表、图像替代文字和链接目的地。HTML 版本将正文与 CID 图像放在同一个 multipart/related 中，普通附件另外保存在 multipart/mixed 中。发件箱冻结整封 MIME，重试沿用当时保存的图片及文字。[MIME 备选正文](https://www.rfc-editor.org/rfc/rfc2046.html#section-5.1.4) · [相关 MIME 部分](https://www.rfc-editor.org/rfc/rfc2387.html) · [Content-ID 链接](https://www.rfc-editor.org/rfc/rfc2392.html)

## 大附件与 Nextcloud 云链接

在「写信 → 更多草稿操作 → 云附件」填入自己的 Nextcloud 服务网址、用户 ID 和 Nextcloud 应用密码。应用密码存入系统密钥环，由该邮件账户单独使用。服务须使用 HTTPS，本机回环测试也可使用 HTTP。授权多个服务后可选择本次上传的服务。

选择将来的到期日，再选择本地文件。默认的只读链接可由任何持有人打开；要限制访问，请先填写访问密码，通过其他渠道交给收件人。上传前检查文件、访问范围和到期日，点「上传或重试」可查看已上传字节数或取消。Nextcloud 开启联邦共享时，核对结果会注明接收方可以将只读链接添加到其他 Nextcloud 账户。文件上限由所选服务、反向代理和剩余配额决定。上传过程中需保留所选文件，重试从文件开头重新上传，完成后可移走本地原件。

新建、重试和定时投递都会在联系 SMTP 前从 Nextcloud 核对共享 ID、远端文件 ID、ETag、大小、权限和到期日，并从收件人一侧验证只读访问。受密码保护的共享以密钥环里的原访问密码核对，更换密码后会拦截投递。未上传、无法核对或权限变更时，草稿或待发记录保留。邮件正文携带链接，富文本邮件会同时写入纯文本与 HTML 版本，访问密码和文件内容不会进入该链接邮件。仅同步了 IMAP 草稿的其他设备要回到原设备发送，或移除引用并重新选择、授权文件。

「从草稿移除」保留既有共享。如要阻止后续访问，在云附件中点「撤销链接」；已发送的链接可在「显示或隐藏其他云附件」中找到。撤销经过 Nextcloud 确认，服务端私人文件保留；收件人已保存的副本仍由收件人持有。CLI 的相同操作见 `gds-mail cloud --help`，应用密码及访问密码均通过标准输入提供。服务接口见 [Nextcloud WebDAV](https://docs.nextcloud.com/server/stable/developer_manual/client_apis/WebDAV/basic.html) 和 [Nextcloud OCS Share API](https://docs.nextcloud.com/server/stable/developer_manual/client_apis/OCS/ocs-share-api.html)。

以下夹具各自创建本机 Nextcloud 34、SQLite、GreenMail 和私有密钥环。第二项另启无屏幕 Sway、独立会话总线和测试文件选择器。使用已构建的正式二进制运行：

```sh
nix develop --impure --expr 'import ./bin/mail/tests/cloud-shell.nix' -c \
  bash -c '"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/cloud_files.py target/native-mail/debug/gds-mail'
nix develop --impure --expr 'import ./bin/mail/tests/cloud-shell.nix' -c \
  bash -c '"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/cloud_files_gui.py target/native-mail/debug/gds-mail'
```

## 拼写检查与写信模板

写信窗口工具栏中的「拼写检查」用本机 Enchant 2 检查当前正文。在「词典语言」中选择已安装的语言，逐处查看上下文和建议，也可输入自己的替换词。点「替换这处」只修改当前一处。「加入个人词典」和「始终忽略此词」按语言保存在本机，可在「个人词典」中移除。默认跳过以 `>` 开头的引用、行内反引号代码、缩进和围栏代码块。需要一并校对时可以分别关闭这两个选项。如果缺少系统词典，可关闭提示继续写信，安装 Enchant 2 和所需的语言词典后再点「重新检查」。

在写信或回复窗口点「模板与片段」。可把正文选区保存为模板，或新建空白模板。在模板中使用 `{{称呼}}`、`{{项目}}` 等命名占位符，插入前可填写并预览，同名位置会一起替换。留空的占位符可以继续在草稿中编辑。插入覆盖当前选区，Ctrl+Z 撤销，Ctrl+Shift+Z 重做。库按账户保存，模板更名或删除后，已有草稿仍保留插入时的文字。

## 安装和授权本地邮件扩展

从应用菜单打开「邮件扩展」，选择或粘贴本地 JSON 文件，预览名称、版本、动作和申请的权限，再点「安装此版本」。新安装的扩展默认为停用，读信头和发信两个授权分别管理。运行时，打开一封信的「更多 → 使用邮件扩展」。窗口绑定打开时的账户和邮件。也可以从主菜单运行使用固定收件地址、不依赖所选邮件的动作。

接口版本 1 提供两种声明式操作。[通信回执示例](examples/extensions/correspondence.json)可直接导入。

| 操作 | 所需权限 | 用户可见行为 |
| --- | --- | --- |
| `read-headers` | 读所选信头 | 按声明的 `fields` 在本地显示 `from`、`subject`、`message-id` 中选取的字段 |
| `send-template` | 确认后发送 | 固定地址、主题、纯文本正文在窗口预览，点「确认并发送」后经当前账户发件箱投递 |
| `send-template`，`to` 为 `sender` | 两项权限 | 从所选邮件的唯一发件地址填写收件人，显示完整预览后确认 |

清单包含 `api_version`、稳定的 `id`、`name`、`version` 和 `actions` 数组。应用保存审核时的文件快照；重新安装内容有变化的版本会停用并重置两项授权。未来接口版本会显示「接口版本不兼容」且无法启用。还原本机资料时会保留扩展清单，所有扩展需要重新启用和授权。撤销权限会使旧窗口已经打开的操作确认失效。已确认入队的邮件仍可在发件箱中检查。停用扩展后，普通收发继续工作。唯一可读取的信件信息是用户所选邮件的三个信头；扩展接口不提供读取正文、附件、账户口令或执行外部程序的能力。

在隔离 Sway、D-Bus 和本机 GreenMail 中可复跑安装、撤权、升级以及正常收发：

```sh
nix develop --impure --expr 'import ./bin/mail/tests/accessibility-shell.nix' -c sh -c 'export TMPDIR=/tmp; exec "$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/extensions_gui.py target/native-mail/debug/gds-mail'
```

## OpenPGP 密钥、签名和加密

写信时点发送按钮旁的盾牌「签名与加密」，从「邮件保护」选择 OpenPGP 的签名、加密或两者，再打开「OpenPGP 密钥」。在当前账户生成受口令保护的身份密钥，或恢复自己已有的加密备份。选中密钥、填写发件地址，点「绑定为我的发件身份」。与联系人通过其他渠道核对完整指纹，再导入其公钥并授权给对应地址。可导出公钥、移除联系人信任或确认吊销自己生成的密钥。吊销后应向联系人分发更新的公钥，收件人导入更新后才能识别吊销。GnuPG 工作进程使用账户专属密钥环并关闭自动取钥。[OpenPGP/MIME 标准](https://www.rfc-editor.org/rfc/rfc3156.html) · [GnuPG 密钥管理](https://www.gnupg.org/documentation/manuals/gnupg/OpenPGP-Key-Management.html)

签名覆盖正文、附件及其 MIME 内容头。主题和投递地址可见。加密要求发件人和全部收件人（含抄送、密送）都有可用绑定，队列和已发送副本均保留封装后的邮件。写信时输入的本地草稿可以含明文；选择保护后此草稿暂停服务器同步，更早已上传的版本仍按服务器保留策略处理。普通资料备份可含本地草稿；私钥另用「保存加密的私钥备份」导出。恢复私钥后重新核对并绑定地址。

阅读密件时点「解密或验签」，在窗口中查看正文并按需另存附件。解密后的内容不进入收件缓存、检索索引或网页引擎。默认显示一分钟，点击时限可改为五分钟或离开邮件时清除。也可立即清除。签名有效时会核对原信 From 与绑定，界面区分未导入公钥、未授权身份、已过期、已吊销和签名不符。命令行可用 `gds-mail protection --help` 管理密钥或验签，只有显式传入 `--save-content 文件` 才会把 MIME 明文写入所选文件。

从仓库根目录可在隔离环境运行独立 NeoMutt/GPGME 的双向 SMTP/IMAP 回归与正式窗口验收：

```sh
nix develop --impure --expr 'import ./bin/mail/tests/openpgp-shell.nix' -c python3 -B bin/mail/tests/openpgp.py target/native-mail/debug/gds-mail
nix develop --impure --expr 'import ./bin/mail/tests/openpgp-shell.nix' -c sh -c 'export TMPDIR=/tmp; exec "$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/openpgp_gui.py target/native-mail/debug/gds-mail'
```

## S/MIME 证书、签名和加密

写信时点发送按钮旁的盾牌「签名与加密」，在「邮件保护」选择 S/MIME 签名、加密或两者，并从旁边的「S/MIME 证书」管理当前账户的证书。导入个人 PKCS#12 身份后，可以选择某个地址使用的签名证书和加密证书。为联系人导入带邮箱地址的证书后，可指定向该地址加密时使用哪一张。发送密件时，每位收件人和发件人自己都需要合适的证书，以便发件人将来读取已发送副本。

组织发证支持 PKCS#10。点击「向组织申请证书」，填写邮箱地址，把生成的公开申请交给组织。收到签发件时选「导入已签发或续签的证书」。更新签名和加密两项选择后，新的邮件使用新证书，旧私钥保留用于历史邮件。组织根证书需要单独导入并核对 SHA-256 指纹；PKCS#12 或来信附带的证书链不会自动取得根信任。可导入组织中间 CA、导入颁发者签发的 CRL 或停止信任某个根。证书链和 CRL 均在本机核验，产品不会自动联系组织的 OCSP 或 CRL 服务。

阅读器根据签名内容、当前证书有效期、受信证书链、证书用途及发件地址给出结果。密码学签名有效但所属根未获信任、证书过期、已有 CRL 确认吊销、正文被改动和发件地址不符均分别显示。收到加密邮件后，点「解密或验签」才读取私钥和显示明文。新建密件使用 AES-256-GCM，外层收发地址、主题与时间仍可见。支持分离及封装签名，也可读取常见的 CMS EnvelopedData。

账户证书库保存公证书、指纹和使用选择，私钥放在系统密钥环。需要备份私钥时，在证书详情选择「导出加密的 PKCS#12」，输入新的导出密码并选择新文件。整机邮件备份可以恢复公证书与选择，换设备后仍需导入原 PKCS#12 才能解历史邮件。CLI 提供相同的申请、导入、选择、撤销信任和导出操作，见 `gds-mail smime --help`。协议依据见 [S/MIME 消息规范 RFC 8551](https://www.rfc-editor.org/rfc/rfc8551) 与 [证书处理规范 RFC 8550](https://www.rfc-editor.org/rfc/rfc8550)。

```sh
nix develop --impure --expr 'import ./bin/mail/tests/desktop-shell.nix' -c \
  bash -c '"$GDS_MAIL_SMIME_PYTHON" -B bin/mail/tests/smime.py target/native-mail/debug/gds-mail'
nix develop --impure --expr 'import ./bin/mail/tests/smime-shell.nix' -c \
  bash -c '"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/smime_gui.py target/native-mail/debug/gds-mail'
```

## 发件箱与已发送副本

点击「发送」时会先在 `outbox/queue.sqlite3` 保存 MIME 原文、发件人及含密送的收件人信封。离线时可退出应用，联网打开账户或点击「收信」后继续处理。发件箱显示每个收件人的状态、回复码和各次提交或归档的记录。某些地址被永久拒绝时可以手动重试这些地址。重新连接会自动处理临时拒绝的地址。已被服务器接受的收件人不会收到重投。

选择「稍后发送」可留出 10 秒撤销时间，或指定本地日期和时间。夏令时跳过的时间不能预约，出现两次的时间会列出两个 UTC 偏移供选择。发件箱保存预约时的时区、偏移与绝对时间。等待时可点「撤销发送」回到原草稿，或点「立即发送」提前提交。应用关闭或离线时，预约保留到原发件账户下次在打开的客户端联网。队列详情可核对预约时间与实际提交时间。

命令行支持 `send --undo` 和 `send --send-at '<YYYY-MM-DD HH:MM>'`，也接受含偏移的 RFC 3339 时间，例如 `2030-11-03T01:30:00-05:00`。两种方式都返回发件项 UUID。`outbox cancel <UUID>` 撤销待提交的预约，`outbox send-now <UUID>` 立即提交。`outbox flush` 会遵守预约时间。

在「账户设置」中可以选择「核对服务器保存的副本」或「使用 IMAP 保存一份」，也可指定已发送文件夹。新建 Google OAuth 账户默认使用服务器保存，已有的显式选择会保留。普通 IMAP 账户尚未选择策略时，已接受邮件会显示待归档。文件夹优先使用这次提交已经记录的目标，其次是账户指定目录、已发送角色映射、服务器唯一的 `\Sent` 文件夹。环境变量 `GDS_MAIL_SENT_MODE` 和 `GDS_MAIL_SENT_FOLDER` 分别对应账户的 `sent_mode` 和 `sent_folder`。`server` 只核对副本，`append` 先查找精确的 Message-ID，缺失时补存同一份 MIME。[Google 已发送设置](https://support.google.com/mail/answer/78892) · [窗口与独立收件端回归](tests/sent_copies.py)

SMTP DATA 的最终回执或 IMAP APPEND 确认丢失时，打开该项并点「核对已发送邮箱」。找不到已发送副本会保持结果不明。查到服务商自动保存的副本后，会单独显示已通过副本核对，并保留缺少 SMTP 回执的事实。APPEND 中断后只查证，避免重复追加。

Google 账户的 SMTP 端口连不上时，打开「发件箱」，选中原邮件并点「通过 Gmail HTTPS 发送」。这个入口面向已登录的 Google 主发件地址，使用「核对服务器保存的副本」策略。客户端用现有授权提交发件箱保存的邮件，并记录 Gmail 返回的邮件 ID。Gmail 可能重写邮件头里的 Message-ID。选择 HTTPS 后，此项的再次投递由你手动触发。提交结果不明时，可点「核对已发送文件夹」，用服务器留存的邮件确认结果。[Gmail 官方发件接口](https://developers.google.com/workspace/gmail/api/reference/rest/v1/users.messages/send)

```sh
bin/mail/run.sh send --queue --to reader@example.org --subject 周报 --body-file report.txt --attach report.pdf
bin/mail/run.sh outbox list
bin/mail/run.sh outbox show <发件项UUID>
bin/mail/run.sh outbox flush
bin/mail/run.sh outbox retry <发件项UUID>
bin/mail/run.sh outbox archive <发件项UUID>
bin/mail/run.sh outbox check <发件项UUID>
bin/mail/run.sh outbox submit-gmail <发件项UUID>
bin/mail/run.sh outbox observe <发件项UUID>
```

`outbox observe` 适合检查发给自己的测试信。它只读统计**同一账户**收件箱及已发送文件夹中的匹配数。普通 IMAP 邮件按完整的 Message-ID 核对。Gmail 已确认接收且改写邮件头时，还可用提交回执中的 Gmail 邮件 ID 核对。没有匹配时返回 0，无法读取任一文件夹时报告错误。

后续功能与验收条件见[开发任务清单](../../docs/apps/mail/tasks.md)。

## 备份和恢复本机邮件资料

打开「邮件菜单 → 下载与存储 → 存储与修复」，点「保存备份」并选择新文件。备份包含全部本地文件夹及原始 MIME、已下载的 IMAP 邮件、POP3 收取记录、草稿及附件快照、发件箱及投递记录。联系人与 CardDAV 待同步改动、服务器草稿的比较版本、本地规则、ManageSieve 配置和本机已有的回退记录、标签、身份与签名、模板、拼写词典、隐私和工作区设置也随包保存。邮件和附件在文件中可直接读取，请选可信磁盘或加密卷。桌面密钥环、OAuth 令牌、环境变量和外部 CA 文件需要在目标设备单独配置。

点「查看备份」，客户端逐项核验 SHA-256 和 SQLite 完整性并显示格式版本、文件数与大小。确认「下次启动时恢复」后，关闭所有 GDS 邮件进程再启动。启动时会整体切换到准备好的资料，当前配置保存到界面显示的 `gds-mail-recovery/<恢复编号>/previous`。确认后到切换前仍可取消。若只需合并几个本地文件夹，请使用「本地文件夹」页的档案恢复入口。整套恢复需要为新资料和暂存文件预留磁盘空间。

密码账户需重新填写密码并启用，OAuth 账户需重新登录。POP3 重新填写密码，CardDAV 重新验证目录权限后才同步本机更改。ManageSieve 的线上脚本仍由服务器保存。恢复后待审查的 IMAP 操作保留在历史中，旧的删除预演和草稿冲突选择失效。发件箱中的每一条都暂停，包括已到期的计划、等待归档的副本和回执。请先检查每个收件人的结果、Message-ID、已发送文件夹和尝试记录，再按「我已核对，恢复此项」。启用邮箱或批量处理发件箱都不会释放其他项目。原有投递结果与结果不明时的核对规则继续生效。

```sh
gds-mail backup create ./本机邮件.gdsbackup
gds-mail backup inspect ./本机邮件.gdsbackup
gds-mail backup restore ./本机邮件.gdsbackup --confirm
gds-mail backup status
gds-mail backup activate
gds-mail outbox show <待发项目ID>
gds-mail outbox review-restored <待发项目ID> --confirm
```

`backup cancel` 可撤回等待重启的恢复。格式 2 使用带版本、大小和 SHA-256 的文件清单，也兼容格式 1 的校验清单。历史收件箱随恢复升级，旧单草稿 JSON 在首次打开对应账户时迁入多草稿库。专用回归使用临时 XDG 配置、独立 GNOME Keyring、GreenMail 和 Radicale，可在桌面测试环境运行。[备份恢复回归](./tests/backup.py)

```sh
nix develop --impure --expr 'import ./bin/mail/tests/desktop-shell.nix' -c \
  bash -c '"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/backup.py target/native-mail/debug/gds-mail'
```

## 本机存储、服务器配额与索引修复

「邮件菜单 → 下载与存储 → 存储与修复」展示本机所有账户的数据库和文件大小，包括收信缓存、本地档案、草稿和待发件，并显示磁盘剩余空间。联网时同时读取当前文件夹的 IMAP 配额。一个文件夹可能归属多个配额组，每组各项资源分别显示。STORAGE 的单位为 KiB。[IMAP 配额定义](https://www.rfc-editor.org/rfc/rfc9208.html#section-5.1)

```sh
gds-mail storage usage
gds-mail storage quota --folder INBOX
gds-mail storage check
gds-mail storage repair-index
```

「检查完整性」核对收信原文表、邮件头、成员引用和全文索引。「重建搜索索引」以本机原文和邮件头为来源，事务性替换搜索表，再分批填入可查询内容。草稿、待发附件及本地档案位于各自的数据库。源数据表损坏时会报错，可从已有备份恢复。磁盘已满时草稿窗口会显示保存失败，腾出空间后可点「重新保存」写入当前编辑。

收件箱第 8 版数据库为每个已缓存的远端位置保存稳定的本地邮件 ID。`headers` 输出中的 `local_id` 与邮件头 Message-ID 独立。经服务器确认的复制、移动和改名会保留同一封信的本地身份。旧版升级在同一事务内填写成员关系，并沿用历史操作中已确认的来源与目的 UID。服务器换代或新出现的邮件分配新身份，旧的原始 MIME 字节继续按原位保存。

## 自动收取与同步恢复

打开在线邮箱后，客户端会为每个已启用的 IMAP 账户检查收件箱。服务器支持 IDLE 时等待实时更新，每 25 分钟续订。其他服务器默认每 60 秒轮询。收到网络恢复或唤醒事件会提前补取。断线后重试间隔从 2 秒逐步增加，最长 5 分钟。首次建立收件箱基线和服务器更换 UIDVALIDITY 时，已有邮件只更新列表。普通未读到件按账户汇总，受关注会话沿用专门的提醒，静音对话不提醒。

从底栏右侧或邮件菜单打开「同步活动」可查看账户和文件夹的最近成功时间、当前进度以及下次重试时间。「暂停」只取消这一行的任务。修改失效凭据后，启用的任务从已提交的文件夹游标继续。也可选「立即重试」手工恢复指定目录。收件箱行可在服务器推送和定时检查之间切换。

```sh
gds-mail --account <账户UUID> sync preferences --push true --poll-seconds 120
gds-mail --account <账户UUID> sync watch --all
```

`sync watch` 每次状态变化输出一行 JSON。把状态中的 `key` 原样作为 `account`，可向标准输入逐行写入命令，例如 `{"command":"cancel","account":"<key>","folder":"Projects"}`。同样的地址可以执行 `retry` 或 `refresh`。`{"command":"reload"}` 重新读取账户资料与密钥环版本，`{"command":"wake"}` 立即检查在线任务，`{"command":"stop"}` 结束监听。

## 离线下载与缓存预算

打开「邮件菜单 → 下载与存储 → 离线下载」可设置当前文件夹或账户默认值。自动下载可只保留邮件头，也可按服务器收信日期预取最近若干天、最新一页或全部邮件。固定文件夹会跨过时间窗及预算，在刷新账户中的其他文件夹时一并更新。单封原始邮件有 8 MiB 下载上限。每个文件夹按服务器 UIDVALIDITY 保存已扫描范围。中断后再次同步会复用已写入的原始邮件，完成余下的下载。

正文与附件分开计量，完整 MIME 是清理单位。固定邮件优先保留；其余邮件先满足文件夹预算，再满足账户总预算。自动清理先核对远端文件夹代号和 UID，确认仍可重新下载后才删除本机原始邮件。邮件头、草稿与发件箱附件继续保留。查看设置可见当前用量，保存时可见超限与待核实的数量。

```sh
bin/mail/run.sh download set --days 30 --body-bytes 104857600 --attachment-bytes 268435456
bin/mail/run.sh download set --folder Archive --pin
bin/mail/run.sh download sync --folder Archive
bin/mail/run.sh download show --folder Archive
bin/mail/run.sh download clean
bin/mail/run.sh download inherit --folder Archive
```

## 本地文件夹和邮件迁移

### 从已有邮件软件导入

选择来源，核对预演中的原文件、目标和重复项，再点「确认导入」。Maildir 和 Thunderbird 需要选择目录，联系人需要选择文件。可以粘贴本机路径。中途停止后用相同来源和目标重新预演，已写入的邮件和联系人会在下一次预演中标明。结果列出单项失败原因，点击「查看本地文件夹」或「查看通讯录」可直接核对导入内容。

| 来源 | 导入内容与边界 |
| --- | --- |
| Maildir | 从 `cur`、`new` 读取完整邮件，支持嵌套及 Maildir++ 文件夹。可以指定本地目标名或已有目录的 UUID。同一目标中按原始字节去重，同一 Message-ID 的不同内容分别保留。 |
| Thunderbird 153.4.0esr | 选含 `prefs.js` 的配置目录。从本地文件夹及 IMAP 离线存储读取已下载的完整原文，账户与文件夹的目标路径在预演中可见。仅有 `.msf` 索引、部分下载及已删除记录会单独列出。可识别的 IMAP/SMTP 配置以停用状态导入，需在账户设置中填写凭据后启用。通讯录可在原程序导出为 vCard 或 CSV 后导入。 |
| vCard 3.0 / 4.0 | 读取姓名、UID 和多个邮箱地址。同名不同邮箱可以各自保留，地址或 UID 对应不同资料时列为冲突。群组、电话等未映射资料可在预演或报告中核对。 |
| UTF-8 CSV | 自动识别常见中英文及 Google、Outlook 表头。也可指定姓名列和多个邮箱列，界面中每行填写一个邮箱表头，列名里的逗号按原样填写。 |

命令行可独立于邮箱账户运行。预演与执行是两次读取，`apply` 依据当时的来源执行，结果以 JSON 输出。桌面窗口会在写入前检查先前预演的内容。

```sh
gds-mail migrate preview --format maildir --source "$HOME/Maildir" --prefix "旧邮件"
gds-mail migrate apply --format maildir --source "$HOME/Maildir" --prefix "旧邮件"
gds-mail migrate preview --format thunderbird --source "/path/to/profile"
gds-mail migrate preview --format vcard --source "/path/to/contacts.vcf"
gds-mail migrate preview --format csv --source "/path/to/contacts.csv" --name-column "姓名" --email-column "工作邮箱" --email-column "私人邮箱"
```

### EML、mbox 和本地档案

在侧栏打开「本地文件夹」，从页头下拉列表选择文件夹。点击邮件行就能阅读原信。新建文件夹和导入 EML 或 mbox 在页头，右上角的更多菜单可导出当前文件夹、备份或恢复本地档案。阅读服务器邮件时，在邮件操作菜单中选择「存入本地文件夹…」，再选目的文件夹。只有明确选择「将服务器原件移至回收站」才会移动远端邮件。客户端先提交本地原件，再执行或排队远端操作。清理下载缓存、远端删除和退出账号均不影响本地原件。

```sh
gds-mail archive create "项目档案"
gds-mail archive import <本地文件夹UUID> ./旧邮件/ ./合作项目.mbox
gds-mail archive list <本地文件夹UUID>
gds-mail archive export <本地文件夹UUID> ./项目原件/
gds-mail archive export <本地文件夹UUID> ./项目.mbox --mbox
gds-mail archive read <本地邮件UUID> > 原件.eml
gds-mail archive save <本地文件夹UUID> --folder INBOX --uid-validity <代次> --uid <UID>
gds-mail archive backup ./本地邮件.sqlite3
gds-mail archive restore ./本地邮件.sqlite3
```

EML 导入按原始字节的 SHA-256 在目的文件夹查重，同一 Message-ID 的不同内容会分别保留。导出 EML 使用稳定的邮件 UUID 命名，遇到已有同名文件会校验内容。结果列出重复来源和失败原因。取消后再次选择相同文件和目的地，已写出的 EML 可复用，mbox 导入和导出会从最近完整的一封继续。mbox 使用 mboxrd 行转义，保留 MIME 内的日期与附件。读取第三方标准分隔行，对声明 Content-Length 的变体会提示转为 mboxrd 或 EML。归档备份含所有本地文件夹、来源和完整 MIME。恢复先校验全部原件，再合并到当前档案。[mbox 格式说明](https://www.rfc-editor.org/rfc/rfc4155.html#section-2)

## 通讯录和收件人补全

在侧栏「资料库」或写信页中打开「通讯录」，可创建联系人、为同一人保存多个邮箱，以及选择具体地址组成地址组。输入姓名、地址片段或组名时，收件人、抄送和密送栏都提供候选。方向键可选择，回车确认。选中地址组后仍可逐项取消成员，再加入当前字段。

通讯录在当前邮箱窗口打开。宽窗使用页签，窄窗使用标题下的下拉菜单，可切换联系人、地址组和远程目录。从写信页进入时，点窗口左上角返回可继续编辑草稿。

手工保存的联系人和地址组在本机各账户间共享。最近收件人来自当前发件账户已确认投递的记录。隐藏建议只影响该账户，可在「已隐藏的建议」中恢复。

```sh
gds-mail contacts person --name "陈明" --email work@example.org --email home@example.org
gds-mail contacts list
gds-mail contacts group --name "项目组" --member <地址UUID> --member <地址UUID>
gds-mail contacts suggest "陈明"
gds-mail contacts hide --email work@example.org
gds-mail contacts unhide email:work@example.org
```

### 连接组织的 CardDAV 通讯录

在「通讯录 → 远程目录 → 连接 CardDAV 通讯录」填写目录名称、通讯录集合的 HTTPS 地址和登录凭据。公开目录可以留空用户名和密码。每个目录归当前邮件账户使用，密码由桌面密钥环保存。收件人、抄送和密送候选都显示来源名称。

可以离线编辑姓名、添加地址或删除联系人。联网启动、恢复在线以及在线期间每五分钟会同步一次，也可在目录内点「同步」。提交前校验服务器版本。两端编辑同一人，或对方删除本机正在编辑的联系人时，点开标有「两端都有改动」的记录可查看本机和服务器两个版本。保留本机姓名和地址时，会保留服务器上的电话及其他未编辑属性。若同一地址已被另一位联系人占用，原联系人的本机改动会另存一份。

如果服务器撤销写权限，仍会接收更改，待写内容保留在本机。如果撤销读权限，目录会暂停同步，已缓存地址仍可补全。恢复权限后点「重新验证权限」。移除目录前，需先同步或舍弃待写内容。

命令行使用同一目录缓存和冲突处理。添加目录时有用户名就从标准输入读取密码。可以用 `gds-mail contacts carddav --help` 查看编辑和冲突处理命令。

```sh
gds-mail contacts carddav list
gds-mail contacts carddav cards <目录ID>
gds-mail contacts carddav sync <目录ID>
```

协议互操作测试通过独立 HTTP 客户端与实际 Radicale 服务修改同一通讯录，可用仓库的桌面测试环境复现。[CardDAV 规范](https://www.rfc-editor.org/rfc/rfc6352.html) · [互操作测试](./tests/carddav.py)

```sh
nix develop --impure --expr 'import ./bin/mail/tests/desktop-shell.nix' -c \
  bash -c '"$GDS_MAIL_FIXTURE_PYTHON" -B bin/mail/tests/carddav.py target/native-mail/debug/gds-mail'
```

## 开发入口

Cargo 目标为 `gds-mail`，构建特性为 `mail`，Wayland 应用标识为 `io.github.GanDesktop.Mail`。进程内 Blitz 阅读器与应用使用同一份 Cargo.lock。兼容的 `mail-reader` example 共享实现，在没有账户时装入示例 EML。

| FSD 层 | 职责 |
| --- | --- |
| app | 命令行、窗口、应用生命周期 |
| pages/mailbox | 邮件选择、翻页、撰写交互以及阅读器事件 |
| widgets/message_body | 简版邮件和纯文本组件 |
| features | IMAP/SMTP、缓存同步、草稿保存、Blitz 阅读会话 |
| entities | 邮件、MIME 正文与收件箱存储模型 |
| shared | 应用数据路径、剪贴板、翻译 |

运行邮件应用的 Rust 测试，再用回环邮箱验证 SMTP–IMAP 往返。

```sh
nix develop --impure --expr 'import ./bin/mail/shell.nix' -c \
  cargo test --locked --bin gds-mail --features mail
examples/mail-reader/transport/local-demo.sh --check -- bin/mail/run.sh
# 与上面的回环验证一样，需要 Java 运行本机临时 GreenMail。
python3 bin/mail/tests/imap_folders.py target/debug/gds-mail
python3 bin/mail/tests/imap_actions.py target/debug/gds-mail
python3 bin/mail/tests/server_search.py target/debug/gds-mail
python3 bin/mail/tests/attachment_transfers.py
python3 bin/mail/tests/labels.py target/debug/gds-mail
python3 bin/mail/tests/local_archive.py target/debug/gds-mail
python3 bin/mail/tests/contacts.py target/debug/gds-mail
# 验证跨页固定、时间窗、断线保留、预算和中断后的增量续传。
python3 bin/mail/tests/download_policy.py target/debug/gds-mail
python3 bin/mail/tests/outbox.py target/debug/gds-mail
python3 bin/mail/tests/server_drafts.py target/debug/gds-mail
python3 bin/mail/tests/scheduled_send.py target/debug/gds-mail
python3 bin/mail/tests/plain_composition.py target/debug/gds-mail
python3 bin/mail/tests/sender_identities.py target/debug/gds-mail
# 同时需要 dbus-run-session、gdbus 和 gnome-keyring-daemon。使用独立临时会话和密钥环。
python3 bin/mail/tests/accounts.py target/debug/gds-mail
python3 bin/mail/tests/pop3.py target/debug/gds-mail
python3 bin/mail/tests/automatic_sync.py target/debug/gds-mail
python3 bin/mail/tests/storage.py target/debug/gds-mail
```

附件夹具将两个同名中文文件和一个空文件写入临时 GreenMail，通过回环代理记录实际 IMAP 分段读取。夹具核对两种编码的解码字节、未读标记和邮箱代号校验，并在服务器暂停响应时验证取消会立即关闭连接。[附件传输夹具](tests/attachment_transfers.py)

标签夹具先在真实 GreenMail 收件箱中写入 IMAP 关键字，用独立 IMAP 客户端读取和修改旗标，并核对待同步状态、颜色和统一列表的行数。随后用本机 IMAP 扩展模拟器覆盖受限关键字回落、Gmail 能力开关、中文多标签及远端移除。Gmail 分支尚未使用真实 Google 账户验收。[标签回归夹具](tests/labels.py)

在邮件开发环境可单独运行真实系统词典回归，覆盖 en_US、de_DE、引用与代码排除、词条持久化及正文变更后的替换位置。

```sh
nix develop --impure --expr 'import ./bin/mail/shell.nix' -c \
  cargo test --locked --bin gds-mail --features mail features::spelling -- --include-ignored
```

### 回执、邮件列表和满盘专用夹具

从仓库根目录进入邮件开发环境。以下命令在同一个 shell 中运行。`mail_test` 是 Cargo 生成的 Rust 测试程序，普通的 `target/debug/gds-mail` 用于启动客户端。

```sh
nix develop --impure --expr 'import ./bin/mail/shell.nix'
mail_test=$(cargo test --locked --features mail --bin gds-mail --no-run --message-format=json |
  "$GDS_MAIL_FIXTURE_PYTHON" -c '
import json, sys
rows = [json.loads(line) for line in sys.stdin]
print(next(r["executable"] for r in rows if r.get("executable") and r["target"]["name"] == "gds-mail" and r["profile"]["test"]))')
```

回执夹具使用开发环境提供的 Java、含 aiosmtpd 的 Python 和 GreenMail 2.1.15。打开或拒绝时统计 SMTP 连接，同意后从两个收件箱取回回执并校验 MIME。此版本 GreenMail 在空退信地址后的 RCPT 阶段返回 503，成功路径由本机 aiosmtpd 接受空信封并把相同 MIME 通过 IMAP 存入 GreenMail。

```sh
"$GDS_MAIL_FIXTURE_PYTHON" bin/mail/tests/receipts.py "$mail_test"
# 用恢复后的草稿向 GreenMail 的纯文本和 HTML 收件箱投递，并校验内嵌图和普通附件字节。
"$GDS_MAIL_FIXTURE_PYTHON" bin/mail/tests/rich_composition.py "$mail_test"
```

邮件列表夹具使用含 dkimpy 的 Python、OpenSSL 和 Bubblewrap。在隔离网络中提供 DNS 和 HTTPS，核对有效及被篡改的签名、是否收到请求、提交目标、表单内容及重定向处理。会议夹具生成一封含跨夏令时、全天、浮动时间和损坏附件的 EML，可在客户端打开后逐项核对。

```sh
"$GDS_MAIL_AUTH_PYTHON" bin/mail/tests/mailing_lists.py
calendar_fixture=$(mktemp -d)
python3 bin/mail/tests/calendar_invitation.py generate "$calendar_fixture"
bin/mail/run.sh "$calendar_fixture/planning.eml"
```

Outlook 封装夹具从 Apache POI 的固定版本取回公开样本及六份参考文件，下载时逐个校验 SHA-256。以下命令在仓库根目录的邮件开发环境中运行。用正式窗口打开生成的 `package.eml`、`meeting.eml` 和 `damaged.eml` 可复验阅读与导出。依次将 PDF、RTF、原始封装和截断封装存为夹具的 `exports/quick.pdf`、`exports/message.rtf`、`exports/original.dat` 和 `exports/damaged.dat` 后，运行 `python3 bin/mail/tests/tnef.py verify "$tnef_fixture"` 核对导出字节。另可用安装了 tnefparse 1.4.0 的 Python 运行 `tnef.py oracle "$tnef_fixture"`，独立读取生成的会议命名属性。[Apache POI 样本](https://github.com/apache/poi/tree/52401ba0d834014c098a60873f24022ee401df3f/test-data/hmef) · [上游许可证](https://github.com/apache/poi/blob/52401ba0d834014c098a60873f24022ee401df3f/legal/LICENSE)

```sh
tnef_fixture=$(mktemp -d)
python3 bin/mail/tests/tnef.py generate "$tnef_fixture"
GDS_MAIL_TNEF_SAMPLE="$tnef_fixture" cargo test --locked --features mail --bin gds-mail entities::message::tnef
```

满盘回归需要 Linux 用户命名空间和独立的小型 tmpfs。以下命令只在 Bubblewrap 的挂载命名空间内将临时目录挂成 6 MiB 的内存文件系统，触发真实 ENOSPC，检查已保存的草稿、附件、发件箱原文和搜索索引的恢复。

```sh
full_disk=$(mktemp -d)
bwrap --unshare-user --die-with-parent --ro-bind / / --dev /dev --proc /proc \
  --size 6291456 --tmpfs "$full_disk" --setenv GDS_MAIL_TEST_TMPFS "$full_disk" \
  --setenv TMPDIR "$full_disk" --setenv SQLITE_TMPDIR "$full_disk" \
  "$mail_test" --ignored --exact features::draft::tests::a_full_filesystem_preserves_confirmed_draft_and_queued_attachment
rmdir "$full_disk"
```
