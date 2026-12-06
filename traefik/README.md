# OpenWrt 上的 Traefik

Traefik 已部署在软路由的 `/opt/docker/traefik`。OpenWrt 和阿里云 DNS 都将 `tv.liujixiang.me`、`luci.liujixiang.me`、`ddns.liujixiang.me` 和 `*.apps.liujixiang.me` 解析到内网 IP `10.10.1.1`。在家经 LAN 访问，外网经 WireGuard 访问。WireGuard 公网端点为 `vpn.liujixiang.me:51820`（UDP）。如果客户端的默认 DNS 过滤指向私有 IP 的记录，可以在隧道里使用 `10.10.1.1` 作为 DNS，并确认客户端 `AllowedIPs` 包含该地址。

## 新容器

在同一台 Docker 主机上，将以下标签加到应用的 Compose 服务，然后执行 `docker compose up -d`。示例应用的地址是 `https://notes.apps.liujixiang.me`。

```yaml
labels:
  traefik.enable: "true"
  lan.hostname: notes
  traefik.http.services.notes.loadbalancer.server.port: "8080"
```

每个服务使用唯一的子域名和 Traefik 服务名。`lan.hostname` 可省略，Traefik 会使用规范化后的 Docker 服务名。端口填写容器内的 HTTP 监听端口，应用监听容器网络接口即可。Traefik 直接连接 Compose 网桥上的地址，新应用无需添加 `ports`。应用默认向 LAN 和 WireGuard 开放，管理应用可用 `traefik.http.routers.notes.middlewares: luci-clients@file` 追加管理白名单。Traefik 通过本机 Unix 套接字代理接收 Docker 事件，代理只放行容器发现所需的查询。

`*.apps.liujixiang.me` 的 A 记录和通配证书覆盖该域名下的一级应用。应用启动时 Traefik 根据标签新增路由，停止时移除路由。通配 DNS 仍会返回 `10.10.1.1`，已下线的应用访问时返回 HTTP 404。

## 现有应用

- Jellyfin 的标签已加入现有 Compose，使用 `tv.liujixiang.me`。Jellyfin 的 Known Proxies 包含网桥网关 `172.20.0.1`。
- ddns-go 的标签已合并进设备上的 Compose，使用 `ddns.liujixiang.me`。`ddns-go/compose.traefik.yaml` 保留同一组标签供参考。
- LuCI 由 OpenWrt 的 `uhttpd` 提供，使用 `dynamic/openwrt.yaml` 中的文件路由，对应 `luci.liujixiang.me`。
- LuCI 和 ddns-go 的域名入口仅接受 LAN 和管理手机 `18ProMax`（`10.66.66.2/32`）的连接。

## 维护与恢复

- Traefik 监听 `10.10.1.1:80` 和 `10.10.1.1:443`。Traefik 通过阿里云 DNS-01 自动续签 Let's Encrypt 免费证书。证书状态和 AliDNS 凭据均保存在软路由上。
- 变更前的配置在路由器 `/opt/docker/traefik/backup/`。需要回退时保留 LAN SSH 会话，先停止 Traefik，再恢复 `uhttpd`、防火墙和 DHCP 配置并重载服务。恢复 Docker 应用时使用各自原项目和备份的 Compose，Jellyfin 代理设置在 `jellyfin-network.xml`。
- 上线时已在 LAN 验证三个域名的 DNS、受信 TLS、页面和 HTTP 跳转，并在路由器上验证带标签的临时容器启动后返回 HTTP 200、移除后返回 404。外网 WireGuard 客户端的实际访问待测试。

[Traefik Docker 发现](https://doc.traefik.io/traefik/reference/install-configuration/providers/docker/) · [Traefik ACME](https://doc.traefik.io/traefik/https/acme/) · [AliDNS 凭据变量](https://go-acme.github.io/lego/dns/alidns/) · [Jellyfin 反代配置](https://jellyfin.org/docs/general/post-install/networking/reverse-proxy/)
