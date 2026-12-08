import { defineConfig } from 'astro/config';
import tailwindcss from '@tailwindcss/vite';
import { satteri } from '@astrojs/markdown-satteri';
import { guyuMarkdown } from './src/lib/markdown-plugins.mjs';
import { guyuDark, guyuLight } from './src/lib/shiki-theme.mjs';

// site 用于 canonical URL 与绝对链接；站内链接都是相对路径，不依赖它。
export default defineConfig({
  site: 'https://guyu.liujixiang.me',
  trailingSlash: 'always',
  markdown: {
    // 默认处理器是 Sätteri；代码块外壳、提示块、mermaid 容器都由这里的 hast 插件生成。
    processor: satteri(guyuMarkdown({ shiki: true })),
    shikiConfig: {
      themes: { light: guyuLight, dark: guyuDark },
      // 让 <pre> 只带 --shiki-light/--shiki-dark 变量，实际颜色交给 .css 决定
      defaultColor: false,
      wrap: false,
    },
  },
  vite: {
    plugins: [tailwindcss()],
  },
});
