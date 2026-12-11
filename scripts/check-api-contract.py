#!/usr/bin/env python3
"""检查宿主路由、guyu-api DTO、OpenAPI 文档与仓库内客户端是否一致。

约定来源：.agents/rules/api-contract.md。检查项：

- route-parity       http.rs 的路由集合与 OpenAPI paths 的路径和方法一致
- schema-types       components 里的对象或枚举 schema 有 x-rust-type 且类型真实存在
- dto-fields         x-rust-type 指向的 Rust 类型与 schema 的字段名、必填性一致
- operation-docs     每个 operation 有 tags、summary 和错误响应
- path-conventions   对外路径只允许 /healthz 与 /api/v1/*
- client-violation   cli、telegram-bot、console 不得硬编码 /api/v1 或复制 guyu-api 的 DTO

已有欠账登记在 scripts/api-contract-allowlist.json，见该文件顶部的说明。
"""

from __future__ import annotations

import json
import re
import subprocess
import sys
from pathlib import Path

try:
    import yaml
except ImportError:
    raise SystemExit("需要 PyYAML：python3 -m pip install pyyaml")


ROOT = Path(__file__).resolve().parents[1]
HTTP_SOURCE = ROOT / "crates/guyu/src/http.rs"
API_DIR = ROOT / "crates/api/src"
OPENAPI_FILE = ROOT / "website/src/openapi/openapi.yaml"
ALLOWLIST_FILE = ROOT / "scripts/api-contract-allowlist.json"
CLIENT_SOURCE = ROOT / "crates/client/src/client.rs"
# 目录 -> 是否检查直接使用 reqwest。console 需要访问宿主之外的 HTTP（图片、桌面更新），
# 不对它要求“只能走 guyu-client”；它硬编码宿主路径仍会被 api-path-literal 捕获。
CLIENT_DIRS = (
    ("crates/cli/src", True),
    ("crates/telegram-bot/src", True),
    ("crates/console/src", False),
)

METHODS = ("get", "post", "put", "patch", "delete")
# DTO 复制判定：本地带 Deserialize 的结构与 guyu-api 同名类型有这么多字段重合就算复制。
DTO_COPY_MIN_FIELDS = 3


class Issue:
    """一条待处理的问题：定位键、说明、规则出处。"""

    def __init__(self, check: str, key: str, detail: str) -> None:
        self.check = check
        self.key = key
        self.detail = detail

    @property
    def id(self) -> str:
        return f"{self.check}:{self.key}"


# ---------- 解析 Rust 源码 ----------


class RustType:
    """从 crates/api 里读出的结构或枚举，附 serde 之后的 wire 形状。"""

    def __init__(self, kind: str, name: str) -> None:
        self.kind = kind
        self.name = name
        # struct：wire 名 -> (请求必填, 响应必填)
        self.fields: dict[str, tuple[bool, bool]] = {}
        # enum：wire 名列表
        self.variants: list[str] = []


def snake_case(name: str) -> str:
    return re.sub(r"(?<!^)(?=[A-Z])", "_", name).lower()


def wire_name(name: str, rename_rule: str | None) -> str:
    if rename_rule == "snake_case":
        return snake_case(name)
    if rename_rule == "kebab-case":
        return snake_case(name).replace("_", "-")
    if rename_rule == "camelCase":
        head, *tail = name.split("_")
        return head + "".join(part.title() for part in tail)
    if rename_rule == "PascalCase":
        return "".join(part.title() for part in name.split("_"))
    return name


def leading_attributes(text: str, start: int) -> str:
    """取某个 pub struct / pub enum 之前紧邻的属性行。"""

    lines = text[:start].splitlines()
    collected: list[str] = []
    for line in reversed(lines):
        stripped = line.strip()
        if stripped.startswith("#[") or stripped.startswith("///") or stripped.startswith("//"):
            collected.append(stripped)
            continue
        break
    return "\n".join(reversed(collected))


def balanced_block(text: str, open_index: int) -> str:
    """从 `{`、`(` 或 `[` 开始取到配对的闭括号，返回括号之间的内容。"""

    closers = {"{": "}", "(": ")", "[": "]"}
    stack: list[str] = []
    index = open_index
    while index < len(text):
        character = text[index]
        if character in closers:
            stack.append(closers[character])
        elif stack and character == stack[-1]:
            stack.pop()
            if not stack:
                return text[open_index + 1 : index]
        index += 1
    raise SystemExit(f"无法解析括号配对：{text[open_index : open_index + 60]!r}")


def split_top_level(body: str) -> list[str]:
    """按深度 0 的逗号切分字段或变体，忽略字符串和括号内部的逗号。"""

    parts: list[str] = []
    depth = 0
    current: list[str] = []
    in_string = False
    escaped = False
    for character in body:
        if in_string:
            current.append(character)
            if escaped:
                escaped = False
            elif character == "\\":
                escaped = True
            elif character == '"':
                in_string = False
            continue
        if character == '"':
            in_string = True
            current.append(character)
        elif character in "(<[{":
            depth += 1
            current.append(character)
        elif character in ")>]}":
            depth -= 1
            current.append(character)
        elif character == "," and depth == 0:
            parts.append("".join(current))
            current = []
        else:
            current.append(character)
    tail = "".join(current).strip()
    if tail:
        parts.append(tail)
    return parts


def serde_rename(attributes: str) -> str | None:
    match = re.search(r'rename\s*=\s*"([^"]+)"', attributes)
    return match.group(1) if match else None


def serde_rename_all(attributes: str) -> str | None:
    match = re.search(r'rename_all\s*=\s*"([^"]+)"', attributes)
    return match.group(1) if match else None


def parse_rust_types() -> dict[str, RustType]:
    types: dict[str, RustType] = {}
    for path in sorted(API_DIR.glob("*.rs")):
        source = path.read_text(encoding="utf-8")
        for match in re.finditer(r"pub (struct|enum|type) (\w+)", source):
            kind, name = match.group(1), match.group(2)
            if kind == "type":
                types[name] = RustType("alias", name)
                continue
            attributes = leading_attributes(source, match.start())
            rename_rule = serde_rename_all(attributes)

            brace = source.find("{", match.end())
            if brace < 0:
                continue
            body = balanced_block(source, brace)
            parsed = RustType(kind, name)

            if kind == "struct":
                for chunk in split_top_level(body):
                    field_match = re.search(r"pub (\w+)\s*:\s*(.+)", chunk, re.S)
                    if not field_match:
                        continue
                    field_name, field_type = field_match.group(1), field_match.group(2)
                    field_attributes = "\n".join(
                        line for line in chunk.splitlines() if line.strip().startswith("#[")
                    )
                    renamed = serde_rename(field_attributes)
                    wire = renamed or wire_name(field_name, rename_rule)
                    is_option = field_type.strip().startswith("Option<")
                    skipped = "skip_serializing_if" in field_attributes
                    has_default = re.search(r"\bdefault\b", field_attributes) is not None
                    required_response = not is_option and not skipped
                    required_request = required_response and not has_default
                    parsed.fields[wire] = (required_request, required_response)
                types[name] = parsed
            else:
                for chunk in split_top_level(body):
                    code_lines = [
                        line
                        for line in chunk.splitlines()
                        if line.strip()
                        and not line.strip().startswith(("#[", "///", "//"))
                    ]
                    variant_match = re.match(r"\s*(\w+)", "\n".join(code_lines))
                    if not variant_match:
                        continue
                    variant = variant_match.group(1)
                    variant_attributes = "\n".join(
                        line for line in chunk.splitlines() if line.strip().startswith("#[")
                    )
                    if "skip" in variant_attributes:
                        continue
                    renamed = serde_rename(variant_attributes)
                    parsed.variants.append(renamed or wire_name(variant, rename_rule))
                types[name] = parsed
    return types


# ---------- 解析路由与 OpenAPI ----------


def parse_routes() -> dict[str, set[str]]:
    """读取 `.route("/path", get(..).post(..))`，补上 /api/v1 前缀。"""

    source = HTTP_SOURCE.read_text(encoding="utf-8")
    routes: dict[str, set[str]] = {}
    index = 0
    while True:
        found = source.find(".route(", index)
        if found < 0:
            break
        cursor = found + len(".route(")
        literal = re.match(r'\s*"([^"]*)"\s*,', source[cursor:])
        if not literal:
            raise SystemExit(f"无法解析路由声明：{source[found : found + 80]!r}")
        path = literal.group(1)
        call_paren = found + len(".route")
        expression = balanced_block(source, call_paren)
        methods = {
            method
            for method in re.findall(r"\b(get|post|put|patch|delete)\s*\(", expression)
        }
        public_path = path if path.startswith("/healthz") else f"/api/v1{path}"
        routes.setdefault(public_path, set()).update(methods)
        index = call_paren
    return routes


def collect_refs(node: object, found: set[str]) -> None:
    """递归收集一个 OpenAPI 子树里的 schema 引用名。"""

    if isinstance(node, dict):
        ref = node.get("$ref")
        if isinstance(ref, str) and ref.startswith("#/components/schemas/"):
            found.add(ref.rsplit("/", 1)[-1])
        for value in node.values():
            collect_refs(value, found)
    elif isinstance(node, list):
        for value in node:
            collect_refs(value, found)


def schema_usage(document: dict) -> tuple[set[str], set[str]]:
    """返回 (被请求体引用的 schema, 被响应引用的 schema)。"""

    request_schemas: set[str] = set()
    response_schemas: set[str] = set()
    for item in document.get("paths", {}).values():
        for method in METHODS:
            operation = item.get(method)
            if not operation:
                continue
            collect_refs(operation.get("requestBody"), request_schemas)
            collect_refs(operation.get("responses"), response_schemas)
    return request_schemas, response_schemas


# ---------- 检查 ----------


def check_route_parity(
    routes: dict[str, set[str]], document: dict
) -> list[Issue]:
    issues: list[Issue] = []
    documented: dict[str, set[str]] = {}
    for path, item in document.get("paths", {}).items():
        documented[path] = {method for method in METHODS if method in item}

    for path in sorted(set(routes) - set(documented)):
        issues.append(
            Issue("route-parity", path, "实现里有该路由，OpenAPI paths 里没有")
        )
    for path in sorted(set(documented) - set(routes)):
        issues.append(
            Issue("route-parity", path, "OpenAPI 声明了该路由，实现里没有")
        )
    for path in sorted(set(routes) & set(documented)):
        if routes[path] != documented[path]:
            missing = sorted(routes[path] - documented[path])
            extra = sorted(documented[path] - routes[path])
            detail_parts = []
            if missing:
                detail_parts.append("OpenAPI 缺少方法 " + ", ".join(missing))
            if extra:
                detail_parts.append("OpenAPI 多出方法 " + ", ".join(extra))
            issues.append(Issue("route-parity", path, "；".join(detail_parts)))
    return issues


def check_schema_types(
    document: dict, rust_types: dict[str, RustType]
) -> tuple[list[Issue], dict[str, str]]:
    """检查 schema 的 x-rust-type，并返回 schema 名到 Rust 类型的映射。"""

    issues: list[Issue] = []
    annotated: dict[str, str] = {}
    for name, schema in document.get("components", {}).get("schemas", {}).items():
        if not isinstance(schema, dict):
            continue
        pointer = schema.get("x-rust-type")
        is_object = schema.get("type") == "object" or "properties" in schema
        is_enum = "enum" in schema
        if pointer is None:
            if is_object or is_enum:
                issues.append(
                    Issue(
                        "schema-types",
                        f"components.schemas.{name}",
                        "缺少 x-rust-type（对象或枚举 schema 必须标注；包装类型可写 none 并加 x-rust-reason）",
                    )
                )
            continue
        if not isinstance(pointer, str):
            issues.append(
                Issue("schema-types", f"components.schemas.{name}", "x-rust-type 必须是字符串")
            )
            continue
        if pointer == "none":
            if not schema.get("x-rust-reason"):
                issues.append(
                    Issue(
                        "schema-types",
                        f"components.schemas.{name}",
                        "x-rust-type: none 必须同时写 x-rust-reason 说明为何没有对应 Rust 类型",
                    )
                )
            continue
        type_name = pointer.split("::")[-1]
        if type_name not in rust_types:
            issues.append(
                Issue(
                    "schema-types",
                    f"components.schemas.{name}",
                    f"x-rust-type 指向 {pointer}，但 crates/api 里没有该类型",
                )
            )
            continue
        annotated[name] = type_name
    return issues, annotated


def check_dto_fields(
    document: dict,
    annotated: dict[str, str],
    rust_types: dict[str, RustType],
    request_schemas: set[str],
    response_schemas: set[str],
) -> list[Issue]:
    """逐字段报告差异，放行条目才能精确到字段而不是整个 schema。"""

    issues: list[Issue] = []
    schemas = document.get("components", {}).get("schemas", {})
    for schema_name, type_name in sorted(annotated.items()):
        schema = schemas[schema_name]
        rust = rust_types[type_name]
        pointer = f"components.schemas.{schema_name}"

        if rust.kind == "alias":
            continue

        if rust.kind == "enum":
            documented = schema.get("enum")
            if documented is None:
                issues.append(
                    Issue("dto-fields", pointer, "Rust 侧是枚举，schema 缺少 enum 取值")
                )
                continue
            for value in sorted(set(rust.variants) - set(documented)):
                issues.append(
                    Issue("dto-fields", f"{pointer}.{value}", "Rust 枚举有此取值，schema 缺少")
                )
            for value in sorted(set(documented) - set(rust.variants)):
                issues.append(
                    Issue("dto-fields", f"{pointer}.{value}", "schema 多出该枚举取值，Rust 侧没有")
                )
            continue

        properties = schema.get("properties") or {}
        rust_fields = set(rust.fields)
        documented_fields = set(properties)
        for field in sorted(rust_fields - documented_fields):
            issues.append(
                Issue("dto-fields", f"{pointer}.{field}", "Rust 结构有此字段，schema 缺少")
            )
        for field in sorted(documented_fields - rust_fields):
            issues.append(
                Issue("dto-fields", f"{pointer}.{field}", "schema 多出该字段，Rust 结构没有")
            )

        required = set(schema.get("required") or [])
        # schema 同时被请求和响应引用时按响应规则要求，请求侧只允许更少。
        if schema_name in request_schemas and schema_name not in response_schemas:
            expected = {name for name, (request, _) in rust.fields.items() if request}
        else:
            expected = {name for name, (_, response) in rust.fields.items() if response}
        for field in sorted(expected - required):
            issues.append(
                Issue(
                    "dto-fields",
                    f"{pointer}.{field}",
                    "Rust 侧总会序列化该字段，schema 的 required 漏了它",
                )
            )
        for field in sorted(required - expected):
            issues.append(
                Issue(
                    "dto-fields",
                    f"{pointer}.{field}",
                    "schema 声明该字段必填，但 Rust 侧可能省略",
                )
            )
    return issues


def check_operation_docs(document: dict) -> list[Issue]:
    issues: list[Issue] = []
    for path, item in document.get("paths", {}).items():
        for method in METHODS:
            operation = item.get(method)
            if not operation:
                continue
            key = f"{method.upper()} {path}"
            if not operation.get("tags"):
                issues.append(Issue("operation-docs", key, "缺少 tags"))
            if not operation.get("summary"):
                issues.append(Issue("operation-docs", key, "缺少 summary"))
            statuses = {str(status) for status in (operation.get("responses") or {})}
            if not any(status.startswith(("4", "5")) or status == "default" for status in statuses):
                issues.append(Issue("operation-docs", key, "缺少错误响应（4xx/5xx）"))
    return issues


def check_path_conventions(document: dict) -> list[Issue]:
    issues: list[Issue] = []
    for path in document.get("paths", {}):
        if path == "/healthz":
            continue
        if not path.startswith("/api/v1/"):
            issues.append(
                Issue("path-conventions", path, "对外路径必须是 /healthz 或 /api/v1/ 开头")
            )
    return issues


def local_struct_shapes(path: Path) -> dict[str, set[str]]:
    """读取一个客户端文件里带 Deserialize 的本地结构，返回字段集合。"""

    source = path.read_text(encoding="utf-8")
    shapes: dict[str, set[str]] = {}
    for match in re.finditer(r"(?:pub )?(?:struct|enum) (\w+)", source):
        attributes = leading_attributes(source, match.start())
        if "Deserialize" not in attributes and "Serialize" not in attributes:
            continue
        brace = source.find("{", match.end())
        if brace < 0:
            continue
        body = balanced_block(source, brace)
        fields: set[str] = set()
        for chunk in split_top_level(body):
            field_match = re.search(r"(?:pub )?(\w+)\s*:\s*(.+)", chunk, re.S)
            if field_match:
                fields.add(field_match.group(1))
        if fields:
            shapes[match.group(1)] = fields
    return shapes


def check_client_violations(rust_types: dict[str, RustType]) -> list[Issue]:
    issues: list[Issue] = []
    api_shapes = {name: set(rust.fields) for name, rust in rust_types.items() if rust.kind == "struct"}

    for directory, checks_http in CLIENT_DIRS:
        for path in sorted((ROOT / directory).glob("*.rs")):
            relative = path.relative_to(ROOT).as_posix()
            source = path.read_text(encoding="utf-8")

            api_literals = re.findall(r'"(/api/v1[^"]*)"', source)
            if api_literals:
                issues.append(
                    Issue(
                        "client-violation",
                        f"{relative}#api-path-literal",
                        "直接硬编码了 " + ", ".join(sorted(set(api_literals))),
                    )
                )

            if checks_http and re.search(r"\breqwest::", source):
                issues.append(
                    Issue(
                        "client-violation",
                        f"{relative}#direct-http",
                        "直接使用 reqwest 访问宿主，应经 guyu-client",
                    )
                )

            for name, fields in local_struct_shapes(path).items():
                if len(fields) < DTO_COPY_MIN_FIELDS:
                    continue
                # 本地结构是 guyu-api 某个类型的子集或同形，视为复制了 DTO。
                matched = sorted(
                    api_name
                    for api_name, api_fields in api_shapes.items()
                    if fields <= api_fields
                    and len(fields & api_fields) >= DTO_COPY_MIN_FIELDS
                )
                if matched:
                    issues.append(
                        Issue(
                            "client-violation",
                            f"{relative}#{name}",
                            "复制了 guyu-api 的 DTO（对应 " + ", ".join(sorted(matched)) + "）",
                        )
                    )
    return issues


# ---------- 放行清单 ----------


def load_allowlist(path: Path) -> tuple[dict[str, dict], dict[str, dict]]:
    if not path.exists():
        return {}, {}
    data = json.loads(path.read_text(encoding="utf-8"))
    debt = {entry["id"]: entry for entry in data.get("debt", [])}
    exempt = {entry["id"]: entry for entry in data.get("exempt", [])}
    for entry_id, entry in {**debt, **exempt}.items():
        if not entry.get("reason"):
            raise SystemExit(f"放行条目 {entry_id} 缺少 reason")
        if entry_id in debt and not entry.get("issue"):
            raise SystemExit(f"债务条目 {entry_id} 缺少 issue")
    return debt, exempt


def check_new_debt(base_ref: str, debt: dict[str, dict]) -> list[str]:
    try:
        previous_text = subprocess.check_output(
            ["git", "show", f"{base_ref}:scripts/api-contract-allowlist.json"],
            cwd=ROOT,
            text=True,
            stderr=subprocess.DEVNULL,
        )
    except subprocess.CalledProcessError:
        return []
    previous = {entry["id"] for entry in json.loads(previous_text).get("debt", [])}
    return sorted(set(debt) - previous)


def main() -> int:
    document = yaml.safe_load(OPENAPI_FILE.read_text(encoding="utf-8"))
    rust_types = parse_rust_types()
    routes = parse_routes()
    request_schemas, response_schemas = schema_usage(document)

    issues: list[Issue] = []
    issues.extend(check_route_parity(routes, document))
    schema_issues, annotated = check_schema_types(document, rust_types)
    issues.extend(schema_issues)
    issues.extend(
        check_dto_fields(document, annotated, rust_types, request_schemas, response_schemas)
    )
    issues.extend(check_operation_docs(document))
    issues.extend(check_path_conventions(document))
    issues.extend(check_client_violations(rust_types))

    debt, exempt = load_allowlist(ALLOWLIST_FILE)

    blocking: list[Issue] = []
    registered: list[Issue] = []
    for issue in issues:
        if issue.id in exempt:
            continue
        if issue.id in debt:
            registered.append(issue)
            continue
        blocking.append(issue)

    triggered = {issue.id for issue in issues}
    stale = sorted(
        entry_id for entry_id in {**debt, **exempt} if entry_id not in triggered
    )

    for issue in blocking:
        print(f"[失败] {issue.check}: {issue.key}\n       {issue.detail}")
    for issue in registered:
        print(f"[债务] {issue.id}\n       {issue.detail}（{debt[issue.id].get('issue')}）")
    for entry_id in stale:
        print(f"[失效] {entry_id}：问题已不存在，删除该放行条目")

    new_debt: list[str] = []
    if "--forbid-new-debt" in sys.argv:
        base_ref = "origin/main"
        for flag in sys.argv:
            if flag.startswith("--base-ref="):
                base_ref = flag.split("=", 1)[1]
        new_debt = check_new_debt(base_ref, debt)
        for entry_id in new_debt:
            print(f"[新增债务] {entry_id}：allowlist 只能删除，不能新增")

    if blocking or stale or new_debt:
        print(
            f"\n契约检查失败：{len(blocking)} 个未登记问题，{len(stale)} 个失效条目，"
            f"{len(new_debt)} 个新增债务。约定见 .agents/rules/api-contract.md。"
        )
        return 1

    print(
        f"契约检查通过：{len(annotated)} 个 schema 与 Rust 类型对齐，"
        f"{len(routes)} 条路由与 OpenAPI 一致，{len(registered)} 条已登记债务。"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
