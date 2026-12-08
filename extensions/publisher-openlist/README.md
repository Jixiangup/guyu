# publisher-openlist

整理完成后，把成品经 OpenList 上传到媒体库所在的机器。宿主和媒体库（如 Jellyfin 所在的 NAS）不在同一台机器时使用。

## 工作方式

1. 目标路径 = `PUBLISH_OPENLIST_ROOT` + 文件在媒体库里的相对路径，例如 `/nas-media/tv/剧名/Season 01/剧名 S01E01.mp4`。
2. 用 `POST /api/fs/get` 查目标是否已存在且大小一致，是则跳过，所以重试不会重复上传。
3. 宿主流式上传字节（`PUT /api/fs/put`），插件本身不接触文件内容。
4. 上传后再核对一次大小，不一致即失败。

## 配置

| 变量 | 必填 | 说明 |
| --- | --- | --- |
| `OPENLIST_URL` | 配置了 `PUBLISH_OPENLIST_ROOT` 时必填 | OpenList 地址，与下载插件共用 |
| `OPENLIST_TOKEN` | 同上 | OpenList 令牌，与下载插件共用 |
| `PUBLISH_OPENLIST_ROOT` | 否 | OpenList 里媒体库目录的挂载路径，如 `/nas-media`。不配置则本插件不做任何事 |

`PUBLISH_OPENLIST_ROOT` 指向的存储必须是可写的 Local 存储，且它的根目录就是 Jellyfin 的媒体库根目录。

## 测试

```bash
cargo test -p guyu-publisher-openlist
```

构建与安装：`./scripts/build-extensions.sh publisher-openlist`。
