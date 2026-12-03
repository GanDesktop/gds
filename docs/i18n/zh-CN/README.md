# GDS（Gan Desktop Suit）
GDS 是一个旨在为一般人提供一个现代，简单，易用，且美观的wayland桌面的计划。

我们将会围绕一套设计语言，打造一系列在Linux中您每天都会用到的软件，最终让没有专业背景的普通用户也能顺利的使用Linux。

我们关注软件的视觉体验，特别是个性化的与跟随系统的主题方案。

在项目的早期，我们会专注Niri + Nixos + DMS这个组合场景。补齐DMS中缺少或不完善的桌面软件。

## 桌面软件
### 文件

[![GDS Files 文件管理器](../../../bin/files/docs/assets/file-browsing.gif)](../../../bin/files/docs/i18n/zh-CN/README.md)

GDS Files，一个原生文件管理器，提供熟悉的文件浏览体验、内置终端和全键盘操作，方便日常浏览与整理文件。

[查看详细介绍与安装说明 →](../../../bin/files/docs/i18n/zh-CN/README.md)

### 图像

0.0.7 的发行包包括 Files 和 Portal。Images 目前以源码/开发构建形式提供。

GDS Images 可以浏览同一目录的照片、SVG/SVGZ 与截图，支持目录实时监听与排序、裁剪与缩放、多种画布标注与吸管取色、元数据编辑以及交互式导出与剪贴板复制。在源码目录运行 `just dev images /path/to/photo.png`，或用 `just install images` 安装 Nix 开发包。[Images 功能概览](../../apps/images/README.md) · [开发指南](../../development.md) · [Nix 安装说明](../../nixos.md)

## 维护文档

- [已实施的进程、应用和窗口资源归属](../../development/i18n/zh-CN/files-and-shared-resource-lifetimes.md)
- [测试清理复盘](../../reviews/i18n/zh-CN/files-and-shared-test-cleanup.md)和[静态变量与常量评审](../../reviews/i18n/zh-CN/statics-and-constants.md)
- [Files 待办与桌面兼容性验证](../../roadmap/files.md)
