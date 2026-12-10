//! 授权会话与凭据生命周期。
//!
//! 凭据只写扩展自己的 KV，不经过配置接口、动作结果或日志。轮换用宿主提供的
//! 命名锁串行化：并发调用里只有一个会拿旧 refresh token 去换新凭据，其余调用
//! 在拿到锁后重新读取，直接复用已经写入的新 access token。

use serde::{Deserialize, Serialize};

use crate::host::{Clock, KeyValue, LockHost, Transport, log_info, log_warn};
use crate::quark::{ErrorKind, QuarkClient, QuarkError, TokenBundle};

const CREDENTIALS_KEY: &str = "quark.credentials";
const PENDING_KEY: &str = "quark.pending-auth";
const DEVICE_KEY: &str = "quark.client-device-id";
const CREDENTIALS_LOCK: &str = "quark.credentials";

/// 一套完整的夸克凭据。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Credentials {
    pub access_token: String,
    pub refresh_token: String,
    pub device_id: String,
    #[serde(default)]
    pub user_id: String,
    #[serde(default)]
    pub access_token_expires_at: Option<serde_json::Value>,
    #[serde(default)]
    pub refresh_token_expires_at: Option<serde_json::Value>,
}

impl Credentials {
    fn from_bundle(bundle: TokenBundle, previous: Option<&Credentials>) -> Self {
        let device_id = if bundle.device_id.is_empty() {
            previous
                .map(|creds| creds.device_id.clone())
                .unwrap_or_default()
        } else {
            bundle.device_id
        };
        let user_id = if bundle.user_id.is_empty() {
            previous
                .map(|creds| creds.user_id.clone())
                .unwrap_or_default()
        } else {
            bundle.user_id
        };
        Self {
            access_token: bundle.access_token,
            refresh_token: bundle.refresh_token,
            device_id,
            user_id,
            access_token_expires_at: bundle.access_token_expires_at,
            refresh_token_expires_at: bundle.refresh_token_expires_at,
        }
    }
}

/// 已经发起、等待用户在浏览器确认的授权会话。
#[derive(Debug, Clone, Serialize, Deserialize)]
struct PendingAuth {
    page_code: String,
    url: String,
    #[serde(default)]
    server_device_id: String,
    client_device_id: String,
}

/// 授权状态，供「查看授权状态」动作展示。
pub enum AuthStatus {
    Authorized,
    Pending,
    NotAuthorized,
}

pub fn load_credentials<K: KeyValue>(store: &K) -> Result<Option<Credentials>, QuarkError> {
    let Some(raw) = store.get(CREDENTIALS_KEY) else {
        return Ok(None);
    };
    let credentials = serde_json::from_str(&raw).map_err(|error| {
        QuarkError::failed("读取凭据", format!("本地凭据格式损坏，请重新授权：{error}"))
    })?;
    Ok(Some(credentials))
}

pub fn auth_status<K: KeyValue>(store: &K) -> Result<AuthStatus, QuarkError> {
    if load_credentials(store)?.is_some() {
        return Ok(AuthStatus::Authorized);
    }
    if store.get(PENDING_KEY).is_some() {
        return Ok(AuthStatus::Pending);
    }
    Ok(AuthStatus::NotAuthorized)
}

/// 开始授权：取授权页 URL、保存待完成会话，只把 URL 返回给界面。
pub fn start_auth<T: Transport, C: Clock, K: KeyValue, L: LockHost>(
    client: &QuarkClient<'_, T, C>,
    store: &K,
    lock: &L,
) -> Result<String, QuarkError> {
    let guard = LockGuard::acquire(lock)?;
    let client_device_id = client_device_id(store, client.now_ms())?;
    let page = client.authorize_page(&client_device_id)?;
    let pending = PendingAuth {
        page_code: page.page_code,
        url: page.url.clone(),
        server_device_id: page.server_device_id,
        client_device_id,
    };
    let encoded = serde_json::to_string(&pending).map_err(|error| {
        QuarkError::failed("保存授权会话", format!("授权会话序列化失败：{error}"))
    })?;
    store.set(PENDING_KEY, &encoded).map_err(|error| {
        QuarkError::failed("保存授权会话", format!("本地状态写入失败：{error}"))
    })?;
    drop(guard);
    Ok(page.url)
}

/// 完成授权：用 page code 换一次性授权码，再换整套凭据。
///
/// 用户在浏览器还没确认时返回可重试的错误，待完成会话保留；授权码过期则丢弃会话。
pub fn finish_auth<T: Transport, C: Clock, K: KeyValue, L: LockHost>(
    client: &QuarkClient<'_, T, C>,
    store: &K,
    lock: &L,
) -> Result<(), QuarkError> {
    let pending = load_pending(store)?
        .ok_or_else(|| QuarkError::failed("完成授权", "没有待完成的授权，请先点击「开始授权」"))?;
    let auth_code = match client.poll_auth_code(&pending.page_code) {
        Ok(Some(auth_code)) => auth_code,
        Ok(None) => {
            return Err(QuarkError::failed(
                "完成授权",
                "浏览器里还没有确认授权。确认后请再点击一次「完成授权」",
            ));
        }
        Err(error) => {
            if error.kind == ErrorKind::Unauthorized {
                delete_pending(store);
            }
            return Err(error);
        }
    };

    let guard = LockGuard::acquire(lock)?;
    let bundle = match client.exchange_auth_code(&auth_code, &pending.client_device_id) {
        Ok(bundle) => bundle,
        Err(error) => {
            if error.kind == ErrorKind::Unauthorized {
                delete_pending(store);
            }
            return Err(error);
        }
    };
    let credentials = Credentials::from_bundle(bundle, None);
    if credentials.device_id.is_empty() {
        delete_pending(store);
        return Err(QuarkError::failed(
            "完成授权",
            "服务端未返回设备标识，无法保存授权",
        ));
    }
    store
        .set(CREDENTIALS_KEY, &encode_credentials(&credentials)?)
        .map_err(|error| {
            delete_pending(store);
            QuarkError::failed("完成授权", format!("凭据写入失败，请重新授权：{error}"))
        })?;
    store
        .delete(PENDING_KEY)
        .map_err(|error| QuarkError::failed("完成授权", format!("清理授权会话失败：{error}")))?;
    drop(guard);
    log_info("transfer-quark:夸克授权完成，凭据已保存");
    Ok(())
}

/// 轮换凭据。并发调用中只有一个真正使用旧 refresh token，其余复用新结果。
pub fn refresh_credentials<T: Transport, C: Clock, K: KeyValue, L: LockHost>(
    client: &QuarkClient<'_, T, C>,
    store: &K,
    lock: &L,
    stale: &Credentials,
) -> Result<Credentials, QuarkError> {
    let guard = LockGuard::acquire(lock)?;
    let latest = load_credentials(store)?
        .ok_or_else(|| QuarkError::unauthorized("轮换凭据", "本地没有可用凭据，请重新授权"))?;
    if latest.access_token != stale.access_token {
        drop(guard);
        return Ok(latest);
    }
    if latest.refresh_token.is_empty() || latest.device_id.is_empty() {
        delete_credentials(store);
        return Err(QuarkError::unauthorized(
            "轮换凭据",
            "本地凭据缺少 refresh token 或设备标识，请重新授权",
        ));
    }

    let bundle = match client.rotate(
        &latest.refresh_token,
        &latest.device_id,
        Some(&latest.access_token),
    ) {
        Ok(bundle) => bundle,
        Err(error) => {
            if error.kind == ErrorKind::Unauthorized {
                delete_credentials(store);
            }
            return Err(error);
        }
    };
    let credentials = Credentials::from_bundle(bundle, Some(&latest));
    let encoded = encode_credentials(&credentials)?;
    if let Err(error) = store.set(CREDENTIALS_KEY, &encoded) {
        delete_credentials(store);
        return Err(QuarkError::failed(
            "轮换凭据",
            format!("新凭据写入失败，请重新授权：{error}"),
        ));
    }
    drop(guard);
    log_info("transfer-quark:夸克凭据已轮换");
    Ok(credentials)
}

fn load_pending<K: KeyValue>(store: &K) -> Result<Option<PendingAuth>, QuarkError> {
    let Some(raw) = store.get(PENDING_KEY) else {
        return Ok(None);
    };
    serde_json::from_str(&raw)
        .map(Some)
        .map_err(|error| QuarkError::failed("读取授权会话", format!("本地授权会话损坏：{error}")))
}

fn client_device_id<K: KeyValue>(store: &K, now_ms: u64) -> Result<String, QuarkError> {
    if let Some(existing) = store
        .get(DEVICE_KEY)
        .filter(|value| value.len() >= 16 && value.chars().all(|c| c.is_ascii_hexdigit()))
    {
        return Ok(existing);
    }
    // WASM 里没有系统熵，`fastrand` 的默认种子在实例间可能相同；混入墙上时间，
    // 让不同安装生成不同的本地设备标识。它只用于授权设备识别，不是密钥。
    let generated = format!("{now_ms:016x}{:016x}", fastrand::u64(..));
    store.set(DEVICE_KEY, &generated).map_err(|error| {
        QuarkError::failed("生成设备标识", format!("本地状态写入失败：{error}"))
    })?;
    Ok(generated)
}

fn encode_credentials(credentials: &Credentials) -> Result<String, QuarkError> {
    serde_json::to_string(credentials)
        .map_err(|error| QuarkError::failed("保存凭据", format!("凭据序列化失败：{error}")))
}

fn delete_credentials<K: KeyValue>(store: &K) {
    if let Err(error) = store.delete(CREDENTIALS_KEY) {
        log_warn(&format!("transfer-quark:删除失效凭据失败:{error}"));
    }
}

fn delete_pending<K: KeyValue>(store: &K) {
    if let Err(error) = store.delete(PENDING_KEY) {
        log_warn(&format!("transfer-quark:删除授权会话失败:{error}"));
    }
}

struct LockGuard<'a, L: LockHost> {
    lock: &'a L,
    held: bool,
}

impl<'a, L: LockHost> LockGuard<'a, L> {
    fn acquire(lock: &'a L) -> Result<Self, QuarkError> {
        lock.acquire(CREDENTIALS_LOCK)
            .map_err(|error| QuarkError::failed("获取凭据锁", error))?;
        Ok(Self { lock, held: true })
    }
}

impl<L: LockHost> Drop for LockGuard<'_, L> {
    fn drop(&mut self) {
        if self.held
            && let Err(error) = self.lock.release(CREDENTIALS_LOCK)
        {
            log_warn(&format!("transfer-quark:释放凭据锁失败:{error}"));
        }
    }
}
