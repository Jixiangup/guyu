# 交付说明：控制台迁移到 gpui-base + 自有组件库

分支 `console-base-ui`，24 个提交，未推送。本文说明做了什么、验证了什么、还差什么。

## 一眼看完

| 目标 | 结果 |
| --- | --- |
| 移除 `gpui-kit` 的 styled component 层 | 完成。`cargo tree -p console -p guyu-ui \| grep gpui-component` → 0 |
| `crates/ui` 成为可复用的自有组件库 | 完成。11 个组件 + 语义主题 + JSON 主题包 |
| 按锁定原型实现控制台界面 | 完成。登录、剧场、片库、详情、选集、演职员、追更、简介、运行、抽屉、搜索台 |
| 桌面与 Web 一致 | 完成。同一套视图，差异只在窗口外框；WASM 产物已实测 |
| 主题系统（JSON 主题包） | 完成。schema + 两套官方主题 + 差异合并 + 持久化 |
| 按段提交、不推送 | 完成。24 个提交，工作树干净 |

## 提交分段

**组件库（4 个）**

| 提交 | 内容 |
| --- | --- |
| `1a467ae` | `guyu-ui` 关闭 component feature；6 个组件改用 base 原语；新增语义主题 |
| `b70dfdf` | 主题实现 serde，`from_json` / `to_json` |
| `900a278` | 主题 JSON Schema、差异合并 `from_json_patch`、官方 `themes/{night,paper}.json` |
| `a538c5e` | Button（5 变体×4 尺寸）、TextField、Pill、PosterTile、EmptyState |

**视图模型与状态（3 个）**

| 提交 | 内容 |
| --- | --- |
| `9d6af82` | `Media` / `Season` / `EpisodeState` / `Run` 等模型 + 演示数据 |
| `c77e480` | 路由、浮层、登录表单、选集、追更、拆批提交 |
| `9ffecac` | `Platform` 四端判定 + 登录界面 |

**界面与交互（5 个）**

| 提交 | 内容 |
| --- | --- |
| `9fa369e` | 外壳 + 剧场/片库/运行骨架 |
| `32e2f04` | 详情页 + 五个浮层 |
| `6be4f08` | 全部按钮接线；修海报色相 |
| `7745057` | 单条 52px 标题栏；窗口控件与导航同居一行 |
| `3c87e3e` | 红绿灯垂直居中；追更排期输入 |

**接真实宿主（4 个）**

| 提交 | 内容 |
| --- | --- |
| `32ff733` | 登录改走真实 `guyu-client` |
| `2d0480e` | 任务聚合为媒体的适配层 |
| `4e011ab` | 点播/重试/候选确认接真实接口 |
| `db9dd9f` | 订阅任务事件流 |

**收尾（5 个）**

| 提交 | 内容 |
| --- | --- |
| `e20c3ed` | 删除旧工作台（约 1.5 万行），桌面与 Web 统一 |
| `ba0d6de` | 浏览器版布局对齐 + WASM 实测 |
| `c5f3ca9` | 空片库用片名创建点播 |
| `5c62b2b` | 主题持久化 |
| `dea151e` / `47c5749` | README 重写、截图入库、⌘A 全选 |

## 验证证据

**编译与静态检查**

```
cargo test -p console -p guyu-ui            9 个测试目标全绿
cargo test --workspace                      全绿
cargo clippy -p console -p guyu-ui          0 warning
cargo fmt --all --check                     通过
cargo doc -p console -p guyu-ui --no-deps   通过，无坏链接
cargo check --target wasm32-unknown-unknown 通过
```

**真实宿主联调**（host 日志为证）

```
POST /api/v1/tasks           201  任务已创建
POST /api/v1/tasks/3/start   202  任务已开始
GET  /api/v1/tasks           200
GET  /api/v1/events/stream   200  事件 SSE 连接建立
```

`crates/console/tests/live_host.rs` 是可重复的联调测试：未设置环境变量时跳过，设置后真实创建并启动一个任务。

**无头窗口集成测试**（`crates/console/tests/studio_ui.rs`，6 个）

用真实按钮派发点击：搜索按钮开搜索台、预设按钮换选集、剧场/运行切页、无 client 时点播给出提示而不是假装成功、全选动作覆盖已播集、平台窗口控件映射。

**截图**（`docs/design/`，15 张）

- 桌面 10 张：登录成功/失败、剧场、片库、详情、运行、搜索台、演职员、简介、追更设置、运行抽屉、纸主题
- 浏览器 5 张：登录、剧场、片库、详情、运行

## 关键设计决定

1. **适配层是这次的核心设计。** 宿主没有媒体实体，`studio/adapter.rs` 把 `TaskRow` 聚合成界面需要的 `Media`，字段名与目标契约 `GET /api/v1/media/{id}` 逐字对齐。宿主补上媒体接口后只换数据源，界面不动。
2. **平台差异收敛到运行时枚举。** 页面代码不写 `cfg(target_arch)`，四端差异只在 `studio/platform.rs`：标题栏高度、左右内边距、窗口控件位置。
3. **事件流只补丁不新建。** 事件到达时更新已有运行，不新建运行——避免事件与列表数据打架。
4. **拖动区必须是独立元素。** 最初把 `start_window_move` 挂在整条标题栏上，点击任何按钮都会先触发拖动；改成只让中间空白区响应。
5. **主题只改令牌。** 主题包不能改组件结构、数据来源或宿主契约，这是「主题」与「扩展」的边界。

## 已知限制（需要在验收时知情）

| 限制 | 原因 | 影响 |
| --- | --- | --- |
| 演职员、季结构、播出状态来自演示数据 | 宿主 `MediaInfo` 没有这些字段，TMDb 扩展没取 | 真实宿主上这些区块为空或退回单季 |
| 追更不会真的定时检查 | 宿主没有订阅调度器实现 | 排期能存能显示，但不会触发点播 |
| 浏览器侧只验证了渲染 | gpui-web 只处理真实指针事件，CDP 合成的 `PointerEvent` 不触发命中测试 | 浏览器交互未自动化验证 |
| 键盘快捷键未在真窗口验证 | 无头窗口不会把 action 派发到视图的 `on_action` | 键映射已注册、动作已接线、状态方法有单测，但端到端未实测 |
| 详情页运行历史 | 聚合媒体的运行来自 `GET /tasks`，分集聚合存在近似 | 稀疏集号的展示可能不完全精确 |
| 设置页、扩展页未迁移 | 原型范围外 | 新界面没有这两个入口 |

## 怎么验收

```sh
git switch console-base-ui
cargo run -p console          # 桌面版：登录 → 剧场 → 详情 → 选集 → 运行
cargo xtask console-web       # 浏览器版：http://127.0.0.1:8080
```

想直接看界面不连宿主：`GUYU_STUDIO_ROUTE=detail:m1 cargo run -p console`；
浏览器用 `http://127.0.0.1:8080/#studio-demo/detail/m1`。

建议重点检查：标题栏四种平台形态（`GUYU_STUDIO_PLATFORM=windows` 等）、集网格的六种状态与 Shift 区间选择、`⌘K` 搜索台与 `⌘A` 全选、主题切换后重启是否记住。
