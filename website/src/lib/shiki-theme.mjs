// 代码高亮主题与 Markdown 插件。
//
// 主题只允许两种颜色来源：@theme 令牌的同一套 hex（这里没法用 CSS 变量，
// Shiki 在构建期就要具体色值），因此集中在此声明，样式层用 --shiki-* 变量消费。
// 语法着色刻意压到三档：关键字用 accent、字面量用 offgray、注释用更浅的 offgray，
// 避免出现彩色主题的霓虹感。

const base = {
  settings: [
    { settings: { foreground: '#35373e' } },
    { scope: ['comment', 'punctuation.definition.comment'], settings: { foreground: '#888b98', fontStyle: 'italic' } },
    { scope: ['keyword', 'storage', 'storage.type', 'storage.modifier', 'keyword.control'], settings: { foreground: '#1348dc' } },
    { scope: ['string', 'string.quoted', 'constant.character'], settings: { foreground: '#545762' } },
    { scope: ['constant.numeric', 'constant.language', 'constant.other'], settings: { foreground: '#626673' } },
    { scope: ['entity.name.function', 'support.function', 'meta.function-call'], settings: { foreground: '#24252a' } },
    { scope: ['entity.name.type', 'entity.name.class', 'support.type', 'support.class'], settings: { foreground: '#35373e' } },
    { scope: ['variable.parameter', 'variable.other'], settings: { foreground: '#474a53' } },
    { scope: ['punctuation', 'meta.brace', 'keyword.operator'], settings: { foreground: '#757986' } },
    { scope: ['invalid', 'invalid.illegal'], settings: { foreground: '#eb5757' } },
  ],
};

export const guyuLight = {
  name: 'guyu-light',
  type: 'light',
  colors: {
    'editor.background': '#ffffff',
    'editor.foreground': '#35373e',
  },
  ...base,
};

export const guyuDark = {
  name: 'guyu-dark',
  type: 'dark',
  colors: {
    'editor.background': '#ffffff08',
    'editor.foreground': '#cecfd5',
  },
  settings: [
    { settings: { foreground: '#cecfd5' } },
    { scope: ['comment', 'punctuation.definition.comment'], settings: { foreground: '#757986', fontStyle: 'italic' } },
    { scope: ['keyword', 'storage', 'storage.type', 'storage.modifier', 'keyword.control'], settings: { foreground: '#8fb0ff' } },
    { scope: ['string', 'string.quoted', 'constant.character'], settings: { foreground: '#c0c2c9' } },
    { scope: ['constant.numeric', 'constant.language', 'constant.other'], settings: { foreground: '#abadb6' } },
    { scope: ['entity.name.function', 'support.function', 'meta.function-call'], settings: { foreground: '#e3e4e7' } },
    { scope: ['entity.name.type', 'entity.name.class', 'support.type', 'support.class'], settings: { foreground: '#cecfd5' } },
    { scope: ['variable.parameter', 'variable.other'], settings: { foreground: '#c0c2c9' } },
    { scope: ['punctuation', 'meta.brace', 'keyword.operator'], settings: { foreground: '#888b98' } },
    { scope: ['invalid', 'invalid.illegal'], settings: { foreground: '#ff7369' } },
  ],
};
