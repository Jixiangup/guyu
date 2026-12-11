# transfer-quark

夸克网盘的转存扩展。它用纯 HTTP 完成分享解析、按季和集选文件、中转目录创建、指定文件转存和任务轮询，不依赖 Node、npm、Git、官方 CLI 或任何本机 JS 运行时。

## 安装后先授权

扩展页面提供三个动作：

1. **开始授权**：扩展向夸克申请授权页，把 `page_code` 等待完成信息写进自己的 KV，只把可以打开的授权 URL 返回给界面。
2. **完成授权**：用户在浏览器确认后点击。扩展用 `page_code` 换一次性 `agent_auth_code`，再换出 access token、refresh token 和服务端设备标识。确认前点击会提示稍后再试，不会一直占住一次 WASM 调用。
3. **查看授权状态**：只显示已授权、等待确认或未授权，不显示任何 token。

access token 过期时，转存会自动用 refresh token 轮换，并把新的一整套凭据一次写回 KV；refresh token 失效时才提示重新授权。并发调用通过宿主命名锁串行化轮换：后到的调用在拿到锁后重新读取 KV，复用前一个调用写入的新 token，不会拿同一个 refresh token 重复轮换。

凭据只存在扩展私有 KV 的 `quark.credentials`，待完成会话存在 `quark.pending-auth`。它们不进入扩展配置，不出现在动作结果或日志里。

## 配置

| 键 | 说明 |
| --- | --- |
| `QUARK_STAGE_FID` | 可选。中转根目录 fid；留空时在网盘根目录下查找或创建 `guyu-staging`。填了 fid 时，返回给下载端的路径用该目录在网盘里的真实名字和层级（经 `/open/v1/file/info` 逐级解析），不假定它叫 `staging` |

没有 `QUARK_COOKIE`，也不读任何环境变量。授权只走扩展页面。

## 协议

所有请求发往 `https://open-api-drive.quark.cn`，按官方 Skill 1.0.26 的链路核对：

- 授权：`POST /agent/v1/get_authorize_page_url`、`GET /agent/v1/oauth/get_aac_by_pagecode`、`GET /agent/v1/oauth/agent_auth_code`、`POST /agent/v1/oauth/access_token/rotate`。
- 分享：`POST https://drive-pc.quark.cn/1/clouddrive/share/sharepage/v2/detail`、`GET https://drive-pc.quark.cn/1/clouddrive/share/sharepage/detail`。这两个是网盘 Web 接口，不签名，只凭 `Authorization`。
- 网盘：`POST /open/v1/file/list`、`POST /open/v1/dir`。
- 转存：`POST /open/v1/share/saveas`、`POST /open/v1/task/query`。

`open-api-drive.quark.cn` 上的受保护请求带 `x-pan-client-id`、`x-pan-tm`、`x-pan-token`（`sha256("METHOD&path&毫秒时间戳&sign_key")`）和 `Authorization: Bearer <access_token>`；`drive-pc.quark.cn` 的分享详情不签名。两类请求的查询参数里都带 `req_id`、`access_token`、`device_id`。签名用的客户端身份来自官方 Skill 分发的第三方 agent 配置，不是用户凭据。

`saveas` 只提交选中的 `fid_list` 和 `fid_token_list`，不传 `save_all`。选中文件为空时直接结束，不会转存整个链接。

## 开发与测试

```bash
cargo test -p guyu-transfer-quark
./scripts/build-extensions.sh transfer-quark
```

`tests/logic.rs` 覆盖季/集识别、链接解析和按季选文件规则。`tests/protocol.rs` 用模拟 HTTP 覆盖首次授权、确认前重试、重启后复用、过期轮换、并发轮换去重（两个线程共享 KV 和命名锁，真实断言只轮换一次）、带提取码的指定文件转存、子目录命中、按季只选中目标季文件、未选中文件不建目录、临时网络错误保留凭据，以及错误消息不泄露令牌。

## 真实接口核对记录

2026-12-10 用未授权的测试客户端直接请求真实夸克接口，确认「路由存在 + 签名格式被接受 + 错误码可识别」。没有使用任何他人账号的凭据。

| 步骤 | 结果 |
| --- | --- |
| `POST /agent/v1/get_authorize_page_url` | 跑通。返回 `authorize_page_url`、`page_code`、`device_id`、`has_active_grant:false` |
| `GET /agent/v1/oauth/get_aac_by_pagecode` | 跑通。未确认时返回 `data.status:"pending"` |
| `GET /agent/v1/oauth/agent_auth_code` | 未跑到成功分支（需要真实用户在浏览器确认一次性授权码） |
| `POST /agent/v1/oauth/access_token/rotate` | 路由与签名被接受。假 refresh token 返回 HTTP 503 `errno=53000`，按临时故障处理 |
| `POST /open/v1/share/saveas` | 路由与签名被接受（不是 10001 签名错误）。假 token 返回 `errno=11001`，扩展据此走轮换 |
| `POST /open/v1/file/list`、`POST /open/v1/dir`、`POST /open/v1/task/query` | 同上：签名通过，业务层因 token 无效返回 `errno=11001` |
| `POST https://drive-pc.quark.cn/1/clouddrive/share/sharepage/v2/detail` | 跑通。假分享返回 `code=41006 分享不存在`；该接口不验签名 |
| `GET https://drive-pc.quark.cn/1/clouddrive/share/sharepage/detail` | 跑通。假参数返回 `code=14001` |

宿主侧也跑通了真实流程：启动临时 Guyu 实例 → 批准 `kv.self` 与两个主机 → `开始授权` 返回可打开的授权 URL → `查看授权状态` 显示等待确认 → 在浏览器确认前调用 `完成授权` 返回明确的可重试错误，待完成会话保留。`guyu-cli doctor` 加载新组件成功。

**没有完成**：用户本人在浏览器确认后换出凭据、重启后复用、过期轮换、真实转存到指定目录、OpenList 读到目标文件。这些需要用户自己的夸克账号授权；报告里不会把模拟结果当成真实联调成功。
