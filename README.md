# jsdoc2ts

把「JSDoc + 纯 JS」语料内联改写成带真类型的 TS，并由 `cargo jsdoc2ts build` 直接产出一个可执行二进制（替代 rquickjs 嵌入方案）。

- 方案：[`docs/IMPL_PLAN.md`](docs/IMPL_PLAN.md)（v10.1）
- 规则书：[`docs/TYPING_DISCIPLINE.md`](docs/TYPING_DISCIPLINE.md)（v2.5，已定稿）
- 仓库：<https://github.com/jonathan197608/jsdoc2ts>

## 结构

```
crates/jsdoc2ts           库：解析 / 证据 / 三条冻结检查 / 报告（oxc 类型不出 crate）
crates/cargo-jsdoc2ts     子命令：analyze / apply / check / build / report
examples/jsdoc2ts.toml    配置样例（不含任何真实路径，复制后按实填）
```

本仓库是纯工具仓：**不含语料、不含真实 schema、不含任何内网路径**。

## 现在能跑什么

```powershell
# A 档：编译
cargo build

# 先复制一份配置样例，把语料路径/别名填成你自己的（样例不含任何真实路径）
copy examples\jsdoc2ts.toml my.jsdoc2ts.toml

# B 档：全量语料 collect + 解析 + 三条冻结检查 + 槽分析（只读，不写语料）
cargo jsdoc2ts analyze --config my.jsdoc2ts.toml --json out\report.json --md out\MISSING_ANNOTATION.md

# 只出债务账本
cargo jsdoc2ts report --config my.jsdoc2ts.toml --md out\MISSING_ANNOTATION.md

# 落盘 TS（内联注解 + import 归一 + 删已内联的 JSDoc + 生成 _host/_types.d.ts/tsconfig）
# 同时在投影侧做语义无损的机械修复（null 守卫 / Date 相减），语料 JS 不动
cargo jsdoc2ts fix --config my.jsdoc2ts.toml

# 债务基线：写一份（放语料仓），之后 `[gate] baseline` 指向它，只许降
cargo jsdoc2ts baseline --config my.jsdoc2ts.toml --out baseline.json

# 全流程：analyze 门禁 → fix → bun fmt → bun x tsc（类型验收）
cargo jsdoc2ts transpile --config my.jsdoc2ts.toml

# 逐文件清零：只按该文件的 tsc 结果定性
cargo jsdoc2ts transpile --config my.jsdoc2ts.toml --file js/sync

# --write-back：把投影侧的机械修复也写回语料 JS（默认只落在 out/ts）
cargo jsdoc2ts fix --config my.jsdoc2ts.toml --write-back
```

实测（语料重新同步后 431 文件；下列为历史快照，当时还存在 `build` 子命令，现已移除）：

```
files=431 parsed_ok=431 parse_fail=0 | specifiers=1137 bare=1137 relative=0 builtin=0 alias_resolved=1137 | require=0 emit_decls=1554 | ~300ms
slots: fns=2640 (exported=558 async=962) | slots=5583 jsdoc=1651 (29.6%) inferred=1174 any=2758 (49.4%)
  decl : fns=1234 slots=3148 jsdoc=1606 (51.0%) inferred=214 any=1328 (42.2%)
  arrow: fns=1406 slots=2435 jsdoc=45 (1.8%) inferred=960 any=1430 (58.7%)
projection: calls=274 parsed=274 shapes=274 fields=1130 dynamic=5 unresolved=12 (missing_field=12)
apply: files=431 annotations=4420 projected=261 imports=1137 jsdoc_removed=679 typedef_docs_kept=61 entry=415 missing_types=4 errors=0
  bun fmt --no-script --ignore-path <.fmtignore> dev/out/ts → passes=2  All 437 files are formatted.
  bun build dev/out/ts/_entry.ts --target=bun      → exit 0，421 modules / 2.46 MB
  bun build … --compile --outfile dev/out/app      → exit 0，app.exe 159.6 MB，冷启 208 ms
  bun build … --compile --aot                      → exit 1（--aot 隐含 --check，1,729 条类型错拦下）
  bun x tsc -p dev/out/ts/tsconfig.json            → 1,737 条（TS2339 828 / TS7053 303 / TS2551 91 …），全是语料语义类
  cargo jsdoc2ts transpile                         → exit 0（fix / fmt / tsc 三步全 ok）
  cargo jsdoc2ts build                             → exit 0，出二进制
```

`strict` 下任一**冻结检查**命中即 exit 1；`--mode loose` 只报警不阻断（单向降档）。
R19′/R27′/R30′/L4 的产出是**债务台账**（`MISSING_ANNOTATION.md`），本身不参与退出码；要它参与就配 `[gate] baseline`，按「只许降」比 baseline（见 `docs/BASELINE.md`）。

## 已实现 / 未实现

- 已实现：M0（config / corpus / 三条冻结检查 / Report）、M1 的 L0–L3（JSDoc 扫描 → 槽枚举 → 局部定型 → R19′/R27′/R30′ 判定 → 债务账本）、L4 投影（`schema.graphql` SDL 解析 → 调用点选择集 → 根变量对象形状表 → JSDoc 具名类型三分类消解：opaque / malformed / unresolved）、M2 的 R42′ 四件（边界归一化 `unnormalized_boundary` / 每函数 `ErrorSummary` / 协议消费点 `error_protocol_compare` / `non_error_throw` 分级）、M3 的 `apply`（槽位内联注解 / 箭头形参显式 `any` / 别名 import → 相对说明符 / 删已内联 JSDoc / 生成 `_host.ts`+`_entry.ts`+`_types.d.ts`+`tsconfig.json`）。
- 已实现（续）：`check` 与 `build` 编排（`analyze` 门禁 → `apply` → `bun fmt` → `bun build [--compile]`，含 Windows `bun.cmd` 解析与路径绝对化；命令口径按 bun 1.5.0 官网文档校准：`bun fmt` 要 `--ignore-path`+`--no-script`、退出码只认 `--check`、目录模式 2 轮收敛；`--aot` 隐含类型检查）。
- 已实现（续）：L4 投影发射（286 个调用点里 273 个变量拿到 SDL 形状；动态选择集/漂移字段/超 600 字符的一律跳过）、`@typedef` 点号键还原嵌套（1,843 条 `TS2339` 的来源）。
- 已实现（续）：`baseline.json` 断言（`baseline` 子命令生成 / `--gate baseline` 比对，每个键只许降，只装债务不装规模；`corpus_rev` 不一致只标 stale）、`@throws` × `ErrorSummary` 不相交判定（`throws_mismatch`：声明带 message 而实测无 message → 阻断，声明非 Error 而实测是 Error 形 → 警告）、schema 边角（fragment / `... on` / 一行式 SDL / `input` / `union`）。
- 已实现（续）：多 operation 文档（匿名选择集与具名 operation 都识别；多于一个时按调用点第二个实参的字面量 operationName 选取，缺名字记未解析而不猜）。
- 未实现：双架构镜像；`--aot` 通不过（`bun build --compile --aot` 触发类型检查，被剩余 1,737 条语料语义类错误拦下，故 `[build] aot` 默认 false 走 `--compile`）。

## 依赖

Rust **1.97.1**（`rust-toolchain.toml` 钉死，本地与 CI 同一条；1.98+ 不参与）、`oxc = 0.158.0`（1.97 工具链上限）、`bun 1.5.0`（仅 `build` 需要）。

## 开发与发布

```powershell
cargo test --offline           # 单测：SDL 解析 + L4 投影 + JSDoc 类型解析 + 错误侧分级（22 条）
cargo build --offline --bins
```

本仓库**不含任何语料与真实 schema**。测试的 SDL 来源只有两条：
`JSDOC2TS_SCHEMA` 环境变量（指向你自己的 SDL）→ 仓库内的合成夹具
`crates/jsdoc2ts/tests/fixtures/schema.graphql`（CI 与默认都走这条，与任何真实 schema 无关）。

发布：`git tag v0.1.2 && git push origin v0.1.2` 触发 `.github/workflows/release.yml`，
先发 `jsdoc2ts` 再等索引同步发 `cargo-jsdoc2ts`；需要仓库 secret `CARGO_REGISTRY_TOKEN`。
