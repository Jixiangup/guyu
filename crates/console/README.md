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
| 搜索台 | `⌘K` 或顶栏「搜索」打开；结果是「打开已有媒体」与「创建点播」的统一列表，每行带海报缩略图；选中项的预查结果（海报、标题、年份、更新进度、简介）显示在列表上方。`↑↓` 选择、`Enter` 或点击直接执行 |
| 扩展 | 已安装列表、官方目录安装、离线压缩包安装（桌面端）、按扩展声明编辑配置 |
| 设置 | 连接状态、外观、宿主配置（存储值/环境变量/默认值分层展示）、关于 |

选集网格里每格是一集，状态有未播出、未点播、点播中、待选源、失败、已入库六种，选中是独立的一层描边。`Shift` 点击选区间；集号输入框与网格双向同步；一季超过 100 集按 100 集分页。

点播没有选集时等于「全部已播」。宿主单次最多接收 100 个集号，超出由客户端拆成多个任务，每批带序号幂等键（`studio-{media}-{season}-{index}-{total}` 的摘要形式），重试不会重复建任务。幂等键只接受可见 ASCII，所以片名这类中文内容按 FNV-1a 摘要拼进键里，不会出现「幂等键须由 1 到 255 个可见 ASCII 字符组成」。

## 连接

登录窗口是 920×600 的固定小窗，启动时居中于主显示器可用区域，并主动激活到前台。

连接成功后**新开一个 1440×900 的主界面窗口**（居中，并按屏幕可用区钳制），再关掉登录窗口。GPUI 只提供 `resize`、没有移动窗口的接口，原地放大后窗口位置仍停在登录窗左上角，右侧会顶出屏幕——所以走「换窗口」而不是「放大窗口」。输入宿主地址与 API Key，「测试连接」只验证凭据，「连接」验证通过后才进入主界面；失败留在原窗口并保留输入。

- 浏览器版只能同源请求：地址固定为当前页面来源且不可编辑。
- 地址与 API Key 只保存在进程内存，不写偏好文件、不写日志。
- 主题选择会写入本机偏好：桌面 `~/.guyu/console.json`，浏览器 `localStorage`。偏好里只有外观，没有凭据与业务数据。

## 数据来源

**媒体属于宿主。** 控制台通过 `GET /api/v1/media` 读取片库，通过 `GET /api/v1/tasks` 读取任务；不在本地保存媒体副本，也不自己从任务里拼媒体——否则同一部影片会在不同客户端显示出不同的集数。

宿主侧的 `crates/guyu/src/media.rs` 负责把任务上的元数据聚合成媒体记录，`State::list_media` 提供数据，`/api/v1/media` 与 `/api/v1/media/{id}` 对外暴露。等宿主有了独立的媒体表与入库流程，只需要换掉 `list_media` 的实现，HTTP 契约不变。

控制台侧只有一个形状转换（`studio/adapter.rs`）：宿主的 `MediaRecord` → 界面用的 `Media`，再用任务（运行）补上「哪些集已入库、失败、待选源」。

写操作走真实接口：点播 `create_task` + `start_task`，重试 `retry_task`，候选确认 `confirm_candidate`；连接后订阅 `subscribe_tasks` 更新进度。

搜索台的结果是一个统一列表，没有单独的「创建」按钮：片库匹配项与「创建点播」项并排放，`↑↓` 移动、`Enter` 或点击当前项直接执行。片库没有匹配时「创建点播」就是第一项，选中回车即可。

输入停下 350ms 后会调 `POST /api/v1/metadata/preview` 预查数据源，匹配结果写进列表上方的预查行与「创建点播」这一项的副标题（例如标题「创建点播「我的世界你好」」、副标题「tmdb · 2025 · 更新至第 36 集」），预查行还显示海报与简介；创建时会带上 `decision_params.tmdb_id` 钉住这条结果，避免创建后又匹配到别的片子。宿主没装元数据扩展时提示「无法预查」，不会静默失败。

### 无障碍

界面代码必须满足 `.agents/rules/accessibility.md`。控制台侧的落地方式：

- 可点击卡片（海报、泳道卡、待处理卡、集格子、搜索行）统一用 `guyu_ui::CardButton`——它用 base 的按钮承载交互，因此 Tab 能到、Enter/Space 能激活、读屏能念出名字；用 `div().on_click()` 拼出来的区域在无障碍树里不存在。
- 名字写「动作 + 对象」：`打开 雾隐之城`、`创建点播 世界你好`、`第 3 集，已入库`。
- 图标按钮带 tooltip + 可访问名；`TextField` 带 `aria_label`。
- 选中态除了背景与左侧竖条，还会把「已选中」拼进可访问名（base 按钮没有 `aria_selected`）。
- 无头测试用 `window.try_find` 断言 role 与名字，见 `tests/studio_ui.rs` 的 `search_items_expose_role_and_name`、`poster_tiles_are_real_buttons`。

**真机辅助技术未实测**：VoiceOver / 讲述人 / Orca 都还没跑过，只验证了输出的语义。

### 扩展配置

扩展在 manifest 里声明 `config`，控制台按声明渲染表单：

- `secret` 字段永不回显原文，只显示「已设置 / 未设置」；留空提交表示保持原值。
- 普通字段留空提交为 `null`，即清掉保存值、恢复声明里的默认值。
- 数字字段在界面上先校验，不合法就地提示，不发请求。
- 枚举字段渲染成按钮组，布尔字段渲染成开关。

读取走 `GET /api/v1/extensions/{id}/config-status`，保存走 `PATCH .../config`（局部更新，只提交改动的字段）。配置保存在宿主，不在控制台。

扩展声明的独立动作（`actions`，例如 `transfer-quark` 的「开始授权」「完成授权」「查看授权状态」）在已安装列表里逐项显示为按钮，走 `POST /extensions/{id}/actions/{action_id}`。结果文本里的第一个 `http(s)` 链接会自动用系统浏览器打开，结果下方保留「在浏览器打开」「复制链接」两个入口——夸克授权就是「点开始授权 → 浏览器确认 → 点完成授权」这条路径。

### 扩展能力授权

扩展调用受控能力（如 `http.fetch`）前需要用户批准对应能力与域名范围。控制台的流程：

1. 连上宿主后读取所有已安装扩展的批准记录（`GET /extensions/{id}/grants`）。
2. 发起会用到扩展的操作前先预检（元数据预查、点播）。没批准就把操作挂起、拉起授权弹层。
3. 弹层列出扩展**声明过的**能力与域名，用户可逐项选择；不能批准超出声明的范围。
4. 批准后自动继续挂起的操作；点「取消」则放弃，操作不执行。

预检只覆盖这次操作真正会调用的扩展。预查只要元数据扩展（输入输出都是 `query` 的那一类）；建任务（用片名点播、详情页点播）按宿主的默认方案（`GET /api/v1/profile`）预检，只检查方案里的步骤扩展。装在目录里但**没进方案**的扩展不会被要求配置或授权——例如默认方案用 `decider-user-choice` 时，装了 `decider-ai` 也不会挡住建任务。默认方案在连接后与刷新扩展列表时重新读取；读不到时扩展页会提示，建任务前的预检随之跳过。

`http.fetch` 的域名范围可能来自扩展的地址类配置（例如 PanSou 地址）。宿主按当前配置计算这份范围并在扩展列表里回显，所以**地址没填时没有可批准的域名**：弹层把能力标成「待配置」、不发出必然被宿主 422 拒绝的空范围，并给出「去配置」按钮——保存地址后控制台重读扩展声明，再自动回到授权弹层，继续原来的操作。直接关掉配置则放弃挂起的操作。

批准记录只存在宿主（`PUT /extensions/{id}/grants`）。没读到记录时按「未授权」处理——宁可多问一次，也不要让请求带着未知状态发出去。

### 本机只存软件设置

`~/.guyu/console.json` 里只有软件设置：主题，以及上次成功连接的地址、名称与 API Key（登录页「记住连接」默认开启，可取消）。文件权限是 `0600`，只有当前用户能读。

`GUYU_HOME` 可以整体换掉这个目录，便于便携使用与测试隔离；Windows 上没有 `HOME` 时退回 `USERPROFILE`。

**业务数据一律不放本机**：媒体、季、集、运行进度都由宿主持有，控制台重装或换机器后数据不会丢。

## 主题

主题由 `guyu-ui` 的 `GuyuTheme` 描述，可序列化成 JSON 主题包，字段由 `crates/ui/theme.schema.json` 校验。当前支持夜与纸两套调色板，切换后写入 `~/.guyu/console.json`。主题只改视觉令牌，不改组件结构与宿主契约。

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
| `GUYU_STUDIO_QUERY` | 预填搜索词并打开搜索台，用于核对元数据预查与海报 |

搜索台与详情页的海报来自元数据源给出的 `poster_url`：桌面端用内置的 `reqwest` HTTP 客户端下载（`studio::image_client`），图片加载失败时退回标题首字占位，不影响列表与操作。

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
- 浏览器版没有本地文件系统，离线安装（压缩包）只在桌面端可用；在线安装两端都可用。
- 设置页展示的是宿主全局配置，目前只读；扩展自己的配置在扩展页里编辑（见下）。

控制台不发布到 crates.io（`publish = false`）。WASM 库目标名是 `console`；浏览器产物由 `cargo xtask build-console-web` 生成到 `dist/console`，本地预览走 `cargo xtask console-web` 提供同源代理。
