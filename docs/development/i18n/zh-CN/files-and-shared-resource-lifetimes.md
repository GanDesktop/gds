# GDS 公共库与 GDS Files 资源所有权与生命周期

[English](../../files-and-shared-resource-lifetimes.md)

每个 GUI 进程由启动入口持有一个进程资源结构，统一负责进程级资源的创建、共享和退出清理。应用级服务由应用根持有，窗口级资源随各自窗口清理。[生命周期规范](../../task-manager.md#resource-ownership-and-cleanup) · [静态变量与常量评审](../../../reviews/i18n/zh-CN/statics-and-constants.md)

## 进程级：由启动入口统一持有

Files 启动入口持有 `FilesProcess`，其中包含公共的 `ProcessResources`、Files 的远程预览会话和 MIME 数据库及缓存。公共部分持有 `Supervisor`、可选内存日志、桌面外观、系统字体，以及按功能启用的缩略图配额和密钥环端点锁表。浏览器和选择器共用同一份预览会话，属性窗口和浏览器共用缩略图配额。Images 进程持有它自己的公共结构实例。[Files 所有者](../../../../bin/files/src/app.rs) · [公共结构](../../../../src/app/process.rs)

正常退出先等待已登记的任务收尾，再清理本次会话的预览目录，最后释放运行时。用 `RUST_LOG=gds_files::app=debug gds-files` 可在终端看到资源树。使用默认日志过滤器时，也可以通过 `gds-files --enable-logs` 在日志窗口查看。[退出顺序](../../../../bin/files/src/app.rs) · [资源树](../../task-manager.md)

| 进程所有者 | 资源与更新方式 |
| --- | --- |
| `ProcessResources.desktop_appearance` | 持有桌面 Portal 最近一次成功取得的设置。每个进程的启动预取、应用监听和后台主题及图标解析读取它自己的快照。独立宿主保留 `prime_session().await` 返回的 `DesktopAppearance`，将其 `snapshot()` 传给 `prepare_for_desktop`。[桌面外观](../../../../src/appearance/desktop.rs) |
| `ProcessResources.fonts` | 持有系统字体资源。Fontconfig 默认字体族和已安装字体列表检验缓存所依赖的环境及文件。SVG 缩略图和图像引擎共用字体数据库和后备字体规则。使用期间，渲染线程最多每五秒检查一次数据源。更新后，已取得旧字体数据库的任务可继续完成。[字体服务](../../../../src/service/fonts.rs) · [SVG 字体](../../../../src/service/fonts/svg.rs) |
| `FilesProcess.mime` | 持有当前 MIME 数据库和该版本的祖先类型、描述缓存，两张表各限 2,048 项，未查到的描述也占一项。Files 在后台加载首版后才打开窗口或受理打开文件的请求。打开文件时的可执行类型判断也读取同一份规则。浏览器按 F5 会为整个进程重载，连续刷新的请求会合并，同一时刻只有一个后台任务在读取数据库。新版本发布后各窗口重新读取，之前缺失的 XML 描述也可以重查。已取得旧版的任务仍可用它完成。[Files MIME 数据库与缓存](../../../../bin/files/src/entities/file/api/directory/content/service.rs) · [Shared MIME-Info 读取器](../../../../src/service/desktop/mime.rs) |

## 应用级与窗口级清理

下表记录已经落实的所有者和释放时机。验证每批改动时运行仓库的 `just lint`、`just fmt-check` 和受影响目标的 `just test`。窗口行为用现有无头窗口驱动验证，涉及原生窗口激活时使用 Files 的桌面测试入口。[仓库验证命令](../../../../justfile#L116) · [Files 测试入口](../../../apps/files/testing.md)

### Files 属性窗口的复用与注销

**已实施。** Files 应用的窗口管理器持有路径索引，桌面命令和浏览器共用这张表。同一路径的请求可复用正在打开或已经打开的窗口。索引只保留弱引用。窗口关闭时会取消属性任务作用域，并在确认表项仍指向自己后移除路径。[桌面命令入口](../../../../bin/files/src/app/windows.rs#L282) · [属性窗口](../../../../bin/files/src/pages/workspace/panes/inspection/details/window.rs#L45)

**验收。** 两次打开路径 A，只出现一个属性窗口，第二次请求仍可用启动令牌激活它。另开 B，关闭 A 后表中只有 B，B 仍可用。重开 A 后，即使旧窗口的清理延迟执行，新 A 也不会被注销。关闭窗口会取消其专属作用域；已经开始且无法中断的读取可以结束，结果不能再投递给已关闭窗口。

### 应用级资源

| 所有者 | 持有的资源及清理时机 |
| --- | --- |
| GDS 响应式根 | 根持有服务实例，UI 线程仅保留查找句柄。旧根即便仍被回调引用，也无法继续注册服务或取得新应用的服务。[应用根](../../../../src/app.rs) |
| GDS UI | 保存暂时没有目标窗口的应用通知。窗口获得焦点后，每条待投递报告交付一次。各窗口持有自己的显示队列和计时器，窗口操作启动时捕获目标，关窗后到达的报告结束投递。[通知路由](../../../../src/ui/feedback/notifications/routing.rs) |
| Files 应用根 | 浏览窗口和选择器共享备用剪贴板与偏好服务。根卸载时清空注册和备用剪贴板，退出时排空已受理的偏好写入。旧窗口收尾时只使用之前取得的句柄。[剪贴板](../../../../bin/files/src/shared/lib/clipboard.rs) · [偏好服务](../../../../bin/files/src/entities/preferences/service.rs) |
| GDS UI 的桌面图标 | 以选中的内嵌图稿为键共享已渲染的位图。应用根卸载时释放缓存对 zgui 图像的引用；独立调用者持有自己获得的图像。[桌面图标](../../../../src/ui/primitives/metadata.rs) |
| 应用外观服务 | 持有桌面 portal 监听。连接失败时逐步增加重试间隔，上限 30 秒。系统服务恢复后继续接收设置；应用退出时可取消连接和退避等待。[监听器](../../../../src/appearance/portal.rs) |
| Files 卷服务 | 各窗口共用按卷去重的密钥环查询。同一个卷已有查询时，第二个窗口不会再发起；查询完成或取消时释放占用。[卷服务](../../../../bin/files/src/entities/location/api/volumes/service.rs) |
| Files 拖放来源表 | 同一应用内的目标窗口可以查询发起窗口正在拖动的项目。工作区拥有自己的来源登记，拖动结束或源窗口关闭时清除。[拖动来源](../../../../bin/files/src/pages/workspace/state/drag_sources.rs) |
| Files Places 服务 | “快捷访问”、内置目录图标和主题图标候选读取同一份 XDG 用户目录快照。已有的目录监听器重新加载配置后，改名或改位置的特殊目录会一起更新。[位置服务](../../../../bin/files/src/entities/location/places.rs) · [目录图标](../../../../bin/files/src/entities/file/ui/icon.rs) |
| Fluent 翻译目录 | 每份目录保存自己已经报告过的缺失键。替换目录后，最后一个读者释放它时，去重集合随之回收。[翻译目录](../../../../src/i18n.rs) |

### 窗口级资源

| 所有者 | 持有的资源及清理时机 |
| --- | --- |
| 窗口内的时间组件 | 常规 GDS 应用共用一个 Tokio 时钟。独立窗口或没有 Tokio 的窗口各有一个滴答信号和一个计时器，最后一个订阅组件卸载就停表。独立应用的时间格式由响应式根共享。[时钟](../../../../src/ui/controls/time.rs) |
| 菜单和弹出层 | 每个窗口登记自己的关闭回调，打开模态框时仅收起本窗口的弹出层。释放登记句柄即可单独注销。[弹出层注册](../../../../src/app/ui.rs) |
| 窗口的键盘提示和焦点 | 窗口持有快捷键提示、模态作用域、遮挡区域、焦点轮廓和输入方式监听器。关闭窗口会释放这些登记，其他窗口继续响应输入。需要在别的作用域观察焦点时，在原窗口创建 `use_focus_visible` 信号。[键盘提示](../../../../src/ui/interaction/keytips.rs) · [焦点](../../../../src/ui/interaction/region.rs) |
| Files 工作区 | 编辑弹窗状态、拖放协调器和设备移除队列观察器归所属工作区。关闭工作区时释放，并撤销该工作区的拖放来源。[编辑弹窗](../../../../bin/files/src/pages/workspace/panes/inspection/dialogs.rs) · [拖放协调器](../../../../bin/files/src/pages/workspace/panes/drag/coordinator.rs) · [设备观察器](../../../../bin/files/src/pages/workspace/operations/devices.rs) |

### 生命周期回归验证

- **关闭一个窗口，另一个继续工作。** 无头双窗口用例覆盖焦点切换后的通知归属、原窗口关闭后的异步错误、独立时钟的最后一个订阅者卸载，以及快捷键模态范围的隔离。[通知](../../../../src/ui/feedback/notifications/tests.rs) · [时钟](../../../../src/ui/controls/time/tests.rs) · [键盘提示](../../../../src/ui/interaction/keytips/tests.rs)
- **旧回调不能更改新会话。** 关窗、重开、再触发旧拖放回调；卸载应用根、安装新根、再使用旧剪贴板句柄。测试同时检查旧桌面图标在释放最后一个句柄后已从 zgui 注销。[拖放](../../../../bin/files/src/pages/workspace/panes/drag/tests.rs) · [剪贴板](../../../../bin/files/src/shared/lib/clipboard/tests.rs) · [桌面图标](../../../../src/ui/views/about/tests.rs)
- **运行中更新系统配置。** 测试实际改写临时的 XDG 用户目录配置，并通过测试 D-Bus 服务模拟连续断线、恢复连接及退出时取消重试。[XDG 配置](../../../../bin/files/src/entities/location/places/tests.rs) · [桌面外观](../../../../src/appearance/portal/tests.rs)
- **资源更新时，已经开始的工作能继续。** 打开文件的用例在任务取走 MIME 规则后替换磁盘文件，验证新旧请求各用对应规则。字体用例在发布新快照后继续使用旧快照，并用同一张纯文字 SVG 对比缩略图和图像引擎输出的每个像素。[双窗口刷新](../../../../bin/files/src/pages/workspace/navigation/tests.rs) · [打开文件](../../../../src/service/desktop/client/tests.rs) · [字体快照](../../../../src/service/fonts/svg/tests.rs) · [缩略图渲染](../../../../src/service/file_inspection/thumbnail/tests.rs)

### 按请求读取的系统信息

本机名随一批 URI 的解析而读取并释放。最近文件、D-Bus、剪贴板和 Files 地址解析保持同一批内的主机判断一致。后续请求会读取新的系统主机名。公共函数 `local_hostname()` 现在返回 `Option<String>`；传递给接受 `Option<&str>` 的接口时使用 `.as_deref()`。[最近文件](../../../../src/service/desktop/recent_files.rs) · [剪贴板](../../../../bin/files/src/shared/lib/clipboard/protocol.rs)

### 保留的静态数据与平台约束

嵌入方可以先配置日志窗口、后安装 GDS，暂存选项仍需兼容这条入口。zgui 的后台执行器绑定受其进程级接口约束。编译期定义、协议常量、唯一编号计数器和原生库同步锁继续保留。[日志启动选项](../../../../src/app/ui.rs) · [执行器适配](../../../../src/app/process.rs)

共享最近文件的保留策略，以及仍待处理的 EXIF 字段保留问题，详见[静态变量与常量评审](../../../reviews/i18n/zh-CN/statics-and-constants.md)。
