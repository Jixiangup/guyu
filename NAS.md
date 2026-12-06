# 家庭 NAS 装机配置

这套 x86 主机用于运行 ImmortalWrt 和 Docker，同时承担软路由、家庭媒体存储和 Jellyfin 播放服务。首期用一块 128 GB NVMe 作系统盘、一块 12 TB SATA 硬盘作数据盘。机箱预留八个专用 3.5 英寸盘位，后续可以逐块加盘。下表是装机方案，实际装机时记录硬件型号、磁盘挂载点和固件版本。

## 硬件清单

| 配件 | 型号和数量 | 用途与装机要点 |
| --- | --- | --- |
| CPU 和散热 | Intel Core i3-12100 盒装 × 1 | 带 UHD 730 核显，支持 Quick Sync。使用盒装附送的 Laminar RM1 散热器。 [Intel CPU 规格](https://www.intel.com/content/www/us/en/products/sku/134584/intel-core-i312100-processor-12m-cache-up-to-4-30-ghz/specifications.html) · [RM1 规格](https://www.intel.com/content/www/us/en/support/articles/000089190/processors/intel-core-processors.html) |
| 主板 | 微星 PRO B760M-A DDR4 II × 1 | Micro-ATX，板载四个 SATA、两个 M.2 和一个 Realtek 2.5GbE 网口。预留 `PCI_E3` 长槽给 SATA 扩展卡，该槽电气规格为 PCIe 4.0 ×4。 [微星规格](https://www.msi.cn/Motherboard/PRO-B760M-A-DDR4-II/Specification) |
| 内存 | 金士顿 ValueRAM DDR4-3200 16 GB × 1，`KVR32N22S8/16` | 288 针台式机 UDIMM，单条安装到 `DIMMA2`。16 GB 给 Docker 服务留余量。电视直放和听歌可以使用主板支持的较低 DDR4 频率。 [金士顿规格](https://www.kingston.com/en/memory/search?partId=KVR32N22S8%2F16) · [微星手册](https://download.msi.com/archive/mnu_exe/mb/PROB760M-ADDR4II.pdf) |
| 系统盘 | 128 GB M.2 2280 NVMe × 1，可选 WD PC SN520 `SDAPNUW-128G` | 装在 `M2_1`。存放系统和应用配置，媒体文件放在数据盘。 [SN520 规格](https://documents.sandisk.com/content/dam/asset-library/en_us/assets/public/western-digital/product/internal-drives/pc-sn520-ssd/data-sheet-pc-sn520-compute.pdf#page=2) |
| 数据盘 | WD Red Plus 12 TB × 1，`WD120EFBX` | 3.5 英寸 SATA、CMR。首期只有一块数据盘，重要文件需要独立备份。 [WD Red Plus 规格](https://documents.westerndigital.com/content/dam/doc-library/en_us/assets/public/western-digital/product/internal-drives/wd-red-plus-hdd/data-sheet-western-digital-wd-red-plus-hdd.pdf#page=2) |
| 机箱 | Fractal Design Node 804 × 1 | 八个专用 3.5 英寸盘位。买二手时确认 6 TB 以上硬盘所需的托架转接件齐全。 [机箱规格](https://www.fractal-design.com/products/cases/node-series/node-804/node-804/) · [大容量硬盘安装说明](https://support.fractal-design.com/support/solutions/articles/4000194652-node-804-installing-large-capacity-drives-6tb-) |
| 电源 | 海韵 FOCUS GX-550 金牌全模组 × 1 | 选原装配齐 10 个 SATA 供电头的版本，二手到手核对随附线材。 [海韵规格](https://seasonic.com/wp-content/uploads/2024/04/FOCUS-GX-FX.pdf#page=1) |
| SATA 数据线 | 首期 1 根 | 每加一块 SATA 硬盘就补一根数据线，硬盘另接电源的 SATA 供电头。 |
| SATA 扩展卡 | 第五块硬盘时加装 ASM1166 六口卡 × 1，可选 StarTech `6P6G-PCIE-SATA-CARD` | 前四盘接主板，第五至第八盘接扩展卡。 [StarTech 规格](https://www.startech.com/en-us/cards-adapters/6p6g-pcie-sata-card) |

## 系统和服务

- **ImmortalWrt** 选用 Generic x86/64 目标，按实际启动方式选择镜像。若兼作主路由且 WAN 和 LAN 各用一根网线，需要另配网口。使用单口方案时，先规划由支持 VLAN 的交换机分隔 WAN 和 LAN。 [ImmortalWrt 固件选择器](https://firmware-selector.immortalwrt.org/) · [网络部署笔记](IPv6_WireGuard_ddns-go_完整部署与排障笔记.md)
- **Docker 与 Jellyfin** 将数据盘上的 `/opt/media/jellyfin` 挂进 Jellyfin 的 `/media`。Jellyfin 负责局域网电视、手机和电脑的媒体播放，可按现有部署通过 WireGuard 远程访问。 [Jellyfin Compose](docker-compose.yaml) · [Traefik 配置说明](traefik/README.md)
- **媒体通** 使用 Telegram 接收补集和追更命令，并将下载完成的文件写进 Jellyfin 媒体目录。现有代码可从 OpenList 挂载目录下载，夸克外部分享需先转存。 [媒体通配置](media-bot/README.md)

## 4K 播放验收

电视能直接播放原文件时，客户端负责解码，实际并发主要取决于片源码率和各端网络。拿 60 Mb/s 片源估算，四路直放合计约 240 Mb/s，还需给码率波动留余量。

需要转码时，将宿主机的 Intel 核显渲染设备传入容器并启用 Quick Sync。用常看的 HEVC/HDR 片源和字幕组合逐路增加设备，在 Jellyfin 控制台核对直放、转码和掉帧情况。最终并发数以实测为准。 [Jellyfin Intel 硬件加速文档](https://jellyfin.org/docs/general/administration/hardware-acceleration/intel/)
