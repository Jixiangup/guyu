//! 可点击的卡片：外观完全自定义，但行为是真正的按钮。
//!
//! # 为什么需要它
//!
//! 海报、泳道卡片这类元素需要自定义布局，用 `div().on_click()` 拼出来的话：
//! 指针能点，但**键盘到不了、读屏也看不见**——无障碍树里它们根本不存在。
//! 这里用 [`gpui_kit::base::Button`] 承载交互（焦点、Enter/Space 激活、按钮语义），
//! 只把样式清空后塞进自定义内容，这样布局自由与可访问性可以同时成立。
//!
//! # Examples
//!
//! ```rust
//! use gpui_kit::ParentElement as _;
//! use guyu_ui::CardButton;
//!
//! let card = CardButton::new("poster-1", "打开 雾隐之城")
//!     .description("剧集 · 连载中 · 已入库 3/10 集")
//!     .child(gpui_kit::div().child("海报"));
//! ```

use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, Refineable as _, RenderOnce, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, base::Button as BaseButton,
};

/// 点击回调签名。
type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;
/// 悬停回调签名。
type HoverHandler = Box<dyn Fn(&bool, &mut Window, &mut App) + 'static>;

/// 自定义外观的可点击卡片。
#[derive(IntoElement)]
pub struct CardButton {
    id: ElementId,
    label: SharedString,
    description: Option<SharedString>,
    content: Option<AnyElement>,
    selected: bool,
    disabled: bool,
    style: gpui_kit::StyleRefinement,
    on_click: Option<ClickHandler>,
    on_hover: Option<HoverHandler>,
    hover_background: Option<Hsla>,
    hover_border: Option<Hsla>,
}

impl CardButton {
    /// 创建一个卡片按钮。
    ///
    /// `label` 是读屏朗读的名字，必须写清「点了会发生什么」，例如「打开 雾隐之城」。
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            description: None,
            content: None,
            selected: false,
            disabled: false,
            style: gpui_kit::StyleRefinement::default(),
            on_click: None,
            on_hover: None,
            hover_background: None,
            hover_border: None,
        }
    }

    /// 补充说明，读屏在名字之后朗读。
    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// 卡片内容。
    pub fn child(mut self, child: impl IntoElement) -> Self {
        self.content = Some(child.into_any_element());
        self
    }

    /// 选中态。
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// 禁用态。
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// 设置激活回调。指针、Enter、Space 与读屏激活走同一个回调。
    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }
    /// 设置悬停回调。指针进入/离开卡片按钮时触发，与点击共用同一个命中盒。
    pub fn on_hover(mut self, handler: impl Fn(&bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_hover = Some(Box::new(handler));
        self
    }

    /// 悬停时的背景色；用于追更 / 待补齐这类整行卡片。
    pub fn hover_background(mut self, color: Hsla) -> Self {
        self.hover_background = Some(color);
        self
    }

    /// 悬停时的边框色。
    pub fn hover_border(mut self, color: Hsla) -> Self {
        self.hover_border = Some(color);
        self
    }
}

impl gpui_kit::Styled for CardButton {
    fn style(&mut self) -> &mut gpui_kit::StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for CardButton {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        // 描述与选中态都拼进可访问名。
        //
        // `gpui_kit::base::Button` 没有暴露 `aria_selected`（它的 `selected` 只改样式），
        // 所以选中状态必须写进名字，否则读屏用户听不出当前停在哪一项。
        let mut label = self.label.to_string();
        if self.selected {
            label.push_str("，已选中");
        }
        if let Some(description) = self.description.as_ref() {
            label.push('，');
            label.push_str(description);
        }
        let label = SharedString::from(label);

        let mut button = BaseButton::new(self.id)
            .cursor_pointer()
            .accessibility_label(label)
            .disabled(self.disabled)
            .selected(self.selected);

        if let Some(handler) = self.on_click {
            button = button.on_click(move |event, window, cx| handler(event, window, cx));
        }
        if let Some(handler) = self.on_hover {
            button = button.on_hover(move |hovered, window, cx| handler(hovered, window, cx));
        }
        let hover_background = self.hover_background;
        let hover_border = self.hover_border;
        if hover_background.is_some() || hover_border.is_some() {
            button = button.hover(move |mut style| {
                if let Some(background) = hover_background {
                    style = style.bg(background);
                }
                if let Some(border) = hover_border {
                    style = style.border_color(border);
                }
                style
            });
        }
        if let Some(content) = self.content {
            button = button.child(content);
        }

        let style = self.style;
        button.style().refine(&style);
        button
    }
}
