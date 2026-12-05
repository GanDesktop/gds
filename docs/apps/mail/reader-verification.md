# GDS Mail 正文复验

在正式应用打开同一批 EML，可分别检查 MIME 选择、作者排版、图片以及桌面交互。无账户时可从命令行打开单封邮件。需验证收信时，启动测试邮箱并从收件箱选择对应邮件。两条路径都使用应用进程内的 Blitz 绘制原文。[正式程序使用说明](../../../bin/mail/README.md)

```sh
bin/mail/run.sh --new-instance examples/mail-reader/assets/invoice.eml
examples/mail-reader/transport/local-demo.sh
```

## 原文与文本来源

下表是可重复的检查项目。首先使用 100% 缩放，分别在约 360 和 720 CSS px 的**正文区域**观察。记录构建版本、正文宽度和桌面缩放。窗口宽度还包括侧栏及邮件列表。[竞品测量方法与结果](../../../examples/mail-reader/parity/README.md)

| 样本 | 检查内容 |
| --- | --- |
| [账单](../../../examples/mail-reader/assets/invoice.eml) | 阅读表格中 ¥136.00、¥42.00 和合计 ¥178.00，核对分项对齐和列宽。文本模式显示发件人的纯文本分项及合计。 |
| [门票](../../../examples/mail-reader/assets/ticket.eml) | 核对 CID 二维码和票号 0719。查看外部横幅的替代文字。 |
| [代码评审](../../../examples/mail-reader/assets/review.eml) | 核对五行 SQL、AND 的缩进和两层回复。在文本模式查看从 HTML 提取的正文。 |
| [周报](../../../examples/mail-reader/presentation/newsletter.eml) | 比较渐变页头、两个计数和三个站点条形。改变宽度后核对作者的媒体查询。 |
| [收据](../../../examples/mail-reader/parity/receipt.eml) | 查看跨行单元格、右对齐金额和 CID 印章。调整宽度后检查作者声明的两种横条颜色。 |

在深色桌面主题下打开未声明背景色的 HTML。默认浅色画布上的深色文字应清楚可见；自带深色背景的邮件应保留作者的颜色。Blitz 的像素回归同时检查未声明背景的纯文本原文、透明度合成和验证码字体回退。

```sh
nix develop --impure --expr 'import ./bin/mail/shell.nix' -c \
  cargo test --locked --features mail --bin gds-mail features::render
```

## 内嵌图片与外部资源

原文阅读器接受经过验证的 CID 和 data 图片。外部样式、字体、脚本和表单受到文档准备规则限制。Blitz 仅加载内嵌图片数据。可用回环监听器生成两封带追踪资源的 EML，在打开、回复和切信时检查请求日志。查看邮件声明的外部主机和管理发件人规则见[图片隐私说明](sender-privacy.md)。

```sh
python3 bin/mail/tests/reader_tracker.py "$(mktemp -d)"
```

## 选区、滚动和闪动

打开代码评审原文，保持 100% 缩放。拖选一段中文，按 Ctrl+C 并检查剪贴板。用 Page Down 滚动长信，切换简版后返回原文并核对阅读位置。用无损录屏检查拖选中的重绘时，将一个采样矩形落在静止的正文标题，另一个落在正在变化的选区。下例坐标按实际窗口调整。

```sh
wf-recorder -D -r 60 -c ffv1 -f selection.mkv
python3 bin/mail/tests/reader_frames.py selection.mkv \
  --title 550,194,176,32 --selection 550,240,480,24
```

## 文内查找与内嵌图

打开[查找样本](../../../bin/mail/tests/reader-find.eml)。按 Ctrl+F 在简版查找「预约」，用 Enter 或 Shift+Enter 切换位置。原文启动查找会转到简版。样本的 HTML 中共有三处可见的「预约」，发件人的纯文本备选只有两处。切到文本视图可用这个差异检查查找范围。在简版点击 CID 印章查看大图，再按 Esc 返回正文。完整邮件头与原始 MIME 字节可从邮件的更多操作另行查看。
