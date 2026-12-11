## 改动说明

<!-- 说明改了什么、为什么改，以及影响范围。 -->

## 契约同步自查

改动路由、请求/响应字段、错误 `code` 或客户端调用时，逐项确认（不涉及时勾掉并写明不适用）：

- [ ] `crates/api` 的 DTO 已同步，字段名、可选性、默认值与 wire 形状一致
- [ ] `guyu-client` 已有对应方法，参数编码与错误映射正确
- [ ] `website/src/openapi/openapi.yaml` 已更新，带 `x-rust-type` 的 schema 与 Rust 类型一致
- [ ] 仓库内客户端（console、cli、telegram-bot）已迁移，或已在 `scripts/api-contract-allowlist.json` 登记债务
- [ ] 新增端点有「`guyu-client` 经真实 router」的集成测试
- [ ] 本地跑过 `python3 scripts/check-api-contract.py`
- [ ] 放行清单只删不增（新增债务不会被 CI 接受）

## 验证

<!-- 写清实际执行的命令和观察到的结果；没有实测的项写「未实测」及原因。 -->
