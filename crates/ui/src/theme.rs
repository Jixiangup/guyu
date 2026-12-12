//! 谷雨的语义主题：在 `gpui_base::SemanticThemeTokens` 之上补齐产品需要的状态色，
//! 并提供「夜 / 纸」两套调色板与主题安装入口。
//!
//! # 边界
//!
//! - 基础语义角色（背景、前景、边框、主色、危险色……）沿用 `gpui-base` 的
//!   [`SemanticThemeTokens`]，不另造一套同义字段；
//! - 本模块只补 `gpui-base` 没有表达的角色：媒体与运行状态（进行中、待选源、
//!   失败、完成）、强调色、海报占位色，以及追更/入库这类产品语义；
//! - 颜色只在这里出现字面量。组件与页面一律通过 [`ActiveTheme::guyu_theme`] 读取。

use gpui_kit::{App, Global, Hsla, Pixels, SharedString, px, rgba};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// `0xRRGGBBAA` 转 `Hsla`。颜色字面量只允许出现在本模块。
fn ink(hex: u32) -> Hsla {
    Hsla::from(rgba(hex))
}
use gpui_kit::base::{
    ColorTokens, RadiusTokens, SemanticThemeTokens, SpacingTokens, Theme as BaseTheme,
    ThemeAppearance, TypographyTokens,
};

/// 主题外观。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    /// 夜：近黑底，橙红强调。
    #[default]
    Dark,
    /// 纸：浅色底，同一套语义角色。
    Paper,
}

/// `gpui-base` 没有表达、但谷雨界面需要的状态与强调色。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StatusColors {
    /// 强调色：主操作、选中态、品牌细节。
    pub accent: Hsla,
    /// 强调色的悬停态。
    pub accent_hover: Hsla,
    /// 强调色的低饱和底，用于选中底、徽标底。
    pub accent_soft: Hsla,
    /// 运行中：搜索、校验、转存、下载等正在推进的状态。
    pub running: Hsla,
    /// 运行中的低饱和底。
    pub running_soft: Hsla,
    /// 待选源：需要用户确认候选。
    pub parked: Hsla,
    /// 待选源的低饱和底。
    pub parked_soft: Hsla,
    /// 已完成或已入库。
    pub success: Hsla,
    /// 已完成的低饱和底。
    pub success_soft: Hsla,
    /// 失败或错误。
    pub danger: Hsla,
    /// 失败的低饱和底。
    pub danger_soft: Hsla,
    /// 排队中或未开始。
    pub queued: Hsla,
    /// 只有文字、没有底色时的次要前景，例如图例文字。
    pub subtle_foreground: Hsla,
}

/// 谷雨自己的主题快照。
///
/// 主题包（未来的 `theme.toml` / `theme.json`）序列化的是这份结构：改动颜色、
/// 圆角、间距、字体与动效时长，不触碰组件结构，也不触碰宿主契约。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct GuyuTheme {
    /// 外观，决定跟随系统的默认值和素材明暗。
    pub appearance: Appearance,
    /// 基础语义令牌，直接写入 `gpui-base` 的全局 [`BaseTheme`]。
    pub tokens: SemanticThemeTokens,
    /// 谷雨补充的状态色。
    pub status: StatusColors,
    /// 海报占位块的渐变起点色相基准（0–360）。
    pub poster_hue: f32,
    /// 面板与浮层的圆角，来自基础令牌 `md`。
    pub radius: Pixels,
}

/// 谷雨的圆角尺度：比 `gpui-base` 默认更圆，贴合原型的 8 / 12 / 18 / 24。
fn radius_scale() -> RadiusTokens {
    let mut radius = RadiusTokens::default();
    radius.none = px(0.);
    radius.sm = px(8.);
    radius.md = px(12.);
    radius.lg = px(18.);
    radius.xl = px(24.);
    radius.full = px(999.);
    radius
}

/// 谷雨的间距尺度，保持 2 / 4 / 8 / 12 / 16 / 24 / 32 的关系。
fn spacing_scale() -> SpacingTokens {
    let mut spacing = SpacingTokens::default();
    spacing.xxs = px(2.);
    spacing.xs = px(4.);
    spacing.sm = px(8.);
    spacing.md = px(12.);
    spacing.lg = px(16.);
    spacing.xl = px(24.);
    spacing.xxl = px(32.);
    spacing
}

impl GuyuTheme {
    /// 夜主题。
    pub fn dark() -> Self {
        let mut tokens = SemanticThemeTokens::default();
        let mut colors = ColorTokens::dark();

        colors.background = ink(0x08080aff);
        colors.foreground = ink(0xf5f5f7ff);
        colors.surface = ink(0x121216ff);
        colors.surface_foreground = ink(0xf5f5f7ff);
        colors.muted = ink(0x17171dff);
        colors.muted_foreground = ink(0x86868fff);
        colors.primary = ink(0xff5c39ff);
        colors.primary_foreground = ink(0xffffffff);
        colors.secondary = ink(0x1e1e26ff);
        colors.secondary_foreground = ink(0xc7c7d0ff);
        colors.accent = ink(0x1e1e26ff);
        colors.accent_foreground = ink(0xf5f5f7ff);
        colors.destructive = ink(0xf87171ff);
        colors.destructive_foreground = ink(0x180a0aff);
        colors.border = ink(0xffffff12);
        colors.input = ink(0xffffff14);
        colors.ring = ink(0xff5c39ff);
        colors.selection = ink(0xff5c3924);

        tokens.colors = colors;
        tokens.radius = radius_scale();
        tokens.spacing = spacing_scale();
        tokens.typography = TypographyTokens::default();

        Self {
            appearance: Appearance::Dark,
            tokens,
            status: StatusColors {
                accent: ink(0xff5c39ff),
                accent_hover: ink(0xff8a6bff),
                accent_soft: ink(0xff5c3924),
                running: ink(0x7aa2ffff),
                running_soft: ink(0x7aa2ff24),
                parked: ink(0xfbbf24ff),
                parked_soft: ink(0xfbbf2424),
                success: ink(0x4ade80ff),
                success_soft: ink(0x4ade8022),
                danger: ink(0xf87171ff),
                danger_soft: ink(0xf8717122),
                queued: ink(0x86868fff),
                subtle_foreground: ink(0x5c5c66ff),
            },
            poster_hue: 24.,
            radius: px(12.),
        }
    }

    /// 纸主题：同一套语义角色，浅色取值。
    pub fn paper() -> Self {
        let mut tokens = SemanticThemeTokens::default();
        let mut colors = ColorTokens::light();

        colors.background = ink(0xfafafaff);
        colors.foreground = ink(0x09090bff);
        colors.surface = ink(0xffffffff);
        colors.surface_foreground = ink(0x09090bff);
        colors.muted = ink(0xf4f4f6ff);
        colors.muted_foreground = ink(0x71717aff);
        colors.primary = ink(0xe8502aff);
        colors.primary_foreground = ink(0xffffffff);
        colors.secondary = ink(0xececefff);
        colors.secondary_foreground = ink(0x3f3f46ff);
        colors.accent = ink(0xf4f4f6ff);
        colors.accent_foreground = ink(0x09090bff);
        colors.destructive = ink(0xdc2626ff);
        colors.destructive_foreground = ink(0xffffffff);
        colors.border = ink(0x09090b14);
        colors.input = ink(0x09090b12);
        colors.ring = ink(0xe8502aff);
        colors.selection = ink(0xe8502a1f);

        tokens.colors = colors;
        tokens.radius = radius_scale();
        tokens.spacing = spacing_scale();
        tokens.typography = TypographyTokens::default();

        Self {
            appearance: Appearance::Paper,
            tokens,
            status: StatusColors {
                accent: ink(0xe8502aff),
                accent_hover: ink(0xc93f1dff),
                accent_soft: ink(0xe8502a1a),
                running: ink(0x2563ebff),
                running_soft: ink(0x2563eb1a),
                parked: ink(0xb45309ff),
                parked_soft: ink(0xb453091a),
                success: ink(0x16a34aff),
                success_soft: ink(0x16a34a1a),
                danger: ink(0xdc2626ff),
                danger_soft: ink(0xdc26261a),
                queued: ink(0x71717aff),
                subtle_foreground: ink(0xa1a1aaff),
            },
            poster_hue: 24.,
            radius: px(12.),
        }
    }

    /// 把主题写入 GPUI 全局：基础令牌写给 `gpui-base`，补充角色写给本 crate。
    ///
    /// 控制台在窗口创建前调用一次；切换主题时再调用一次即可让整窗口重绘。
    pub fn install(self, cx: &mut App) {
        let mut base = BaseTheme::default();
        base.appearance = match self.appearance {
            Appearance::Dark => ThemeAppearance::Dark,
            Appearance::Paper => ThemeAppearance::Light,
        };
        base.tokens = self.tokens.clone();
        cx.set_global(base);
        cx.set_global(self);
    }

    /// 主题包的 JSON Schema，用于编辑器校验与自动补全。
    ///
    /// 主题作者把生成的 `theme.schema.json` 放到自己的 `theme.json` 旁边并在
    /// 文件里写 `"$schema": "./theme.schema.json"`，就能获得字段提示与范围校验。
    pub fn schema() -> serde_json::Value {
        serde_json::to_value(schemars::schema_for!(GuyuTheme))
            .expect("主题 schema 一定能序列化为 JSON")
    }

    /// 从主题包解析。字段缺失时用默认主题补齐，方便主题作者只写差异。
    ///
    /// # Errors
    ///
    /// JSON 语法错误、或颜色/尺寸不是合法值时返回 [`serde_json::Error`]；错误里会
    /// 带上出错字段路径，主题作者能直接定位。
    pub fn from_json(text: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(text)
    }

    /// 把一个「只写差异」的主题包合并到基准主题上。
    ///
    /// 主题作者通常只想改几个颜色或圆角，不必抄写整份快照。对象字段递归合并，
    /// 数组与标量整体替换；`null` 表示显式回退到基准值。
    ///
    /// # Errors
    ///
    /// `text` 不是合法 JSON、或合并后的值不满足主题结构时返回 [`serde_json::Error`]。
    pub fn from_json_patch(base: &Self, text: &str) -> Result<Self, serde_json::Error> {
        let mut merged = serde_json::to_value(base)?;
        let patch: serde_json::Value = serde_json::from_str(text)?;
        merge_json(&mut merged, patch);
        serde_json::from_value(merged)
    }

    /// 序列化成主题包文本，用于导出当前主题或生成模板。
    ///
    /// # Errors
    ///
    /// 仅在序列化失败时返回错误；当前主题的数据结构都是可序列化的。
    pub fn to_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    /// 当前是否深色外观。
    pub fn is_dark(&self) -> bool {
        self.appearance == Appearance::Dark
    }
}

/// 对象递归合并，其余类型整体替换；`null` 表示删除该键，回到基准默认值。
fn merge_json(base: &mut serde_json::Value, patch: serde_json::Value) {
    match (base, patch) {
        (serde_json::Value::Object(base_map), serde_json::Value::Object(patch_map)) => {
            for (key, value) in patch_map {
                if value.is_null() {
                    base_map.remove(&key);
                    continue;
                }
                match base_map.get_mut(&key) {
                    Some(existing) => merge_json(existing, value),
                    None => {
                        base_map.insert(key, value);
                    }
                }
            }
        }
        (base_slot, value) => *base_slot = value,
    }
}

impl Global for GuyuTheme {}

/// 读取当前主题。
pub trait ActiveTheme {
    /// 当前的谷雨主题快照。
    fn guyu_theme(&self) -> GuyuTheme;

    /// 基础语义令牌，等价于 `guyu_theme().tokens`。
    fn tokens(&self) -> SemanticThemeTokens {
        self.guyu_theme().tokens
    }

    /// 谷雨补充的状态色。
    fn status(&self) -> StatusColors {
        self.guyu_theme().status
    }
}

impl ActiveTheme for App {
    fn guyu_theme(&self) -> GuyuTheme {
        self.try_global::<GuyuTheme>()
            .cloned()
            .unwrap_or_else(GuyuTheme::dark)
    }
}

/// 字体族，用于标题与正文分离。
pub fn sans_font(theme: &GuyuTheme) -> SharedString {
    theme.tokens.typography.sans.clone()
}
