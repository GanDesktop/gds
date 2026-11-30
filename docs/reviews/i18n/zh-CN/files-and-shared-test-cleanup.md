# GDS 公共库与 GDS Files 测试清理审查

清理前，把判断文件是否已选中的索引查找换成逐项扫描，**原有的 9 个选择测试仍全部通过**，其中两项的名称明确声称能验证复杂度。

[英文原文](../../files-and-shared-test-cleanup.md)

## 清理结果

已移除下表的 5 个用例，并将卷挂载点选择、取消固定标签页、拖动取消和冲突对话框改为从用户操作验证结果。选择查找新增了键操作次数断言。索引实现通过全部 10 项测试，临时改用线性查找后，成员查找和范围选择两项都按预期失败。真实 UDisks 卷、系统 MIME 数据库和合成器计时均可按需运行。

下文记录清理前的断言，源码行号对应提交 `9f514f89ef07`。可用 `git show 9f514f89ef07:<仓库内路径>` 查看已删除用例的原文。

清理后通过了 799 项常规 Rust 测试，另行运行的 UDisks 和 MIME 两项也通过。Files 原生驱动、Weston 和截图库均运行成功。Ubuntu 上用更新后的 F08 脚本验证了取消冲突后的文件内容，使用的虚拟机应用包来自 `1086f27`。

## 审查范围与验证方式

在提交 `9f514f89ef07` 上，共计 **162 个文件、809 个显式声明的 Rust 测试**。三个子 agent 分别审查了 GDS 公共库、Files 的实体与功能及共享代码，以及 Files 的其余部分。审查还覆盖了 13 个 Files 桌面虚拟机端到端用例、原生测试运行器及其检查点，并核对了相关断言。受功能开关或平台限制的测试，以及标记为忽略的测试，都按源码声明计一次。下表为盘点数量。

| 源码范围 | Rust 测试数 | 含测试声明的文件数 |
| --- | ---: | ---: |
| `src/` 下的 GDS 公共库 | 465 | 94 |
| 设置派生宏与仓库根目录的公共图像合成器集成测试 | 6 | 2 |
| Files 的实体、功能与共享代码 | 199 | 39 |
| Files 的应用、页面与组件 | 139 | 27 |

审查通过核对源码、追踪调用位置和临时替换选择查找实现，确认了原有断言能发现的故障。下表列出各项改动需要保留的行为。 [仓库测试规范](../../../../agents.md#testing--verification-workflow) · [Files 测试入口](../../../apps/files/testing.md)

## 建议整体移除的 5 个测试

| 测试 | 移除理由 | 应保留的覆盖 |
| --- | --- | --- |
| 公共按钮 · `untoggled_buttons_omit_a11y_toggled_while_toggled_buttons_set_it` | 直接调用属性辅助函数检查“无切换状态”和“已开启”，随后构造四个视图，却没有挂载它们。 | 已有测试挂载真实按钮，从辅助技术实际读取的无障碍树中验证这两种状态。保留该处断言即可。 [候选测试](../../../../src/ui/controls/button/tests.rs#L14) · [挂载后的断言](../../../../src/ui/controls/button/tests.rs#L301) |
| 公共菜单 · `menu_entries_reserve_a_leading_column_for_icons` | 调用私有函数判断测试数据里有没有图标，再检查三个菜单项生成了四个视图。即使各行图标列错位，这两项也能通过。 | 保留菜单打开时的键盘焦点、选中条目和按 Escape 关闭的交互测试。如果列对齐确实需要自动验证，应比较渲染后各行的相对位置。 [候选测试](../../../../src/ui/controls/menu/tests.rs#L120) · [焦点](../../../../src/ui/controls/menu/tests.rs#L362) · [选择与关闭](../../../../src/ui/controls/menu/tests.rs#L626) |
| Files 拖动 · `dragged_tab_ghost_adapts_to_expanded_and_collapsed_sidebar` | 单独挂载标签页拖动预览，切换侧栏状态，再用当前侧栏宽度公式和标签页高度计算预期值。整个测试没有发起拖动。 | 已有侧栏投放测试检查生成的标签页、快速访问条目和拒绝投放的结果。若需要验证拖动预览，可在真实拖动过程中观察。 [候选测试](../../../../bin/files/src/pages/workspace/panes/drag/tests.rs#L1658) · [宽度公式](../../../../bin/files/src/pages/workspace/panes/drag/sidebar.rs#L60) · [投放流程](../../../../bin/files/src/pages/workspace/panes/drag/tests.rs#L975) |
| Files 侧栏 · `quick_access_sidebar_tall_and_accordion_gpu_preview` | GPU 无法初始化时直接通过。有 GPU 时只检查两次手风琴布局的布尔状态。PNG 导出可选，截图失败也可能被忽略。 | 已有窗口缩放测试检查哪些分组和分隔条可用，以及用户设置是否得到保留。如果维护者仍使用这两张图，将它们放入按需运行的截图库。 [候选测试](../../../../bin/files/src/pages/workspace/shell/chrome/tests/sidebar.rs#L1263) · [设置保留](../../../../bin/files/src/pages/workspace/shell/chrome/tests/sidebar.rs#L923) · [分隔条](../../../../bin/files/src/pages/workspace/shell/chrome/tests/sidebar.rs#L1217) |
| Files 挂载发现 · `live_network_mount_discovery_succeeds` | 只要求宿主机上的挂载发现调用成功，空列表也合格。即使所有网络挂载都被漏掉，测试依然通过。 | mountinfo 和 GVFS 的固定输入测试会核对解码后的具体路径和去重结果。要验证真实环境的互操作性，应准备一个已知挂载并要求它出现在结果中。 [候选测试](../../../../bin/files/src/entities/location/api/volumes/tests.rs#L108) · [mountinfo](../../../../bin/files/src/entities/location/api/volumes/tests.rs#L21) · [GVFS](../../../../bin/files/src/entities/location/api/volumes/tests.rs#L53) |

## 功能失效仍可能通过的 9 组测试

| 测试或流程 | 会漏掉什么 | 建议如何验证 |
| --- | --- | --- |
| Files 选择 · `large_selection_lookup_and_retain_scale_without_quadratic_scans`、`backing_deduplicates_and_supports_constant_time_range_selection` | 一万条数据和一千次范围变化，最终检查的仍是元素、顺序和部分数据共享关系。下述实验中的线性查找通过了这两个测试。 | 用小规模数据验证选择语义。要约束查找复杂度，可统计在大集合中查找不存在的键时比较了几次，或用专门的基准测试观察开销如何随规模增长。范围更新的成本需要单独验证。 [大集合](../../../../bin/files/src/shared/lib/selection/tests.rs#L78) · [范围选择](../../../../bin/files/src/shared/lib/selection/tests.rs#L112) |
| 公共进程服务 · `child_guard_drop_and_wait_kill_same_pgrp_descendant_after_direct_child_exits` | 两个分支都通过通道传送 FIFO 的读取结果，却只检查有没有收到消息。读取线程返回 I/O 错误也算收到消息。 | 两个分支都应确认读取成功且字节数为零，并保留超时和清理残留进程的逻辑。相邻测试已有验证 EOF 的写法。 [析构分支](../../../../src/service/task_manager/process/tests.rs#L323) · [等待分支](../../../../src/service/task_manager/process/tests.rs#L369) · [EOF 断言](../../../../src/service/task_manager/process/tests.rs#L284) |
| Files 存储集成 · `live_udisks_refresh_and_capacity_probe_when_bus_available`、`create_from_template_preserves_tags_even_on_readonly_template` | UDisks 刷新一旦出错，测试就成功返回。请求列表为空时也没有检查任何卷。另一个测试只要初始标签写入失败，就会跳过从模板创建文件的整段操作。两者都可能把产品错误误判为环境缺失。 | 在有已知挂载卷的任务中核对卷标识和容量。模板测试先独立确认扩展属性（xattr）可用，再验证创建后的文件保留标签和权限。前置条件不满足时应单独报告。 [UDisks](../../../../bin/files/src/entities/location/api/volumes/tests.rs#L503) · [只读模板](../../../../bin/files/src/features/file_operations/api/templates/tests.rs#L118) |
| 公共目录监视 · 祖先目录拒绝访问与重试 | 如果后端仍能监视本应不可访问的目录，两个测试都会在构造 `Sources` 之前返回。在特权账号下，两项可能都显示通过，权限恢复逻辑却从未执行。 | 用确实会拒绝该监视请求的身份和后端运行，分别验证可跳过的祖先目录、必须能访问的直接父目录，以及权限恢复后的重新监视。 [访问被拒](../../../../src/service/desktop/watch/tests.rs#L133) · [恢复后重试](../../../../src/service/desktop/watch/tests.rs#L175) |
| Files 设置 · `extensions_page_renders_tags_and_external_thumbnailers_cleanly` 与卷页面测试 | 扩展页根据坐标寻找展开按钮，找不到就跳过展开断言。多放一段空白就可能通过警告检查。卷页面检查按钮位置、旧操作是否消失和标签译文，却没有实际选择挂载点。 | 为扩展页提供已知探测结果，要求展开控件存在，并检查警告和展开后的内容。卷页面应选择第二个挂载点，再核对保存的偏好和界面显示的选择。 [有条件的展开断言](../../../../bin/files/src/pages/workspace/shell/chrome/tests/toolbar.rs#L1149) · [以位置推断警告](../../../../bin/files/src/pages/workspace/shell/chrome/tests/toolbar.rs#L1280) · [卷页面](../../../../bin/files/src/pages/workspace/shell/chrome/tests/toolbar.rs#L754) · [挂载偏好](../../../../bin/files/src/pages/workspace/shell/collections.rs#L889) |
| 公共库与 Files 图标 · 解码、切换主题、内置 SVG | SVG 和 PNG 解码断言都接受任意非空 URL，也都没有检查测试名提到的缩略图缓存。工作区用空渲染器加载文件行，只核对当前图标来源。内置 SVG 只要含有两个指定子串，即使 XML 已损坏也能过。 | 读取并解码返回的资源，用可区分的测试图像核对结果。通过实际使用图标的组件分别观察主题命中和缺失回退。若要声称缓存隔离，就观察缓存。若要求 SVG 有效，就实际解析。 [解码](../../../../src/ui/primitives/themed_icon/tests.rs#L32) · [工作区](../../../../bin/files/src/pages/workspace/shell/view/tests/interaction.rs#L1234) · [内置资源](../../../../src/ui/primitives/icon/tests.rs#L4) |
| Files 拖动 · `active_drag_sources_track_and_clear_ghosted_paths`、`is_source_or_descendant_blocks_self_and_children_only` | 两个测试都自行往私有集合插入、移除拖动中的文件，自动清理失效也不会被发现。第二项还调用了只在测试中编译的组合判断。 | 通过拖动协调器发起、拒绝和取消拖动。检查子目录不能作为投放目标，名称前缀相似的同级目录仍可用，取消后源文件能再次参与操作。 [测试](../../../../bin/files/src/pages/workspace/panes/drag/tests.rs#L132) · [仅测试使用的函数](../../../../bin/files/src/pages/workspace/panes/drag/coordinator.rs#L338) · [原生拖动流程](../../../../bin/files/src/pages/workspace/panes/drag/tests.rs#L579) |
| Files 偏好设置 · `install_uses_isolated_temp_path_and_persists_without_error` | 先检查一个临时路径并释放其目录，再用另一个路径安装服务。最后只检查错误信号，静默丢失一次写入也能过。 | 将其作为测试环境的隔离检查，从已安装实例自己的临时路径读回编辑后的设置。保留针对实际存储实现的独立读回测试。 [候选测试](../../../../bin/files/src/entities/preferences/service/tests.rs#L302) · [服务安装](../../../../bin/files/src/entities/preferences/service.rs#L72) · [读回测试](../../../../bin/files/src/entities/preferences/service/tests.rs#L122) |
| Files 原生检查点 · `09-details-terminal` | 直接调用两个切换方法，再读回各自的开关标志。只要工作区有内容，即使详情面板和终端都没挂载，截图也不会是纯色。 | 通过界面控件打开面板，观察所选文件的详情或确认终端能接收输入。现有虚拟机终端测试会执行命令，并验证产出的文件和工作目录。 [检查点](../../../../bin/files/src/pages/workspace/e2e.rs#L1723) · [画面检查](../../../../bin/files/src/pages/workspace/e2e.rs#L1175) · [虚拟机终端](../../../../tests/e2e/test_files.py#L205) |

**选择查找实验。** 在临时目录中，使用 `rustc --edition=2024 --test` 单独编译选择模块及原有的 9 个测试，结果为 9/9 通过。只将 `Selection::contains` 的函数体替换为 `self.as_slice().iter().any(|item| item.borrow() == value)`，重新编译并运行，结果仍为 9/9。此时查找一个不存在的键必须遍历整个选择集合。这个反例确认了成员查找成本的覆盖缺口。实验未修改其他范围操作。 [生产代码中的成员查找](../../../../bin/files/src/shared/lib/selection.rs#L188)

## 有行为价值、但应精简断言的 10 组测试

| 范围 | 建议删除或移出的断言 | 应保留的行为 |
| --- | --- | --- |
| 公共主题与动效 | 要求 CSS 精确写成 `20.00px`，检查已废弃的 `--gds-font-size-small` 不再出现，逐字匹配阴影字符串，以及把动效时长常量与其定义值再比一次。仅要求两种颜色不同，也无法保证最低对比度。 | 检查主题和缩放切换能否实时更新公开的样式变量。保留减少动态效果、动画反向过渡和实际测量最低对比度的验证。 [主题](../../../../src/appearance/theme/tests.rs#L112) · [动效](../../../../src/appearance/motion/tests.rs#L251) · [调色板](../../../../src/appearance/theme/palette/tests.rs#L26) · [对比度](../../../../src/appearance/theme/tests.rs#L196) |
| 公共设置、帮助与日志查看器 | 去掉构造后直接丢弃的编辑器、字段和帮助视图。次级窗口测试中的 `1000 × 720` 常量断言也可删除。它调用关闭后就结束，未确认关掉了哪扇窗口。 | 保留搜索、选项、挂载后的筛选、关闭帮助和日志窗口只打开一个实例的行为。关闭日志后，断言诊断窗口已消失且应用主窗口仍在。 [设置](../../../../src/ui/forms/settings/form/tests.rs#L166) · [挂载后的筛选](../../../../src/ui/forms/settings/form/tests.rs#L373) · [帮助](../../../../src/ui/views/help/tests.rs#L67) · [日志](../../../../src/ui/views/logs/tests.rs#L353) |
| Files 设置与快捷键 | 删除针对 Files 测试专用辅助函数的四个透明度断言，以及仅用来引用五个重新导出的动作符号的元组。 | 保留设置页面循环切换和快捷键分发，特别是 Alt+C 的冲突处理。生产环境中的透明度转换由公共设置编辑器负责。 [透明度断言](../../../../bin/files/src/widgets/settings/ui/tests.rs#L99) · [辅助函数](../../../../bin/files/src/widgets/settings/ui.rs#L397) · [公共编辑器](../../../../src/ui/forms/settings/appearance.rs#L714) · [快捷键测试](../../../../bin/files/src/shared/ui/actions/tests.rs#L9) |
| Files 网格、侧栏与设置 | 缩略图和详情测试在多种选择状态下反复检查 100、168、44 像素。固定标签页测试统计绘制的图形精灵数量。设置页的焦点测试又测了一遍公共控件尺寸。 | 保留缩略图解码与回退切换、改变选择时布局稳定、唯一可用的取消固定操作，以及换页后的焦点。设计规范明确要求公共控件尺寸和侧栏 ID 稳定。有明确约定的尺寸应在负责该尺寸的组件上集中验证一次。 [网格](../../../../bin/files/src/pages/workspace/shell/view/tests/layout.rs#L231) · [固定标签页](../../../../bin/files/src/pages/workspace/shell/chrome/tests/sidebar.rs#L152) · [设置](../../../../bin/files/src/widgets/settings/ui/tests.rs#L118) · [控件尺寸规范](../../../visual-language/composition.md#settingrow--form-controls-gdsuiforms) · [侧栏规范](../../../visual-language/sidebar.md#spatial-stability-between-expanded--collapsed-states) |
| Files 冲突对话框 GPU 测试 | 只在一种窗口尺寸下，要求三种状态的操作区高度均不超过 44 像素。操作按钮被裁掉甚至消失，仍可能满足这个上限。没有 GPU 时测试立即返回。 | 保留“应用到全部”在决策状态可见、进入重命名状态后消失的检查。如果要保证按钮可操作，就在支持的窗口宽度下实际触发相应操作。可选的 PNG 导出归入截图库。 [高度断言](../../../../bin/files/src/pages/workspace/panes/dialogs/conflict/tests.rs#L422) · [状态切换](../../../../bin/files/src/pages/workspace/panes/dialogs/conflict/tests.rs#L492) · [冲突处理](../../../../bin/files/src/pages/workspace/panes/dialogs/conflict/tests.rs#L103) |
| Files 选择与导航历史 | 去掉对私有 `Repr` 枚举分支、特定 `Arc` 地址和临时引用计数的精确匹配。导航测试为测试视图构造了两份各五万项的数据。 | 核对新旧选择快照各自的内容、元素首次出现的顺序，以及历史记录释放底层数据后弱引用确实失效。保留真实标签页测试，并区分刷新与后退两条路径。 [内存表示](../../../../bin/files/src/shared/lib/selection/tests.rs#L179) · [导航](../../../../bin/files/src/entities/location/model/navigation/tests.rs#L291) · [真实标签页](../../../../bin/files/src/pages/workspace/state/model/tests.rs#L69) |
| Files MIME、路径导航与标签 | 真实环境的 MIME 测试遇到空数据库直接返回，还逐字匹配宿主软件包提供的中文名称。其他测试也重复了随产品发布的译文和装饰性图标。 | 用受控的 XML 描述和可区分的翻译条目验证语言选择、回退顺序和分类。保留实际 MIME 识别、可信启动器与符号链接的区别，以及点击路径导航后到达的目标。 [宿主 MIME 数据](../../../../bin/files/src/entities/file/api/directory/content/tests.rs#L246) · [展示逻辑](../../../../bin/files/src/entities/file/ui/presentation/tests.rs#L43) · [文件身份](../../../../bin/files/src/entities/file/ui/presentation/tests.rs#L255) · [路径导航](../../../../bin/files/src/pages/workspace/shell/chrome/tests/toolbar.rs#L96) |
| Files 配置与文件选择器 | 用子串检查格式化后的 TOML 会固定空格与引号。一项选择器测试同步调用验证函数，名称却声称验证了在 UI 线程外执行。另一项只要 UTF-8 输出含有 `picked.txt` 就通过。 | 解析 TOML 并检查键、类型和默认值省略，保留旧配置样本。按实际验证的筛选行为命名测试。保留只允许完成一次、防止重复进入的检查，以及核对完整 JSON 和退出状态的虚拟机用例。 [TOML](../../../../bin/files/src/entities/preferences/model/tests.rs#L94) · [筛选](../../../../bin/files/src/features/pick_files/tests.rs#L53) · [选择器输出](../../../../bin/files/src/features/pick_files/tests.rs#L260) · [虚拟机结果](../../../../tests/e2e/test_files.py#L192) |
| Files 冲突取消 · 虚拟机用例 F08 | 用例按 Escape 取消，却两次依赖按钮的英文名称 `Abort` 来判断对话框状态。提交 `1086f27` 只把这两处预期从 `Cancel` 改成了 `Abort`。 | 按无障碍角色等待冲突对话框出现和消失。保留 Escape 操作，以及对源文件、目标文件内容的逐字节检查。13 个 Files 虚拟机工作流均有值得保留的行为结果。 [F08](../../../../tests/e2e/test_files.py#L112) · [支持按角色查找的驱动](../../../../tests/e2e/driver.py#L337) · [模态对话框](../../../../bin/files/src/pages/workspace/shell/view/prompts.rs#L283) |
| 公共图像合成器与 Files 截图库 | Section 8.5 用例多次渲染、取平均耗时并打印，没有验收阈值。整帧相等断言用同一实现重复处理相同输入。截图库模式等待网格就绪时，即使超时也能继续截图。 | 计时移至专门的基准测试。保留局部裁剪渲染与整帧渲染的像素对照，截图库按需生成产物。成功截图只说明捕获完成，交互行为由原生驱动和虚拟机用例验证。 [渲染负载](../../../../tests/image_compositor_perf_and_parity.rs#L678) · [裁剪像素对照](../../../../tests/image_compositor_perf_and_parity.rs#L718) · [截图前的等待](../../../../bin/files/src/pages/workspace/e2e.rs#L2229) |

## 值得保留的回归测试

- **旧版用户数据。** 位置收藏迁移测试打开处于旧迁移状态的数据库，检查保存的位置是否保留，以及快速访问是否正确初始化。全新安装成功无法覆盖已有用户的升级路径。 [版本 1 数据库](../../../../bin/files/src/entities/location/api/places/tests.rs#L215) · [旧迁移编号](../../../../bin/files/src/entities/location/api/places/tests.rs#L263)
- **数据丢失与取消。** 跨设备移动测试在复制结束、清理开始之间修改或替换源文件。虚拟机冲突测试则检查按 Escape 后源文件与目标文件的原始内容。两者保护的是不同环节。 [移动中的并发改动](../../../../bin/files/src/features/file_operations/transfer/tests.rs#L65) · [取消冲突处理](../../../../tests/e2e/test_files.py#L121)
- **无障碍与组件生命周期。** 应保留实测的高对比度下限、侧栏折叠前后节点身份不变，以及一个 Frame 卸载后另一个仍能使用样式表的检查。这些回归在颜色或间距没有调整时也可能发生。 [对比度](../../../../src/appearance/theme/tests.rs#L196) · [侧栏节点身份](../../../../bin/files/src/pages/workspace/shell/chrome/tests/sidebar.rs#L295) · [样式表生命周期](../../../../src/ui/layout/frame/tests.rs#L195)
- **测试运行器的可信度。** 故意令虚拟机无法运行时，运行器必须给出失败退出状态。原生运行器拒绝覆盖已有产物目录后，目录里预先放置的文件必须完好。这两项分别防止未执行的用例被报为通过，以及已有文件被误删。 [环境不可用时的退出状态](../../../../tests/runner/test_reporting.py#L31) · [保留已有产物](../../../../tests/runner/test_runner_safety.py#L43)
