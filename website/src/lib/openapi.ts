import { parse } from 'yaml';
// 用 Vite 的 ?raw 把 YAML 打进产物：构建期模块被挪进 dist/.prerender，
// 用 import.meta.url + readFileSync 会按产物路径去找源文件而失败。
import specSourceFromFile from '../openapi/openapi.yaml?raw';

// OpenAPI 文档是接口形状的唯一机器可读来源：/api 页面、/openapi.json、/openapi.yaml
// 三处都从这一份 YAML 生成，避免规范文本、文档页和导出文件各写一遍而对不上。

export const specSource: string = specSourceFromFile;

/** 原始 YAML 文本，供 /openapi.yaml 直接下发。 */
export const openApiYaml = specSource;

type Json = Record<string, any>;

export interface OpenApiDocument extends Json {}

export const document: OpenApiDocument = parse(specSource) as OpenApiDocument;

export const info = document.info as Json;
export const servers = (document.servers ?? []) as Json[];
export const tags = (document.tags ?? []) as Json[];
export const components = (document.components ?? {}) as Json;

/** 解析 `#/components/schemas/X` 这类内部引用。 */
export function resolveRef(ref: string): Json | undefined {
  if (!ref.startsWith('#/')) return undefined;

  let current: any = document;
  for (const segment of ref.slice(2).split('/')) {
    if (current == null) return undefined;
    current = current[segment];
  }

  return current as Json | undefined;
}

/**
 * 把 `{ $ref: ... }` 换成被引用的节点，并记下引用名。
 * 只跟随一层：渲染器需要知道何时打住，避免自引用死循环。
 */
export function deref(node: Json | undefined): { schema: Json; name?: string } {
  if (!node) return { schema: {} };
  if (typeof node.$ref === 'string') {
    const name = node.$ref.split('/').at(-1);
    return { schema: resolveRef(node.$ref) ?? {}, name };
  }

  return { schema: node };
}

const METHODS = ['get', 'post', 'put', 'patch', 'delete'] as const;

export interface OperationEntry {
  path: string;
  method: string;
  operation: Json;
  /** 第一个 tag，用于分组 */
  tag: string;
}

/** 按 tag 归组后的全部操作，组内保持 YAML 里的书写顺序。 */
export function getOperationsByTag(): { tag: Json; operations: OperationEntry[] }[] {
  const buckets = new Map<string, OperationEntry[]>();

  for (const [path, item] of Object.entries(document.paths as Json)) {
    for (const method of METHODS) {
      const operation = (item as Json)[method] as Json | undefined;
      if (!operation) continue;

      const tag = (operation.tags?.[0] as string | undefined) ?? '默认';
      const entry: OperationEntry = { path, method, operation, tag };
      const bucket = buckets.get(tag);
      if (bucket) bucket.push(entry);
      else buckets.set(tag, [entry]);
    }
  }

  // 先按 tags 声明的顺序，未声明的 tag 排在后面
  const declared = tags.map((tag) => tag.name as string);
  const ordered = [...buckets.keys()].sort((left, right) => {
    const leftIndex = declared.indexOf(left);
    const rightIndex = declared.indexOf(right);
    if (leftIndex === -1 && rightIndex === -1) return left.localeCompare(right);
    if (leftIndex === -1) return 1;
    if (rightIndex === -1) return -1;
    return leftIndex - rightIndex;
  });

  return ordered.map((name) => ({
    tag: tags.find((tag) => tag.name === name) ?? { name },
    operations: buckets.get(name) ?? [],
  }));
}

/** 一个对象的字段行，用于把 schema 渲染成表。 */
export interface SchemaField {
  name: string;
  type: string;
  required: boolean;
  description?: string;
  /** 指向 components 里的名字，渲染成锚点 */
  ref?: string;
  children?: SchemaField[];
}

function typeOf(schema: Json): string {
  if (schema.$ref) return schema.$ref.split('/').at(-1) ?? 'object';
  if (schema.const !== undefined) return JSON.stringify(schema.const);
  if (schema.enum) return schema.enum.map((value: unknown) => `\`${value}\``).join(' | ');

  const type = schema.type;
  if (Array.isArray(type)) return type.join(' | ');
  if (type === 'array') {
    const items = schema.items;
    if (items?.$ref) return `${items.$ref.split('/').at(-1)}[]`;
    return items ? `${typeOf(items)}[]` : 'array';
  }

  return (type as string | undefined) ?? 'object';
}

/** 把 schema 展开成可渲染的字段表；`level` 防止递归引用无限展开。 */
export function fieldsOf(schema: Json, level = 0): SchemaField[] {
  if (!schema || level > 3) return [];

  const { schema: resolved } = deref(schema);
  const properties = resolved.properties as Json | undefined;
  if (!properties) return [];

  const required = new Set<string>((resolved.required as string[] | undefined) ?? []);

  return Object.entries(properties).map(([name, raw]) => {
    const { schema: value, name: refName } = deref(raw as Json);
    const field: SchemaField = {
      name,
      type: typeOf(raw as Json),
      required: required.has(name),
      description: (raw as Json).description ?? value.description,
      ref: refName,
    };

    if (value.type === 'array' && value.items) {
      const { schema: itemSchema } = deref(value.items as Json);
      const children = fieldsOf(itemSchema, level + 1);
      if (children.length > 0) field.children = children;
    } else {
      const children = fieldsOf(value, level + 1);
      if (children.length > 0) field.children = children;
    }

    return field;
  });
}

/** schema 里的 examples，渲染成 JSON 代码块。 */
export function exampleOf(node: Json | undefined): string | undefined {
  if (!node) return undefined;

  const media = node.content?.['application/json'] as Json | undefined;
  if (media?.examples) {
    const first = Object.values(media.examples as Json)[0] as Json | undefined;
    if (first?.value !== undefined) return JSON.stringify(first.value, null, 2);
  }
  if (media?.example !== undefined) return JSON.stringify(media.example, null, 2);

  return undefined;
}

/** 请求体或响应的主 schema。 */
export function schemaOf(node: Json | undefined): Json | undefined {
  const media = node?.content?.['application/json'] as Json | undefined;
  return media?.schema as Json | undefined;
}

/** 供侧边栏和锚点使用：`getTask` → `op-getTask`。 */
export const anchorOf = (operation: Json): string => `op-${operation.operationId as string}`;

export const schemaNames = Object.keys((components.schemas ?? {}) as Json);
