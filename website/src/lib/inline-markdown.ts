/**
 * OpenAPI 描述文本里允许写轻量 Markdown（`code`、**bold**、[text](url)），
 * 这是写 spec 时最自然的表达方式，但 Astro 页面是 JSX 式渲染，
 * 不会自动解析这些语法，直接输出就会露出字面反引号和星号。
 *
 * 这里只支持这三种最常用的行内语法：足够写清接口描述，
 * 又不至于在 YAML 里引入一段需要完整 Markdown 引擎的内容。
 */

const escapeHtml = (value: string): string =>
  value
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;');

export function renderInlineMarkdown(source: string | undefined): string {
  if (!source) return '';

  // 先转义，再按固定顺序替换，避免 `<` 之类被当成标签又转一次。
  let output = escapeHtml(source);

  output = output.replace(/`([^`]+)`/g, '<code>$1</code>');
  output = output.replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>');
  output = output.replace(
    /\[([^\]]+)\]\((https?:\/\/[^)\s]+)\)/g,
    '<a href="$2" rel="noreferrer" target="_blank">$1</a>',
  );

  // 段落分隔：spec 里的描述常用空行分段。
  return output
    .split(/\n{2,}/)
    .map((paragraph) => `<p>${paragraph.replace(/\n/g, ' ')}</p>`)
    .join('');
}
