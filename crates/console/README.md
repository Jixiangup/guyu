# Guyu 控制台

控制台是 Guyu 的 HTTP 客户端。桌面版和浏览器版共用连接、任务表单和任务列表，任务由所连接的 Guyu 实例执行。

桌面版需要 GPUI Kit 支持的图形环境以及 Rust 1.100 或更新版本。从仓库根目录运行 `cargo run -p guyu-console`。启动 Guyu 后，在控制台输入服务地址和 API Key。开发用的默认地址是 `http://127.0.0.1:5266`。
