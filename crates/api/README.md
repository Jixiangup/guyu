# guyu-api

Guyu HTTP 与事件接口的序列化结构，供宿主和客户端共享。默认可用于原生和浏览器 WASM，`yaml` 特性提供扩展声明与方案的 YAML 解析。任务调度、媒体库整理和扩展加载由宿主实现。

```rust
use guyu_api::{RunStatus, TaskEvent};

let event = TaskEvent::new("42", RunStatus::Running, 40, 1_796_630_700_000);
assert_eq!(event.progress, 40);
```

扩展目录相关类型（`CatalogVersion`、`ExtensionCatalogSnapshot`、`PublishExtensionRequest`、`PublishExtensionResult`、`ReloadExtensionsResult`、`InstallResult`）描述完整快照通知、本地发布、重载与商店安装结果；目录版本由 `(instance_id, revision)` 组成，宿主和客户端共用同一份定义。
