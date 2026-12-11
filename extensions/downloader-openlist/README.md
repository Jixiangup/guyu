# downloader-openlist

通过 OpenList（夸克挂载）把云端文件下载到宿主暂存目录，供后续整理步骤使用。

## 工作方式

1. 挂载下路径 = `OPENLIST_ROOT` + 云内路径；用 `POST /api/fs/list` 列父目录，按文件名匹配条目拿到云上 `size` 与 `sign`。
2. 下载地址 = `{OPENLIST_URL}/p{挂载路径}`（`sign` 非空时带 `?sign=`），由宿主流式搬运字节。
3. 下载前按本地已有字节数决定动作：
   - 本地大小等于云上大小：跳过，重试任务不会重复下载；
   - 本地大小小于云上大小：用 `download-range` 从断点续传；
   - 本地大小大于云上大小（上次写入异常）或目标大小未知：清空本地文件后从头下载。
4. 下载完成后核对云上大小；与云上记录不一致直接失败，错误信息同时给出云上与实际字节数。清单大小不符只告警。

## 配置

| 变量 | 必填 | 说明 |
| --- | --- | --- |
| `OPENLIST_URL` | 是 | OpenList 地址，如 `https://openlist.example.test` |
| `OPENLIST_TOKEN` | 否 | OpenList 令牌；未开启 API 认证时留空 |
| `OPENLIST_ROOT` | 否 | 挂载路径，默认 `/quark-tv` |

## 已知限制

- 续传按字节数拼接：只有「本地文件是远端文件的前缀」时结果才正确。若上次下载的中途字节已损坏但长度未变，扩展不会发现；需要时可手动删除暂存文件后重试。
- 断点续传依赖服务端支持 `Range`。服务端忽略 Range 返回 200 时，宿主会自动截断本地文件从头写，扩展无需处理。

## 测试

```bash
cargo test -p guyu-downloader-openlist
```

构建与安装：`./scripts/build-extensions.sh downloader-openlist`。
