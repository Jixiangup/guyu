# metadata-tmdb

从 TMDb 查一部剧已经播出到第几集，用来算出「还缺哪几集」。不带集号的补全任务依赖它。

## 工作方式

1. 按剧名搜索 `GET /3/search/tv`。名称（或原名）规范化后与剧名相等的优先，其次是包含剧名的；`anime` 任务优先动画类，`tv` 任务优先非动画。没有名称相关的结果就报错，不会退而选第一条。
2. `GET /3/tv/{id}` 取 `last_episode_to_air`，即已播出的最新一集，不需要时钟。
3. `GET /3/tv/{id}/season/1` 取第一季的集列表。宿主的媒体库统一放 `Season 01`，与分享里的累计集号一致。

任务的 `decision_params` 里给 `{"tmdb_id": 106449}` 可以直接指定剧，跳过搜索。

## 配置

| 变量 | 必填 | 说明 |
| --- | --- | --- |
| `TMDB_API_KEY` | 是 | TMDb 的 v3 API Key，或 v4 读取令牌（`eyJ` 开头，走 `Authorization: Bearer`） |
| `TMDB_BASE_URL` | 否 | 默认 `https://api.themoviedb.org`，可以改成镜像或代理地址 |
| `TMDB_LANGUAGE` | 否 | 默认 `zh-CN` |

## 测试

```bash
cargo test -p guyu-metadata-tmdb
```

构建与安装：`./scripts/build-extensions.sh metadata-tmdb`。
