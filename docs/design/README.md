# 控制台界面截图（实测）

这些截图由 `cargo run -p console` 的真实 GPUI 窗口抓取（macOS，Retina 2x），
不是设计稿。用于对照 `prototype/index.html` 检查实现是否与锁定的原型一致。

抓取方式：用 `GUYU_STUDIO_*` 环境变量让窗口开在固定位置并进入指定页面，再用
`osascript` 读取窗口 bounds 后按坐标裁剪，避免把桌面背景或系统弹窗裁进来。

| 文件 | 界面 |
| --- | --- |
| `studio-login.png` | 登录窗口（920×600） |
| `studio-login-error.png` | 登录失败：真实宿主返回 401，错误就地展示 |
| `studio-theater.png` | 剧场：标题栏（前进/后退/刷新 + 四处导航）、主视觉（背景图 + 轮播）、追更中、待补齐、全部影片 |
| `studio-theater-carousel.png` | 剧场主视觉轮播：右下角上一部／下一部、圆点与 `1/2` 位置，按 `←`/`→` 也能切换 |
| `studio-hero-crossfade.png` | 主视觉切换的中间帧（交叉淡入进行中），用于确认不是硬切 |
| `studio-library.png` | 片库：类型过滤与海报墙 |
| `studio-detail.png` | 媒体详情：档案头、选集、演职员 |
| `studio-runs.png` | 运行：需要处理／进行中／最近完成三组清单 |
| `studio-drawer.png` | 运行抽屉：步骤、分集与失败原因 |
| `studio-search.png` | 搜索台（重构前）：片库匹配与「创建点播」在同一张列表里；浮层现在是「剧场」与「数据源」两组，待重新抓图 |
| `studio-search-page.png` | 搜索页（新）：大搜索框、全部／剧集／电影／动画／综艺筛选，结果按剧集与电影分组；本次为空查询状态 |
| `studio-cast.png` | 演职员弹层 |
| `studio-overview.png` | 简介弹层（长简介按段展示） |
| `studio-extensions.png` | 扩展页：已安装、官方目录、离线安装 |
| `studio-extension-config.png` | 扩展配置弹层（以 TMDb 为例） |
| `studio-follow.png` | 追更设置弹层（每周几、播出时刻、查找策略） |
| `studio-paper.png` | 纸主题下的剧场 |

### 浏览器版

由 `cargo xtask console-web` 构建并用 Chrome 的 SwiftShader 软件后端抓取，
用于核对「桌面与 Web 是同一套界面」：

| 文件 | 界面 |
| --- | --- |
| `web-login.png` | 页面内居中的登录卡片（地址固定为页面来源） |
| `web-theater.png` | 剧场 |
| `web-library.png` | 片库 |
| `web-detail.png` | 媒体详情 |
| `web-runs.png` | 运行 |

浏览器版没有窗口控件，其余排版与桌面版一致；宽屏时内容限宽 1560 居中。

用 `#studio-demo/theater`、`#studio-demo/library`、`#studio-demo/detail/m1`、
`#studio-demo/runs` 可以直接进入对应页面核对渲染，不带这个前缀就是正常启动路径。

## 复现方式

截图依赖 macOS 的窗口捕获，仅作为开发期核对手段：

```sh
# 直接进入某个页面（开发辅助，不影响正常启动）
GUYU_STUDIO_ROUTE=library cargo run -p console
GUYU_STUDIO_ROUTE=detail:m1 GUYU_STUDIO_OVERLAY=cast cargo run -p console
GUYU_STUDIO_ROUTE=theater GUYU_STUDIO_THEME=paper cargo run -p console

# 旧工作台仍可启动
GUYU_CONSOLE_WORKBENCH=1 cargo run -p console
```

`GUYU_STUDIO_ROUTE`、`GUYU_STUDIO_OVERLAY`、`GUYU_STUDIO_THEME`、`GUYU_STUDIO_ORIGIN`
只在直接运行视图中生效，宿主的 HTTP 契约与生产入口不受影响。

> [!NOTE]
> 浏览器版的鼠标点击无法用 CDP 合成事件驱动：gpui-web 只处理真实指针事件，
> 合成出来的 `PointerEvent` 不会触发命中测试。上面的浏览器截图因此验证的是
> **渲染与布局**；交互仍以桌面端的无头集成测试和宿主请求日志为准。

联调真实宿主时还有三个变量：`GUYU_STUDIO_SERVER` 与 `GUYU_STUDIO_KEY` 预填登录
表单，`GUYU_STUDIO_AUTOCONNECT=1` 启动后立即发起一次连接。用它们可以一次性验证
「登录 → 真实 `guyu-client` 请求 → 进入主界面」这条链路：

```sh
# 另一个终端先起宿主
GUYU_API_KEY=local-demo-key-1234 GUYU_LISTEN_ADDR=127.0.0.1:5399 cargo run -p guyu

# 控制台自动连接；换成错误的 Key 会看到就地报错
GUYU_STUDIO_SERVER=http://127.0.0.1:5399 \
GUYU_STUDIO_KEY=local-demo-key-1234 \
GUYU_STUDIO_AUTOCONNECT=1 \
cargo run -p console
```

## 标题栏（桌面端）

桌面端隐藏系统标题栏，导航与窗口控件都画在同一条 52px 横条上：

| 平台 | 左侧 | 右侧 | 说明 |
| --- | --- | --- | --- |
| macOS | 系统红绿灯 + 品牌 + 导航 | 待处理 / 搜索 / 主题 | 内容从红绿灯之后开始，留 78px |
| Windows | 品牌 + 导航 | 待处理 / 搜索 / 主题 + 最小化·最大化·关闭 | 标题栏按钮 46×52，悬停高亮，关闭悬停变红 |
| Linux | 品牌 + 导航 | 待处理 / 搜索 / 主题 + 圆形按钮 | 26px 圆钮，靠右 12px 内边距 |
| Web | 品牌 + 导航 | 待处理 / 搜索 / 主题 | 没有窗口，不画任何窗口控件 |

只有标题栏中间的空白区（`titlebar-drag-region`）响应拖动，导航与操作按钮保留各自的命中区——否则点击会被窗口拖动吞掉（这条在无头集成测试里踩到过）。

登录窗口复用同一条标题栏规则：桌面端一条 52px 的「连接到谷雨」标题条，Web 端没有标题条、直接是居中的卡片。

用 `GUYU_STUDIO_PLATFORM=windows|macos|linux|web` 可以在一台机器上强制切换四端，核对标题栏与登录窗口布局；它只影响界面渲染，不改宿主契约。
