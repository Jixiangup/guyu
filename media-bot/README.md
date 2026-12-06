# Telegram 补集和追更

这个 Rust 服务使用 crates.io 发布的 Jingzhe 接收指令。机器人只处理配置的管理员私聊，下载和入库由后台队列执行。任务和追更订阅保存在 Docker 卷中。

| 指令 | 行为 |
| --- | --- |
| `/b 凡人修仙传 201` | 补累计第 201 集，磁盘上已经有时只检查 Jellyfin 是否识别。 |
| `/b 凡人修仙传` | 下载可读取的缺集，并按默认六小时间隔继续检查。 |
| `/b 凡人修仙传 201 https://pan.quark.cn/s/example` | OpenList 模式找不到文件时会回传这个分享，供你转存。夸克 CLI 模式直接检查该分享。 |
| `/stop 凡人修仙传` | 取消后续定时检查。在途下载执行完毕。 |
| `/status` | 查看当前任务阶段、正在处理的集数、实时下载速度、排队数量和上次处理结果。 |
| `/login` | OpenList 模式检查挂载可读性。夸克 CLI 模式发起授权，页面只给授权码时可在私聊发送 `/login 授权码`。 |
| `/help` | 查看指令和用法。 |

默认向 `@kejiqubot` 发送 `/s 剧名`。此路径需要双方开启 Telegram 机器人私聊互通。如果配置了 PanSou，资源机器人不可用时会搜索 PanSou 的 Telegram 频道来源。指定单集和分享地址可以验证下游流程。把 `TELEGRAM_SOURCE_BOT` 设为空可以仅使用 PanSou 或手工提供的分享。 [机器人互通](https://core.telegram.org/bots/features#bot-to-bot-communication) · [PanSou](https://github.com/fish2018/pansou)

如果 Telegram 返回 `USER_BOT_TO_BOT_DISABLED`，在 `@BotFather` 打开自己机器人的设置并启用 Bot-to-Bot Communication Mode。对方机器人也需要启用。需要独立的自动搜索来源时，配置 `PANSOU_URL` 指向可访问的 PanSou 实例。 [Telegram 错误说明](https://core.telegram.org/method/messages.sendMessage)

服务按实际视频文件的累计集数对照 `tv/<剧名>/Season 01/`。支持 `S01E201`、`EP201`、`第201集` 和 `201.mkv` 等格式。其他季的显式季集号和多集打包文件需要先确认对应关系。完结后可用 `/stop` 停止追更。下载先写入暂存目录，大小核对通过后才发布到 Jellyfin 媒体目录。Jellyfin API 查得到具体文件路径后才报告已入库。

选定资源后，机器人会先发可点击的来源链接。任务进行时，机器人每两秒检查阶段变化，并更新同一条进度消息。下载期间发送 `/status` 可以查看当前集数和速度。单位按每 1,000 进一档，依次使用 B/s、KB/s、MB/s 和 GB/s。

## OpenList 下载

填写 `OPENLIST_URL` 即启用 OpenList 下载后端。机器人从挂载目录读取已转存的剧集并自动入库。夸克 TV 驱动用于读取网盘文件。遇到挂载内找不到的集数，机器人会搜索分享并将候选链接发到私聊，打开后在夸克网盘完成转存。定时追更检查挂载目录中新出现的缺集。 [OpenList 夸克 TV 驱动](https://doc.oplist.org/guide/drivers/quark)

1. 在 Windows 打开 OpenList 的管理后台，默认地址为 [本机 OpenList](http://127.0.0.1:5244)。在「存储 → 添加」选择 `QuarkTV`，挂载路径设为 `/quark-tv`。保存后按挂载页面提示扫码授权。编辑存储，启用「Web 代理」，把视频链接方式选为 `download`，下载代理 URL 留空。 [OpenList 存储的通用设置](https://doc.oplist.org/guide/drivers/common)
2. 在「管理 → 设置 → 其他」复制 OpenList 令牌，填入 `media-bot/.env` 的 `OPENLIST_TOKEN`。同一文件中设置 `OPENLIST_URL=http://127.0.0.1:5244` 和 `OPENLIST_ROOT=/quark-tv`。使用自定义挂载时填写实际路径。 [OpenList 令牌说明](https://www.oplist.org.cn/guide/drivers/common)
3. 在网盘挂载对应目录下按剧名建文件夹，例如让视频在 OpenList 网页显示为 `/quark-tv/凡人修仙传/201.mkv`。剧名目录内可再建季目录。先在 OpenList 网页确认文件可下载。
4. 在 `media-bot` 目录执行 `cargo run --locked -- --check-preview`。检查通过后结束旧机器人进程，运行 `cargo run --locked -- --preview`。私聊发送 `/login` 检查挂载，然后发 `/b 凡人修仙传 201`。测试下载时选 Jellyfin 里还没有、OpenList 里已有的一集。

Docker 中的 `OPENLIST_URL` 填容器能访问的 OpenList 地址。同一 Docker 网络且服务名为 `openlist` 时可填 `http://openlist:5244`。机器人也用这个地址生成来源链接。需要从手机点开时，填写机器人和手机都能访问的地址。

## 夸克 CLI 模式

留空 `OPENLIST_URL` 时使用夸克官方 CLI。

夸克官方 CLI 返回 `23018` 时，机器人会在已找到的同一集候选里尝试较小的版本，并跳过超过夸克明确返回的大小上限的候选。全部候选仍超限时，这一集的下载会停止。 [夸克 CLI 下载大小报告](https://github.com/quark-clouddrive/quarkclouddrive_offical/issues/15)

夸克按 `中转根目录/动画/剧名` 或 `中转根目录/电视剧/剧名` 存放文件。机器人按文件名里的动画标签和 `ANIME_TITLES` 清单判断，其他连载剧集归到电视剧。Jellyfin 沿用现有电视剧媒体库，例如《凡人修仙传》补集会写入 `tv/凡人修仙传/Season 01/`。

## Windows 本地预览

1. 在 Telegram 给 `@BotFather` 发 `/newbot`，按提示创建自己的机器人，拿到 Bot Token。已有自己的机器人时可以使用现有 Token。 [Telegram 官方教程](https://core.telegram.org/bots/tutorial#obtain-your-bot-token)
2. 在 `media-bot` 目录打开已有的 `.env`。第一次配置且文件尚未创建时，把 `.env.example` 复制为同目录的 `.env`。在 `TELEGRAM_BOT_TOKEN=` 后填完整 Token，再用 PowerShell 运行以下命令。

   ```powershell
   Set-Location 'D:\ZedProjects\OpenWRT\media-bot'
   cargo run --locked -- --setup
   ```

   程序启动时读取当前目录的 `.env`。如果同名环境变量已经设置，优先使用环境变量。如果电脑需要通过本机 HTTP 代理连接 Telegram，在 `.env` 填写 `TELEGRAM_PROXY_URL`，例如代理实际监听 7890 时填 `TELEGRAM_PROXY_URL=http://127.0.0.1:7890`。

3. 看到终端显示「Telegram 配置模式已启动」后，私聊机器人发送 `/id`，将回复的数字填到 `TELEGRAM_ADMIN_ID`。按 Ctrl+C 结束配置模式。
4. 按参数表补齐 `JELLYFIN_API_KEY`、`JELLYFIN_URL` 和 `MEDIA_SSH_TARGET`。Windows OpenSSH 支持密钥或密码登录，主机密钥应已验证并保存在 `known_hosts`。使用 OpenList 时按上面的步骤配置挂载。使用夸克 CLI 时安装 Windows 的 Node.js 和夸克官方 CLI。先运行 `cargo run --locked -- --check-preview` 检查配置。 [夸克官方 CLI](https://github.com/quark-clouddrive/quarkclouddrive_offical/tree/main/skills/quarkclouddrive)
5. 运行 `cargo run --locked -- --preview`，在 Telegram 发 `/login`。Windows 下载完后通过局域网 SFTP 写入软路由媒体盘，大小核对通过后才通知 Jellyfin 扫描。用 `/status` 查看进度。

## 配置参数

Windows 配置模式 `--setup` 只需要 `TELEGRAM_BOT_TOKEN`，网络需要代理时再填 `TELEGRAM_PROXY_URL`。`--preview` 会实际下载并入库。OpenWrt 部署时，把本服务的 [.env.example](.env.example) 复制为 `/opt/docker/media-bot/.env`，在设备上把真实值写到对应的等号右侧。

| 参数 | OpenWrt 上怎么填 |
| --- | --- |
| `TELEGRAM_BOT_TOKEN` | 必填。填 `@BotFather` 发给你的完整 Bot Token，包括中间的冒号。 |
| `TELEGRAM_ADMIN_ID` | 真实下载必填。填配置模式中 `/id` 回复的纯数字。下载模式只接受这个账号的私聊指令。 |
| `OPENLIST_URL` | 启用 OpenList 时必填。Windows 本机默认填 `http://127.0.0.1:5244`。 |
| `OPENLIST_TOKEN` | 启用 OpenList 时必填。从 OpenList 后台「设置 → 其他」复制令牌。 |
| `OPENLIST_ROOT` | OpenList 上包含各剧名子目录的挂载路径。默认 `/quark-tv`。 |
| `QUARK_STAGE_FID` | 选填。留空时首次下载会在夸克根目录创建 `media-bot-staging`，并在其中按媒体类型和剧名分目录。要使用已有的中转根目录可填写该目录的 `fid`。 |
| `JELLYFIN_API_KEY` | 必填。用管理员登录 Jellyfin，在「控制台 → 高级 → API 密钥」为 `media-bot` 新建密钥，填生成的值。 [Jellyfin 配置示例](https://gethomepage.dev/widgets/services/jellyfin/) |
| `JELLYFIN_URL` | Windows 真实预览填写 `https://tv.liujixiang.me`，供机器人发起扫描并确认入库。OpenWrt Compose 自动提供容器内地址。 |
| `MEDIA_SSH_TARGET` | Windows 向 OpenWrt 上传时必填。填 SSH 主机别名或 `用户名@局域网IP`。OpenWrt 上运行 Compose 时留空。 |
| `MEDIA_SSH_PASSWORD` | Windows 使用密码登录 SSH 时提供，使用 SSH 密钥时留空。可在 PowerShell 中用 `$env:MEDIA_SSH_PASSWORD = Read-Host '请输入软路由 SSH 密码' -MaskInput` 为当前终端设置。 |
| `MEDIA_REMOTE_ROOT` | Windows 通过 SFTP 上传时使用，默认 `/opt/media/jellyfin`。 |
| `ANIME_TITLES` | 选填。逗号分隔的动画片名，默认包含《凡人修仙传》。 |
| `QUARK_CLI_SCRIPT` | 选填。Windows 默认从用户目录下的 `.quarkclouddrive/skills/quarkclouddrive/scripts/quark-drive.cjs` 查找。安装到其他路径时填脚本的绝对路径。 |
| `TELEGRAM_SOURCE_BOT` | 保留模板的 `kejiqubot` 即可。显式留空会关闭从 Telegram 资源机器人搜索，仍可使用手动分享链接，或使用已配置的 PanSou。 |
| `TELEGRAM_PROXY_URL` | 选填。填写运行环境能访问的代理地址。OpenWrt 上由容器连接代理，容器内的 `127.0.0.1` 指容器自身。 |
| `PANSOU_URL` | 选填。PanSou 是独立部署的网盘搜索服务，作为 `@kejiqubot` 的备用搜索来源。没有部署时留空。已部署时填 media-bot 容器能访问的基础地址，例如同一 Docker 网络里的 `http://pansou:8888`。程序会自行追加 `/api/search`。 |
| `PANSOU_TOKEN` | 选填。PanSou 启用认证时，用 PanSou 账号调用 `POST /api/auth/login`，填返回的 `token` 字段值。认证默认关闭，可以留空。Token 到期后需重新登录、更新配置并重启 media-bot。 [PanSou 认证接口](https://github.com/fish2018/pansou#认证api) |
| `POLL_INTERVAL_SECONDS` | 选填。默认 `21600` 秒，即每 6 小时检查一次，每次允许设置的间隔为 60 至 604800 秒。 |

以下参数由 [compose.yaml](compose.yaml) 提供，本设备按表中值运行。

| 参数 | Compose 值 | 用途 |
| --- | --- | --- |
| `MEDIA_ROOT` | `/library` | 下载服务内的媒体根目录，挂载自 OpenWrt 的 `/opt/media/jellyfin`。 |
| `STATE_DIR` | `/state` | 队列和追更记录所在的持久卷。 |
| `QUARK_CLI_SCRIPT` | `/home/node/.quarkclouddrive/skills/quarkclouddrive/scripts/quark-drive.cjs` | 官方夸克 CLI 脚本路径。 |
| `JELLYFIN_URL` | `http://jellyfin:8096` | 通过共享 Docker 网络访问 Jellyfin 的地址。 |
| `JELLYFIN_MEDIA_ROOT` | `/media` | Jellyfin 容器内识别的媒体根目录。 |

## OpenWrt 部署

1. 把本目录的源码和配置模板通过 SFTP 放到 `/opt/docker/media-bot`，在设备上按参数表创建并填写本服务的 `.env`。
2. 核对 `/opt/media/jellyfin/tv` 已挂载在数据盘。容器默认以 UID 1000 运行，需要能够读取剧集目录、创建新剧集目录并在媒体盘写入 `.media-bot` 和对应季目录。按实际 UID 和组权限配置，避免递归修改整个现有库。
3. 在该目录运行 `docker compose config --quiet` 和 `docker compose build`。OpenList 模式填写容器可访问的地址。夸克 CLI 模式按下方命令初始化 CLI，授权状态保存在 `quark-config` 卷。
4. 结束使用同一 Token 的 Windows 预览，再运行 `docker compose up -d`。机器人通过现有 `jellyfin_jellyfin` 网络访问 Jellyfin。在 Telegram 发 `/login` 检查挂载或完成夸克授权。
5. 先用单集指令验证下载和入库，再重发同一集核对查重。使用你有权下载的几 GB 文件作为 4K 大小测试。停止服务用 `docker compose down`，订阅和授权卷可供下次启动使用。

夸克 CLI 返回 `-104` 时，授权流程在生成链接前终止。Windows 上从 Codex 会话启动的媒体通曾获取到授权链接，在普通 PowerShell 中运行的实例返回了 `-104`。生成链接后还需在夸克页面确认，等媒体通回复已授权。官方 CLI 另有大文件下载返回 `23018` 的报告，容器内授权和大文件下载仍需实测。 [夸克支持的 Agent](https://www.quark.cn/documents/help/quark-drive-skill) · [后台运行报告](https://github.com/quark-clouddrive/quarkclouddrive_offical/issues/18) · [大文件下载报告](https://github.com/quark-clouddrive/quarkclouddrive_offical/issues/15)

### 初始化夸克 CLI

在 OpenWrt 的部署目录运行以下命令。先检查官方脚本，再在同一个容器中安装 CLI。

```sh
docker compose run --rm --entrypoint bash media-bot
skill_dir="$HOME/.quarkclouddrive/skills/quarkclouddrive"
mkdir -p "$skill_dir"
curl -fsSL 'https://raw.githubusercontent.com/quark-clouddrive/quarkclouddrive_offical/main/skills/quarkclouddrive/install.sh' -o "$skill_dir/install.sh"
cat "$skill_dir/install.sh"
bash "$skill_dir/install.sh"
exit
```

如需在 Windows 终端授权，可运行 `cargo run --locked -- --login`。日常使用可直接私聊机器人发送 `/login`。 [夸克官方授权说明](https://github.com/quark-clouddrive/quarkclouddrive_offical/blob/main/skills/quarkclouddrive/references/auth.md#登录命令)

### 获取夸克中转目录 ID

在已授权的夸克网盘账户里创建一个专用文件夹，例如 `media-bot-staging`。在刚授权的容器会话中用同一个文件夹名执行以下命令。 [夸克官方文件检索说明](https://github.com/quark-clouddrive/quarkclouddrive_offical/blob/main/skills/quarkclouddrive/references/file-search.md)

```sh
node "$QUARK_CLI_SCRIPT" search --keyword media-bot-staging --search-type dir --stdout-only
```

从输出的 `artifact` 行找到 `data.file_path`，打开该 JSONL 清单，找到 `filename` 与中转文件夹同名的条目，复制完整的 `fid` 字段值。退出容器会话，在 OpenWrt 上把这个值填到 `/opt/docker/media-bot/.env` 的 `QUARK_STAGE_FID=` 后面。中转文件会留在该网盘目录，失败重试时可复用。
