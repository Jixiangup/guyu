//! 连接配置与启动上下文：连接记录、启动时选择首次连接还是直接进工作台。
//!
//! 连接记录只保存在当前进程内存里，不写入普通偏好或配置文件；API Key 也只跟着
//! 记录走，不落盘、不写日志。启动上下文用 GPUI 全局在窗口之间传递，窗口打开后
//! 即被读取，不再保留第二份状态。

use gpui_kit::Global;

/// 一条本机连接记录。
#[derive(Clone, Debug)]
pub(crate) struct ConnectionProfile {
    /// 连接身份，只在本次运行内稳定。
    pub id: u64,
    /// 展示名称，本机连接列表内唯一。
    pub name: String,
    /// 规范化后的服务器地址（协议 + 主机 + 端口）。
    pub origin: String,
    /// API Key，只保存在内存。
    pub api_key: String,
}

/// 启动上下文：决定先开首次连接窗口还是直接开工作台。
#[derive(Clone, Debug, Default)]
pub(crate) struct LaunchContext {
    /// 启动时已有的连接记录。
    pub profiles: Vec<ConnectionProfile>,
    /// 需要自动连接的记录。
    pub initial: Option<u64>,
}

impl Global for LaunchContext {}

/// 读环境变量里的连接配置，作为「已有记录」的启动来源。
///
/// 只有同时给出地址与 API Key 才算已有记录；只给地址视为未配置。
pub(crate) fn profiles_from_environment() -> LaunchContext {
    let origin = std::env::var("GUYU_CONSOLE_ORIGIN")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    let key = std::env::var("GUYU_CONSOLE_API_KEY")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    match (origin, key) {
        (Some(origin), Some(api_key)) => LaunchContext {
            profiles: vec![ConnectionProfile {
                id: 1,
                name: "本机".to_owned(),
                origin,
                api_key,
            }],
            initial: Some(1),
        },
        _ => LaunchContext::default(),
    }
}
