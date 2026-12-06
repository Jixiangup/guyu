# IPv6 + WireGuard + ddns-go + 阿里云：完整部署与排障笔记

整理日期：2026-12-04，时区 Asia/Shanghai。

适用环境：ImmortalWrt 25.12.0、LuCI、Docker Compose、iPhone WireGuard、阿里云云解析 DNS。本笔记按照可复现的配置顺序整理，包含本次真实遇到的问题和已验证结果；不是要求在现有设备上重新执行所有命令。

本文不保存路由器密码、光猫密码、WireGuard 私钥、预共享密钥、阿里云 AccessKey ID 或 AccessKey Secret。需要填写密钥的位置使用说明或占位符。

## 1. 目标与最终工作方式

目标：外网设备通过一个 IPv6 UDP 入口连接 WireGuard，建立 VPN 后再访问家庭内部服务。ddns-go 自动将变化的 WAN IPv6 更新到阿里云 AAAA 记录。

```text
手机移动网络（需要能够访问 IPv6）
    │
    │ vpn.liujixiang.me:51820，IPv6 / UDP
    ▼
电信光猫（上网连接桥接）
    │
    ▼
ImmortalWrt 软路由，PPPoE 拨号
    ├─ WAN：动态公网 IPv6
    ├─ WireGuard wg0：10.66.66.1/24
    │      └─ 手机对等点：10.66.66.2/32
    ├─ LAN：10.10.1.1/24
    │      └─ TP-Link AP → 家庭 Wi-Fi 设备
    └─ Docker 桥接网络
           └─ ddns-go：172.19.0.2，管理端口 TCP 9876

软路由每分钟读取 pppoe-wan 的公网 IPv6
    → 写入 ddns-go 持久数据卷中的 wan_ipv6.txt
    → ddns-go 用命令读取
    → 调用阿里云 HTTPS API
    → 更新 vpn.liujixiang.me 的 AAAA 记录
```

WireGuard 与 Traefik 的区别：

| 项目 | WireGuard | Traefik |
|---|---|---|
| 核心功能 | 建立加密 VPN 隧道 | 反向代理、按域名等条件转发应用流量 |
| 客户端使用 | 先启动 WireGuard 客户端 | 常见用法是浏览器直接访问 HTTPS 域名 |
| 本方案用途 | 唯一公网应用入口 | 暂不需要；以后可以部署在 VPN 内部 |

外层 VPN 使用 IPv6，不妨碍隧道内部使用 IPv4。访问家庭服务不需要给每个服务开放公网端口。

## 2. 本次环境与地址速查

| 项目 | 本次值 |
|---|---|
| 光猫 | 天翼网关 TGCT-526G |
| 光猫管理地址 | `192.168.1.1`，还存在 `http://192.168.1.1:8080/` 管理页面 |
| 软路由管理地址 | `http://10.10.1.1/` |
| 物理 WAN 设备 | `eth1` |
| PPPoE 逻辑设备 | `pppoe-wan` |
| TP-Link | TL-XDR5430 易展版，AP（有线中继）模式 |
| TP-Link 管理地址 | `http://10.10.1.246/`，DHCP 地址可能变化 |
| WireGuard 接口 | `wg0` |
| WireGuard 防火墙区域 | `wg` |
| 服务端隧道地址 | `10.66.66.1/24` |
| 手机隧道地址 | `10.66.66.2/32` |
| 手机对等点描述 | `18ProMax` |
| 公网 WireGuard 端口 | IPv6 UDP `51820` |
| DDNS 域名 | `vpn.liujixiang.me` |
| ddns-go 管理页面 | `http://10.10.1.1:9876/` |
| Compose 文件 | `/opt/docker/ddns_go/docker-compose.yaml` |
| 命名数据卷 | `ddns-go-data` |
| 数据卷宿主机目录 | `/opt/docker/volumes/ddns-go-data/_data` |
| ddns-go 容器内数据目录 | `/root` |
| ddns-go 配置文件 | `/root/.ddns_go_config.yaml`，含敏感信息，不公开 |
| IPv6 更新脚本 | `/opt/docker/ddns_go/update-wan-ipv6.sh` |
| 容器内 IPv6 文件 | `/root/wan_ipv6.txt` |

整理时确认的 WAN IPv6 为：

```text
240e:3b0:32cb:a148:8542:7e66:d361:3fb6
```

这只是当时的地址快照，不是固定地址。重新拨号、网络服务重启后可能变化，以接口实际状态为准。光猫自己的 `fe80::1` 是链路本地地址，不能拿来作为公网 AAAA 记录。

## 3. 先确认原生 IPv6 与光猫拓扑

### 3.1 查看软路由的公网 IPv6

在软路由 SSH 执行：

```sh
ip -6 addr show dev pppoe-wan scope global
```

`inet6` 后面的地址是接口地址，`/64` 是前缀长度，不属于 DNS 记录值。

查看分配的前缀和默认路由：

```sh
ubus call network.interface.wan_6 status
ip -6 route show default
```

本机实际使用的是 PPPoE 自动生成的 `wan_6` DHCPv6 接口。另一个手工 `wan6` 绑定 `eth1`，曾只收到光猫的链路本地 DNS，并未获得公网地址或前缀。不能只看接口名称，要看 `l3_device`、地址和路由。

可选出口查询：

```sh
curl -6 --noproxy '*' --interface pppoe-wan \
  --connect-timeout 5 --max-time 10 https://api6.ipify.org
echo
```

此查询失败不等于接口没有 IPv6。透明代理也可能改变外部查询看到的出口地址。用于本方案 DDNS 的数据源应是本地 `pppoe-wan` 地址，而不是未经核对的外部 IP 查询结果。

### 3.2 光猫与 TP-Link 的作用

本次核实的主要上网连接是 `3_INTERNET_B_VID_41`：VLAN 41、桥接、IPv4&IPv6，软路由负责 PPPoE 拨号。TP-Link 处于 AP 模式，Wi-Fi 终端直接从软路由获取地址。

TP-Link 在 AP 模式下提示无法使用其自身的 IPv6 路由功能，不等于不能桥接透传 IPv6；本次手机和电脑可通过它获得 IPv6。

光猫安全页面的防火墙总开关、IP 过滤、URL 过滤曾显示未启用，DoS 保护开启。页面状态只能反映可见配置，不能单独证明桥接路径绝无其他过滤。

早期独立 HTTP 测试超时，曾怀疑上游前缀路由或过滤异常。但后续真实手机 IPv6 WireGuard 握手和双向数据已经成功，因此不能继续把早期推测当作“电信封锁 IPv6”的定论。更换端口、地址、协议或重新拨号后的状态需要重新验证。

## 4. 安装 WireGuard，并使 LuCI 加载协议

本机使用 APK 包管理器：

```sh
apk update
apk add luci-proto-wireguard wireguard-tools kmod-wireguard
```

安装后关闭“添加接口”弹窗，按 Ctrl+F5 刷新 LuCI，必要时重新登录。

如果协议列表仍没有 WireGuard，先检查：

```sh
apk info -e luci-proto-wireguard wireguard-tools kmod-wireguard
ls -l /www/luci-static/resources/protocol/wireguard.js
ls -l /lib/netifd/proto/wireguard.sh
ubus call network get_proto_handlers | grep -A 18 '"wireguard"'
```

本次三个包和内核模块都已安装，但运行中的 netifd 未注册新协议；普通 `network reload` 无效。重启网络服务后才出现：

```sh
/etc/init.d/network restart
```

**这会短暂断网并重新拨号，也可能改变公网 IPv6。只在确实需要时执行，不要每次编辑 WireGuard 都重启整个网络。**

## 5. 创建软路由 WireGuard 接口

进入 LuCI：**网络 → 接口 → 添加新接口**。

| 字段 | 填写 |
|---|---|
| 名称 | `wg0` |
| 协议 | WireGuard VPN |
| 私钥 | 点击生成密钥；仅保存在软路由 |
| 公钥 | 由私钥生成，后续填写到手机的节点公钥中 |
| 监听端口 | `51820` |
| IP 地址 | `10.66.66.1/24` |
| MTU | 先保持默认 |
| 不创建到对端的路由 | 不勾选，保持默认 |

`wg0` 是独立 VPN 接口，不是 `lan` 或 `wan`，不用把设备选成 `eth1` 或 `br-lan`。示例 VPN 网段应与家中和手机所在网络的其他网段避开冲突。

“不创建到对端的路由”控制到对端 Endpoint 地址的主机路由，不是下面的“路由允许的 IP”。

## 6. 配置防火墙：公网入口与 VPN 内部权限分开

### 6.1 创建 `wg` 防火墙区域

进入 **网络 → 防火墙 → 常规设置 → 区域 → 添加**，也可在 `wg0` 接口的“防火墙设置”中创建并关联。

| 字段 | 设置 |
|---|---|
| 名称 | `wg` |
| 涵盖的网络 | `wg0` |
| 入站数据 | 拒绝 |
| 出站数据 | 接受 |
| 转发 | 拒绝 |
| 限制地址族 | IPv4 和 IPv6／任意，不要设为仅 IPv6 |
| IP 动态伪装 | 不勾选 |
| 到其他区域的转发 | 暂时不添加整体放行 |

**注意：公网连接使用 IPv6，但隧道内部使用 IPv4。`wg` 区域如果仅匹配 IPv6，手机访问 `10.66.66.1` 就不会命中预期允许规则。** 本次实际踩过这个问题。

### 6.2 WAN 允许 WireGuard 入站

进入 **网络 → 防火墙 → 通信规则 → 添加**：

| 字段 | 设置 |
|---|---|
| 名称 | `Allow-WireGuard-IPv6` |
| 协议 | UDP |
| 源区域 | `wan` |
| 源地址、源端口 | 留空 |
| 目标区域 | 设备（输入）／此设备 |
| 目标地址 | 留空 |
| 目标端口 | `51820` |
| 动作 | 接受 |
| 限制地址族 | 仅 IPv6 |

这是允许公网到路由器自身监听端口的输入规则，不是到 LAN 的端口转发。

### 6.3 VPN 内允许 SSH 和 LuCI

仍在“通信规则”中创建：

| 名称 | 源区域 | 目标区域 | 协议 | 目标端口 | 地址族 | 动作 |
|---|---|---|---|---|---|---|
| `WG-Allow-Router-SSH` | `wg` | 设备（输入） | TCP | 22 | 任意或 IPv4 | 接受 |
| `WG-Allow-LuCI` | `wg` | 设备（输入） | TCP | 80 | IPv4 | 接受 |

这样只允许 VPN 内部访问对应服务，不需要再给 WAN 放行 22 或 80。

保存并应用后查看真实生效规则：

```sh
nft list chain inet fw4 input_wan
nft list chain inet fw4 input_wg
```

规则名称不决定协议。曾有名为 `Allow-IPv6-8080` 的规则实际匹配 IPv4；要核对 `meta nfproto ipv6`、协议、端口、输入或转发方向，而不是只看名字。

## 7. 创建手机隧道，并在软路由登记对等点

### 7.1 手机的“接口”部分

在 iPhone WireGuard 中添加隧道，选择从头创建／创建空白隧道。

| 手机接口字段 | 设置 |
|---|---|
| 名称 | 例如 `18ProMax` |
| 私钥 | 手机自己生成，不复制软路由私钥 |
| 公钥 | 手机自动生成，复制给软路由 |
| 局域网 IP 地址 | `10.66.66.2/32` |
| 监听端口 | 自动分配即可，不需要与服务端一致 |
| DNS | 直接用 IP 测试时可以先留空 |

手机页面的“局域网 IP 地址”在这里指 VPN 内部地址，不是手机原来连接家里 Wi-Fi 获得的 `10.10.1.x` 地址。

### 7.2 软路由登记手机对等点

进入 **网络 → 接口 → 编辑 wg0 → 对等点 → 添加／编辑**：

| 字段 | 设置 |
|---|---|
| 描述 | `18ProMax` |
| 公钥 | 手机的公钥 |
| 预共享密钥 | 本次留空；若使用，则双方必须一致 |
| 允许的 IP | `10.66.66.2/32` |
| 路由允许的 IP | 勾选 |
| 对端地址、端口 | 服务端这里留空，等待手机主动连接 |
| 禁用 | 不勾选，保证该对等点已启用 |

AllowedIPs 有两个作用：校验这个对等点允许使用的隧道源地址，并选择向哪些对等点发送目标流量。“路由允许的 IP”还会添加相应系统路由。它不代替防火墙的访问权限。

本机 `10.66.66.0/24` 也有接口直连路由，因此不能只凭缺少单独的 `/32` 路由就认定不通。不要在软路由的手机对等点里随意填写 `0.0.0.0/0` 并自动添加路由，以免影响默认上网路径。

### 7.3 手机的“节点／对等点”部分

| 手机节点字段 | 设置 |
|---|---|
| 公钥 | 软路由 `wg0` 的公钥 |
| 预共享密钥 | 本次留空 |
| 对端 | 初次测试用 `[当前WAN公网IPv6]:51820` |
| 路由的 IP 地址（段） | `10.66.66.0/24, 10.10.1.0/24` |
| 连接保活间隔 | 25 秒 |

双方互相登记对方公钥；各自私钥始终留在各自设备上。手机公网源端口随机变化属于正常现象。

### 7.4 保存后确认已加载

在 LuCI 保存并应用，然后执行：

```sh
wg show wg0
```

应出现 `peer:` 以及 `allowed ips: 10.66.66.2/32`。

本次曾发生：对等点先被禁用，后来虽已保存为启用，但运行中的 `wg0` 还没有加载。执行下面命令后恢复：

```sh
ifup wg0
```

这会重新建立 `wg0`，暂时中断已有 VPN 会话，但不需要重启 WAN，也不会改动密钥配置。

## 8. 先用固定 IPv6 验证 VPN

测试步骤：

1. 手机关闭 Wi-Fi，使用能访问 IPv6 的移动网络。
2. 开启 WireGuard 隧道。
3. 查看“最近握手”，不能只看绿色开关。
4. 浏览器访问 `http://10.66.66.1/`。
5. 能打开 LuCI 登录页，说明公网 IPv6 → WireGuard → 路由器 Web 路径已打通。

路由器端验证：

```sh
wg show wg0
wg show wg0 latest-handshakes
wg show wg0 transfer
nft list chain inet fw4 input_wan | grep 51820
nft list chain inet fw4 input_wg
```

正常应有最近握手时间和双向数据。整理时实际看到过约 581 KiB 接收、6.01 MiB 发送，证明不是只发出握手尝试。

还可以通过 VPN 测试 SSH：

```sh
ssh root@10.66.66.1
```

不能用普通 UDP 端口探测的“没响应”直接判定 WireGuard 不通；WireGuard 不会对任意无效报文进行正常应用响应。以真实客户端握手为准。

### 为什么 `10.10.1.1` 也能访问？

手机的路由包含 `10.10.1.0/24`，所以会把访问 `10.10.1.1` 的请求送进 VPN。`10.10.1.1` 和 `10.66.66.1` 都属于同一台软路由，且 VPN 输入规则允许 TCP 80，因此二者都能打开后台。这不是公网直接开放了 80。

### “按需启动”要不要开启？

不必。关闭时手动开关 VPN 即可使用；开启只是根据所选 Wi-Fi、蜂窝网络等条件自动连接，不是建立握手的必需条件。

## 9. 部署 ddns-go：保持 Docker 桥接模式

本次参考 PostgreSQL 的部署风格，使用 DaoCloud 镜像地址、固定容器名、自动重启、命名数据卷。按用户要求不使用 host 网络。

文件：`/opt/docker/ddns_go/docker-compose.yaml`

```yaml
name: ddns-go

services:
  ddns-go:
    image: m.daocloud.io/docker.io/jeessy/ddns-go:latest
    container_name: ddns-go
    restart: unless-stopped
    environment:
      TZ: Asia/Shanghai
    command:
      - -l
      - 0.0.0.0:9876
    ports:
      - "0.0.0.0:9876:9876"
    volumes:
      - data:/root

volumes:
  data:
    name: ddns-go-data
```

首次部署顺序：

```sh
mkdir -p /opt/docker/ddns_go
# 将上面的 YAML 保存为该目录中的 docker-compose.yaml
cd /opt/docker/ddns_go
docker compose config -q
docker compose up -d
docker compose ps
```

`0.0.0.0` 表示绑定所有 IPv4 地址，不是浏览器中的访问地址，也不是 IPv6 的 `[::]`。没有公网 IPv4 不代表可以忽略防火墙；应用的公网可达性还受上游转发、Docker NAT 和本机策略影响。

### 文件与运行状态的差异

整理时，Compose 文件已经是 `0.0.0.0:9876:9876`，但运行中的容器仍显示 `10.10.1.1:9876->9876/tcp`，因为尚未按新 Compose 重建。

`docker restart ddns-go` 只重启已有容器，不会更新其端口映射。若要应用新 Compose，执行 `docker compose up -d`。重建前应留意下节的防火墙规则绑定了容器 IP；重建后需要核对地址是否仍为 `172.19.0.2`。

## 10. 放行 ddns-go 的局域网管理与 HTTPS 出站

### 10.1 为什么容器运行了，LAN 仍打不开？

本次容器地址是 `172.19.0.2`。局域网访问 `10.10.1.1:9876` 被 Docker DNAT 到 `172.19.0.2:9876`，之后经过转发链，不再是普通的“访问路由器自身”输入流量。

现有 Docker 防火墙区域只覆盖 `docker0`，没有自动涵盖 ddns-go 的自定义网桥；因此 PostgreSQL、ddns-go 的访问需要核对实际转发策略，不能认为“发布端口就必然能访问”。

### 10.2 局域网管理规则

LuCI **网络 → 防火墙 → 通信规则 → 添加**：

| 字段 | 设置 |
|---|---|
| 名称 | `Allow-DDNS-Go-LAN` |
| 源区域 | `lan` |
| 目标区域 | 任意区域／任意转发，即 `*`，不要选设备输入 |
| 目标 IP | `172.19.0.2` |
| 协议 | TCP |
| 目标端口 | `9876` |
| 地址族 | IPv4 |
| 动作 | 接受 |

这里虽选择任意目标区域，仍通过精确目标 IP 和端口限制为这个容器服务。本次实际 UCI：

```uci
config rule 'allow_ddns_go_lan'
    option name 'Allow-DDNS-Go-LAN'
    option src 'lan'
    option dest '*'
    option dest_ip '172.19.0.2'
    option dest_port '9876'
    option proto 'tcp'
    option family 'ipv4'
    option target 'ACCEPT'
```

这些是 `/etc/config/firewall` 的配置示例，不是直接粘贴到 Shell 执行的命令。现有系统已经有同名规则，不要重复创建。

添加后，从家里 Wi-Fi 打开：

```text
http://10.10.1.1:9876/
```

本次从电脑测试得到 `/login` 页面 HTTP 200，标题为 DDNS-GO。按页面提示完成首次管理账号和密码设置，再填写服务商信息。

### 10.3 ddns-go 访问阿里云 API 的出站规则

本次还遇到：界面能访问、IPv6 文件能读取，但更新域名时报 `dial tcp ...:443: connect: connection refused`。

原因：容器的自定义网桥出站未被 fw4 允许。补充以下精确出站规则后，阿里云 API 连通并新增记录成功：

| 字段 | 设置 |
|---|---|
| 名称 | `Allow-DDNS-Go-HTTPS-Out` |
| 源区域 | 任意区域，即 `*` |
| 源 IP | `172.19.0.2` |
| 目标区域 | `wan` |
| 协议 | TCP |
| 目标端口 | `443` |
| 地址族 | IPv4 |
| 动作 | 接受 |

```uci
config rule 'allow_ddns_go_https_out'
    option name 'Allow-DDNS-Go-HTTPS-Out'
    option src '*'
    option src_ip '172.19.0.2'
    option dest 'wan'
    option dest_port '443'
    option proto 'tcp'
    option family 'ipv4'
    option target 'ACCEPT'
```

这是容器主动访问外部 HTTPS 的允许规则，不是给公网开放 TCP 443。本次容器 DNS 通过 Docker 内置解析器 `127.0.0.11` 已正常工作；若以后 DNS 也失败，应单独诊断，不要直接全放开 Docker 到所有区域的流量。

### 10.4 VPN 下访问 ddns-go 需要另一条规则

上面的局域网规则源区域是 `lan`，不会自动包含 `wg`。如需手机通过 VPN 访问 `10.10.1.1:9876`，还需一条源区域 `wg`、目标区域 `*`、目标 IP `172.19.0.2`、TCP 9876、IPv4、接受的转发规则。

**这条 VPN 到 ddns-go 的额外规则在本次整理时尚未创建。** 不要把 LuCI 的 `wg → 设备输入 → 80` 规则直接照搬为 Docker 9876 输入规则。

## 11. 阿里云准备：RAM 用户与 DNS 权限

域名为 `liujixiang.me`，选定的子域名为 `vpn.liujixiang.me`。

在阿里云 RAM 访问控制中创建专门用于 DDNS 的用户，并为其创建 AccessKey。将密钥直接填写到自己的 ddns-go 页面，不通过聊天或笔记传播。

需要云解析 DNS 记录读写权限。系统策略 `AliyunDNSFullAccess` 可以满足功能需求，但覆盖全部云解析资源；有能力维护自定义策略时，应将权限限制为必要 API 和目标域名。不要把“域名注册管理权限”与“云解析记录管理权限”混为一谈。

本次成功调用阿里云 API 并新增记录，说明当时填写的凭据和权限满足这次更新。

域名的权威 DNS 必须实际由对应阿里云解析服务托管；仅在阿里云注册域名，不自动意味着记录也由阿里云托管。

## 12. 桥接容器准确获取宿主机 WAN IPv6

### 12.1 为什么不用容器网卡或外部查询接口？

桥接容器看不到宿主机 `pppoe-wan`，容器本身也没有配置原生 IPv6。直接选容器 `eth0` 得不到所需的 WAN IPv6；普通外部查询还可能受透明代理影响。

本次方案：宿主机读取物理运行状态，写入已有命名数据卷，容器只读该文本。容器无需 host 网络，也无需 Docker socket 或宿主机 SSH 私钥。

### 12.2 宿主机脚本完整内容

文件：`/opt/docker/ddns_go/update-wan-ipv6.sh`

```sh
#!/bin/sh
set -eu
PATH=/usr/sbin:/usr/bin:/sbin:/bin
export PATH

data_dir=$(docker volume inspect ddns-go-data --format '{{.Mountpoint}}')
case "$data_dir" in
    /opt/docker/volumes/ddns-go-data/_data) ;;
    *) logger -t ddns-go-ipv6 'Unexpected volume path; update skipped'; exit 1 ;;
esac
[ -d "$data_dir" ] || exit 1

wan_ipv6=$(ip -6 -o addr show dev pppoe-wan scope global 2>/dev/null |
    awk '!/deprecated|tentative|dadfailed/ {split($4, addr, "/"); if (addr[1] ~ /^[23]/) {print addr[1]; exit}}')

if [ -z "$wan_ipv6" ]; then
    rm -f "$data_dir/wan_ipv6.txt"
    exit 0
fi

if [ -f "$data_dir/wan_ipv6.txt" ] && [ "$(cat "$data_dir/wan_ipv6.txt")" = "$wan_ipv6" ]; then
    exit 0
fi

tmp_file=$(mktemp "$data_dir/.wan-ipv6.XXXXXX")
trap 'rm -f "$tmp_file"' EXIT
printf '%s\n' "$wan_ipv6" > "$tmp_file"
chmod 644 "$tmp_file"
mv "$tmp_file" "$data_dir/wan_ipv6.txt"
trap - EXIT
```

这个脚本针对本机环境：过滤弃用、暂定、DAD 失败的地址，只取 `2` 或 `3` 开头的全球单播地址；没有可用地址时清除之前生成的文件；地址改变时原子更新。

数据卷路径被显式校验。以后迁移 Docker 数据根目录或更换数据卷名称，必须同时调整路径校验，不能照抄到另一台机器后忽略错误。

保存后设置权限、检查语法并运行：

```sh
chmod 700 /opt/docker/ddns_go/update-wan-ipv6.sh
sh -n /opt/docker/ddns_go/update-wan-ipv6.sh
/opt/docker/ddns_go/update-wan-ipv6.sh
docker exec ddns-go cat /root/wan_ipv6.txt
```

应输出一个纯 IPv6 地址，不带 `/64`、URL 或端口。

### 12.3 配置每分钟刷新

LuCI **系统 → 计划任务** 中添加下列一行，不要覆盖已有任务：

```cron
* * * * * /opt/docker/ddns_go/update-wan-ipv6.sh >/dev/null 2>&1
```

本次该任务已实际写入，cron 已启用且运行。检查命令：

```sh
crontab -l | grep update-wan-ipv6
/etc/init.d/cron status
/etc/init.d/cron enabled
```

这只负责每分钟刷新文件，DNS 更新频率仍由 ddns-go 自身的检查周期决定，不能理解为地址变化后立即完成全球 DNS 更新。

## 13. 在 ddns-go 中填写并保存

初始化登录后按以下填写：

| 项目 | 设置 |
|---|---|
| DNS 服务商 | 阿里云 |
| AccessKey ID / Secret | 专用 RAM 用户的凭据 |
| IPv4 更新 | 关闭 |
| IPv6 更新 | 开启 |
| IPv6 获取 IP 方式 | 通过命令获取 |
| 命令 | `cat /root/wan_ipv6.txt` |
| Domains | `vpn.liujixiang.me` |
| TTL | 支持时可选 300 秒，或保持服务商默认 |

Domains 填完整域名，不填 `http://`、方括号或端口。阿里云实际新增的是主机记录 `vpn` 的 AAAA 记录。整理时公共查询返回 TTL 600 秒，不能声称已经设置为 300。

点击保存，观察更新日志。本次在 2026-12-04 03:33:29 看到：

```text
新增域名解析 vpn.liujixiang.me 成功!
IP: 240e:3b0:32cb:a148:8542:7e66:d361:3fb6
```

没有必要先手动添加一条固定 AAAA 再等 DDNS 接管；本次已由 ddns-go 成功新增。若已存在多条同名 AAAA，应检查是否符合预期，避免轮询到旧地址。

## 14. 查询 AAAA，并将手机切换为域名端点

在路由器上明确指定 AAAA 查询：

```sh
nslookup -type=AAAA vpn.liujixiang.me 223.5.5.5
```

如果所用 nslookup 不支持该参数，查看 `nslookup --help`，或使用 DNS-over-HTTPS JSON 查询：

```sh
curl -sS --connect-timeout 5 --max-time 10 \
  'https://dns.alidns.com/resolve?name=vpn.liujixiang.me&type=AAAA'
```

Windows PowerShell 也可执行：

```powershell
Resolve-DnsName vpn.liujixiang.me -Type AAAA -Server 223.5.5.5
```

成功的 DNS JSON 应有 `Status: 0`，`Answer` 中 `type: 28`，地址与 `pppoe-wan` 当前地址及共享文件一致。本次最后通过该 AAAA 查询再次验证一致。

不要只根据未指定类型的 `nslookup` 某一段“找不到记录”判断 AAAA 没写入：A 与 AAAA 是不同查询，结果和缓存需要分别核对。

确认成功后，把手机的节点“对端”改为：

```text
vpn.liujixiang.me:51820
```

域名端点不加方括号；只有 IPv6 字面地址加方括号。关闭再开启手机隧道，检查最近握手及 `http://10.66.66.1/`。

地址变化后，DDNS 文件刷新、ddns-go 更新、DNS TTL 缓存和 WireGuard 客户端重新解析均可能引入延迟。客户端仍连接旧地址时，先关闭再开启隧道，不能认为域名更新后已有会话会自动无缝换地址。

## 15. 本次故障与处理对照

| 现象 | 实际发现 | 处理与验证 |
|---|---|---|
| LuCI 没有 WireGuard 协议 | 包已安装、模块已加载，netifd 没注册 | 必要时重启网络，查 `get_proto_handlers` |
| VPN 开关绿色但不通 | 开关只表示接口已启动 | 查最近握手、双向流量 |
| 有对等点配置但运行中没 peer | 对等点曾被禁用，或新配置没加载 | 启用、保存应用，必要时只 `ifup wg0` |
| 隧道内 IPv4 访问失败 | `wg` 区域被设为仅 IPv6 | 区域改双栈／任意；WAN 入口仍仅 IPv6 |
| 手机上监听端口不是 51820 | 手机用自动本地端口 | 正常，无需改；服务端 Endpoint 才填 51820 |
| 手机能访问 10.66.66.1，也能访问 10.10.1.1 | 两个地址同属软路由，手机包含两个路由网段 | 属于预期行为，不代表公开了公网 80 |
| ddns-go LAN 页面打不开 | DNAT 后的容器转发被 fw4 拒绝 | 放行 LAN → 172.19.0.2 TCP 9876，实测 HTTP 200 |
| 配置保存了但阿里云没记录 | 容器到阿里云 TCP 443 被拒绝 | 放行容器 HTTPS 出站，重试后新增成功 |
| Docker bridge 里无法选 pppoe-wan | 容器和宿主机网络命名空间不同 | 宿主机更新共享文件，容器 `cat` |
| 查出的外部 IPv6 不像本地 WAN | 透明代理出口或不同取地址路径 | DDNS 使用本机 WAN 地址 |
| 重拨后固定 IPv6 失效 | 地址动态变化 | DDNS 更新 AAAA，客户端重新连接 |
| 只改 Compose，端口映射没变 | 容器没有按新文件重建 | `docker compose up -d`，随后复查 IP 和规则 |
| ping 不通，但 VPN 可能已连 | `wg` 输入默认拒绝，未单独允许 ICMP | 用真实握手和已放行的 HTTP/SSH 验证 |

早期用公网 8080、48292 等测试 HTTP，只适合辅助定位。测试服务关闭、规则因防火墙重载消失、地址变化或地址族填错，都足以导致超时，不能据此直接认定运营商封禁。

## 16. 后续新增内部应用怎么做

不需要每加一个应用就新增 WAN 端口。先区分目标类型：

| 目标 | 典型规则 |
|---|---|
| 软路由自身原生服务 | 源 `wg` → 设备输入 → 对应 TCP/UDP 端口 |
| LAN 内另一台设备 | 源 `wg` → `lan` → 精确目标 IP 和端口 |
| Docker 发布端口 | 核对 DNAT 后容器 IP 和网络区域，允许对应转发 |

本次没有整体放开 `wg → lan` 或 `wg → docker`，所以不能假设 VPN 已能访问所有家庭应用。

新增第二台客户端时，在其本机生成密钥，给它不同地址，例如 `10.66.66.3/32`，在软路由创建独立对等点。不要让多台设备共用同一个私钥或相同 `/32`。

如果以后需要友好的内部应用域名，可在 VPN 内再配置 DNS 或 Traefik。这与当前公网 VPN 入口是两层设置，不要求开放公网 HTTP/HTTPS。

## 17. 实际已完成与仍需处理的项目

### 已完成并验证

- WireGuard 组件安装，LuCI 协议注册正常。
- `wg0` 启动，手机 peer 已实际加载。
- 公网 IPv6 UDP 51820 入站规则生效。
- 手机移动网络真实握手成功，有双向数据。
- 用户确认通过 VPN 能访问软路由 Web。
- `wg` 区域地址族已修正，允许 VPN 内 SSH 与 LuCI。
- ddns-go 使用 Docker 桥接网络及持久命名卷。
- LAN 到容器 TCP 9876 规则已修复，电脑 HTTP 200。
- 宿主机 WAN IPv6 文件脚本及每分钟定时任务已配置。
- 容器能读取文件，IPv6 来源与 `pppoe-wan` 一致。
- ddns-go 到 WAN 的 HTTPS 出站已放行。
- 阿里云成功新增 `vpn.liujixiang.me` AAAA，公共 AAAA 查询匹配。

### 仍需确认或清理，不能误记为已完成

1. **严格“公网只有 WireGuard 一个应用入口”尚未完成。** 最后核对时仍保留名为 `Allow-IPv6-8080`、实际放行 TCP 8089 的规则，以及名为 `Allow-IPv6-80`、实际转发 TCP/UDP 8088 的规则。不再使用时应在 LuCI 禁用并保存应用。
2. 默认还有 IPsec ESP 和 UDP 500 到 LAN 的放行规则。如果明确不使用 IPsec，应在确认业务用途后评估禁用；不能笼统声称除 51820 外没有任何其他协议规则。
3. 保留必要 DHCPv6、ICMPv6 等系统规则。它们不是普通应用端口暴露，不要为追求“只留一条规则”而删除 IPv6 基础通信。
4. 本次没有创建 VPN → ddns-go 的 9876 转发权限；初始化是在家庭 LAN 完成。
5. Compose 文件的全 IPv4 绑定与当前旧容器的 LAN 绑定有差异，见第 9 节。没有为了写笔记重建容器。
6. 当前 Docker 访问规则依赖容器 IP `172.19.0.2`。重建网络、恢复备份或调整 Docker IPAM 后应重新核对，必要时使用规划好的固定地址和专用区域；本次未另行改为固定 IP。
7. 最后确认了域名 AAAA 正确；手机已被告知改用域名端点，但没有收到“改域名后再次握手成功”的独立确认。固定 IPv6 端点下的握手成功已验证。

## 18. 日常维护、备份与恢复顺序

### 18.1 常用检查命令

```sh
# WireGuard：普通 show 隐藏私钥；不要使用 showconf 或 dump 随意分享输出
wg show wg0

# 当前 WAN IPv6
ip -6 addr show dev pppoe-wan scope global

# ddns-go 状态及当前容器地址
docker compose -f /opt/docker/ddns_go/docker-compose.yaml ps
docker inspect ddns-go --format '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}'

# 共享文件与计划任务
docker exec ddns-go cat /root/wan_ipv6.txt
crontab -l | grep update-wan-ipv6

# 生效规则及计数
nft list chain inet fw4 input_wan
nft list chain inet fw4 input_wg
nft list chain inet fw4 forward_lan
nft list chain inet fw4 forward

# 日志只在自己的终端查看；API URL 可能含签名或密钥标识
docker logs --tail 30 ddns-go
```

### 18.2 需要安全备份的内容

- `/etc/config/network`：包含 WireGuard 私钥、对等点等。
- `/etc/config/firewall`：区域和允许规则。
- `/opt/docker/ddns_go/docker-compose.yaml`。
- `/opt/docker/ddns_go/update-wan-ipv6.sh`。
- root crontab 中的更新任务。
- `ddns-go-data` 数据卷：含 `.ddns_go_config.yaml`，其中有账号信息和云凭据。
- 手机 WireGuard 隧道配置：包含手机私钥。

以上备份可能包含完整访问凭据，应加密保存；本 Markdown 笔记不替代这些备份。不要把私钥、AccessKey 或完整隧道二维码放进公开截图。

### 18.3 恢复时的顺序

1. 恢复软路由 LAN/WAN，确认拨号和 IPv6 地址正常。
2. 安装 WireGuard 组件，恢复接口与防火墙，确认 peer 已加载。
3. 先用当前 IPv6 字面地址测试手机真实握手。
4. 恢复 ddns-go Compose 和数据卷；确认容器地址与访问规则相符。
5. 恢复 IPv6 更新脚本、路径校验和计划任务。
6. 检查共享文件和容器 HTTPS 出站。
7. 确认阿里云更新成功、公共 AAAA 正确。
8. 手机恢复域名端点，重新连接，最后验证内部应用。

## 附录 A：通过软路由访问光猫管理页面

这是可选管理功能，不是 WireGuard 能握手的必要条件。

电脑在 `10.10.1.0/24`，光猫管理地址在 `192.168.1.0/24`。仅有 PPPoE 默认路由时，通常不能直接访问光猫的物理管理网段。

LuCI **网络 → 接口 → 添加新接口**：

| 字段 | 设置 |
|---|---|
| 名称 | `modem_mgmt` |
| 协议 | 静态地址 |
| 设备 | `eth1`，不是 `pppoe-wan` |
| IPv4 地址 | `192.168.1.254/24`，或地址加掩码分别填写 |
| 网关、DNS | 留空 |
| 使用默认网关 | 不启用 |
| 防火墙区域 | 现有 `wan` |

利用现有 LAN → WAN 转发及 WAN IPv4 地址伪装，使光猫能回包。本次已经配置完成。光猫 DHCP 池包含 `.254`，长期使用应避免该管理地址被另一个设备租用，例如经确认后规划排除地址；本次未改动光猫地址池。

若从 VPN 访问光猫，手机的允许路由需要增加对应管理地址或网段，且防火墙还需单独允许；本次没有配置这一项。不要误以为 LAN 能打开，VPN 就必然能打开。

本次未获取或记录光猫超级管理员凭据，也未使用论坛中的绕过权限方法。其他型号的旧固件教程不能直接套用于 TGCT-526G。

## 附录 B：参考资料

- [ddns-go 官方项目及 Docker 使用方式](https://github.com/jeessy2/ddns-go)
- [ddns-go：通过命令获取 IP 参考](https://github.com/jeessy2/ddns-go/wiki/通过命令获取IP参考)
- [阿里云：AliyunDNSFullAccess 系统策略](https://www.alibabacloud.com/help/en/ram/developer-reference/aliyundnsfullaccess)
- [阿里云 DNS：RAM API 授权说明](https://www.alibabacloud.com/help/en/dns/api-alidns-2015-01-09-ram)
- [TGCT-526G/E 厂家产品资料](https://www.technicolorchina.com/ProDetail.aspx?Proid=14)

公开文档可能随版本变化；以本机 LuCI 界面、`wg show`、`docker inspect`、真实 nftables 规则及真实客户端验证为准。
