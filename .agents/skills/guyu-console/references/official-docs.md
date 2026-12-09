# GPUI Kit 中文文档阅读索引

按官方 [v0.13 文档侧栏](https://gpui-kit.com/zh-CN/docs/) 的 42 个入口整理。升级 GPUI Kit 时，以锁文件、发布包源码和版本对应的示例为准。下表指向原文，记录 Guyu 的取用场景。

| 文档 | 在 Guyu 中何时使用 |
| --- | --- |
| [GPUI Kit](https://gpui-kit.com/zh-CN/docs/) | 确定 GPUI、Kit、Base、Component、Shell 的职责及成熟度。 |
| [Installation](https://gpui-kit.com/zh-CN/docs/installation/) | 确定 Rust 版本、目标平台构建依赖和 feature。 |
| [Getting Started](https://gpui-kit.com/zh-CN/docs/getting-started/) | 窗口启动、`init`、单窗 Root 和异步 `open_window`。 |
| [Entity](https://gpui-kit.com/zh-CN/docs/entity/) | 需要跨帧 model 或共享 handle 时核对强弱引用及订阅生命周期。 |
| [Context](https://gpui-kit.com/zh-CN/docs/context/) | 确认更新实体、窗口或 Global 所需上下文及延迟更新时机。 |
| [Window](https://gpui-kit.com/zh-CN/docs/window/) | 在目标窗口处理焦点、输入与视口，窗口恢复单独使用窗口 bounds。 |
| [Multi Window](https://gpui-kit.com/zh-CN/docs/multi-window/) | 多窗口共享模型，各自处理导航、焦点和关闭资源。 |
| [ElementId](https://gpui-kit.com/zh-CN/docs/element_id/) | 为重排内容、重复动作和语义节点选择稳定身份。 |
| [Focus](https://gpui-kit.com/zh-CN/docs/focus/) | `FocusHandle`、Tab stop、切页后备焦点与浮层恢复。 |
| [SharedString](https://gpui-kit.com/zh-CN/docs/shared-string/) | 持久显示文本在 UI 层共享，复制内容成本单独观察。 |
| [Render](https://gpui-kit.com/zh-CN/docs/render/) | 根据跨帧状态组合视图，核对更新与失效。 |
| [RenderOnce](https://gpui-kit.com/zh-CN/docs/render-once/) | 把属性完备的值型控件做成可复用组件。 |
| [Style](https://gpui-kit.com/zh-CN/docs/style/) | 主题令牌、rem、分栏伸缩、滚动与焦点环裁切。 |
| [Action](https://gpui-kit.com/zh-CN/docs/action/) | 按钮、菜单、快捷键走同一指令，跨页面指令由共同 owner 处理。 |
| [KeyBinding](https://gpui-kit.com/zh-CN/docs/keybinding/) | 焦点路径、键位优先级、实际快捷键提示与原生菜单。 |
| [Event](https://gpui-kit.com/zh-CN/docs/event/) | 可观察的语义事件、视图失效和底层指针事件各自处理。 |
| [Task](https://gpui-kit.com/zh-CN/docs/task/) | 保留异步任务、在切换会话时取消订阅，处理已提交的外部操作。 |
| [Global](https://gpui-kit.com/zh-CN/docs/global/) | 全局服务和主题有明确 owner，功能页状态放在功能实体。 |
| [View Cache](https://gpui-kit.com/zh-CN/docs/view-cache/) | 测出重绘问题后才缓存，核对空间约束及失效条件。 |
| [Element](https://gpui-kit.com/zh-CN/docs/element/) | 确有自定义控件时区分 layout、prepaint、paint 和语义。 |
| [Paint](https://gpui-kit.com/zh-CN/docs/paint/) | 自绘需要明确 clipping、命中、键盘和语义。 |
| [TextSystem](https://gpui-kit.com/zh-CN/docs/text-system/) | 检查字形覆盖、度量、换行以及组合输入的索引边界。 |
| [Geometry](https://gpui-kit.com/zh-CN/docs/geometry/) | 避免混淆窗口视口、逻辑像素和设备像素。 |
| [Animation](https://gpui-kit.com/zh-CN/docs/animation/) | 过渡有真实状态、固定身份，并支持减少动态效果。 |
| [Testing](https://gpui-kit.com/zh-CN/docs/test/) | 用生产视图测试实际键盘、指针、焦点、模型及语义，不同平台分别实测。 |
| [Accessibility](https://gpui-kit.com/zh-CN/docs/accessibility/) | 核对 role、name、state、action、实际焦点和播报。 |
| [WebAssembly](https://gpui-kit.com/zh-CN/docs/webassembly/) | 区分编译、首个可操作帧、两种图形后端和 Web 的实际输入环境。 |
| [Images](https://gpui-kit.com/zh-CN/docs/image/) | 图片有确定布局与回退，远端缓存考虑凭据和响应策略。 |
| [Icons & Assets](https://gpui-kit.com/zh-CN/docs/assets/) | 图标随原生资源和静态站部署，验证同源路径、MIME 和许可证。 |
| [Fonts](https://gpui-kit.com/zh-CN/docs/fonts/) | 首窗前注册真实 family，检查字重、长中文及无 CJK 系统字体时的回退。 |
| [I18N](https://gpui-kit.com/zh-CN/docs/i18n/) | 译文整句管理，切换语言刷新菜单，按目标语言验证布局。 |
| [SystemNotification](https://gpui-kit.com/zh-CN/docs/system-notification/) | 需要系统通知时检查权限和平台差异，从通知返回真实任务。 |
| [Native Extensions](https://gpui-kit.com/zh-CN/docs/native-extension/) | 接入系统菜单或子视图时验证窗口句柄、焦点和缩放。 |
| [WebView](https://gpui-kit.com/zh-CN/docs/webview/) | 对照平台边界，Guyu 桌面继续采用 GPUI 原生渲染。 |
| [Mobile](https://gpui-kit.com/zh-CN/docs/mobile/) | 评估其他平台时核对目标适配器、实际依赖和真机行为。 |
| [Packaging](https://gpui-kit.com/zh-CN/docs/packaging/) | 验证发布包身份、架构、系统库、资源、签名和干净机器启动。 |
| [Auto Update](https://gpui-kit.com/zh-CN/docs/auto-update/) | 按安装来源验证下载、身份、升级、失败后的恢复。 |
| [Design Guides](https://gpui-kit.com/zh-CN/docs/design-guides/) | 设计任务、视觉与交互验收。使用原文规范。 |
| [Coding Guides](https://gpui-kit.com/zh-CN/docs/coding-guides/) | 设置应用壳、功能、组件和状态所有权。使用原文规范。 |
| [FAQ](https://gpui-kit.com/zh-CN/docs/faq/) | 核对 `gpui-pre` 快照、GPUI Fast 和配套版本。 |
| [Comparison](https://gpui-kit.com/zh-CN/docs/comparison/) | 确定能力与测试目标，实际表现以 Guyu 的产物为准。 |
| [FPS Monitor](https://gpui-kit.com/zh-CN/docs/fps/) | 测活跃任务与滚动时区分 draw 吞吐、present 和实际刷新率。 |

侧栏控件另见 [Sidebar](https://gpui-kit.com/zh-CN/component/sidebar/)，其中具体构造和键盘行为需核对 [v0.13.0 源码](https://github.com/longbridge/gpui-kit/tree/v0.13.0/crates/component/src/sidebar)。
