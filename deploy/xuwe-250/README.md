# xuwe-250 服务器：Jellyfin / PanSou / OpenList 部署记录

- 日期：2026-12-07
- 主机：`xuwe-250`（Ubuntu 7.0.0，x86_64，48 核 / 62G；数据盘 `/data` 1.4T；局域网 `191.168.0.250`，网段 `191.168.0.0/22`）
- Docker 29.7.2 + Compose v5.5.0（主机原有，未改动）；主机上已有 imes 系列容器与 Traefik（80/443），本次未触碰。
- 镜像全部经 DaoCloud 加速（`m.daocloud.io/docker.io/...`、`m.daocloud.io/ghcr.io/...`）拉取。

## 服务一览

| 服务 | 端口 | Compose | 数据/配置 | 状态 |
| --- | --- | --- | --- | --- |
| Jellyfin | 8096 | `/opt/docker/jellyfin/compose.yaml` | 配置 `/opt/docker/jellyfin/config`、缓存 `/opt/docker/jellyfin/cache` | Healthy |
| PanSou | 8888 | `/opt/docker/pansou/compose.yaml` | `.env` 存认证（600） | ok，认证已开启 |
| OpenList | 5244 | `/opt/docker/openlist/compose.yaml` | `/opt/docker/openlist/data`（属主 uid 1001） | 200 |

- 媒体根目录：`/data/media/jellyfin`（已建 `tv/`、`movies/`），Jellyfin 容器内挂载 `/media`（只读；后续由下载服务写入）。
- 本机无 `/dev/dri/renderD128`，Jellyfin 走 CPU 软解。

## 凭据位置（值不在此记录，自行查看）

- PanSou：账号 `admin`，密码在 `/opt/docker/pansou/.env` 的 `PANSOU_AUTH_USERS=admin:<密码>`；JWT 密钥同文件。Bot 使用 `POST /api/auth/login` 换 Token。
- OpenList：账号 `admin`，密码在 `/opt/docker/openlist/admin-password.txt`。

## 已验证

- Jellyfin `/health` = Healthy（本机与局域网 `http://191.168.0.250:8096/health`）。
- PanSou `/api/health` ok；实测搜索"凡人修仙传"返回 13 条夸克分享（插件源 `huban`/`duoduo` 等），`/api/check/links` 检测 `state: ok`。响应结构为 `{"code":0,"data":{...}}`（注意 `data` 包裹层）。
- OpenList 网页 200，`admin` CLI 设置密码后登录 API 200。
- 局限：PanSou 的 Telegram 频道源在无代理的服务器上不可达（`tg.reachable: false`），当前仅插件源可用；以后要用 TG 源需给 pansou 容器配 `PROXY=socks5://...`。

## 你接下来要做的（人工步骤）

1. **Jellyfin 初始化向导**：打开 `http://191.168.0.250:8096` → 选中文 → 创建管理员账号 → 添加媒体库：
   - 类型"电视节目"，文件夹 `/media/tv`；
   - 类型"电影"，文件夹 `/media/movies`；
   - 元数据语言中文。完成后即可放文件测试播放。
2. **OpenList 挂夸克**：打开 `http://191.168.0.250:5244`，用 `admin-password.txt` 里的密码登录 →「存储 → 添加」：
   - 挂载自己的夸克：选 `Quark` 填网页 Cookie，或选 `QuarkTV` 扫码授权；
   - 「设置 → 其他」复制 API Token，给之后自研的 bot 用。
3. **PanSou 账号**：见 `.env`；自研 bot 登录拿 JWT 即可调用搜索。

## 运维速查

```bash
cd /opt/docker/<服务名> && docker compose up -d        # 启动/更新
cd /opt/docker/<服务名> && docker compose logs -f      # 日志
docker compose -f /opt/docker/<服务名>/compose.yaml pull && docker compose -f /opt/docker/<服务名>/compose.yaml up -d   # 升级镜像
```

工作区对应的 compose 副本在本目录（`deploy/xuwe-250/<服务名>/compose.yaml`），改配置时保持两边同步。

## 相关

- [点播方案与组件选型](../../docs/on-demand.md)
- [引擎设计与里程碑](../../media-bot/DESIGN.md)
- [工程与运维约定](../../AGENTS.md)
