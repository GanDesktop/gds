# GDS 桌面邮件客户端技术验证总结

GDS Mail 使用 Rust/zgui 构建桌面窗口，使用 IMAP、SMTP 和本地缓存完成收发，使用进程内 Blitz 阅读 HTML 原文。可以在一个仅监听回环地址的临时邮箱投递、阅读和回复邮件。原始设备上的竞品测量、当前阅读器复验、服务商登录与投递分别有独立记录。[试用临时邮箱](README.md) · [正式功能清单](../../docs/apps/mail/tasks.md) · [服务商互操作](../../docs/apps/mail/i18n/zh-CN/providers.md)

## 收到一封邮件后怎样选出正文

以带二维码和 PDF 发票的账单为例。一个 EML 文件保存整封邮件，邮件头记录发件人、主题等信息。正文可以由多个 MIME 部分组成，每个部分有自己的内容类型。下面是一种合法的组织方式。[MIME 媒体类型](https://www.rfc-editor.org/rfc/rfc2046.html) · [关联资源与根部分](https://www.rfc-editor.org/rfc/rfc2387.html)

```text
multipart/mixed                     正文和附件共同组成这封信
├── multipart/alternative           同一份账单有两种读法
│   ├── text/plain                  文字版金额和说明
│   └── multipart/related           图文版及其配套资源
│       ├── text/html               账单表格，引用 cid:payment-code
│       └── image/png               邮件内的二维码，对应同一个 Content-ID
└── application/pdf                 可单独保存的发票
```

解析时先选正文，跳过标为附件的部分。在 `alternative` 中按所需类型寻找发件人提供的版本。在 `related` 中按 `start` 指定的 Content-ID 找根部分，省略时取第一个子部分。随后只在对应的关联组里解析内嵌图片。这样即使 PDF 或其他附件也带文件名和内容，阅读器仍能选中真正的账单。[正文选择](../../bin/mail/src/entities/message.rs) · [内嵌图片解析](../../bin/mail/src/features/render/presentation/resources.rs)

| 阅读页签 | 用户实际读到的内容 |
| --- | --- |
| 原文 | Blitz 在应用进程内排版经过邮件展示规则处理的 HTML。纯文本邮件也能打开，换行和缩进经转义后保留。此处的「原文」指正文的原有排版，完整邮件头和 MIME 源码属于另一项功能。 |
| 简版 | zgui 按应用主题绘制标题、段落、表格、引用、代码、链接等结构。发件人只提供纯文本时使用文本视图。 |
| 文本 | 优先显示发件人提供的 `text/plain`，其中可能有专门写的摘要。只有 HTML 时才提取文字，并在界面标明来源。 |

会议邀请可以用 `text/calendar` 表达时间和参与者，嵌套邮件可以用 `message/rfc822` 携带另一封完整邮件。PDF、图片等也可以作为独立附件。签名和加密还为这些部分增加验证或解密步骤。这些类型由不同的客户端组件处理。会议应答、签名和加密、附件处理的实现与验收分别记录在正式客户端清单中。[阅读模式实现](../../bin/mail/src/widgets/message_body.rs) · [MIME 消息类型](https://www.rfc-editor.org/rfc/rfc2046.html#section-5.2) · [日历邮件规范](https://www.rfc-editor.org/rfc/rfc6047.html)

退信也是结构化邮件。投递报告能按收件人携带投递状态和诊断信息，客户端可以据此解释失败原因。另一个常见的兼容场景是 Outlook 的部分富文本邮件，排版和附件可能被封装在 TNEF 文件 `winmail.dat` 里，需要相应的解包器。这两类邮件分别使用投递报告和 TNEF 处理流程。[投递状态报告](https://www.rfc-editor.org/rfc/rfc3464.html) · [微软对 TNEF 的说明](https://learn.microsoft.com/en-us/exchange/mail-flow-best-practices/message-format-and-transmission)

## 原文如何在当前窗口显示

邮件内容先经过 MIME 解码和清洗。原文保留通过筛选的作者样式、媒体查询、表格和邮件内图片，Blitz 负责布局、滚动、命中测试与绘制。邮件原文使用浅色画布，作者指定的背景绘制在它之上。简版和文本由原生组件按桌面主题呈现。[文档准备](../../bin/mail/src/features/render/presentation.rs) · [Blitz 阅读器](../../bin/mail/src/features/render/blitz.rs)

原文可拖选、复制和放大文字。点击正文链接由宿主检查目标，普通 HTTP(S) 链接交给系统浏览器，mailto 进入撰写器。查找文字可使用简版或文本视图；简版支持预览邮件内图片。脚本、表单、外部样式和下载字体不进入正文。Blitz 只读取准备好的嵌入图片数据，CID 图片可离线显示。[正式阅读窗复验](../../docs/apps/mail/reader-verification.md)

## 收发与渲染如何分别验证

| 用例 | 观测点 |
| --- | --- |
| SMTP → IMAP | 临时邮箱向自己投递，检查收到的主题、正文和原始 MIME。用 GreenMail 覆盖隐式 TLS，使用 maddy 覆盖 STARTTLS。 |
| 桌面渲染 | 正式程序打开 EML，或同步同一份回环邮箱样本。在唯一阅读窗口核对真实正文像素与邮件进程。 |
| 表格与字体 | 账单检查分项和合计、金额对齐和表格宽度。验证码检查真实数字的像素。分别测试未指定背景及作者自定背景的邮件。 |
| 竞品对照 | Thunderbird、Evolution、KMail 在 360 和 720 CSS px 下打开同一收据、周报与讨论信。三款客户端对于媒体查询、引用缩进和默认边距的处理有差异。 |

从仓库根目录运行以下命令。收发回归使用测试邮箱；渲染回归用本地 MIME 在内存中生成和检查画面。

```sh
examples/mail-reader/transport/local-demo.sh --check -- bin/mail/run.sh
nix develop --impure --expr 'import ./bin/mail/shell.nix' -c \
  cargo test --locked --features mail --bin gds-mail features::render
```

发布体积取决于源码、Cargo 配置、系统依赖和打包方式。对拟发布的 Debian 包实测下载字节、Installed-Size 和运行时依赖，并记录源码提交和包摘要。[发行与测量](../../docs/apps/mail/release.md) · [三款竞品的测量方法](parity/README.md)
