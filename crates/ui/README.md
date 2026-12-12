# guyu-ui

Guyu 控制台共享界面组件库。它把控制台各页面重复的布局、反馈和列表样式抽成有独立
API 的组件，供 `console` 与构建同类界面的社区应用复用以保持风格统一。

`guyu-ui` 只依赖 [`gpui-kit`](https://crates.io/crates/gpui-kit) 的 **base** 与
**assets** 两层，不使用它的 styled component 层——外观、变体与密度都由本 crate
自己定义，这样官方控制台与社区插件能共用一套可定制的视觉语言。本 crate 不依赖
Guyu 的 HTTP、客户端或宿主类型。状态、请求、命令、键盘路径和业务文案都由调用方持有；
组件只负责布局、主题令牌与反馈语义。

## 安装

```toml
[dependencies]
guyu-ui = "0.1"
# 只要 base 与 assets：本 crate 不依赖 gpui-kit 的 styled component 层。
gpui-kit = { version = "0.13", default-features = false, features = ["gpui-pre", "assets"] }
```

组件库要求宿主先调用 `gpui_kit::init(cx)`，再调用一次 `GuyuTheme::install(cx)` 安装
主题；两者都在创建窗口之前完成。

## 主题包

主题由 [`GuyuTheme`] 描述，可序列化成 JSON 主题包。仓库里随包分发两份官方主题：
`themes/night.json`（夜）与 `themes/paper.json`（纸），同时作为模板。

```rust
use guyu_ui::{ActiveTheme as _, GuyuTheme};

// 完整主题包：直接解析
let theme = GuyuTheme::from_json(&std::fs::read_to_string("themes/night.json")?)?;

// 只写差异的主题包：合并到基准主题上
let base = GuyuTheme::dark();
let theme = GuyuTheme::from_json_patch(&base, r##"{ "status": { "accent": "#22d3eeff" } }"##)?;

theme.install(cx);
```

主题作者把 `theme.schema.json` 放到自己的 `theme.json` 旁边，并加上
`"$schema": "./theme.schema.json"`，主流编辑器就会给出字段补全和取值校验。
schema 由 `cargo run -p guyu-ui --example theme_schema` 生成，`crates/ui/theme.schema.json`
是提交进仓库的产物；改了主题结构要重新生成并一起提交。

主题包只能改视觉令牌（颜色、圆角、间距、字体、动效），不能改组件结构、数据来源或宿主
契约——这是「主题」与「扩展」两层能力的边界。

## 组件

| 组件 | 用途 |
| --- | --- |
| `Button` | 5 种变体 × 4 档尺寸；焦点、Enter/Space、禁用与 Tab 顺序沿用 gpui-base |
| `TextField` | 单行输入：外壳样式 + base 的编辑引擎，支持无效与禁用态 |
| `Pill` | 状态胶囊：中性 / 进行中 / 待选源 / 成功 / 失败 |
| `PosterTile` | 海报占位块：按标题取色，可挂角标与入库进度条 |
| `EmptyState` | 空状态：标题 + 说明 + 下一步动作 |
| `Workspace` | 页面外壳：固定头部 + 唯一的纵向滚动内容区 |
| `PageHeader` | 页面标题栏：左侧标题 + 右侧刷新等页面级操作 |
| `Heading` | `Heading` 角色的页面级或分区标题 |
| `Feedback` | 动态状态、成功与错误反馈行（状态角色播报） |
| `MutedText` | 空状态、加载提示、字段帮助等次要说明 |
| `ListRow` | 列表条目容器：顶部细线、内边距与间距 |

主题相关 API：

| 项 | 用途 |
| --- | --- |
| `GuyuTheme` | 主题快照：基础语义令牌 + 谷雨状态色 + 圆角 |
| `GuyuTheme::install` | 把主题写入 GPUI 全局，切换主题时再调用一次 |
| `ActiveTheme` | 组件读取当前主题的入口（`cx.guyu_theme()`） |
| `StatusColors` | base 未表达的状态色：进行中、待选源、成功、失败、排队 |

## 示例

```rust
use gpui_kit::{
    ParentElement as _, Styled as _,
    base::v_flex,
    div,
};
use guyu_ui::{Feedback, MutedText, PageHeader, Workspace};

let page = Workspace::new(
    "console-workspace",
    v_flex()
        .gap_4()
        .child(
            PageHeader::new("extensions-header", "扩展")
                .action(div().text_sm().child("刷新")),
        )
        .child(MutedText::new("extensions-empty", "这台服务器没有已加载的扩展。"))
        .child(Feedback::error("extensions-error", "无法读取扩展列表。")),
)
.header(div().px_5().py_3().child("Guyu 控制台"));
```

## 设计约定

- 所有组件使用 `gpui-kit` 的主题语义令牌与 rem 相对尺寸，支持浅色、深色和自定义主题；
- 每个有状态或可访问语义的组件都要求调用方提供稳定、唯一的 `ElementId`；
- 错误与状态文本通过 `Feedback` 暴露 Live Region，变化时由辅助技术播报；
- 列表条目只提供容器样式，点击操作使用 `gpui-kit` 的语义组件（如 `Button`），
  不把点击行为挂到普通容器上。

## 许可证

MIT。仓库内其他 crate 与本 crate 使用同一许可证，见发布范围的 crate 清单。
