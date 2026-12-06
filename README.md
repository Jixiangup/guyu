# ImmortalWrt 软路由运维记录

记录这台软路由的系统安装、网络配置、服务部署和故障恢复。固件以 ImmortalWrt 项目发布的稳定版为基线。选择安装镜像前，核对硬件型号、目标架构、镜像类型和校验和，并记录实际装机版本。

## 现有资料

- [家庭 NAS 装机配置](NAS.md)
- [IPv6、WireGuard 和 ddns-go 部署与排障](IPv6_WireGuard_ddns-go_完整部署与排障笔记.md)
- [Traefik 部署记录](traefik/README.md)
- [Jellyfin Compose 配置](docker-compose.yaml)
- [Telegram 补集与追更服务](media-bot/README.md)
- [设备操作约定和维护记录](AGENTS.md)

## 装机与恢复记录

记录硬件型号和磁盘布局、固件版本和镜像校验和、首次启动后的管理入口，以及恢复网络、防火墙和各项服务的顺序。每次重要变更记录日期、验证结果和回退方法。

Git 中保存脱敏后的操作笔记和配置。设备凭据、WireGuard 私钥和含凭据的系统备份保存在本地。
