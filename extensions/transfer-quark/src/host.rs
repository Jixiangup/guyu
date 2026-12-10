//! 宿主能力的薄适配层。
//!
//! 扩展逻辑只依赖这里定义的 trait；正式的 WASM 构建把它们接到 `guyu:abi` 的
//! `kv`、`http`、`lock`、`clock` 接口，测试里换成内存实现，因此协议流程可以
//! 在宿主上完整跑一遍而不发真实请求。

use guyu_extension_api as guyu;

use guyu::abi::http::{HttpError, HttpRequest, HttpResponse};
use guyu::abi::{clock, http, kv, lock};

/// 出站 HTTP。
pub trait Transport {
    fn fetch(&self, request: HttpRequest) -> Result<HttpResponse, HttpError>;
}

/// 扩展自己的持久化键值空间。
pub trait KeyValue {
    fn get(&self, key: &str) -> Option<String>;
    fn set(&self, key: &str, value: &str) -> Result<(), String>;
    fn delete(&self, key: &str) -> Result<(), String>;
}

/// 扩展内命名锁，用来串行化凭据轮换。
pub trait LockHost {
    fn acquire(&self, name: &str) -> Result<(), String>;
    fn release(&self, name: &str) -> Result<(), String>;
}

/// 墙上时间，签名请求需要毫秒时间戳。
pub trait Clock {
    fn now_ms(&self) -> u64;
}

/// 正式构建才写宿主日志；宿主上的纯逻辑测试没有 WASM 导入解析器。
pub fn log_info(message: &str) {
    #[cfg(target_arch = "wasm32")]
    guyu::abi::log::info(message);
    #[cfg(not(target_arch = "wasm32"))]
    let _ = message;
}

pub fn log_warn(message: &str) {
    #[cfg(target_arch = "wasm32")]
    guyu::abi::log::warn(message);
    #[cfg(not(target_arch = "wasm32"))]
    let _ = message;
}

/// 正式的 WASM 宿主实现。
pub struct WasmHost;

impl Transport for WasmHost {
    fn fetch(&self, request: HttpRequest) -> Result<HttpResponse, HttpError> {
        http::fetch(&request)
    }
}

impl KeyValue for WasmHost {
    fn get(&self, key: &str) -> Option<String> {
        kv::get(key)
    }

    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        kv::set(key, value)
    }

    fn delete(&self, key: &str) -> Result<(), String> {
        kv::delete(key)
    }
}

impl LockHost for WasmHost {
    fn acquire(&self, name: &str) -> Result<(), String> {
        lock::acquire(name)
    }

    fn release(&self, name: &str) -> Result<(), String> {
        lock::release(name)
    }
}

impl Clock for WasmHost {
    fn now_ms(&self) -> u64 {
        clock::now_ms()
    }
}
