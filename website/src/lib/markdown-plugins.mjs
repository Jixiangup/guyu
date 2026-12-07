// Markdown 的 hast 插件：把 Shiki 产出的 <pre> 包成带语言标签和复制按钮的代码块，
// 把 ```mermaid 换成待渲染的容器，把 >>> [!NOTE] 引用块换成提示块。
//
// 用 markdown.processor 而不是已弃用的 markdown.rehypePlugins——Astro 7 的默认
// 处理器是 Sätteri，它只认 processor 里注册的 mdast/hast 插件。

const CALLOUT_TYPES = new Set(['note', 'tip', 'warning', 'danger']);
const CALLOUT_LABELS = {
  note: 'NOTE',
  tip: 'TIP',
  warning: 'WARNING',
  danger: 'DANGER',
};

const text = (value) => ({ type: 'text', value });

const element = (tagName, properties, children = []) => ({
  type: 'element',
  tagName,
  properties,
  children,
});

// ```rust title="src/main.rs"——只认 title，其它 meta（比如行高亮）忽略。
function titleOf(meta) {
  if (!meta) return undefined;
  const matched = /title=(?:"([^"]*)"|'([^']*)'|(\S+))/.exec(meta);
  return matched?.[1] ?? matched?.[2] ?? matched?.[3];
}

function calloutTypeOf(node, ctx) {
  // blockquote 的孩子里混着换行文本节点，得按元素找第一个段落。
  const first = node.children?.find(
    (child) => child.type === 'element' && child.tagName === 'p',
  );
  if (!first) return undefined;

  const marker = first.children?.[0];
  if (!marker || marker.type !== 'text') return undefined;

  const matched = /^\s*\[!(\w+)\]\s*\n?/.exec(marker.value);
  if (!matched) return undefined;

  const type = matched[1].toLowerCase();
  if (!CALLOUT_TYPES.has(type)) return undefined;

  const rest = marker.value.slice(matched[0].length);
  if (rest) {
    ctx.replaceNode(first, { ...first, children: [text(rest), ...first.children.slice(1)] });
  } else {
    ctx.removeChildAt(first, 0);
  }

  return type;
}

function createCodeBlockPlugin() {
  return {
    name: 'guyu-code-block',
    element: {
      filter: ['pre'],
      visit(node, ctx) {
        const language = String(node.properties?.dataLanguage ?? 'text');
        const body = ctx.textContent(node);

        if (language === 'mermaid') {
          ctx.replaceNode(
            node,
            element('figure', { className: ['mermaid'] }, [text(body.replace(/\n$/, ''))]),
          );
          return;
        }

        const meta = ctx.data.codeMeta?.shift() ?? null;
        const title = titleOf(meta);
        const head = element('div', { className: ['code-head'] }, [
          title
            ? element('span', { className: ['code-file'] }, [text(title)])
            : element('span', { className: ['code-lang'] }, [text(language)]),
          element(
            'button',
            {
              type: 'button',
              className: ['code-copy'],
              'data-copy': '',
              'aria-label': '复制代码',
            },
            [text('复制')],
          ),
        ]);

        const figure = element('figure', { className: ['code-block'] }, [head, node]);
        if (title) figure.properties['data-filename'] = title;

        ctx.replaceNode(node, figure);
      },
    },
  };
}

function createCalloutPlugin() {
  return {
    name: 'guyu-callout',
    element: {
      filter: ['blockquote'],
      visit(node, ctx) {
        const type = calloutTypeOf(node, ctx);
        if (!type) return;

        ctx.replaceNode(
          node,
          element('aside', { className: ['callout'], 'data-type': type }, [
            element('p', { className: ['callout-label'] }, [text(CALLOUT_LABELS[type])]),
            ...node.children,
          ]),
        );
      },
    },
  };
}

// 表格交给 CSS 加外壳，这里只补一个可横向滚动的容器，
// 否则窄屏上宽表格会把整页撑出横向滚动条。
function createTablePlugin() {
  return {
    name: 'guyu-table',
    element: {
      filter: ['table'],
      visit(node, ctx) {
        ctx.wrapNode(node, element('div', { className: ['table-scroll'] }));
      },
    },
  };
}

export function guyuMarkdown({ shiki }) {
  return {
    name: 'guyu',
    mdastPlugins: [createMetaPlugin()],
    hastPlugins: [createCodeBlockPlugin(), createCalloutPlugin(), createTablePlugin()],
    features: {},
    shiki,
  };
}

// ```rust 的 meta 在 Shiki 阶段会被丢掉（默认转换器不写回属性），
// 先在 mdast 上把 meta 收进一个队列，hast 里按出现顺序取用。
function createMetaPlugin() {
  return {
    name: 'guyu-code-meta',
    code(node, ctx) {
      const queue = (ctx.data.codeMeta ??= []);
      queue.push(node.meta ?? null);
    },
  };
}
