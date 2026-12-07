import { getCollection, type CollectionEntry } from 'astro:content';

export type DocEntry = CollectionEntry<'docs'>;

export interface DocGroup {
  /** frontmatter 里的 group，没有分组时是 undefined */
  title: string | undefined;
  entries: DocEntry[];
}

export const docUrl = (id: string) => `/docs/${id}/`;

// 侧边栏顺序只由 frontmatter 决定：先按 groupOrder 分组，组内按 order。
// 不在代码里写导航数组——加一篇 Markdown 就应该自动出现在侧边栏里。
export async function getDocGroups(): Promise<DocGroup[]> {
  const docs = await getCollection('docs');

  const sorted = [...docs].sort((left, right) => {
    const groupDelta = (left.data.groupOrder ?? 0) - (right.data.groupOrder ?? 0);
    return groupDelta !== 0 ? groupDelta : left.data.order - right.data.order;
  });

  const groups: DocGroup[] = [];
  for (const entry of sorted) {
    const title = entry.data.group;
    const current = groups.at(-1);
    if (current && current.title === title) {
      current.entries.push(entry);
    } else {
      groups.push({ title, entries: [entry] });
    }
  }

  return groups;
}

export async function getDocNeighbours(id: string) {
  const groups = await getDocGroups();
  const flat = groups.flatMap((group) => group.entries);
  const index = flat.findIndex((entry) => entry.id === id);

  return {
    previous: index > 0 ? flat[index - 1] : undefined,
    next: index >= 0 && index < flat.length - 1 ? flat[index + 1] : undefined,
  };
}
