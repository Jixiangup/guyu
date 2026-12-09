# 控制台验证手册

以锁定依赖的 API 和 [控制台约定](../../../rules/gpui-console.md) 为依据。官方机制参考 [Testing](https://gpui-kit.com/zh-CN/docs/test/)、[Accessibility](https://gpui-kit.com/zh-CN/docs/accessibility/)、[Sidebar](https://gpui-kit.com/zh-CN/component/sidebar/) 与 [WebAssembly](https://gpui-kit.com/zh-CN/docs/webassembly/)。

## 从用户入口开始

从仓库根运行 `rustc --version` 和 `cargo run -p console`。记录 package selector、实际二进制、目标平台与首个窗口。若只用 `cargo check`，将结论写成编译检查。原生端连接临时 Guyu，浏览器端从同源部署地址登录。使用模拟任务或被隔离的后端数据。

## 选对应的测试层

| 验证对象 | 观察结果 |
| --- | --- |
| API 与传输 | Cargo 集成测试中发真实测试请求，检查序列化、SSE 分片和错误。运行 `python3 scripts/check-crate-boundaries.py`。 |
| GPUI 生产视图 | 有 `test-support` 时使用 `TestWindowExt`。每次操作重新渲染并查询稳定 ID，断言控件名称、值、焦点、禁用时无法触发及最终 model。 |
| 原生平台 | 检查任务流的 Tab、反向 Tab、默认提交、Sidebar 方向键、切页焦点和读屏播报。按平台记录适配器和辅助技术。 |
| 浏览器 | 验证同源 API、实际画布、中文输入法组合、候选确认及键盘提交。再用浏览器辅助技术单独测试语义。 |
| 视觉 | 用同尺寸与同主题的实际截图检查浅深色、窄窗口、放大字号、长名称、错误和加载状态。 |

演示中键盘输入一段 Unicode 字符是文字编辑验证。中文输入法还需要检查预编辑及候选窗口，并确认在输入法确认前触发提交会得到正确结果。状态播报用任务阶段、终态或低频摘要，进度高频更新时核对实际体验。

## 常见回归

- 导航高亮变了但页面还停在旧扩展。测试操作尚未完成时换页与完成后再次进入。
- 标题或标签可见但输入框没有可访问名称。用生产视图断言实际输入控件的语义，并用读屏复核。
- 断开重连后旧事件覆盖新会话或较新的快照。验证请求身份、订阅取消和模型结果。
- 新版示例依赖默认工具链之外的版本或未发布 feature。对照锁文件、安装文档与实际窗口证据。
