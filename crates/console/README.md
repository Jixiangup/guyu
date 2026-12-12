# Guyu 控制台

Guyu 的图形界面。连接一个 Guyu 宿主，浏览媒体、选集点播、追更并查看运行状态；任务始终由所连接的宿主执行，控制台自己不下载、不转存。

桌面版与浏览器版是**同一套界面**：同样的视图、组件与主题，只有窗口外框不同（浏览器没有窗口控件）。界面只依赖 `guyu-ui`（自有组件库）、`guyu-client`（HTTP 契约）与 GPUI 的 base 层，不使用 `gpui-kit` 的 styled component 层。

安装 `rustup` 与本平台的 GPUI Kit 构建依赖，从仓库根目录运行：

```sh
cargo run -p console      # 桌面版
cargo xtask console-web   # 浏览器版，http://127.0.0.1:8080
```

## 界面

| 区域 | 内容 |
| --- | --- |
| 标题栏（52px） | 品牌、剧场／运行切换、待处理计数、搜索、主题；macOS 用系统红绿灯，Windows／Linux 自绘窗口按钮 |
| 剧场 | 主推影片与简介、追更中、待补齐、全部影片 |
| 片库 | 全部／剧集／电影／动画／综艺 五个过滤项与海报墙 |
| 媒体详情 | 面包屑、海报、播出状态、导演与主演、简介（超三行折叠）、点播、季切换、选集网格、演职员、运行历史 |
| 运行 | 待处理事项、搜索→校验→决策→转存→下载→发布 六条泳道、运行抽屉（步骤／分集／候选／日志） |
| 搜索台 | `⌘K` 或顶栏「搜索」打开；输入过滤，可「用「片名」创建点播」 |

选集网格里每格是一集，状态有未播出、未点播、点播中、待选源、失败、已入库六种，选中是独立的一层描边。`Shift` 点击选区间；集号输入框与网格双向同步；一季超过 100 集按 100 集分页。

点播没有选集时等于「全部已播」。宿主单次最多接收 100 个集号，超出由客户端拆成多个任务，每批带序号幂等键（`studio-{media}-{season}-{index}-{total}`），重试不会重复建任务。

## 连接

登录窗口是 920×600 的固定小窗，启动时居中于主显示器可用区域，并主动激活到前台；连接成功后放大为 1440×900。输入宿主地址与 API Key，「测试连接」只验证凭据，「连接」验证通过后才进入主界面；失败留在原窗口并保留输入。

- 浏览器版只能同源请求：地址固定为当前页面来源且不可编辑。
- 地址与 API Key 只保存在进程内存，不写偏好文件、不写日志。
- 主题选择会写入本机偏好：桌面 `~/.config/guyu/console.json`（尊重 `XDG_CONFIG_HOME`／`APPDATA`），浏览器 `localStorage`。偏好里只有外观，没有凭据。

## 数据来源

宿主目前只提供任务（`GET /api/v1/tasks`）与任务上的元数据快照，没有媒体实体。`src/studio/adapter.rs` 负责把任务聚合成界面需要的「媒体」：聚合键优先用元数据 `media_id`，退化到「片名 + 季」；分集状态从每条任务的 `items` 合并。

这一层的字段名与目标契约 `GET /api/v1/media/{id}` 对齐——宿主补上媒体接口后**只换数据源、界面不动**。

**默认从空开始。** 不设置 `GUYU_STUDIO_DEMO` 时，界面不载入任何演示数据；连上宿主后看到的就是宿主上的真实任务与元数据。

### 元数据快照

为了在宿主这次没返回元数据时（扩展被卸载、换了机器）仍能显示海报与简介，控制台把**不随时间变化的字段**缓存到本机：`~/.config/guyu/snapshot.json`（浏览器为 `localStorage`）。

只缓存标题、原名、年份、简介、来源与演职员。**季与集一律不缓存**——那些会随宿主更新，缓存会让界面停在旧的一集上。宿主给出的值总是优先于快照。

写操作已经接真实接口：点播走 `create_task` + `start_task`，重试走 `retry_task`，候选确认走 `confirm_candidate`；连接后订阅 `subscribe_tasks` 事件流更新进度，断流时标题栏标「离线」。

## 主题

主题由 `guyu-ui` 的 `GuyuTheme` 描述，可序列化成 JSON 主题包，字段由 `crates/ui/theme.schema.json` 校验。当前支持夜与纸两套调色板，切换后写入本机偏好。主题只改视觉令牌，不改组件结构与宿主契约。

## 开发辅助

以下环境变量只影响界面渲染，不改变宿主 HTTP 契约与生产入口：

| 变量 | 作用 |
| --- | --- |
| `GUYU_STUDIO_DEMO` | 载入演示数据。**不加这个变量时界面从空开始，只显示宿主的真实数据** |
| `GUYU_STUDIO_ROUTE` | 直接进入 `library`／`runs`／`detail:<media_id>`（配合 `GUYU_STUDIO_DEMO` 使用） |
| `GUYU_STUDIO_OVERLAY` | 打开浮层：`search`／`drawer`／`cast`／`overview`／`follow` |
| `GUYU_STUDIO_THEME` | `paper` 启动即用纸主题 |
| `GUYU_STUDIO_PLATFORM` | `windows`／`macos`／`linux`／`web`，在单机上核对四端标题栏 |
| `GUYU_STUDIO_ORIGIN` | 窗口初始位置，形如 `20,20` |
| `GUYU_STUDIO_SERVER` / `GUYU_STUDIO_KEY` | 预填登录表单 |
| `GUYU_STUDIO_AUTOCONNECT` | 启动后立即发起一次连接，用于联调真实宿主 |

浏览器版用 `#studio-demo/theater`、`#studio-demo/library`、`#studio-demo/detail/<id>`、`#studio-demo/runs` 直接进入对应页面核对渲染。

## 构建与测试

```sh
cargo test -p console                                   # 单元测试 + 无头窗口集成测试
cargo test -p console --test live_host                  # 需要真实宿主，未设环境变量时跳过
cargo xtask build-console-web                           # 产出 dist/console
cargo doc -p console --no-deps
```

`live_host` 联调测试需要先起宿主：

```sh
GUYU_API_KEY=local-demo-key-1234 GUYU_LISTEN_ADDR=127.0.0.1:5399 cargo run -p guyu
GUYU_STUDIO_TEST_SERVER=http://127.0.0.1:5399 GUYU_STUDIO_TEST_KEY=local-demo-key-1234 \
    cargo test -p console --test live_host
```

## 已知限制

- 浏览器版的鼠标点击无法用 CDP 合成事件驱动（gpui-web 只处理真实指针事件），因此浏览器侧只验证过渲染与布局；交互验证在桌面端的无头窗口测试与宿主请求日志里。
- 演职员、季、播出状态依赖元数据字段，宿主目前没有这些字段，由演示数据提供。
- 追更的排期与界面完整，但宿主还没有调度器，不会真的定时检查更新。
- 设置页与扩展页尚未迁移到新界面。

控制台不发布到 crates.io（`publish = false`）。WASM 库目标名是 `console`；浏览器产物由 `cargo xtask build-console-web` 生成到 `dist/console`，本地预览走 `cargo xtask console-web` 提供同源代理。
