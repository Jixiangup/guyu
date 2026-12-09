# guyu-client

用于连接 Guyu 宿主的异步 HTTP 和 SSE 客户端。应用用 API Key 创建 `Client`，再从宿主读取任务、配置、扩展和事件流。响应类型来自 `guyu-api`。原生调用可使用 HTTPS 或本机回环 HTTP，浏览器调用使用当前页面的 HTTP 来源。

```rust
use guyu_client::Client;

async fn list(api_key: &str) -> Result<(), guyu_client::ClientError> {
    let client = Client::new("https://guyu.example.com", api_key)?;
    let tasks = client.list_tasks().await?;
    println!("{}", tasks.len());
    Ok(())
}
```

扩展目录支持实时订阅与本地发布：`subscribe_extension_catalog` 每次都下发完整快照，调用方按 `(instance_id, revision)` 去重；`list_catalog_extensions` 与 `get_extension_at` 用目录版本读取列表和详情，`publish_extension`、`reload_extensions` 和 `install_store_extension` 在写请求里带上同一套版本，目录已变化时宿主返回 409 `extension_catalog_changed`。
