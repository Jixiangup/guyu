//! 谷雨的按钮：base 行为 + 谷雨外观。
//!
//! 行为（焦点、Enter / Space 激活、禁用语义、Tab 顺序）全部来自
//! [`gpui_kit::base::Button`]；本模块只负责变体、尺寸、颜色与悬停反馈，不重写交互。

use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, InteractiveElement as _, IntoElement,
    ParentElement as _, Refineable as _, RenderOnce, SharedString, Styled as _, Window,
    base::Button as BaseButton,
};
use gpui_kit::{AppContext as _, StatefulInteractiveElement as _};

use crate::theme::ActiveTheme as _;

/// 按钮的语义变体，决定底色、边框与文字色。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ButtonVariant {
    /// 主操作：整个决策区里唯一的强调按钮。
    #[default]
    Primary,
    /// 普通可见操作。
    Default,
    /// 需要有边界但不需要强调的操作。
    Outline,
    /// 工具栏、行内等低强调操作。
    Ghost,
    /// 危险或不可逆操作。
    Danger,
}

/// 按钮尺寸。高度、内边距、字号与图标一起变化。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ButtonSize {
    /// 高 24，用于工具栏与表格行。
    XSmall,
    /// 高 28，用于紧凑表单。
    Small,
    /// 高 32，默认。
    #[default]
    Medium,
    /// 高 36，用于登录等稀疏场景。
    Large,
}

/// 只有一行文字的 tooltip 内容。
struct TooltipLabel {
    text: &'static str,
}

impl gpui_kit::Render for TooltipLabel {
    fn render(
        &mut self,
        _: &mut gpui_kit::Window,
        cx: &mut gpui_kit::Context<Self>,
    ) -> impl gpui_kit::IntoElement {
        let theme = cx.guyu_theme();
        let colors = theme.tokens.colors;
        gpui_kit::div()
            .px(gpui_kit::px(8.))
            .py(gpui_kit::px(4.))
            .rounded(theme.tokens.radius.sm)
            .border_1()
            .border_color(colors.border)
            .bg(colors.surface)
            .text_size(gpui_kit::px(11.))
            .text_color(colors.foreground)
            .child(self.text)
    }
}

/// 点击回调签名：与 GPUI 的 `cx.listener` 返回值一致，避免在字段上写完整类型。
type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// 谷雨风格的按钮。
///
/// # Examples
///
/// ```rust
/// use gpui_kit::ParentElement as _;
/// use guyu_ui::{Button, ButtonSize, ButtonVariant};
///
/// let button = Button::new("demand")
///     .variant(ButtonVariant::Primary)
///     .size(ButtonSize::Large)
///     .label("点播所选");
/// ```
#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    label: Option<AnyElement>,
    variant: ButtonVariant,
    size: ButtonSize,
    disabled: bool,
    selected: bool,
    loading: bool,
    icon: Option<SharedString>,
    tooltip: Option<&'static str>,
    accessibility_label: Option<SharedString>,
    style: gpui_kit::StyleRefinement,
    on_click: Option<ClickHandler>,
}

impl Button {
    /// 创建默认（主操作）按钮。
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            label: None,
            variant: ButtonVariant::Primary,
            size: ButtonSize::Medium,
            disabled: false,
            selected: false,
            loading: false,
            icon: None,
            tooltip: None,
            accessibility_label: None,
            style: gpui_kit::StyleRefinement::default(),
            on_click: None,
        }
    }

    /// 设置按钮文本。重复调用替换之前的文本。
    pub fn label(mut self, label: impl IntoElement) -> Self {
        self.label = Some(label.into_any_element());
        self
    }

    /// 切换语义变体。
    pub fn variant(mut self, variant: ButtonVariant) -> Self {
        self.variant = variant;
        self
    }

    /// 切换尺寸。
    pub fn size(mut self, size: ButtonSize) -> Self {
        self.size = size;
        self
    }

    /// 设为禁用。禁用按钮不参与 Tab 遍历，也不响应指针与键盘。
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// 在文字前放一个图标，取自本 crate 的 `assets/icons/`。
    pub fn icon(mut self, name: impl Into<SharedString>) -> Self {
        self.icon = Some(name.into());
        self
    }

    /// 悬停时显示一行说明。
    ///
    /// 只有图标的按钮必须设置：没有文字时图形无法自解释，读屏也拿不到标签。
    pub fn tooltip(mut self, text: &'static str) -> Self {
        self.tooltip = Some(text);
        self
    }

    /// 供读屏使用的可访问名；缺省时用 tooltip 文案。
    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.accessibility_label = Some(label.into());
        self
    }

    /// 显示加载指示器。加载中的按钮同时不可点击。
    pub fn loading(mut self, loading: bool) -> Self {
        self.loading = loading;
        self
    }

    /// 设为选中态，用于分段控件与筛选按钮。
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// 设置激活回调。指针、Enter 与 Space 走同一个回调。
    ///
    /// 直接用 `cx.listener(..)` 的返回值即可，无需再包一层。
    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }
}

impl gpui_kit::Styled for Button {
    fn style(&mut self) -> &mut gpui_kit::StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for Button {
    // 返回具体的 `AnyElement` 而不是 `impl IntoElement`：tooltip 包装层与纯按钮
    // 是两种元素，需要在同一个返回类型下统一。
    #[allow(refining_impl_trait)]
    fn render(self, _: &mut Window, cx: &mut App) -> AnyElement {
        let theme = cx.guyu_theme();
        let colors = theme.tokens.colors;
        let status = theme.status;
        let radius = theme.tokens.radius.sm;

        let (height, padding, text_size) = match self.size {
            ButtonSize::XSmall => (24., 9., 11.5),
            ButtonSize::Small => (28., 11., 12.),
            ButtonSize::Medium => (32., 14., 12.5),
            ButtonSize::Large => (36., 18., 13.),
        };

        let (background, foreground, border) = match self.variant {
            ButtonVariant::Primary => (status.accent, gpui_kit::white(), status.accent),
            ButtonVariant::Default => (colors.secondary, colors.foreground, colors.border),
            ButtonVariant::Outline => (colors.background, colors.foreground, colors.border),
            ButtonVariant::Ghost => (
                colors.background.alpha(0.),
                colors.muted_foreground,
                colors.border.alpha(0.),
            ),
            ButtonVariant::Danger => (status.danger_soft, status.danger, status.danger.alpha(0.35)),
        };
        let (background, foreground) = if self.selected && self.variant != ButtonVariant::Primary {
            (colors.secondary, colors.foreground)
        } else {
            (background, foreground)
        };
        let hover_background = match self.variant {
            ButtonVariant::Primary => status.accent_hover,
            ButtonVariant::Ghost => colors.secondary,
            _ => colors.secondary,
        };

        // 禁用与加载中都要看得出来：压暗底色、降对比，并去掉悬停反馈。
        // 只靠 `disabled()` 只会让点击失效，外观不变会让人以为还能点。
        let inactive = self.disabled || self.loading;
        let (background, foreground, border) = if inactive {
            (
                background.alpha(0.45),
                foreground.alpha(0.5),
                border.alpha(0.5),
            )
        } else {
            (background, foreground, border)
        };

        let has_label = self.label.is_some();
        let label = self
            .label
            .unwrap_or_else(|| gpui_kit::div().into_any_element());
        // 图标与加载指示器都排在文字前面；只有文字的按钮不额外包一层。
        let has_leading = self.loading || self.icon.is_some();
        let tooltip_id = format!("{}::tooltip", self.id);
        let content = if has_leading {
            let mut row = gpui_kit::base::h_flex()
                .gap(gpui_kit::px(6.))
                .items_center();
            if self.loading {
                row = row
                    .child(crate::Spinner::new("button-spinner").size(crate::SpinnerSize::Small));
            }
            if let Some(icon) = self.icon.clone() {
                // 图标跟随按钮的文字颜色：禁用会压暗、危险会变红。
                row = row.child(
                    crate::Icon::new(icon)
                        .size(text_size + 3.)
                        .color(foreground),
                );
            }
            // 纯图标按钮不能塞一个空 label：`gap(6)` 会只加在右侧，
            // 悬停底色看起来就是「右宽左窄」。
            if has_label {
                row = row.child(label);
            }
            row.into_any_element()
        } else {
            label
        };
        let mut button = BaseButton::new(self.id)
            .h(gpui_kit::px(height))
            .px(gpui_kit::px(padding))
            .rounded(radius)
            .border_1()
            .border_color(border)
            .bg(background)
            .text_size(gpui_kit::px(text_size))
            .text_color(foreground)
            .cursor_pointer()
            .disabled(inactive)
            .child(content);

        if let Some(label) = self
            .accessibility_label
            .clone()
            .or_else(|| self.tooltip.map(SharedString::from))
        {
            button = button.accessibility_label(label);
        }

        if !inactive {
            button = button.hover(move |style| style.bg(hover_background));
        }
        button = button.selected(self.selected);
        let style = self.style;
        button.style().refine(&style);

        if let Some(handler) = self.on_click {
            button = button.on_click(move |event, window, cx| handler(event, window, cx));
        }

        // BaseButton 没暴露 tooltip 通道，因此在外层包一个同尺寸的 div 承载提示。
        // 包装层不拦截指针事件：点击、悬停样式仍由内层按钮处理。
        match self.tooltip {
            Some(text) => gpui_kit::div()
                .id(tooltip_id)
                // 包装层必须自己参与布局：裸 `div()` 没有尺寸策略，
                // 里面的按钮会塌成 0 宽，界面上整个按钮就"消失"了。
                .flex()
                .items_center()
                .tooltip(move |_, cx| cx.new(|_| TooltipLabel { text }).into())
                .child(button)
                .into_any_element(),
            None => button.into_any_element(),
        }
    }
}
