# 谷雨文档站

面向使用者的文档站：Astro 静态站 + Tailwind CSS + Bun。

## 开发

```sh
bun install
bun run dev      # 本地预览
bun run check    # 类型检查，提交前跑
bun run build    # 静态构建到 dist/，并生成 Pagefind 搜索索引
bun run preview  # 预览构建产物
```

## 部署

静态站部署到 GitHub Pages，域名 <https://guyu.liujixiang.me/>。

- CI/CD：[`.github/workflows/website.yml`](../.github/workflows/website.yml)。
  推送到 `main`（改动涉及 `website/`）时自动检查、构建并部署；PR 只跑 `check` 和构建，不部署。
- 域名绑定：workflow 每次部署时通过 Pages API 绑定 `guyu.liujixiang.me`，
  HTTPS 证书由 GitHub 自动签发（DNS 生效后）。

需要手动做的一次性配置只有两件：

1. 仓库 Settings → Pages → Build and deployment 的 Source 选 **GitHub Actions** 并保存
   （GITHUB_TOKEN 无法授予 `administration` 权限，启用 Pages 这一步无法自动化）。
2. 在 `liujixiang.me` 的 DNS 服务商处加一条 CNAME——

```text
guyu  CNAME  Jixiangup.github.io
```

DNS 生效前，站点暂用默认地址 `https://jixiangup.github.io/guyu/` 访问；
生效后（`nslookup guyu.liujixiang.me` 出现 185.199.108.153 等 Pages 地址）即切换到自定义域名。

> 注意：`jixiangup.github.io/guyu/` 与 `liujixiang.me/guyu/`（用户站域名下的项目镜像）
> 是子路径，而站点按域名根路径构建（`base: '/'`），所以镜像里的样式和搜索会 404。
> 正式入口只有 <https://guyu.liujixiang.me/>，镜像仅用于确认"部署成功了"。

## 结构

```text
src/
  content/docs/         # 文档正文，一篇一个 Markdown 文件
  content.config.ts     # 文档集合的 schema（title / description / order）
  openapi/openapi.yaml  # HTTP 接口契约，API 页与导出文件都从这里生成
  lib/openapi.ts        # 读 YAML、解引用、按 tag 分组的辅助函数
  layouts/DocsLayout.astro  # 侧边栏 + 正文布局
  pages/index.astro     # 首页
  pages/docs/[...slug].astro # 文档路由
  pages/api/index.astro # API 参考，渲染 openapi.yaml
  pages/openapi.json.ts # 导出 OpenAPI JSON
  pages/openapi.yaml.ts # 导出原始 YAML
  components/SearchPanel.astro # 搜索面板，内容来自 Pagefind
  styles/global.css     # Tailwind 入口
public/favicon.svg
```

## 接口文档

HTTP 接口的形状只在 `src/openapi/openapi.yaml` 里写一次，三处产物都由它生成：

| 产物 | 用途 |
| --- | --- |
| `/api/` | 人读的 API 参考页 |
| `/openapi.json` | 标准 OpenAPI 3.1 JSON，喂给 Swagger UI、Redoc、Postman、SDK 生成器 |
| `/openapi.yaml` | 原始 YAML 原样下发 |

改接口只改 YAML，不要手写这三种产物。提交前跑：

```sh
npx @redocly/cli lint src/openapi/openapi.yaml
bun run check && bun run build
```

团队级约定（路径命名、状态码、批量形状、空值语义）在仓库根
[`.agents/rules/http-api-conventions.md`](../.agents/rules/http-api-conventions.md)。

## 搜索

搜索由 [Pagefind](https://pagefind.app) 在 `bun run build` 的最后一步生成索引，
产物在 `dist/pagefind/`。索引只取带 `data-pagefind-body` 的容器，也就是文档正文与
API 参考正文，不含页头、侧栏和页脚。

`astro dev` 下没有索引，搜索面板会提示先构建；要本地验证搜索，用：

```sh
bun run build && bun run preview
```

改索引范围或加筛选维度，在正文容器上补 `data-pagefind-filter` / `data-pagefind-meta`。

## 写一篇新文档

在 `src/content/docs/` 下新建 `名字.md`，frontmatter 三个字段必填：

```markdown
---
title: 标题
description: 一句话说明，会显示在首页卡片和页头
order: 7
---

正文。
```

侧边栏按 `order` 升序排列，URL 是 `/docs/<文件名>/`。站内链接带尾斜杠：`[配置](/docs/configuration/)`。

内容分工和写作约定见仓库根 `.rules` 的「文档指南」：这里写"怎么用它"，架构与里程碑留在仓库根 `DESIGN.md`，API 契约留 rustdoc。
