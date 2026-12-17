//! Guyu 扩展作者使用的公共 SDK。
//!
//! 这个 crate 把 `wit-bindgen` 生成的 guest 绑定包成稳定的 Rust 接口：扩展只需要实现
//! [`Extension`]，再用 [`register_extension!`] 注册类型，不需要直接接触 WIT 生成代码。
//!
//! 宿主侧绑定在 `guyu-wasm-abi`（不发布），它从同一份 `wit/` 生成加载代码；扩展 crate
//! 只依赖本 crate，不要直接依赖 `wit-bindgen` 或复制 WIT。
//!
//! # Examples
//!
//! ```rust
//! use guyu_extension_api as guyu;
//! use guyu::abi::{
//!     log,
//!     types::{StepInput, StepResult},
//! };
//! use guyu::CallContext;
//!
//! struct MyExtension;
//!
//! impl guyu::Extension for MyExtension {
//!     fn new() -> Self {
//!         Self
//!     }
//!
//!     fn run(
//!         &mut self,
//!         _input: StepInput,
//!         _context: CallContext,
//!     ) -> Result<StepResult, String> {
//!         log::info("hello from an extension");
//!         Ok(StepResult::Skip)
//!     }
//! }
//!
//! guyu::register_extension!(MyExtension);
//! ```

#[doc(hidden)]
#[allow(clippy::too_many_arguments)]
pub mod bindings {
    wit_bindgen::generate!({
        path: "wit",
        world: "extension",
        pub_export_macro: true,
    });
}

pub use bindings::guyu::abi;
pub use bindings::{CallContext, StepInput, StepResult};

/// 扩展的入口状态机。
///
/// 宿主每次调用都会创建新的扩展实例，实例里的状态只在单次 [`Extension::run`] 或
/// [`Extension::act`] 内有效。需要跨调用保留的数据由宿主的 `kv` 能力保存。
pub trait Extension: Sized {
    /// 为一次调用创建扩展状态。
    fn new() -> Self;

    /// 执行方案步骤，返回步骤结果或可读的失败原因。
    fn run(&mut self, input: StepInput, context: CallContext) -> Result<StepResult, String>;

    /// 执行 manifest 中声明的独立操作，默认表示该扩展没有操作入口。
    fn act(&mut self, name: String, _context: CallContext) -> Result<String, String> {
        Err(format!("扩展不支持操作 {name}"))
    }
}

/// 把 `wit-bindgen` 的导出宏固定到本 crate 的绑定模块，避免依赖调用方的 crate 名称。
#[doc(hidden)]
#[macro_export]
macro_rules! __guyu_export_component {
    ($extension:ident) => {
        $crate::__export_extension_impl!($extension with_types_in $crate::bindings);
    };
}

/// 把实现了 [`Extension`] 的类型注册为组件的 WIT 导出。
///
/// 宏只能调用一次，并且必须在扩展 crate 中调用；它生成 `run` 和 `act` 两个 WASM 导出。
#[macro_export]
macro_rules! register_extension {
    ($extension:ty) => {
        // 只有 WASM 组件需要导出入口；原生测试同时链接多个扩展时，重复的
        // wit-bindgen 导出符号会冲突。
        #[cfg(target_arch = "wasm32")]
        const _: () = {
            struct GuyuExtensionBridge;

            impl $crate::bindings::Guest for GuyuExtensionBridge {
                fn run(
                    input: $crate::StepInput,
                    context: $crate::CallContext,
                ) -> Result<$crate::StepResult, String> {
                    let mut extension = <$extension as $crate::Extension>::new();
                    <$extension as $crate::Extension>::run(&mut extension, input, context)
                }

                fn act(name: String, context: $crate::CallContext) -> Result<String, String> {
                    let mut extension = <$extension as $crate::Extension>::new();
                    <$extension as $crate::Extension>::act(&mut extension, name, context)
                }
            }

            $crate::__guyu_export_component!(GuyuExtensionBridge);
        };
    };
}
