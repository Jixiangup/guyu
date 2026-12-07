---
title: 部署
description: 把引擎和三件套（Jellyfin / PanSou / OpenList）装到一台常开的机器上。
group: 部署
groupOrder: 4
order: 1
updated: 2026.12.07
---

部署目标是一台常开的 Linux 机器：媒体库在本地磁盘，Jellyfin 对外提供播放，PanSou 提供搜索，OpenList 负责把网盘文件拉下来，谷雨把整条链路串起来。

> **状态**：三件套的 Compose 已经在一台 Ubuntu 主机上跑起来了；引擎本体的容器镜像还没落地（M4）。下面第三节是草案，**未实测**，等 M4 做完会替换成实际在跑的配置。

本文示例统一用文档保留地址和默认端口：主机 `192.0.2.10`，Jellyfin `8096`、PanSou `8888`、OpenList `5244`。换成你自己的地址即可。

## 1. 三件套

各自一份 `compose.yaml`，放在 `/opt/docker/<服务名>/`，数据和配置也放同一目录下，便于整体备份。

```yaml
# /opt/docker/jellyfin/compose.yaml
services:
  jellyfin:
    image: jellyfin/jellyfin:latest
    container_name: jellyfin
    restart: unless-stopped
    network_mode: host
    volumes:
      - ./config:/config
      - ./cache:/cache
      - /data/media/jellyfin:/media:ro
```

```yaml
# /opt/docker/pansou/compose.yaml
services:
  pansou:
    image: ghcr.io/fish2018/pansou:latest
    container_name: pansou
    restart: unless-stopped
    network_mode: host
    env_file: .env          # 认证信息放这里，权限 600
```

```yaml
# /opt/docker/openlist/compose.yaml
services:
  openlist:
    image: openlistteam/openlist:latest
    container_name: openlist
    restart: unless-stopped
    network_mode: host
    volumes:
      - ./data:/opt/openlist/data
```

启动与排障：

```sh
cd /opt/docker/<服务名> && docker compose up -d
cd /opt/docker/<服务名> && docker compose logs -f
```

## 2. 初始化

1. **Jellyfin**：浏览器打开 `http://192.0.2.10:8096`，选中文、建管理员账号，添加两个媒体库——「电视节目」指向 `/media/tv`，「电影」指向 `/media/movies`，元数据语言选中文。
2. **OpenList**：打开 `http://192.0.2.10:5244`，登录后「存储 → 添加」，挂载你的夸克网盘（`Quark` 填网页 Cookie，或 `QuarkTV` 扫码）；再到「设置 → 其他」复制 API Token，填进谷雨的 `.env`。
3. **PanSou**：认证在服务端 `.env` 里，谷雨用同一组账号密码调 `/api/auth/login` 换 Token。

三件套都在跑之后，用 `curl` 各打一次健康检查，能返回 200 再往下。

## 3. 引擎（草案，未实测）

宿主需要同时访问三个内网服务，还要能出网到夸克和 Telegram（后者通常要走代理）。引擎镜像还没发布（M4 落地），下面按"自己构建镜像"来写，`image` 换成你实际构建出的 tag。

```yaml
# /opt/docker/guyu/compose.yaml
services:
  guyu:
    image: guyu:0.1.0
    container_name: guyu
    restart: unless-stopped
    env_file: .env
    environment:
      MEDIA_ROOT: /library
      STATE_DIR: /state
      STAGING_DIR: /staging
      EXTENSIONS_DIR: /extensions
      TELEGRAM_PROXY_URL: http://192.0.2.10:7890
    volumes:
      - /data/media/jellyfin:/library
      - ./state:/state
      - ./staging:/staging
      - ./extensions:/extensions:ro
```

注意三点：

- `/library` 要**读写**（整理阶段写入）；Jellyfin 那边挂同一个目录但只读；
- `EXTENSIONS_DIR` 里放构建好的插件目录，每个插件一个子目录，含 `.wasm` 和 `manifest.yaml`；
- 容器内路径和 `JELLYFIN_MEDIA_ROOT` 必须对得上：Jellyfin 看到的是 `/media/tv/...`，而谷雨写的是 `/library/tv/...`，所以 `JELLYFIN_MEDIA_ROOT=/media`、`MEDIA_ROOT=/library`。

## 4. 出网与代理

- 夸克、PanSou 的插件源都能直连；
- `api.telegram.org` 在多数服务器上不可直连，**必须**给宿主配 `TELEGRAM_PROXY_URL`，否则 `serve` 模式收不到任何消息；
- PanSou 的 Telegram 频道源同理，需要给 PanSou 容器单独配代理才会返回 `tg.reachable: true`，否则只有插件源可用。

代理填 `http`、`https`、`socks5` 三种形式都行，宿主用的是 reqwest 的代理支持。

## 5. 镜像

直连 Docker Hub 不稳的环境用加速前缀：`m.daocloud.io/docker.io/...`、`m.daocloud.io/ghcr.io/...`。

## 6. 升级与回退

```sh
cd /opt/docker/<服务名>
docker compose pull && docker compose up -d
```

升级前备份 compose 目录和 `/data/media/jellyfin` 的目录结构（媒体文件本身不必复制）。回退就是把 `compose.yaml` 里的镜像 tag 改回上一个版本再 `up -d`——所以**不要用 `latest`**，固定版本号才能回退。

对谷雨自己那两个卷也要留个心眼：`state/` 里有 SQLite 任务状态，`staging/` 是下载暂存，出问题先看大小和权限，再决定删不删。
