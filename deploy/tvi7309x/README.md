# tvi7309x 软路由：OpenList / PanSou 部署记录

- 日期：2026-12-08
- 主机：软路由 `10.10.1.1`（ImmortalWrt 25.12.0 r37854，Techvision TVI7309X，x86_64，16G 内存；系统盘 `/overlay` 1.9G，数据盘 `/opt` NVMe 97.9G 剩 70.9G）
- Docker 27.3.1 + Compose v2.40.3（主机原有，未改动）；已有容器 jellyfin / ddns-go / traefik（含 docker-discovery）/ postgres，本次未触碰。
- 镜像全部经 DaoCloud 加速（`m.daocloud.io/docker.io/...`、`m.daocloud.io/ghcr.io/...`）拉取。

## 服务一览

| 服务 | 端口 | Traefik（HTTPS） | Compose | 数据/配置 | 状态 |
| --- | --- | --- | --- | --- | --- |
| OpenList | 5244 | `https://openlist.apps.liujixiang.me` | `/opt/docker/openlist/compose.yaml` | `/opt/docker/openlist/data`（属主 uid 1001） | 200，admin 登录 OK |
| PanSou | 8888 | `https://pansou.apps.liujixiang.me` | `/opt/docker/pansou/compose.yaml` | `/opt/docker/pansou/.env` 存认证（600） | ok，认证开启，插件源 + TG 源均可用 |

## OpenList 存储

| 挂载路径 | 驱动 | 说明 |
| --- | --- | --- |
| `/quark` | QuarkOpen | 夸克网盘（根文件夹ID=0），下载源 |
| `/nas-media` | Local | Jellyfin 媒体库根 `/opt/media/jellyfin`（容器内 `/jellyfin-media`，已 chown 1001、挂载进 openlist 容器），guyu 发布目标：`PUBLISH_OPENLIST_ROOT=/nas-media` |

## Traefik 接入（iStore 版，docker provider + 只读发现 socket）

- 两个容器通过标签接入（与 jellyfin/ddns-go 同款写法）：`traefik.enable=true` + 显式 `Host()` 路由 + `loadbalancer.server.port`；Traefik 为 host 网络，直接连容器桥接 IP，无需共享网络。
- 域名走 `*.apps.liujixiang.me`：dnsmasq 已有 `address=/apps.liujixiang.me/10.10.1.1`（内网直解到路由器），通配证书已覆盖，无需改 DNS 和证书配置。
- websecure 入口全局挂 `lan-and-wireguard@file` 中间件（仅 10.10.1.0/24 与 WG 网段可访问），因此这些域名只在内网/WG 可达，未暴露公网。
- 直连端口 5244/8888 保留（与 jellyfin 8096 同样的“端口 + Traefik 双通道”惯例）。
- 调用方注意：请求体用 UTF-8 JSON（`{"kw":"..."}`）；用 PowerShell `Invoke-WebRequest` 传中文字符串会按 GBK 编码导致关键词乱码（应传 UTF-8 字节数组；curl / Rust serde_json 默认 UTF-8 无此问题）。

## 防火墙新增规则（uci firewall，与既有逐容器白名单风格一致）

| 规则 | 作用 |
| --- | --- |
| `Allow-OpenList-LAN` | lan → `172.21.0.2:5244` |
| `Allow-PanSou-LAN` | lan → `172.22.0.2:8888` |
| `Allow-OpenList-Out` | `172.21.0.2` → wan 80/443 |
| `Allow-PanSou-Out` | `172.22.0.2` → wan 80/443 |
| `Allow-PanSou-Proxy` | `172.22.0.2` → 路由器 `:5330`（homeproxy mixed 入站） |

## 本机特有坑（部署前先读）

- **fw4 默认 REJECT**：ImmortalWrt 上 docker compose 新建的桥接网络不属于任何 zone，入站（LAN→容器）和出站（容器→wan）都必须加显式规则；本机原有服务（jellyfin/ddns-go/postgres）全是逐容器白名单。
- **容器流量不走路由器的 sing-box TUN 透明代理**：本宽带上容器直连海外 IP（Cloudflare 插件源、t.me）被墙，全部 4s 超时零产出。解法：PanSou 显式 `PROXY=socks5h://172.22.0.1:5330`（网桥网关 = 路由器，5330 为 homeproxy mixed 入站，CN 直连、海外走节点）。若 homeproxy 关闭或改端口，需同步改 compose。
- **OpenList v4.x 不再自动创建 admin**：不设 `OPENLIST_ADMIN_PASSWORD` 时首次启动不建管理员（留给 Web 安装向导），此时 `admin set/random` 会报 `record not found`。本部署用 compose 里的 `OPENLIST_ADMIN_PASSWORD=${OPENLIST_ADMIN_PASSWORD}`（值在 `/opt/docker/openlist/.env`）完成初始化。
- **PanSou 搜索参数是 `kw`**（不是 `keyword`）：`POST /api/search {"kw":"..."}`；响应为 `{"code":0,"data":{...}}`（注意 `data` 包裹层）。
- **两个服务的认证头格式不同**：OpenList v4 的中间件不剥离前缀，`Authorization` 直接放裸 token（不要加 `Bearer `，加了会报 `token is invalidated`）；PanSou 则用标准 `Bearer <token>`。自研 bot 调两个服务时注意区分。
- **夸克（QuarkOpen 驱动）的两段出口要求**：续期接口 `api.oplist.org`（Cloudflare，需代理）+ 业务接口 `open-api-drive.quark.cn`（国内站、拒境外 IP，必须直连）。最终架构（出口路由全部在 homeproxy 管，容器只保留 socks5h 作为进入 sing-box 的通道）：
  - homeproxy `resources/direct_list.txt`：`quark.cn` → sing-box 直连出口；
  - homeproxy `resources/proxy_list.txt`：`api.oplist.org` → 走节点；
  - 容器环境：`HTTPS_PROXY/HTTP_PROXY=socks5h://172.21.0.1:5330`（防火墙 `Allow-OpenList-Proxy` 放行），不再用 NO_PROXY；
  - `lan_proxy_mode` 保持 `disabled`（透明转发未启用，局域网设备不受影响）。注意：代理/直连规则只对进入 sing-box 的流量生效，所以 socks5h 不能去掉——去掉后 api.oplist.org 直连被墙，驱动又会变幽灵存储。

## 凭据位置（值不在此记录，自行查看）

- PanSou：账号 `admin`，密码在 `/opt/docker/pansou/.env` 的 `PANSOU_AUTH_USERS=admin:<密码>`；JWT 密钥同文件。Bot 使用 `POST /api/auth/login` 换 Token。
- OpenList：账号 `admin`，密码在 `/opt/docker/openlist/admin-password.txt`（600）与 `/opt/docker/openlist/.env`。

## 已验证

- OpenList 网页 200；`POST /api/auth/login`（admin）返回 token；`docker exec openlist /opt/openlist/openlist admin` 能列出 admin。
- PanSou `/api/health` ok；登录换 token OK；实测 `{"kw":"哪吒"}` 返回 845 条（zhizhen 等插件源），TG 可达性探测 `https://t.me/s/tgsearchers7` 返回 HTTP 200。
- 以上均从局域网（本机 10.10.1.244 → 10.10.1.1）复核通过。
- Traefik 域名复核：`https://openlist.apps.liujixiang.me/api/public/settings` 200、`https://pansou.apps.liujixiang.me/api/health` 200；经 Traefik 搜索“哪吒”（UTF-8 请求体）返回 849 条。证书有效（Let's Encrypt，alidns resolver）。

## 你接下来要做的（人工步骤）

1. **OpenList 挂夸克**：打开 `http://10.10.1.1:5244`，用 `admin-password.txt` 里的密码登录 →「存储 → 添加」：选 `Quark` 填网页 Cookie，或选 `QuarkTV` 扫码授权；「设置 → 其他」复制 API Token 给自研 bot 用。
2. **PanSou 给 bot 用**：账号密码见 `.env`，`POST /api/auth/login` 拿 JWT（有效期 7 天）后调 `/api/search`。
3. 若要 WireGuard 远程访问这两个服务，参照现有 `WG-Allow-Jellyfin` 规则再加两条 `src 'wg'` 的放行。

## 运维速查

```bash
cd /opt/docker/<服务名> && docker compose up -d        # 启动/更新
cd /opt/docker/<服务名> && docker compose logs -f      # 日志
# 升级镜像
cd /opt/docker/<服务名> && docker compose pull && docker compose up -d
```

工作区对应的 compose 副本在本目录（`deploy/tvi7309x/<服务名>/compose.yaml`），改配置时保持两边同步。

## 相关

- [xuwe-250 服务器部署记录](../xuwe-250/README.md)
- [工程与运维约定](../../.rules)
