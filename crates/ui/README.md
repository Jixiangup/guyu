# guyu-ui

Guyu 控制台共享界面组件库。它把控制台各页面重复的布局、反馈和列表样式抽成有独立
API 的组件，供 `console` 与构建同类界面的社区应用复用以保持风格统一。

`guyu-ui` 只依赖 [`gpui-kit`](https://crates.io/crates/gpui-kit)，不依赖 Guyu 的
HTTP、客户端或宿主类型。状态、请求、命令、键盘路径和业务文案都由调用方持有；
组件只负责布局、主题令牌与反馈语义。

## 安装

```toml
[dependencies]
guyu-ui = "0.1"
gpui-kit = { version = "0.13", features = ["gpui-pre", "component", "assets"] }
```

组件库要求宿主先调用 `gpui_kit::init(cx)` 初始化主题与组件状态。

## 组件

| 组件 | 用途 |
| --- | --- |
| `Workspace` | 页面外壳：固定头部 + 唯一的纵向滚动内容区 |
| `PageHeader` | 页面标题栏：左侧标题 + 右侧刷新等页面级操作 |
| `Heading` | `Heading` 角色的页面级或分区标题 |
| `Feedback` | 动态状态、成功与错误反馈行（Live Region 播报） |
| `MutedText` | 空状态、加载提示、字段帮助等次要说明 |
| `ListRow` | 列表条目容器：顶部细线、内边距与间距 |

## 示例

```rust
use gpui_kit::{
    ParentElement as _, Styled as _,
    component::{button::{Button, ButtonVariants as _}, v_flex},
    div,
};
use guyu_ui::{Feedback, MutedText, PageHeader, Workspace};

let page = Workspace::new(
    "console-workspace",
    v_flex()
        .gap_4()
        .child(
            PageHeader::new("extensions-header", "扩展")
                .action(Button::new("refresh").ghost().label("刷新")),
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
