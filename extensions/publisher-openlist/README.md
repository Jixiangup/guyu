# publisher-openlist

整理完成后，把成品经 OpenList 上传到媒体库所在的机器。宿主和媒体库（如 Jellyfin 所在的 NAS）不在同一台机器时使用。

## 工作方式

1. 目标路径 = `PUBLISH_OPENLIST_ROOT` + 文件在媒体库里的相对路径，例如 `/nas-media/tv/剧名/Season 01/剧名 S01E01.mp4`。
2. 用 `POST /api/fs/get` 查目标是否已存在且大小一致，是则跳过，所以重试不会重复上传。
3. 算本地文件的 sha256，走 OpenList v4.2.9 的多段上传协议：
   - `POST /api/fs/multipart/init`：带 `File-Path`、`X-File-Size`、`X-Chunk-Size`（建议 8 MiB）与 `X-File-Sha256`，拿到 `upload_id`、服务端块大小和已收到的块；
   - `PUT /api/fs/multipart/chunk`：只补传缺失块，每块只发送文件的一个字节区间；遇到 429（接收窗口满）或 409（同块在途）时退避重试同一块；
   - `POST /api/fs/multipart/complete`：`state` 为 `completed` 才算成功。
4. 服务端不支持或禁用了多段上传（init 返回 404 或 message 含 `disabled`）时，回退为单次 `PUT /api/fs/put` 全量上传。
5. 上传后再核对一次大小，并用流式 GET 算远端 sha256 与本地摘要比对，一致才算发布成功。

整个过程中扩展不接触文件内容：分块由宿主按区间搬运，远端摘要由宿主流式计算。

## 配置

| 变量 | 必填 | 说明 |
| --- | --- | --- |
| `OPENLIST_URL` | 配置了 `PUBLISH_OPENLIST_ROOT` 时必填 | OpenList 地址，与下载扩展共用 |
| `OPENLIST_TOKEN` | 同上 | OpenList 令牌，与下载扩展共用 |
| `PUBLISH_OPENLIST_ROOT` | 否 | OpenList 里媒体库目录的挂载路径，如 `/nas-media`。不配置则本扩展不做任何事 |

`PUBLISH_OPENLIST_ROOT` 指向的存储必须是可写的 Local 存储，且它的根目录就是 Jellyfin 的媒体库根目录。

## 已知限制

- 跳过已存在文件只看大小：远端大小与本地一致就跳过，不再算远端摘要。若上一次上传在远端留下了同样大小但内容损坏的文件，需要先手动删除远端文件再重试。
- 多段上传的续传依赖 OpenList 服务端保留的上传会话；宿主重启或 OpenList 清理了会话后会从 init 返回的新会话开始，已传块作废但文件可重新上传。

## 测试

```bash
cargo test -p guyu-publisher-openlist
```

构建与安装：`./scripts/build-extensions.sh publisher-openlist`。
