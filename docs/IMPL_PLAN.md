# jsdoc2ts 实施方案 v10.1

> **命令名已变更（2026-12-22）**：`apply` / `check` / `fix` 统一为 `transpile`（`fix` 不再作为独立子命令，机械修复是流水线里的一步）、`--fix` → `--write-back`。
> 本文是历史设计与实测记录，正文里的旧命令名不再改写，按上表对照即可。

> 规则书：`TYPING_DISCIPLINE.md` v2.4（已定稿）。本文只给结论。
> 规模：新写 ≈4,900 行 / 改造 ≈1,600 行；56.5 人日（含 1.5 人日开工前置）。语料为纯 JS（433 文件），无 `package.json`、无外部依赖、100% 别名 import。
> 进度：**M0/M1/M2/M3 已完成**（433 文件；`analyze` 真实问题 11 处；`apply` 产出 435 个 `.ts`，`bun build` 421 模块 2.46 MB 通过；`tsc` 5,854 → **1,584** 条，全是语料语义类；单测 24 条全绿；全仓单工具链 1.97.1）。v9.8：L4 投影接进 `apply`（273 个调用点）+ `@typedef` 点号键还原嵌套（`TS2339` 2,019 → 449）+ 空对象发 `Record<string, any>`；v9.7：M4 编排落地 + `bun build --compile` 隐含 `--check` 的订正（见 §4）；v9.6：M3 `apply` 落地并记实测（见 §6.1）；v9.5：R42′ 四件落地；v9.4：具名类型三分类落库；v9.3：投影口径定为「根变量整个对象（别名保留）」。

## 0. 决策

| 项 | 结论 |
|---|---|
| oxc | 锁 `=0.158.0`（1.97 工具链上限）；spike 不过则退 `=0.149.0` |
| 发布 | 2 个包：`jsdoc2ts`（库）+ `cargo-jsdoc2ts`（子命令），MIT，0.x 同版本齐发 |
| 内网接入 | `cargo install cargo-jsdoc2ts --locked --version <[tool].version>` |
| 依赖 | 语料无 `package.json`、无 `node_modules`：无 `bun ci`、无 npm 源、无 lock |
| CI | 一条命令：`cargo jsdoc2ts build` |
| formatter | `bun fmt`，只作用于 `out/ts/` |
| 产物 | 可执行二进制 + `MISSING_ANNOTATION.md` + `PROBLEMS.md` |

## 1. oxc

| 版本 | MSRV | 结论 |
|---|---|---|
| 0.149.0（旧工程现值） | 1.96 | 兜底 |
| **0.158.0** | **1.97.0** | **选它** |
| 0.159–0.163 | 1.98.0 | 不可用（镜像 1.97.1） |

features：`oxc_parser` + `oxc_ast_visit` + `oxc_span` + `oxc_allocator`。不用 `transformer` / `minifier` / `codegen` / `semantic` / `isolated_declarations`。

spike（已跑完，结论见 §6）：

```bash
cargo +1.97.1 add 'oxc@=0.158.0' --no-default-features --features ast_visit
# 断言：编译通过；433 个 .js 逐个 oxc_parser 解析，parse fail == 0
```

**0.158 相对 0.149 的破坏点**（已实测，直接影响 `analyze` 的访问器写法）：

| 变化 | 影响 |
|---|---|
| `export … from "m"` 拆出独立节点 `ExportFromDeclaration`（`ExportNamedDeclaration` 不再带 `source`） | 别名 import 统计必须多实现一个 `visit_export_from_declaration`，否则漏掉 re-export 的说明符 |
| `StringLiteral::value` 变 WTF-8 的 `JSStr`，`as_str()` 返回 `Option<&str>` | 所有取字面量的地方要 `.unwrap_or("")`，不能直接当 `&str` |
| `ParserReturn` 字段仍是 `diagnostics`（非 `errors`），另有 `fatal_error` | 判空写 `ret.diagnostics.is_empty()` |

升级触发（满足其一，单独 PR）：语料出现 parse fail；需要 formatter；需要 TS 语法；镜像升 1.98+。升级代价 3–5 人日 + 全语料回归。

## 2. 包与命令

```
jsdoc2ts          库：分析（解析/证据/格/投影/规则→Report）+ 改写（src/rewrite/）+ 报告 + bun 编排
cargo-jsdoc2ts    子命令：analyze / apply / check / build / report
```

```bash
cargo jsdoc2ts analyze --config jsdoc2ts.toml
cargo jsdoc2ts apply   --config jsdoc2ts.toml [--dry-run] [--plan out/plan.json]
cargo jsdoc2ts build   --config jsdoc2ts.toml [--out out/bin/<name>] [--mode loose]
cargo jsdoc2ts report  --config jsdoc2ts.toml [--md docs/]
```

三条硬约束：
1. binary 名必须是 `cargo-jsdoc2ts`。
2. 入口 strip `argv[1] == "jsdoc2ts"`。
3. `build` 只编排，不做类型判断。

| feature | 默认 | 作用 |
|---|---|---|
| `rewrite` | off | 启用 `apply`（EditPlan 应用） |
| `gate-bun` | 库 off / 子命令 on | 允许调 `bun build --compile --aot` |
| `report-md` | on | 渲染两份报告 |

公共 API 禁止出现任何 oxc 类型，跨边界一律 `u32` 偏移 DTO（`Report` / `EditPlan` / `Edit`）。`cargo-jsdoc2ts` 对 `jsdoc2ts` 用 `=x.y.z` 精确依赖。

## 3. 接入

```
<corpus>/
  graph/{js,routes,func}/*.js   # 纯 JS，无 package.json / 无 node_modules / 无 node 内建以外的依赖
  schema.graphql                # 投影来源
  baseline.json                 # 基线
  jsdoc2ts.toml                 # 唯一配置，含 [tool] version
  .corpus-rev                   # 语料同步标记（B 档用）
  out/                          # 产物，.gitignore
```

语料仓不含 Rust 代码、不含 `tools/`、不含 `package.json`。**`tsconfig.json` 与入口 barrel 由工具生成在 `out/` 下**，不要求语料仓提供。

```toml
# jsdoc2ts.toml
[tool]
version = "0.1.2"              # 必须与 CI install 的版本一致

[corpus]
root = "graph"                 # 纯 JS 语料根，相对配置文件所在目录

[[entry]]
path = "routes"                # 入口目录：每个 .js 是一个路由
kind = "route"

[[entry]]
path = "func"                  # 入口目录：每个 .js 是一个函数
kind = "func"

[libs]
roots = ["js"]                 # 库目录：只作类型证据与 import 解析目标

# 别名 → 文件。语料用裸别名 import 时必须逐条列出，否则 `unresolved_import` 直接红。
[alias]
AliasA = "js/lib_a.js"
AliasB = "js/lib_b.js"

[projection]
schema = "schema.graphql"      # 供 L4 投影用的 SDL
roots  = ["js"]

[transport]
transport_fns = ["graphql", "graphqlThrow", "gql", "gql_complete"]
payload_types = ["Graphql", "Golang", "Json"]

# 业务侧自有类型：SDL 里没有、也不是 @typedef，只有 JSDoc 标注在用。
# 先按 Record<string, any> 并通过 opaque_named_type 登记，M3 生成 interface 后逐项删除。
[types]
opaque = []

[gate]
mode = "strict"                # strict | loose
bun  = "bun"
allow_builtin = []             # 默认全禁；豁免写这里（如 "assert"）

[apply]                        # M3 产物落盘
out = "out/ts"                 # 相对配置文件所在目录解析（曾写成 dev/out/ts → 落到 dev/dev/out/ts）
host_globals = ["debug", "uuid", "code", "isPreview"]   # 裸调用、从不 import 的宿主全局
```

兜底（镜像未同步当天）：`cargo install --git <repo> --tag v0.1.2 --locked`。

`build.rs` 只读不写源码：`jsdoc2ts::analyze()` 失败即 `panic!`，默认只报警（`JSDOC2TS_STRICT=1` 才阻断）。改写只能走 `cargo jsdoc2ts apply`。

### 3.1 语料实测（一次真实的 433 文件内网语料，只记形状不记内容）

| 项 | 值 |
|---|---|
| 入口 `routes/` | 344 个 `.js`，无子目录 |
| 入口 `func/` | 73 个 `.js`，无子目录 |
| 库 `js/` | 16 个 `.js` |
| 合计 | **433 个 .js / 80,054 行** |
| SDL | 约 130 KB，37 个类型 |

三条形态事实（决定后续三处修正）：

1. **零相对 import**：全语料 import 说明符都是裸别名，1,144 条全是裸标识符，没有一条 `./x`。
2. **零 `require`**：426 个文件用 `import`，7 个库文件无 import；`mixed_module_syntax` 天然为 0。
3. **入口导出名不统一**：`routes/` 与 `func/` 里既有 `export async function main(...)` 也有 `export async function route(...)`，还有副作用脚本；库文件用 `export { a, b, c }` 具名导出。

### 3.2 由此产生的三处修正

| 修正 | 原方案 | 改为 |
|---|---|---|
| 冻结检查 | `external_import`：非相对即失败 | **`unresolved_import`**：按 `[alias]` 表解析，解析不到才失败（否则 1,144 处误红） |
| 别名解析 | 假定相对 import | **`apply` 把别名改写成相对说明符**（`AliasA` → `../js/lib_a`，无扩展名）；不依赖 tsconfig `paths`，也不依赖 bun 的别名能力 |
| 入口聚合 | `_entry.ts` 直接副作用 import | 每个入口末尾补导出，barrel 注册 `ROUTES` 表；导出名按源码扫描认 |

import 归一的三条规则：

1. **别名展开成相对路径**，深度按源文件所在目录算（`routes/x.js` → `../js/lib_a`，`js/lib_b.js` → `./lib_a`）。
2. **不写扩展名**。`moduleResolution: "bundler"` 与 bun 都按无扩展名解析到 `.ts`，避免"该写 `.js` 还是 `.ts`"的歧义。
3. **改写后 `out/ts` 自包含**：任意机器上 `tsc -p out/ts` 或 `bun build` 都能直接解析，配置文件里不再需要任何别名段。

另一处必须生成的文件：`out/ts/globals.d.ts`。语料里 `debug` 在 **222 个文件**里被直接调用但从未 import（JS 运行时注入），`uuid` 2 处、`eval` 1 处同理，另有 `[runtime_globals]` 的 `code` / `isPreview`。不声明就是 TS2304，且是 222 处一起报。

**P3 实测的补充（方案必须带上）**：`globals.d.ts` 只满足**类型**检查，不产生**运行时绑定**——编译能过，跑起来第一句就是 `ReferenceError: debug is not defined`。所以 ② apply 还要生成 `out/ts/_host.ts`（显式 `export const debug/uuid/…`），并给每个用到这些名字的文件补一行 `import { debug } from "<相对路径>/_host"`。三种注入面分工固定：

| 名字 | 处理 |
|---|---|
| `debug` / `uuid` / `eval` | `_host.ts` 导出 + 用点补 `import`（运行时真实绑定） |
| `code` / `isPreview` | 同上，但由请求上下文注入（`[runtime_globals]`） |
| 其余（DSL 构造器） | 由 `_entry.ts` 的 host 层提供，语料侧不改 |

`globals.d.ts` 仍要留，作用是让 `_host.ts` 之外的漏网名字在 `strict` 下报错，而不是变成隐式 any。

## 4. `build` 编排

| 阶段 | 动作 | 失败即停 |
|---|---|---|
| ① analyze | JS → Report（含三条冻结检查） | `strict` 下 conflict 非空或任一冻结检查命中 |
| ② apply | `.js` → `out/ts/*.ts`（含 import 归一 + `_host`/`_entry`/`_types.d.ts`/`tsconfig.json`） | EditPlan 冲突 |
| ③ format | `bun fmt --no-script --ignore-path <.fmtignore> out/ts` → `bun fmt --check`（最多 3 轮） | `--check` 三轮后仍非 0，或退出码为 2（出错） |
| ④ bundle（= `check`） | `bun build out/ts/_entry.ts --target=bun --outfile out/check.js` | bundle 失败 |
| ⑤ compile（= `build`） | 同上 + `--compile --outfile <bin>`（`[build] aot=true` 时再加 `--aot`） | 产物不存在/0 字节；`aot=true` 时**或**类型检查不干净 |

**v9.9 订正（bun 1.5.0 实测 + 官网文档校准）**

`bun fmt`（<https://bun.com/docs/format>）：

1. **会跳过 `.gitignore` / `.git/info/exclude` 里的文件**。`out/ts` 是纯中间产物、必然被忽略，直接 `bun fmt out/ts` 打印 `Formatted 0 files, 0 unchanged` 就返回 0——看起来成功，其实一个文件没碰。必须 `--ignore-path <空文件>` 把默认忽略表顶掉（该 flag 在 `bun fmt --help --all` 里，Prettier 兼容项）。
2. 还要 `--no-script`：仓库里一旦出现 `package.json` 的 `fmt` 脚本，`bun fmt` 会转去跑那个脚本（文档明写），工具的调用不能被项目配置劫持。
3. **退出码契约只认 `--check`**：`0` 干净、`1` 有文件要格式化、`2` 出错（官网原话）。写模式的退出码不是契约，历史上观测到过 2（`--staged` 场景文档也写 2），所以 ③ 改成「写一轮 → `--check` 一轮」两步。
4. **目录模式单轮不收敛**：一轮写完仍有 3~5 个文件被 `--check` 点名，第二轮写完才 `All 437 files are formatted.`。实现里最多跑 3 轮，实测 `passes=2`。
5. 因此原「spike：连跑两遍产物一致」的判据替换为：**`--check` 在 ≤3 轮内归零**。达不到才降级为提示。

`bun build`（<https://bun.com/docs/bundler/executables>）：

6. **v9.7 的结论是错的**：不是 `--compile` 隐含 `--check`，而是 **`--aot` 隐含 `--check`**。实测同一入口：`--compile` 单独 exit 0 并出二进制（159.6 MB，冷启 208 ms）；`--compile --aot` exit 1，被 1,729 条类型错拦下。`bun build --help` 里 `--check` 的原文是「Nothing is bundled if there are type errors」，`--aot` 标 EXPERIMENTAL 且「Requires `--compile`」。
7. 于是 `[build] aot` 默认改为 **`false`**：`build` 今天就能出真二进制；`aot=true` 是「要 AOT 就先把类型打到 0」的开关。`compile FAIL` 的摘要行按是否 aot 分两种文案。
8. `check`（④，不带 `--compile`）不做类型检查，只验产物能被 bun 完整解析/打包——已通过（421 模块 / 2.46 MB）。原 §4「build 只编排、不做类型判断」仍然成立，只是把类型判断的触发条件从 `--compile` 修正为 `--aot`。

### ① 阶段的三条冻结检查（fail-close）

把"纯 JS、零依赖、统一 ESM"从假设变成可验证的前置条件。全部基于 AST，不用正则：

| 检查 | `ProblemKind` | 判定 | 后果 |
|---|---|---|---|
| Node 内建模块 | `node_builtin_import` | 说明符以 `node:` 开头，或命中内建名单（`fs`/`path`/`crypto`/`os`/`http`/…） | `strict` 失败 |
| 别名解析不到 | `unresolved_import` | 非相对、非内建，且不在 `[alias]` 表内 | `strict` 失败 |
| 模块语法混用 | `mixed_module_syntax` | 同文件（或 import 图内）同时出现 `require(` 与 `import`/`export` | `strict` 失败 |

细则：

1. 动态 `import(<表达式>)` 与 `require(<变量>)` 一律按命中处理——无法静态确认即视为风险。
2. 三条检查在 ② apply **之前**跑，语料一旦越界，第一次 `analyze` 就红，不会等到编译期。
3. 内建名单与豁免（如确有 `assert`）走 `jsdoc2ts.toml` 的 `[gate] allow_builtin = []`，默认空 = 全禁。

无 `package.json` 带来的三条简化：

1. **没有 install 阶段**，也就没有 `bun ci` / `bun.lock` / npm 源。
2. **不生成 `node_modules`**，`--compile` 只解析相对路径，纯离线可跑。
3. **`tsconfig.json` 由工具写**（`strict: true`、`moduleResolution: "bundler"`、`noEmit: true`），不含 `paths`——别名已在 ② 归一为相对路径。

`_entry.ts` 由工具生成：`[[entry]]` 是**目录**，按 corpus 收集到的真实文件展开；导出名用源码扫描认（`main` 优先、其次 `route`、再退第一个），一个导出都没有的副作用脚本不进表；值类型放成 `(...args: any[]) => any`——`--compile` 只接受单一入口。

`bun fmt` 只作用于 `out/ts/`（中间产物），不碰源树。判据（v9.9 校准后）：`--ignore-path` 顶掉 `.gitignore`、`--no-script` 防脚本劫持、`--check` 在 ≤3 轮内归零。达不到才把 ③ 降级为提示（不阻断、不重排），管线其余部分不受影响。

产物位置：`out/ts/`、`out/bin/<name>`、`out/plan.json`、`out/report/`。源树与 `graph/` 全程只读。

## 5. CI

| 组件 | 版本 |
|---|---|
| Rust | 1.97.1 |
| cargo 内网镜像 | 已有 |
| Bun | 1.5.0（预置，断言版本） |
| 目标 | `x86_64` / `aarch64-unknown-linux-musl` |

```
lib-ci（发布侧）
├─ fmt + clippy(-D warnings)
├─ nextest（单测 + golden）
├─ cargo-deny
├─ cargo package --list --allow-dirty
└─ 双架构 musl

corpus-ci（内网）
├─ cargo install cargo-jsdoc2ts --locked --version <[tool].version>
├─ cargo jsdoc2ts build                    # ①analyze ②apply ③format ④check ⑤compile ⑥smoke
├─ 再跑一次 build：out/ 零 diff
└─ artifact：out/bin/<name> + MISSING_ANNOTATION.md + PROBLEMS.md
```

**当前实际**（`.github/workflows/ci.yml`，v10.0）：指令检查 → `cargo fmt --check` → `cargo clippy -D warnings`
→ `cargo test --all-targets` → `cargo build --bins` → CLI 冒烟（缺配置 exit 2）。`release.yml` 的「发布前必须绿」
同样先跑 fmt/clippy/test/build，再打包发布。尚未接入：`nextest`、`cargo-deny`、`cargo package --list` 门禁、双架构 musl。

| 指标 | 基线 | 门禁 |
|---|---|---|
| `conflict` / `value_conflict` / `jsdoc_mismatch` | 0 | 必须 0 |
| `node_builtin_import` | 0 | 必须 0 |
| `unresolved_import` | 0 | 必须 0 |
| `mixed_module_syntax` | 0 | 必须 0 |
| `missing_annotation` | 458 | 只准降 |
| 可补真类型槽 | 178 | 只准降 |
| `non_error_throw` | 123 | 只准降 |
| `error_protocol_compare` | 47 | 只准降，禁新增 |
| `projection_mismatch` | 0 | 必须 0 |

基线存语料仓 `baseline.json`，变大即红。

档位由 `[gate] mode` 决定，命令行只准单向降档（`--mode loose`）：

| 场景 | 档位 | 阻断 |
|---|---|---|
| PR 预演 | 配置 → 可降 loose | 否 |
| main | 配置即 strict | 是 |
| 规则变更 | strict + 基线对比 | 是 |

三条不变量：`apply` 二次 EditPlan 为空；两次 `build`（`--compile`）产物哈希一致；`build` 后 `git status --porcelain graph/ routes/ func/` 为空。`aot=true` 时再要求 `--aot` 也能出二进制。

预算（热）：analyze <30 s、format <5 s、check <40 s、compile <3 min、整条 <4 min。

`corpus-ci` 里已无任何网络依赖（无 npm 源、无 `node_modules`），它需要内网只是因为产物要进内网交付。

## 6. 里程碑

### 开工前置（M0 之前，约 1.5 人日）

四个探针 + 一个契约，任一不过都不进 M1。**四个探针已全部跑通（2026-12-20）**，实测值如下：

| # | 探针 | 通过标准 | 实测结果 |
|---|---|---|---|
| P1 | oxc `=0.158.0` 编译 + 433 文件 parse | 编译通过，parse fail == 0 | ✅ 1.97.1 编译通过（`rust-toolchain.toml` 唯一工具链，1.98.1 已从本机移除）；`files=433 parsed_ok=433 parse_fail=0 fatal=0`，全量 **90 ms** |
| P2 | `bun fmt` 幂等与退出码 | 连跑两遍产物零 diff | ✅ 第二遍 `Formatted 0 files, 7 unchanged`，树哈希一致；`--check` 已格式化 exit 0、有脏文件 exit 1 |
| P3 | 最小端到端：2 lib + 1 route | `bun build --compile --aot` 通过并能跑 | ✅ 正向：bundle 5 modules / check 83 lines / exit 0 / 75.6 MB，行式 JSON 三请求（正常、空 code、未知 route）返回全对；负向：`bad.ts` → `TS2322`+`TS7006`，**exit 1 且不产出二进制** |
| P4 | 三个冻结检查真实值 | 全为 0 | ✅ AST 复核：`specifiers=1144 bare=1144 relative=0 builtin=0 alias_resolved=1144 unresolved=0 require=0 dynamic=0 mixed=0` |

P3 额外证实一件事并已写回 §3.2：**`globals.d.ts` 不足以支撑运行**，必须有 `_host.ts` + 逐文件 import 注入。P1/P2/P3/P4 的探针代码留在 `spike/`，可直接当回归用例。

**契约（已定，细节另案）**：Rust 调 JS 走**子进程 + 行式 JSON**。

```text
stdin : {"route":"91","code":"...","req":{...}}\n
stdout: {"route":"91","ok":true,"result":{...}}\n
```

本文只冻结三条，其余（socket/stdio 选型、并发模型、超时与错误码、`result` 编码）另案设计：

1. 每次调用是子进程，进程内不复用 Rust 侧状态。
2. 一行一请求一行一响应，无长度前缀、无分帧。
3. `ROUTES` 表 key = 文件名 stem（`91.js` → `"91"`）。

| 阶段 | 交付 | 人日 | 状态 |
|---|---|---|---|
| P0 | 上述四个探针 + 契约定稿（已定，细节另案） | 1.5 | ✅ 完成 |
| M0 | 骨架 + 配置解析 + 首发镜像 | 4 | ✅ 完成 |
| M1 | core 分析闭环（L0–L4）+ 报告 | 12 | ✅ 完成（L1–L4 真实问题 11 处） |
| M2 | R42′ 错误层 | 8 | ✅ 完成（`49196b9`） |
| M3 | rewrite + TS 渲染 | 18 | ✅ 完成（M4 → §6.1） |
| M4 | `build` 编排 + 镜像 + 基线断言 + 双架构 | 13 | 编排已落地（`check` 过、`build` 卡在类型检查）；镜像/基线/双架构待做 |
| 合计 | | **56.5** | |

M3 已完成 `apply`，`[gate] mode = "strict"` 已挂 main（存量退 1，R42′ 阻断项为预期）。

### 6.1 M3 `apply` 实测（v9.9 复测：语料重新同步后 431 文件，2026-12-20）

```text
apply:   files=431 annotations=4420 imports=1137 jsdoc_removed=679 typedef_docs_kept=61 entry=415 projected=261 missing_types=4 errors=0
fmt:     passes=2 All 437 files are formatted.
bundle:  exit=0（Bundled 421 modules / 2.46 MB）
build:   compile ok exit=0 → dev/out/app.exe（159.6 MB，冷启 208 ms，裸跑 exit 0）
tsc:     1,737 条（bun build --check 1,729 条，同源）
aot=true → exit 1，被 1,729 条类型错拦下
```

上一轮 433 文件时的基线是 `annotations=4528 / projected=273 / tsc=1584`；语料重新同步后文件数、typedef 覆盖面都变了（`TS18047` 从 248 掉到 2，`TS2339` 从 449 升到 828），所以下面的分布按本轮重算，不与上一轮逐项对比。

`apply` 做五件事，全部是**文本补丁**（按 AST 给的字节偏移插删，不做 AST 重打印——`oxc_codegen` 在本机 registry 只有 0.149，没有 0.158）：

| # | 动作 | 口径 |
|---|---|---|
| ① | 槽位内联注解 | 声明式函数 + 函数表达式 + 对象/类方法，参数与返回按 JSDoc → 类型；`⊥` 渲染成 `any`；`async` 函数返回统一包成 `Promise<T>`（JSDoc 的 `Promise<X>` 在解析时已被剥掉，不包会吃 `TS1064`），`undefined` → `Promise<void>`；传输层函数（`[transport] transport_fns`）的返回**强制 `any`** |
| ② | 箭头形参 | **一律显式 `any`**。规则书说箭头不打债（靠调用点上下文定型），但语料接收者多是 `any`，留空必吃 `TS7006`；无括号单参 `x =>` 必须补成 `(x: any) =>` |
| ③ | import 归一 | 1,144 条别名 import → 相对说明符（无扩展名，公共前缀算相对路径） |
| ④ | JSDoc 清理 + 脚手架 | 内联完的注释块删除 1,049 块；带 `@typedef`/`@property` 的 61 块保留。生成 `_host.ts`（`declare global` + `globalThis` 兜底赋值）、`_entry.ts`（`ROUTES` 注册表）、`_types.d.ts`（typedef → `declare interface`）、`tsconfig.json` |
| ⑤ | **L4 投影发射** | `const resp = await graphql(\`…\`)` 的变量直接写成 SDL 展开出来的形状（286 个调用点里 273 个落地），见下 |

#### ⑤ L4 投影的落地口径

`project::shape_of()` 是投影的唯一实现（`project_call()` 只拿它记统计），apply 复用它：

1. **只注解"干净"的形状**。动态选择集（`${fields}`）、SDL 里查不到的字段（`missing_field`）、空形状一律跳过——宁可留 `any`，也不能把漂移写进注解。
2. **内联上限 600 字符**，超了就跳过（深嵌套读不动，也容易在个别位置翻车）。
3. **传输层返回 `any`**：`graphql()`/`gql()` 的返回类型不写结构，形状只挂在调用点的变量上。否则 `Record<string, any>`（来自 `@returns {Graphql}`）会挡住投影出来的形状，直接吃 `TS2741`。
4. **`@typedef` 的点号键要还原成嵌套**。这是本轮最大的一笔：语料用 `@property {string} profile.name` 记**扁平行**（1,843 条 `TS2339` 全是它），而代码访问是 `user.profile.name`。`_types.d.ts` 现在按 `.` 拆键建树，渲染成
   ```ts
   declare interface User { profile: { name: string; id: string; … }; … }
   ```
   一步把 `TS2339` 从 2,019 打到 449。
5. **空对象字面量发成 `Record<string, any>`**，不是 `{}`：JS 里的 `@param {Object}` 本意是键袋，`{}` 在 TS 里只表示"非空"，赋值/取属性都会报错。

`tsc` 残留 1,737 条的构成（本轮实测）：

| 码 | 条数 | 成因 | 归属 |
|---|---|---|---|
| `TS2339` | 828 | 语料 JSDoc 与代码不一致（typedef 少写字段、`@returns` 过窄） | 语料（真 bug） |
| `TS7053` | 303 | 字面量对象用动态 key 索引（`codesMap[someVar]`），该写 `Record<string, string>` | 语料 |
| `TS2551` | 91 | 拼错字段名（`orderItems` vs `orderItemList` 之类）——真 bug | 语料 |
| `TS2345` | 75 | 实参类型与形参不符 | 语料 |
| `TS2322` | 69 | 赋值两侧类型不兼容 | 语料 |
| `TS2740` | 64 | 数组元素形状不匹配 | 语料 |
| `TS18046` | 57 | `catch (e)` 的 `e` 是 `unknown`，未按 R42′ 归一就取属性 | 语料（R42′ 正指向它） |
| `TS2304` | 49 | 根本没定义也没 import 的名字——真 bug | 语料 |
| `TS2741/2554/2362/2363` | 37+26+26+26 | 缺属性、元数不符、算术操作数非数值 | 语料 |
| 其余 | 332 | `TS7005/2739/18048/7034/2488/2769/18047…` | 语料 |

增量口径：`annotations` 4,420 = 声明式 + 箭头形参 + 空字面量；另有 `projected` 261 条来自 L4。

## 7. 本地开发与验证

分三档。语料无 `package.json`、无外部依赖后，**三档全部可在本地跑**，内网只剩交付。

| 档 | 在哪 | 跑什么 | 前提 |
|---|---|---|---|
| A. 库开发 | 本地机器 | `cargo nextest`、fixture 与 golden（30–50 个脱敏 `.js` 片段） | 无 bun、无语料、无网络 |
| B. 规则回归 | 本地只读语料副本 | `analyze` + `apply --dry-run`，比 `baseline.json` | 手动同步副本（3 MB / 433 文件） |
| C. 端到端 | 本地即可；内网仅交付/publish | `cargo jsdoc2ts build` 出二进制 + smoke | bun 1.5.0；musl 产物需 Linux 或 `--target`；要 AOT 才需要类型清零 |

### 语料同步（B 档的唯一摩擦点）

```powershell
# 从语料仓拉到本地只读副本，只同步输入，不同步产物
robocopy \\<corpus-repo>\graph    D:\corpus\graph    /MIR /XD out node_modules
robocopy \\<corpus-repo>\routes   D:\corpus\routes   /MIR /XD out node_modules
copy \\<corpus-repo>\schema.graphql  D:\corpus\
copy \\<corpus-repo>\baseline.json   D:\corpus\
git -C \\<corpus-repo> rev-parse HEAD > D:\corpus\.corpus-rev
```

规则：

1. **`.corpus-rev` 是必读项**：`analyze` 在报告头打印该 sha；`baseline.json` 里也记一份"产生该基线的 sha"。两者不等时，B 档结论标记为 `stale`，只作参考不作门禁——这是手动同步最容易出的错：拿上个月的副本比这个月的基线。
2. 副本**只读**，`out/` 与 `node_modules` 一律不同步、不生成在副本里（`--plan out/plan.json` 指到别处）。
3. 同步时机：**只在内网语料 commit 后、或里程碑节点**。日常 A 档循环完全不碰副本。

约束与做法：

1. **A 档必须能独立跑**——`analyze` / `apply` 不依赖 bun，这是 `build` 与它们分离的直接收益；否则每次改规则都要连内网。
2. **B 档不能靠内存假设**：`docs/` 里的 178 / 458 / 123 / 47 全部来自一次全量扫描，改规则后必须重跑，故需要一份与内网同 commit 的语料副本；副本只读，`baseline.json` 仍以语料仓为准。核对 `.corpus-rev` 与基线记录 sha 一致，否则结论按 `stale` 处理。
3. **C 档不再受网络限制**：纯 JS 无 `package.json`，`--compile` 只走相对 import 与内建模块，本地 `build` 与 CI 同结果。内网只剩"把二进制发进去"和 musl 目标。
4. **规则 PR 的验收顺序**：A 全绿 → B 基线不升 → C 出二进制。任一档红即不合入。
5. 语料可外带后，B 档在本地即可完成；同步是手动动作，因此**只承认带 `.corpus-rev` 的 B 结论**，避免副本与基线错版。

### 里程碑 × 档位

| 里程碑 | A | B | C | 该里程碑的验收只能由谁给出 |
|---|---|---|---|---|
| M0 | ✓ spike 断言 | ✓ parse fail == 0 | — | A 给"能编"，B 给"能解全部语料"；另需一次内网 `cargo install` 冒烟 |
| M1 | ✓ 规则单测/golden | ✓ | — | 178 / 458 只能由 B 出 |
| M2 | ✓ | ✓ | — | 123 / 47 只能由 B 出 |
| M3 | ✓ fixture 幂等 | ✓ 全语料 apply | ✓ 本地一次 | "能出二进制"由真编译给出（`--compile` 即可，不需要 `--aot`） |
| M4 | — | ✓ 基线断言 | ✓ 全链路 | 二进制 + smoke；内网只做交付 |

结论：**M0–M3 全部在本地收口**（M0 另需一次内网 `cargo install` 冒烟）。B 是唯一需要手动同步的档，只在语料 commit 后或里程碑节点跑，并强制核对 `.corpus-rev`。

## 8. 已定与待办

已定：
1. 镜像同步时延可接受：`[tool] version` 升级单独开 PR，先等镜像收录。
2. formatter 用 `bun fmt`，作用于 `out/ts/`（见 §4 ③）。
3. `out/ts/` 为纯中间产物，不改写源树。
4. `baseline.json` 放语料仓，工具仓只定 schema。
5. 语料可外带，B 档在本地跑；同步手动，以 `.corpus-rev` 对齐版本。
6. 语料无 `package.json`、无外部依赖：取消 `bun ci` / `bun.lock` / npm 源 / `node_modules`；`tsconfig.json` 与 `_entry.ts` 由工具在 `out/` 生成。
7. `bun fmt` 的判据 v9.9 校准为「`--ignore-path` 顶掉 `.gitignore` + `--no-script` + `--check` 在 ≤3 轮内归零」。**已验通过（2 轮），③ 保持阻断。**
8. 语料未使用 Node 内建模块 → 改为 fail-close 检查 `node_builtin_import`（`allow_builtin` 默认空）。
9. 语料统一 ESM → `mixed_module_syntax` fail-close。
10. 语料 100% 用别名 import（无相对路径）→ `apply` 归一为相对说明符（无扩展名），`out/ts` 自包含，不依赖 tsconfig `paths`；检查改为 `unresolved_import`。
11. 入口导出名不统一（`main` / `route`）→ `_entry.ts` 按源码扫描的导出名挑（`main` 优先、其次 `route`、再退第一个），无导出的副作用脚本不进注册表；注册表值类型放成 `(...args: any[]) => any`。
12. `debug`（222 文件）/`uuid`/`eval`/`code`/`isPreview` 是运行时注入 → 生成 `out/ts/_host.ts`（`declare global` 只给类型）+ `_entry.ts` 首行 `import "./_host"`，`_host.ts` 里用 `globalThis as any` 兜底赋值（`globals.d.ts` 只兜类型，不给运行时绑定，见 §3.2）。
13. 调用契约定为**子进程 + 行式 JSON**，`ROUTES` key = 文件名 stem；socket/stdio、并发、超时、`result` 编码另案。
14. M0 骨架已落地：workspace 双 crate（`jsdoc2ts` 库 + `cargo-jsdoc2ts` 子命令），`analyze` 可跑全量语料并产 JSON；三条冻结检查 strict/loose 双向验证通过。
15. 具名类型三分类：`[types] opaque` 命中 → `Record<string, any>` + `opaque_named_type`；非类型名的坏类型串 → `malformed_jsdoc_type`（阻断，逼改注释）；其余合法但未声明 → `unresolved_named_type`（阻断）。语料自己的 `@typedef` 名必须**跨文件**收集，TS 全局内置直接认，`[transport] payload_types` 静默转 `Record<string, any>`。
16. R42′ 门禁按 `Problem.severity` 分级：`non_error_throw` 边界可达（`main`/导出/模块顶层）或整文件无 `catch` → block；同文件有 `catch` 承接 → warn。`error_protocol_compare` 拆两档：`typeof`/字面量比较/`indexOf`/`String(e)` → block，模板插值 `${e}` → warn（只改日志文案）。`Report::has_blocking()` 才是 strict 退 1 的判据。
17. 语料实测（R42′）：`throw` 439（非 Error 434）、`catch` 141、71 文件含 `catch`、41 文件 89 处 `throw` 无 `catch`；可抛函数 184、未承接 143；归一化缺口 51、协议点 63（block 18 / warn 45）、非 Error 抛出 434（block 104 / warn 330）。**strict 门禁现已红，红在 M3 待改的存量上，属预期。**
18. 语料实测：`@typedef` 62 个，几个候选具名类型**全是语料自带的 `@typedef`**，因此 `[types] opaque` 在本地语料上实际为空表——该机制留给"M3 时仍无结构"的类型。
19. `apply` 走**文本补丁**而非 AST 重打印（`oxc_codegen`/`oxc_traverse` 本机 registry 只有 0.149，无 0.158）：按 AST 字节偏移插删，因此 `Slot` 带 `insert_at` + `insert_before`（参数插 pattern 末尾、默认参数插 `AssignmentPattern.left` 之后、rest 插 `argument` 之后、返回插 `body.span.start` 之前）。
20. `async` 函数返回一律包 `Promise<T>`（`undefined` → `Promise<void>`）；箭头形参一律显式 `any`、无括号单参补括号——两条都是为了过 `tsc`，已写进 §6.1。

21. `baseline.json` 断言落地：语义是**每个键只许降**，只装债务（`problems.*` / `errors.*` / `debt.rows` / `projection.unresolved` / `projection.missing_field` / `malformed_jsdoc_type` / `union_incoherent`），不装规模（`files` / `slots` 不入基线，语料增长不判红）。新增键从 0 起算，于是"新加一类检查"必然首次判红——这是有意的，逼一次显式刷新。`corpus_rev` 双方非空且不等时只标 `stale` 不判红（外带同步的常态）。格式见 `docs/BASELINE.md`。
22. `@throws` 与 `ErrorSummary.families` 的不相交判定按"声明 vs 实测"两级：声明带 message（`Error` 子类/业务错误）而函数实测抛的都没有 message → block；声明 `string` 等非 Error 而实测已是 Error 形 → warn；原生 `Error` 与业务类互换不报（误报成本高、修法不同）。

待办（进 M4）：
1. ~~oxc `=0.158.0` 在 1.97.1 上的首次 `cargo build`~~ **已通过**。
2. `_host.ts` 注入形态 **已定死**（`_entry.ts` 首行 import + `globalThis` 兜底）；`--aot` 真二进制实测 **未通**：`bun build --compile --aot` 会触发类型检查，被语料剩余 tsc 残量拦下，故 `[build] aot` 默认 false 走 `--compile`（不做类型检查）。通 AOT 的前提是先清语料，属⑦。
3. ~~L4 投影接进 `apply`~~ **已做**（273/286 调用点，见 §6.1 ⑤）：形状挂在调用点变量上，传输层返回 `any`；`@typedef` 点号键已还原成嵌套。剩余 `TS2339` 449 条是语料 JSDoc 与代码真不一致。
4. `check` / `build` 子命令 **已实现**（不再是 exit 2 占位）；`baseline.json` 断言 **已做**（`baseline` 子命令 + `[gate] baseline`）；双架构镜像 **未做**。
5. ~~`@throws` 与 `ErrorSummary.families` 不相交判定~~ **已做**（见已定 22，语料实测 0 命中——语料只有 1 处 `@throws` 且与抛错一致）。
6. schema/查询边角：fragment 定义与 `...Spread` / `... on T {}` 内联、一行式 SDL（`type X { a: String b: Int }`）、`input`/`union` 显式化、**多 operation 文档**（`scan_operations` / `pick_operation`）**已支持**；循环片段靠 `depth<8` 兜住；未定义片段降级 `dynamic`。多 operation 的选取规则：只有一个就用它，多个则必须由调用点第二个实参的字面量 operationName 指名（GraphQL 语义），缺名字记未解析样本、不猜第一个。
7. 工程门禁：CI 已加 `cargo fmt --all -- --check` 与 `cargo clippy --all-targets -- -D warnings`（本地 clippy 已清零）。

---
变更：v10.1 多 operation 按 operationName 选取（缺名字记未解析）+ 基线/CLI 端到端测试；v10.0 `baseline` 门禁 + `throws_mismatch` + schema 边角（fragment/一行式/input）+ CI 加 fmt/clippy；v9.8 L4 投影发射 + 点号键嵌套 + 空对象 `Record`（`tsc` 3,015 → 1,584）；v9.7 `check`/`build` 编排落地 + `--compile`⇒`--check` 订正 + 解构形参/空字面量两类注释修正；v9.6 M3 `apply` 落地 + §6.1 实测（文本补丁路线、入口目录展开、载荷洗成 `Record<string, any>`、`tsc` 残留按类归因）；v9.5 R42′ 四件；v9.4 具名类型三分类 + `[types] opaque`；v9.3 投影口径；v9.2 回填 P0 四探针实测 + `_host.ts` 注入订正 + 0.158 破坏点 + M0 骨架落地；v9.1 开工前置 + 子进程契约；v9 结论化；v8 import 自动归一；v7 语料路径与别名实测；v6 三条冻结检查 fail-close；v5 语料无依赖；v4 结论化；v3 单路径 `cargo install` + 2 包；v2 cargo 子命令 + bun 编排；v1 subtree/vendor + 48 人日。
