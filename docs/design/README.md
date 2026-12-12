# 控制台界面截图（实测）

这些截图由 `cargo run -p console` 的真实 GPUI 窗口抓取，不是设计稿。用于对照
`prototype/index.html` 检查实现是否与锁定的原型一致。

| 文件 | 界面 |
| --- | --- |
| `studio-login.png` | 登录窗口（920×600） |
| `studio-theater.png` | 剧场：主视觉、追更中、待补齐、全部影片 |
| `studio-library.png` | 片库：类型过滤与海报墙 |
| `studio-detail.png` | 媒体详情：档案头、选集、演职员 |
| `studio-runs.png` | 运行：待处理事项与六条泳道 |
| `studio-drawer.png` | 运行抽屉：步骤、候选选择 |
| `studio-search.png` | 搜索台 |
| `studio-cast.png` | 演职员弹层 |
| `studio-paper.png` | 纸主题下的剧场 |

## 复现方式

截图依赖 macOS 的窗口捕获，仅作为开发期核对手段：

```sh
# 直接进入某个页面（开发辅助，不影响正常启动）
GUYU_STUDIO_ROUTE=library cargo run -p console
GUYU_STUDIO_ROUTE=detail:m1 GUYU_STUDIO_OVERLAY=cast cargo run -p console
GUYU_STUDIO_ROUTE=theater GUYU_STUDIO_THEME=paper cargo run -p console

# 旧工作台仍可启动
GUYU_CONSOLE_WORKBENCH=1 cargo run -p console
```

`GUYU_STUDIO_ROUTE`、`GUYU_STUDIO_OVERLAY`、`GUYU_STUDIO_THEME` 只在直接运行
视图中生效，宿主的 HTTP 契约与生产入口不受影响。
