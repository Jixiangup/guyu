import { defineCollection } from 'astro:content';
import { glob } from 'astro/loaders';
import { z } from 'astro/zod';

// 文档正文在 src/content/docs/*.md。侧边栏分组、排序、元信息全部来自 frontmatter，
// 加一篇文档不需要动任何组件代码。
const docs = defineCollection({
  loader: glob({ pattern: '**/*.md', base: './src/content/docs' }),
  schema: z.object({
    title: z.string(),
    description: z.string(),
    /** 分组名，同一 group 的文档在侧边栏里连在一起 */
    group: z.string(),
    /** 分组之间的顺序 */
    groupOrder: z.number(),
    /** 分组内的顺序 */
    order: z.number(),
    /** 元信息：适用版本或 abi，可省略 */
    version: z.string().optional(),
    /** 最近更新，写成 2026.12.07 */
    updated: z.string().optional(),
  }),
});

export const collections = { docs };
