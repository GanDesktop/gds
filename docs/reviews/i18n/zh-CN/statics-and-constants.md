# GDS 公共库与 GDS Files 静态变量及常量评审

[English](../../statics-and-constants.md)

两处可能丢失数据的上限应当优先处理。GDS Files 记录最近打开的文件时，可能删掉其他应用保存在桌面共享历史里的书签。公共图像库编辑元数据时，如果 EXIF 解析达到上限，保存操作可能丢掉未编辑的字段。限制读取量或显示条数都有合理用途，风险出在写回时用不完整的结果覆盖了原数据。

以下统计、问题描述和复现结果对应提交 `9f514f89ef07`。桌面外观重连、通知投递、独立窗口时钟、属性窗口注销和 XDG 目录图标已在后续清理中修复。Fluent 缺失键去重也已迁入翻译目录，桌面图标改为按实际图稿在应用根内缓存。MIME 数据库、Portal 外观和系统字体已归属显式所有者，本机名改为每批 URI 读取。当前所有者和清理时机见[资源生命周期清单](../../../development/i18n/zh-CN/files-and-shared-resource-lifetimes.md)。

## 审查范围与统计口径

| 源码范围（提交 `9f514f89ef07`） | Rust 文件数 | `const` 声明 | 普通 `static` 声明 | `thread_local!` 条目 | 其中仅用于测试的线程局部条目 |
| --- | ---: | ---: | ---: | ---: | ---: |
| GDS 公共库（`src/`） | 319 | 516 | 22 | 23 | 5 |
| GDS Files（`bin/files/src/`） | 261 | 258 | 20 | 30 | 19 |

按源码声明计数，覆盖不同功能开关和平台分支，包括关联常量、函数内声明、单元测试和端到端测试使用的定义。仓库中的六张 Linguist 生成表和 Files 用于类型检查的匿名常量均计入，图标宏里的声明计一次。统计排除生命周期标注、`const fn`、内联 `const {}`、泛型参数和构建时展开的代码。构建脚本还会生成只读静态变量 `APPLICATIONS` 和常量 `LICENSE_TEXT`。两个源码目录中均未发现 Rust 的 `static mut` 声明。[Linguist 查找表](../../../../bin/files/src/entities/file/api/directory/content/linguist/generated.rs#L8) · [图标宏](../../../../src/ui/primitives/icon.rs#L9) · [构建生成的应用元数据](../../../../build.rs#L67)

对静态状态，评审追踪其初始化、读写方和清理时机。对常量，分别考察协议固定值、资源上限、用户可覆盖的默认值，以及公开给其他组件使用的值。**高优先级**表示写入可能丢失已保存的数据。**中优先级**表示在文中给出的条件下，现有调用路径可能产生错误行为。**低优先级**涵盖影响面较小的缓存或 API 问题，以及多处定义将来可能出现的不一致。共享最近文件记录一项已用临时文件验证，其余判断来自对源码和调用方的检查。

## GDS 公共库

### 高优先级 · 书签条数上限会删除其他应用的历史记录

`record_at` 承诺保留未修改的书签。它读取现有 XBEL 文件里的全部书签，加入当前条目，只保留最新的 `MAX_BOOKMARKS` 条（1,000 条），再原子替换文件。所有应用的条目都参与淘汰，其中包括 Files 界面不会显示的私有书签和非本地书签。用户从 Files 打开文件就能走到这条写入路径。Files 的“最近文件”视图已经有独立的 200 条显示上限。[写入接口约定](../../../../src/service/desktop/recent_files.rs#L220) · [淘汰与写回逻辑](../../../../src/service/desktop/recent_files.rs#L298) · [Files 调用位置](../../../../bin/files/src/pages/workspace/operations/lifecycle.rs#L489) · [显示上限](../../../../bin/files/src/pages/workspace/navigation/tabs.rs#L909)

**验证结果。** 在隔离的临时 XBEL 文件中预置 1,000 条书签，最旧的一条带有其他应用的元数据。调用当前源码的 `record_at` 记录新路径后，文件仍为 1,000 条，新路径已写入，其他应用的旧书签消失。建议把条数上限用于列表展示或 GDS 自己维护的历史。写入共享文件时应保留无关条目，同时保留读取文件时的大小限制。回归测试应验证新增一条记录后，其他应用的旧书签及其元数据仍在。[有大小限制的文件读取](../../../../src/service/desktop/recent_files.rs#L149)

### 高优先级 · EXIF 保留模式会把不完整的解析结果写回原文件

图像引擎的 `PreserveWithEdits` 策略承诺在应用编辑时保留已有 EXIF 标签。解析器对每个 IFD（TIFF 图像文件目录）最多读取 512 项，整个解析过程最多复制 4 MiB 的标签值。超过任一预算的条目会被跳过，写入方却仍然序列化已读出的字段。GDS Images 可以用这份结果原子覆盖源文件。受影响的是公共库 `image-engine` 功能下的元数据编辑，PNG 也在其中。GDS Files 的缩略图读取走另一条路径。[保留策略](../../../../src/service/image/metadata.rs#L116) · [解析预算](../../../../src/service/image/metadata/exif_ifd.rs#L68) · [跳过条目的逻辑](../../../../src/service/image/metadata/exif_ifd.rs#L553) · [PNG 元数据重写](../../../../src/service/image/metadata/container.rs#L467) · [覆盖原文件的调用方](../../../../bin/images/src/features/metadata_edit.rs#L66)

建议保留两项解析预算，让解析器明确报告元数据是否完整。保留模式下，如果无法把未修改的字段完整带入输出，应在替换原文件前返回错误。现有测试验证了重建结果的大小，还应验证字段保留行为：编辑一个字段后，预算范围外的无关字段仍在，或者保存被拒绝且原文件完好。[序列化逻辑](../../../../src/service/image/metadata/exif_ifd.rs#L303) · [现有大小断言](../../../../src/service/image/metadata/tests.rs#L365)

### 公共库的其他评审结果

| 优先级 | 发现与影响 | 建议 |
| --- | --- | --- |
| 中 | **桌面外观监听。** `MAX_RECONNECT_ATTEMPTS = 3`，重试间隔依次为 1、2、4 秒。连续四次快速失败后，监听停止，停止回调只清除状态标志。Files 在初始化时启动监听，因此即使桌面 Portal 稍后恢复，已打开的会话也可能继续使用旧的减弱动态效果、对比度或配色设置。[重试循环](../../../../src/appearance/portal.rs#L183) · [停止回调](../../../../src/app/appearance.rs#L533) · [Files 启动路径](../../../../bin/files/src/app/ui.rs#L40) | 为退避间隔设上限，在作用域取消前持续重试，或在服务恢复时重新连接。验证第三次重试失败后仍能恢复，并确认退避等待期间可以及时取消。 |
| 中 | **通知投递到哪个窗口。** 缺少局部通知上下文时，`MOUNTED_HOSTS` 会选择最后挂载且仍有效的队列。Files 从应用根节点报告设置保存失败。先打开诊断窗口，再切回 Files，此时保存失败的提示可能出现在后台诊断窗口。首个通知宿主挂载前进入队列的报告，也没有交给新宿主的路径。[队列选择](../../../../src/ui/feedback/notifications.rs#L314) · [通知宿主注册](../../../../src/ui/feedback/notifications.rs#L798) · [应用根节点的错误报告](../../../../bin/files/src/app/ui.rs#L129) · [日志窗口的通知宿主](../../../../src/ui/views/logs/window.rs#L133) | 窗口事件应保留发起窗口的身份。应用级错误应明确选择前台宿主，并在有宿主可用时投递积压的报告。 |
| 中 | **SVG 字体。** 图像引擎和缩略图渲染器各自加载进程级 `FONTS`。当通用无衬线字体找不到匹配项时，图像引擎会选用另一种已安装的字体，缩略图渲染器则跳过这一步。在这样的系统上，同一张 SVG 的文字可以在 Images 中正常显示，却在 Files 缩略图中消失。[缩略图渲染器](../../../../src/service/file_inspection/thumbnail/image.rs#L125) · [图像引擎的字体回退](../../../../src/service/image.rs#L122) | 两条路径共用内部字体加载器和回退规则，单独启用任一渲染功能时也能使用。用同一张含文字的 SVG 核对两种结果。 |
| 中，仅独立使用 UI 组件时 | **备用时钟。** 未安装 `Gds` 根上下文时，两个时钟组件可能共享归第一个组件的响应式所有者（`Owner`）管理的信号。第一个组件卸载时会销毁这些信号，第二个组件此时仍在读取。Files 正常运行时使用应用根节点的时钟。[备用信号的所有者](../../../../src/ui/controls/time.rs#L241) · [时钟订阅](../../../../src/ui/controls/time.rs#L290) · [时间戳读取方](../../../../src/ui/controls/time/timestamp.rs#L83) | 将备用时钟挂到生命周期稳定的宿主，或让每个独立所有者维护自己的时钟。验证卸载第一个组件后，第二个仍会刷新。 |
| 中，限嵌入式启动 | **执行器安装。** `PROCESS_EXECUTOR` 遇到任何安装错误都会存入 `None`。如果 `install()` 在创建运行时时失败，这次失败仍会被当成“执行器已处于活动状态”，并缓存到进程结束。Files 正常启动时会提供进程级运行时句柄。[GDS 初始化](../../../../src/app.rs#L90) · [Files 入口](../../../../bin/files/src/app.rs#L129) · [当前锁定版本的执行器错误定义](https://github.com/GanDesktop/zgui/blob/94cd8f8acbecbc0df4e473014e1fcb594dbdf1a3/crates/zgui-tokio/src/lib.rs#L123-L132) | 安装成功后继续持有进程级守卫。单独处理运行时创建失败，让调用方收到错误或有机会重试。 |
| 低 | **会话期间可能过期的快照。** `FAMILIES` 首次查询后就固定 Fontconfig 默认字体族，而已安装字体列表会重新检查文件变更标记。`LOCAL_HOSTNAME` 也会一直沿用首次查询结果，即使首次查询失败。会话期间重载字体配置或修改主机名后，默认字体或本地文件 URI 的判断可能仍使用旧值。[字体缓存](../../../../src/service/fonts/fontconfig.rs#L82) · [主机名与 URI 比较](../../../../src/service/desktop/recent_files.rs#L1139) | 再次解析系统默认字体时复用现有文件变更检查。如果需要在当前会话识别新主机名，可在每批 URI 开始处理时解析一次。 |
| 低 | **诊断去重和图标缓存的键。** 缺失的 Fluent 消息 ID 来自调用方，进程级集合会持续保存这些字符串。桌面图标资源固定，但缓存使用公开的应用字段 `binary` 作为键。若构造两个 `binary` 相同、所选内嵌图标不同的应用对象，后者会拿到前者的位图。[缺失消息去重](../../../../src/i18n.rs#L156) · [图标选择与缓存](../../../../src/ui/primitives/metadata.rs#L103) | 若调用方会传入动态 ID，为诊断去重设置容量上限。图标位图按实际选中的内嵌图标缓存。通过 Cargo 注册的常规应用具有稳定的身份。 |

## GDS Files

| 优先级 | 发现与影响 | 建议 |
| --- | --- | --- |
| 中 | **传输缓冲区。** 本地和远程传输分别默认使用 64 KiB 和 128 KiB。设置界面允许 16–1,024 KiB，TOML 读取路径可以接受更大的值。转换为字节时使用饱和乘法，并只保证至少 4 KiB。本地和远程复制都会按结果直接分配缓冲区，误填的设置可能在传输时耗尽内存。[界面范围](../../../../bin/files/src/widgets/settings/ui/pages/performance.rs#L257) · [TOML 读取](../../../../bin/files/src/entities/preferences/api.rs#L103) · [字节数转换](../../../../bin/files/src/entities/preferences/model.rs#L257) · [本地分配](../../../../bin/files/src/features/file_operations/transfer.rs#L1081) · [远程分配](../../../../bin/files/src/features/file_operations/remote/transfer.rs#L76) | 在设置值转换为传输参数时统一执行上限，并让设置界面复用该值。保留已有的小缓冲区行为。传输引擎和设置应共用默认值，验证应同时覆盖手改配置文件和界面修改。 |
| 中 | **XDG 特殊目录图标。** 内置图标、主题候选图标，以及是否采用默认目录名的标志，各自缓存首次读取的结果。“快捷访问”已经监听并重载 `user-dirs.dirs`。在 Files 运行期间改设下载目录，侧栏路径可以正确更新，但新目录可能显示普通文件夹图标，旧目录仍显示下载图标。[图标快照](../../../../bin/files/src/entities/file/ui/icon.rs#L92) · [默认名称回退标志](../../../../bin/files/src/entities/file/ui/icon.rs#L240) · [已有的目录监听](../../../../bin/files/src/entities/location/places.rs#L157) · [侧栏调用方](../../../../bin/files/src/pages/workspace/shell/chrome/sidebar/items.rs#L217) | 两种图标查询共用同一份可刷新的目录快照。验证两种变化：重新指定一个已有目录，以及在原先没有配置文件时首次创建该文件。 |
| 中 | **属性窗口注册表。** `PROPERTIES_WINDOWS` 按路径复用已打开的窗口。关闭窗口后，只有再次打开同一路径才会移除旧句柄。依次查看并关闭多个不同项目的属性时，UI 线程的注册表会为每个已访问项目保留路径和句柄。[注册表](../../../../bin/files/src/pages/workspace/panes/inspection/details.rs#L1199) · [查找与清理](../../../../bin/files/src/pages/workspace/panes/inspection/details.rs#L1478) · [插入句柄](../../../../bin/files/src/pages/workspace/panes/inspection/details.rs#L1561) | 保留再次打开同一路径时聚焦已有窗口的行为。关闭时用窗口身份核对并注销，避免延迟清理误删刚重开的窗口。验证接连打开和关闭不同路径时，注册表只保留仍打开的窗口。 |
| 中，与公共库相关 | **MIME 数据库的生命周期。** Files 的 `MIME_DB` 和公共库的可执行文件分类器各自缓存首次读取的 XDG MIME 数据。描述缓存 `STORE` 还保留每个查询过的类型，包括从文件属性读取、却找不到描述的 MIME 名称。安装或更新 MIME 数据库和 XML 后，分类和标签可能仍是旧值。打开详情面板或显示“详细类型”列会加载当前目录的描述，会话中遇到的自定义类型越多，缓存就可能越大。同一模块里的 MIME 祖先类型缓存已有 2,048 个键的上限。[Files 数据库](../../../../bin/files/src/entities/file/api/directory/content.rs#L34) · [文件属性提供的 MIME](../../../../bin/files/src/entities/file/api/directory/content.rs#L95) · [详情视图调用方](../../../../bin/files/src/pages/workspace/navigation/enrichment.rs#L596) · [描述缓存写入](../../../../bin/files/src/entities/file/api/directory/content/descriptions.rs#L145) · [祖先类型缓存上限](../../../../bin/files/src/entities/file/api/directory/content.rs#L121) · [公共库分类器](../../../../src/service/desktop/executable.rs#L73) | 为描述缓存设容量上限，未命中结果也计入。注册数据变更或显式重载时，刷新数据库及其派生缓存。验证安装相应 XML 后，先前缺失的描述可以显示。 |

## 建议保留的常量与静态状态

| 类别 | 判断与依据 |
| --- | --- |
| 协议标识与文件格式 | MIME 和 D-Bus 名称、扩展属性键、数据库结构迁移、版本字段、解析器位掩码，都有直接解释它们的代码，适合在该模块就近定义。生成的 Linguist 查找表也适合编译期固化。[文件传输 MIME](../../../../src/service/desktop/file_transfer.rs#L12) · [标签扩展属性](../../../../src/service/file_tags.rs#L5) · [UDisks 接口](../../../../bin/files/src/entities/location/api/volumes/udisks.rs#L24) · [MIME 缓存格式](../../../../src/service/desktop/mime/cache.rs#L15) |
| 按需构建的不可变数据 | 六个内置主题解析的是内嵌定义，基础样式表由编译期资源生成，Files 的 MIME 类型修正表来自内嵌 TOML。这些输入在运行期间固定，可以缓存到进程结束。常见 MIME 类型复用 `Arc<str>`，默认列布局也共享一份，均能避免重复分配。[内置主题](../../../../src/appearance/theme/provider/builtin.rs#L42) · [基础样式表](../../../../src/ui/primitives/styles.rs#L495) · [MIME 修正表](../../../../bin/files/src/entities/file/api/directory/content/formats.rs#L14) · [默认列布局](../../../../bin/files/src/entities/location/model/places.rs#L12) |
| 界面尺寸与组件样式 | 侧栏和工具栏尺寸在整个套件中共享，由设计变量模块生成供样式使用的 CSS。只供一个组件使用的样式表名称和 CSS 则适合保留在该组件的安装代码旁。这样可以直接找到每个值的定义和用途。[套件设计变量](../../../../src/appearance/tokens.rs#L12) · [CSS 声明](../../../../src/appearance/tokens.rs#L127) · [Files 筛选组件样式表](../../../../bin/files/src/pages/workspace/shell/chrome/filter.rs#L92) |
| 共享资源与同步 | 外部缩略图信号量限制各窗口合计启动的辅助进程数，守卫释放时归还许可。密钥环按端点协调请求，注册表保存弱引用并在异步等待前释放互斥锁。Fontconfig 的锁保护共享的原生调用。XBEL 写入同时使用进程内互斥和文件锁。回收站 `directorysizes` 的互斥锁只串行化同一 GDS 进程内的写入。[缩略图许可](../../../../src/service/file_inspection/thumbnail/external.rs#L530) · [密钥环锁](../../../../src/service/remote/keyring.rs#L46) · [Fontconfig 锁](../../../../src/service/fonts/fontconfig.rs#L340) · [XBEL 锁](../../../../src/service/desktop/recent_files.rs#L463) · [回收站缓存写入](../../../../bin/files/src/features/file_operations/recycle/directory_sizes.rs#L94) |
| UI 线程与进程的状态归属 | GDS 每个 UI 线程只安装一个服务注册表，根节点清理时移除。Files 偏好设置和备用剪贴板状态由同一应用的多个窗口共享。键盘提示与焦点注册项按宿主区分，或在卸载时清理。跨窗口拖放要求目标窗口能找到拖拽源，对话框状态和设备观察器则随所属工作区清理。远程预览文件需要在窗口关闭后继续可用，待任务监管器关闭后再统一清理。[GDS 根节点](../../../../src/app.rs#L126) · [偏好设置](../../../../bin/files/src/entities/preferences/service.rs#L102) · [剪贴板](../../../../bin/files/src/shared/lib/clipboard.rs#L259) · [键盘提示](../../../../src/ui/interaction/keytips.rs#L1385) · [焦点](../../../../src/ui/interaction/region.rs#L199) · [拖放清理](../../../../bin/files/src/pages/workspace/panes/drag/coordinator.rs#L1740) · [对话框状态](../../../../bin/files/src/pages/workspace/panes/inspection/dialogs.rs#L64) · [设备观察器](../../../../bin/files/src/pages/workspace/operations/devices.rs#L74) · [预览清理](../../../../bin/files/src/app.rs#L160) |
| 唯一标识计数器 | Files 的七个原子计数器分别为导航请求、文件监听、位置检查、元数据补全、冲突提示、剪贴板和远程暂存分配标识。分配不同编号只需 `Relaxed` 内存序。异步结果返回时，由请求或操作本身判断该结果是否仍有效。[导航请求有效性检查](../../../../bin/files/src/entities/location/model/navigation.rs#L445) · [标识分配](../../../../bin/files/src/entities/location/model/navigation.rs#L541) · [剪贴板序号](../../../../bin/files/src/shared/lib/clipboard.rs#L52) · [暂存计数器](../../../../bin/files/src/features/file_operations/remote/transfer.rs#L31) |
| 可配置默认值和各自独立的上限 | Files 的预览默认值来自公共缓存配置（256 项、128 MiB、两个工作线程），运行时使用用户的实际设置。目录元数据补全和文件系统监听事件合并也采用这个模式。导航过的位置最多保留 100 个，桌面最近文件最多显示 200 条，两者对应不同集合，适合保留各自的上限。[预览默认值](../../../../src/ui/views/file_inspection.rs#L23) · [Files 运行参数](../../../../bin/files/src/entities/preferences/model.rs#L166) · [元数据补全默认值](../../../../bin/files/src/entities/preferences/model.rs#L128) · [目录监听调用方](../../../../bin/files/src/pages/workspace/navigation/tabs.rs#L1320) · [位置历史](../../../../bin/files/src/entities/location/model/places.rs#L40) · [最近文件视图](../../../../bin/files/src/pages/workspace/navigation/tabs.rs#L909) |

### 低优先级 · 多处定义可能逐渐不一致的常量

- **公开的布局尺寸。** `page::HEADER_GAP` 声明为 16 px，页头实际间距为 8 px。`TITLE_SIZE` 声明为 22 px，标题实际使用可随字体缩放的设计变量，回退值为 20 px。这两个常量在仓库内都没有调用方，建议考虑公开 API 兼容性后修正或弃用。`TABLE_INSET` 确实参与 Files 的几何计算，目前与 CSS 的 18 px 内边距一致，适合让两处都从一个值生成。[公开尺寸与 CSS](../../../../src/ui/layout/page.rs#L19) · [表格内边距](../../../../src/ui/layout/page.rs#L89) · [Files 几何计算](../../../../bin/files/src/pages/workspace/projection/geometry.rs#L18)
- **Portal 文件传输协议。** 公共服务、UI 拖放层、剪贴板读取和拖放目标读取分别定义或使用同一 MIME 字符串及 4,096 字节的传输键上限，目前各处取值一致。Files 剪贴板协议已经通过别名复用服务的 MIME。建议把 MIME 定义放进轻量协议模块，并让剪贴板和拖放目标的读取路径共用解码器的字节上限。[服务常量](../../../../src/service/desktop/file_transfer.rs#L12) · [UI 拖放声明](../../../../src/ui/interaction/drag.rs#L355) · [剪贴板别名](../../../../bin/files/src/shared/lib/clipboard/protocol.rs#L10) · [剪贴板读取上限](../../../../bin/files/src/shared/lib/clipboard/native.rs#L62) · [拖放读取上限](../../../../bin/files/src/pages/workspace/operations/paste.rs#L375)
- **Linux 挂载路径。** 卷发现和回收站监听各自维护一份相同的 `mountinfo` 转义表和解码循环。建议共享字节解码逻辑，使包含转义空白字符的路径在两处得到一致解释。用于筛选文件系统类型的列表各有用途，留在对应操作的模块中即可。[卷信息解析](../../../../bin/files/src/entities/location/api/volumes/network.rs#L35) · [回收站监听](../../../../bin/files/src/features/file_operations/recycle/watch.rs#L58)
