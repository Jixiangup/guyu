# xtask

`cargo xtask` 是仓库的构建与本地开发命令入口：不发布到 crates.io，也不在根目录 `cargo build` 的默认成员里，只有显式 `cargo xtask …` 或 `cargo test --workspace` 时才会编译。

## 控制台浏览器版

前置条件：按仓库 `rust-toolchain.toml` 安装 Rust，执行 `rustup target add wasm32-unknown-unknown`，并安装与 `Cargo.lock` 中 `wasm-bindgen` 版本一致的 `wasm-bindgen-cli`（当前是 0.2.130）：

```sh
cargo install --locked wasm-bindgen-cli --version 0.2.130
```

版本不一致时命令会先报错并给出对应的安装命令，不会生成半成品。

从仓库根目录启动本地控制台：先构建 `dist/console`，再在 `http://127.0.0.1:8080` 托管页面，并把 `/api/v1/` 反向代理到默认宿主 `http://127.0.0.1:5266`。

```sh
cargo xtask console-web
```

参数：

- `--server https://guyu.example.com`：代理到其它宿主，必须带协议。
- `--port 8090`：换本地监听端口；只绑定 `127.0.0.1`。
- `--no-build`：跳过构建，直接托管已有的 `dist/console`。

只生成静态文件，等价于 `scripts/build-console-web.sh`：

```sh
cargo xtask build-console-web
```

## 本地托管行为

- `/` 返回 `dist/console/index.html`，其余路径按构建产物中的相对路径查找，拒绝 `..` 与绝对路径。
- `.wasm` 以 `application/wasm` 提供，页面文件带 `Cache-Control: no-store`，改完刷新即可看到新产物。
- `/api/v1/` 与 `/api/v1` 转发到 `--server`，SSE 流式响应不缓冲；请求和响应都去掉逐跳头，请求体的 `Content-Length` 交给代理重新计算。
- 连接不上宿主时返回 502 和具体原因，页面上的错误提示可直接对应。

浏览器版从当前页面所在源请求宿主，所以本地预览必须走这条同源代理，直接打开 `index.html` 无法连接宿主。实现见 [`src/console_web.rs`](src/console_web.rs)，与 `crates/console/web/default.conf.template` 的 nginx 配置对齐。
