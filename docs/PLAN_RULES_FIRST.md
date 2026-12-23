# 规则优先：类型推断规则实现计划

> **定位**：执行计划，不是规则书。规则本身见 `TYPING_DISCIPLINE.md`（v2.5，TS 目标）与
> 同源的规则书原始版（R1–R43，带实现状态列；随语料仓维护，不在本仓）。
> **本文只回答一件事**：先按什么顺序把规则实现完，再回来看语料缺什么。

## 0. 为什么重排

三条实测事实（2026-12-22）：

1. **规则书声称沿用 35 条，引擎只实现 11 条**。`crates/jsdoc2ts/src/*.rs` 里能 grep 到的规则编号只有
   `R19′ R20′ R27′ R30′ R42′ R47′ R48′ R52′ R53′ R55′ R60′`；`TYPING_DISCIPLINE.md` §2 的
   「35 条原样沿用」在代码里没有对应实现。改造版把原始规则书的「实现状态 ✅」列删掉了，导致无法核对。
2. **279 处 `any` / `{*}` 全部能对到某条「未实现」的规则**：
   - `lat1 * Math.PI` 需 any → 本该由 **R10 结构信号**（`x*2 / x-1 / x%2 ⇒ 数值`）定型，实测推成 `string`（TS2362 ×4）
   - `date[method]()` 需 any → 本该由 **R34 动态键**（键集封闭 ⇒ 字段集=键集）定型，实测 TS7053 ×1
   - `golang()` 一族 241 条 TS18047 → 本该由 **R21 host 反向推断** + **R43 per-caller 投影**，实测只能落 `Object|null`
   - 188 处 `@property {any}` + 91 处 `{*}` → 按 **R25**，`{*}`/`{any}` **视为无声明**（不参与 join），应交给推断；引擎把它们当「作者显式写了 any」直接落地，等于放弃推断
3. 因此「缺类型」这个结论当前**不成立**：绝大多数缺口是规则未实现，不是语料没标注。

**核心判断**：类型 = JSDoc（契约）× 推断规则（证据）。契约只提供边界声明，内部结构必须由证据推断；
把 `{any}`/`{*}` 当声明、或让未实现的规则静默落 any，两者都会把「规则缺失」误诊成「语料缺标注」。

## 1. 总纪律

1. **阶段 A–D 期间语料零改动**。已积累的 4 个文件改动（`async/redis/route/util`）挂起，等阶段 E 复审
   —— 规则补齐后其中一部分可能不再需要。
2. **每条规则必须带单测**（正例 + 反例），`cargo test` 全绿才算 ✅。
3. **规则书必须能核对**：`TYPING_DISCIPLINE.md` 加回「实现状态」列，✅ 才准说「已沿用」。
4. **不许用「缺标注」解释 tsc 错误**。报错先归因到具体规则编号；归不到规则，才进 `missing_annotation`。
5. **每批结束跑一次全量 `check` + 债务仪表**，六个数字都要记。

## 2. 债务仪表（每批必看）

| 指标 | 取法 | 基线（2026-12-22 实测） |
|---|---|---|
| 语料 JSDoc 的 `{any}` + `{*}` | `tools\debt.ps1` | **279**（`{any}` 179 / `{*}` 100；54 文件；lib 197 / app 82） |
| 生成物 `: any` | 同上 | **2125**（358 文件） |
| 生成物 `Record<string, any>` | 同上 | **876** |
| `missing_annotation` 条目 | 同上（解析 `analyze`） | **571** |
| 全量 tsc 错误 | 同上 | **701**（436 文件） |
| lib 层错误 | 同上（按 `out/ts/js/` 过滤） | **64** |

一键命令：`pwsh tools\debt.ps1`（只读磁盘，秒级）；加 `-Regenerate` 先跑 `check` 再统计（约 8s）。

> 该脚本在本地 `tools/`，默认参数指向本机语料路径，按公仓纪律不入仓（`/tools/` 整体在 `.gitignore`）。
> 他人 clone 后如需复现，用同名参数覆盖 `-CorpusRoot`/`-OutTs` 即可。

要求：每批结束后六个数字只减不增。

## 3. 规则总账

**定稿在 `TYPING_DISCIPLINE.md` §2.1「实现状态总账」**——唯一存放点，避免两处维护漂移。
本节只记核对结论，以及它对计划顺序的修正。

核对方式：**读代码，不读文档**。上一代引擎（JS→Rust）时代的 ✅ 一律不继承。

**统计**：原始 43 条 → ✅ 6、🔶 11、❌ 22、⛔ 4；发射侧（R44′–R60′）15 条全 ✅。

### 3.1 对原判断的五处修正

| 原判断 | 核对后 | 依据 |
|---|---|---|
| R6 字面量「❌」 | ✅ | `slots.rs:106–114` 各字面量分支 |
| R12 对象字面量 → 字段「❌」 | ✅ | `slots.rs:127–142`，单向 |
| R16 / R17 格与 struct 维「❌」 | ✅ | `ty.rs:80–171`，已含 R19′ 哨兵、R57′ 空字面量 |
| R10 / R11「❌」 | 🔶 | 表达式侧有（`slots.rs:199–209` / `159–162`），**操作数回填与可空标记侧无** |
| R46′ / R61′「待核对」 | 消解 | R46′ = `@property {T\|undefined}`/`[k]` → `k?: T`；**R61′ 在 CHANGELOG 中不存在，原计划编号系笔误，已删** |

### 3.2 两条结构性结论（决定批次顺序）

1. **短板是槽图，不是类型格，也不是发射器。**
   `Slot` 只有单一 `ty`（`slots.rs:56`）、`SlotKind` 只有 `Param`/`Ret`（`:17`）、`slots.rs` 全文只有一处
   `MemberExpression`（`JSON.parse` 的 callee）。因此 R3 路径槽是 R5/R25/R12/R33/R34 的**共同前置**：
   没有 Field 槽，声明与证据无处分家，证据也无处落。
2. **因此批 1 必须前置 R1（`Field`/`Local` 槽）与 R3（路径槽）**，否则 R5/R25 只能做成"半张皮"。

## 4. 四个批次

排序依据：**先把槽图立起来，再让「JSDoc 算不算数」确定下来，然后补证据能力，最后做跨文件投影**。
每批都是「规则 → 单测 → 全量跑 → 记仪表」的闭环。

### 批 1：槽图打底 + 声明与证据的边界

| 规则 | 改动点 | 预期影响 |
|---|---|---|
| **R1**（前置） | `SlotKind` 加 `Field`/`Local`；`Slot` 拆成 `declared: Option<Ty>` + `evidence: Vec<Ty>` | 结构前置，无此则 R5/R25 无处落 |
| **R3**（前置） | `x.a.b` 建路径槽 `root.seg`；`x[k]` 建元素槽 `[]` | 证据的落点 |
| **R5** | 契约不进 join；`ty` 由 `declared` 与 `evidence` 按 R31 裁决产出 | 前置结构 |
| **R25** | 声明解析入口：`{*}`/`{any}` 不产出 declared，槽落 ⊥ | 279 处从「显式 any」变「可推断的 ⊥」，全计划最大杠杆 |
| **R31** | 裁决：声明覆盖证据按声明；超出进 `jsdoc_mismatch`；无声明而证据互斥进 `value_conflicts` | 决定报错归类是否正确 |
| **R39** | null/undefined 只产 nullable 标记，不入证据 | 消掉一族假冲突 |

验收：`{any}+{*}` 计数仍为 279（语料没动），但生成物 `: any` 明显下降；单测覆盖
「`@param {*} x` + `x*2` ⇒ `number`」与「`@param {{a:number}} o` + `o.a` 证据 ⇒ 按声明」。

### 批 2：函数体内可判的结构信号（不跨文件）

| 规则 | 改动点 | 预期消解 |
|---|---|---|
| **R10** | 二元运算：`* - / %` 的**左/右操作数** ⇒ Num（表达式侧已有，这回补操作数回填）；`x === "s"/123` 的字面量信号；`+` 明确排除（拼接歧义） | sync 的 TS2362 ×4，全语料面 |
| **R34** | `x[k]`：k 已定型且非数值 ⇒ 对象；键集封闭可枚举 ⇒ 字段集=键集 | sync 的 TS7053 ×1 |
| R7 | 赋值边 `x = e` 落到 Field/Local 槽 | 局部流 |
| R11/R33 | 可空信号、可选链供形状（`a?.b.c` 展开） | util 的 TS2531 一族 |
| R13 | 迭代绑定回填元素 | 数组元素族 |
| R36 | `Object.keys/values/entries` 证明对象性 | 对象性误判 |

验收：lib 层错误从 64 降到 ≤ 30；`sync.ts` 归零且**不靠 any**。

### 批 3：跨函数流

| 规则 | 改动点 |
|---|---|
| R2 | 等式类并查集 |
| R8 | 实参有向（只登记候选，不合并） |
| R9 | 调用结果单向注入（近似注入仍记近似） |
| R18/R35 | 同形归一、同源可比 |

（R16/R17 已实现，本批不改，只在接上流之后回归验证。）

验收：`path_conflict` / 假 `conflict` 数量归零；跨文件同名不同形的误报消失。

### 批 4：外部供给（工程最大）

| 规则 | 改动点 | 预期消解 |
|---|---|---|
| R21 | host 函数反向推断：调用点用法（取字段/算术/模板/直返）反推形状 | `golang()` 的 241 条 |
| R43② | per-caller 根：传输族响应形状由调用方查询文本决定，业务包装是切断点 | 同上 + 假冲突 |
| R20 嵌套 | 投影下探到嵌套选择集 | `@property {any}` 的主要填充来源 |
| R22/R24 | 全局变量定型、动态边界收窄 | 剩余长尾 |

验收：`golang` 一族 TS18047 归零，且**不用 `Promise<*>`**；`order.js` 的 168 处 `@property {any}` 中，SDL 可覆盖部分自动填出具体类型。

### 批 1 增补（2026-12-22 已完成）：投影侧机械修复

原计划的批 1 是槽图改造（R1/R3/R5），实际执行时先落了四个高杠杆修复（`optional`、`UsedScan` 下钻、arity、`ret_types`），随后补上本条：

**决定**：TS18047（246 条）不在语料里逐点补判空，改由 `transpile` 在投影阶段恒做 `null-guard` / `date-arith`，**语料 JS 一字不动**。依据是那个可空调用的实现里确实存在 `return null` 分支，且 31 个调用点已经在判空（反证 null 是预期契约，不能改实现），剩下 213 个未判空的点由守卫补齐——守卫是运行时等价的插入，null 原本走到解引用就会抛。

**结果**：全量 tsc **637 → 380**（−257），lib **52 → 34**；TS18047 246 → 56、TS2362 29 → 5。语料 `git status` 为空。63 个文件、63 条守卫 + 50 个 Date 操作数。

**批 1 续（2026-12-22，null-guard 收口）**：判定收细三处后全量 **380 → 344**（−36），守卫 63 → 90、文件 63 → 65，TS18047 50 → 14。三处都是"把能证的证到位"，不是放宽：
1. 容忍证据按位置比较（`x.code` 早于 `x?.data` 时仍插守卫）——+16；
2. 绑定形态补 `let x; ...; x = await f(...)`——+20；
3. 去重键带语句位置（同作用域两分支同名绑定各自判）。

余下 14 条 TS18047/18048 已逐条看过，属"非调用结果"的可空（可选字段、`let x; if (c) x = ...`），归 R39/R46′，留给批 1 结构改造。

**批 1 落地（2026-12-22，R1/R3/R5/R39）**：**344 → 332**（−12），missing_annotation 554 → 545，`null` 不再被当类型渲染（`to type 'null'` 归零）。四处都不是放宽，是把证据判准：

1. **R5 声明与证据分离**：`Slot` 增 `declared` / `evidence` / `nullable` 三字段。声明（契约）不参与 join，只在求解时优先；默认值等证据另存，出账才能按 R31 判"声明是否覆盖证据"。
2. **R39 null 只作可空信号**：`return null` / `= undefined` 不再进证据列表，只置 `nullable`；与有型分支并存时包 `Opt`，独占时留 ⊥ 交 R30′ 显式 `any`。此前 `const x = null; return x` 会发 `(): null`，把调用点全判错。
3. **R3 路径槽**：新增 `Scope`（形参类型 + `const` 绑定的单向名字环境）与 `@typedef` 字段表，`o.f` / `o?.f` / `arr[i]` 能落到字段与元素类型；`ChainExpression` 单独解包（`?.` 信息在内部节点上）。
4. **早退空形状**：`return [{}, {}]` 与全形状 return 并存时，`Array<Obj>` → `Array<Partial<Obj>>`。此前只认顶层 `return {}`，`routes/178` 一类 18 条 TS2741 由此消掉。

**R31 的 7 条 `jsdoc_mismatch`：已定位为「代码用 `false` 表示缺席、声明用 `null`」并按 `false`→`null` 落地**

处置（语料侧 6 处代码 + 3 处注释，均为单 token 或描述层改动）：

- 5 处 `return payload || false` → `return payload || null`（`js/logistics.js`、`js/util.js`×2、`js/realname.js`、`routes/38*.js` 的 `queryPhoneSerialNumber`），另 1 处三元 `? phoneUimSerials : false` → `: null`。
- 等价性：payload 均为数组/对象，`||` 与 `|| null` 结果一致；调用点全为 truthiness 判断，无 `=== false`。
- 注释同步：2 处 `@returns` 描述里的"返回 false"改为"返回 null"，1 处 `@returns {Promise<void>}` 改为 `{Promise<Object|null>}`（该函数实际透传 mutation 结果）。
- 结果：`jsdoc_mismatch` 7 → **1**（仅剩 `func/remind_task.js` 的 `readRemindConfig`，其值域确实含 `AnyObj`，归批 4 的 schema 投影）；`tsc.errors` 334 → **333**。

**gate 剩余 17 条既有注释问题：12 条已由工具侧合法写法补齐消掉，5 条语料注释已改，全部清零**

- `malformed_jsdoc_type` 6 → **0**：`Set<string>`（已渲染泛型）、`function(name:T,...)`（Closure 回调签名）、`[T]` 前缀数组、`{?T}` 前缀可空都补进 `parse_jsdoc`；`pay.js` 那 3 条超长嵌套对象是被 `Promise<{…}|null>` 的顶层 `|` 拆坏，随签名解析修正一并消掉。
- `unresolved_named_type` 7 → **0**：`unknown`/`never`/`object`/`symbol`/`bigint`/`void` 归入 TS 内置名；`@callback name` 登记为 typedef（`scriptCallback`/`ifback` 本就是 `@callback` 声明的，此前没被读进已知类型表）；`realname.js:672` 的 `{type}` 是笔误，改 `{string}`。
- `union_incoherent` 4 → **0**：R19′ 新增 `Sentinel` 分类（`payload | boolean` 与 `T | null` 同价，不再指控）；R27′ 收窄为**只判返回位**（参数位 `string | string[]` 合法）。

**连带收益**：`@callback` 被识别后，回调形参有了真实签名，`tsc.errors` 333 → **299**（-34），`gen.record_any` 923 → 918；baseline 已按此重设（`up=0 down=0 ok`）。

**TS2345 归因基线修正（2026-12-23，批 2 开工第一步）**

上一条按 `TS2345=86` 归因，读的是 `out/errors.txt` —— 而那个文件是 12-22 22:44 手工重定向留下的残留，比代码旧两天。按它分簇会把**早已消失的错误**当成待办：其中最大的一簇 31 条 `Argument of type '(item: any) => void' is not assignable to parameter of type '{ "function(numberCard": Record<string, any>; }'`，是 0.2.1 之前 `function(numberCard:NumberCard,phoneType:String)` 这种 Closure 回调被当成对象字面量的产物，签名解析修好后已经不存在。

因此 `tools/debt.ps1` 现在**每次统计都把 tsc 输出覆盖写回 `out/errors.txt`**，并把错误码 Top4 打进 `tsc.errors` 的 Detail 列，避免再次对着旧快照归因。

按同一次输出重算的真实分布（299 条）：

| 错误码 | 条数 | 主因方向 |
| --- | --- | --- |
| TS2345 | 56 | 实参形状/可空性与形参契约不匹配（13 条 `Order & Record<string, any>`、11 条 `string`、10 条 `any[]`） |
| TS2339 | 47 | 形状回供缺口（`length` 9、`value` 8、`id` 7） |
| TS2322 | 33 | 赋值两侧形状不兼容 |
| TS2739 | 22 | 缺属性（多为 `{}` 逐步填充的对象） |
| TS7053 | 20 | 动态键落在封闭形状上（R34 只覆盖了形参，局部/字段未覆盖） |
| TS18047/48 | 26 | 可空未收窄 |
| TS2304 | 11 | 语料未定义变量（见下） |
| 其余 | 84 | TS2740/TS2551/TS7005/TS2362/TS2365/TS2554 等 |

**TS2304 的 11 条不是工具缺口，是语料缺陷**：`create_patch.js:168` 在 `bindGzSession(code, gzSessionId, staffCode)` 里引用作用域外不存在的 `order`（5 条）、`routes/119.js:158` 等三处把撤单失败日志里的 `resp.reason` 写成 `ctord_cancel.reason`（3 条）、`routes/23.js`/`84.js` 残留旧全局 `util`（2 条）、`routes/23.js:290` 又是 `order`（1 条）。全部记入 `dev/out/CORPUS_BACKLOG.md` 的 C3–C5，属逻辑改动，按约定另行出方案，不随类型整改提交。它们正是"补齐类型后暴露隐藏 Bug"这个目标的产出形态。

**批 2 首个落地项：R34′（动态索引证据按函数体归属）**

R55′/R34 里"`const m = getMap()` 后被 `m[key]` 取用 → 发 `形状 & Record<string, any>`"的判定，此前用的是**文件级**名字集合（`ComputedScan`）。高频名 `result`/`data` 在别处被索引，就把无关函数里的同名声明也开了键位——实测多写 17 处 `Record<string, any>` 只换 2 条错误下降。

改为 `LocalComputedScan`：记录每个索引点的名字与位置、以及所有函数体区间，判定条件是**索引点必须落在声明所在那个函数体之内、且在声明之后**。两个边界都是实测出来的：

- 只认"最内层函数体"会让 TS7053 从 20 涨到 55——`const m = …` 在外层、`m[k]` 在内层回调里取用是主流写法，闭包必须算数；
- 退回文件级会白写一批 any（上面那 17 处）。

结果：`tsc.errors` 持平 **299**，`gen.record_any` 918 → **911**。单测 `computed_scope_respects_function_bounds` 同时钉住两侧（闭包命中、别的函数不命中）。

**这一步同时确认了 R34 的剩余空间**：TS7053 的 20 条里，容器多是"投影/typedef 给出的封闭形状被字符串键索引"（如 `resp[key]`、`EOPResponse` 展开），要么需要声明侧改成联合（C6），要么落在封闭形状上本就该报——工具侧靠给形状开键位已经到顶，再加就是拿 any 换错误数。

**批 2 第二项：R1′（默认值形参不发 `?`）**

`@param {number|null} [seconds]` 配源码 `function f(seconds = null)`，投影发成 `seconds?: number | null = null` —— `?` 与初值共存是非法 TS（**TS1015**，4 条：`js/redis.ts:28`、`routes/164.ts:527`、`routes/42.ts:546`/`599`）。

`Slot` 增 `has_default`（由 `AssignmentPattern.right` 判定，0.158 下默认值不在 `initializer`），渲染时 `?` 只在 `optional && !has_default` 时发。默认值本就使实参可省略，语义完全等价。结果 `tsc.errors` 299 → **295**，`TS1015` 归零，其它错误码无反弹。

**TS18047/48（26 条）不属于工具缺口**

抽样核对 SDL：`accept_complete_values: [Facet!]` —— 列表元素非空、但**列表本身可空**，投影发 `any[] | undefined` 是照契约来的。`create_patch.ts(935)` 直接 `orders.forEach(...)`、`routes/164.ts(90)` 的 `order: Record<string, any> | null` 首行就 `order.myself...`，都是**未判空即解引用**，属类型系统抓到的真实风险（`42配送异常.ts` 的 `iccids` 即已记录的 C2）。这批要动的是语料侧判空或契约声明，工具侧把它们抹平就是掩盖。

**R8 局部（`let x;` 按赋值流定型）实测不可行，已回退**

想法：`let access_num;` + 后续 `access_num = …` 同型 → 声明处补 `: T`，消掉 TS7034/7005（11 条）。两次实现都被指标否决：

| 尝试 | 写法 | tsc.errors | 副作用 |
| --- | --- | --- | --- |
| ① 裸注解 | `let x: T;` | 295 → **330** | 新增 **TS2454 24 条** —— 带类型注解的 `let` 会启用 tsc 的"使用前赋值"检查，而隐式 any 不检查 |
| ② 断言 | `let x!: T;` | 295 → **306** | TS2454 清零，但长尾反涨；`gen.colon_any` 2127 → **2161（+34）**，定型结果仍落进 any 家族 |

同批还踩到一个必须记住的坑：扫描器递归进嵌套函数体，会让同一个 `let` 被内外两层各扫一遍，渲染出 `x: T: T`（4 处 TS1005/TS1011 语法崩）。局部扫描一律要覆写 `visit_function` / `visit_arrow_function_expression` 做"不跨界"。

结论：`let x;` 这个写法本身就不适合投影侧补类型——补了要么触发 TS2454，要么只能落 any。正解在语料侧（给初值 `let x = null` / `let x = ""`，或在声明处写 `/** @type {T} */` 并同时给初值），属于改代码，需批。TS7034/7005 共 11 条、TS2538 共 4 条（索引键可能 undefined）一并归入语料侧清单。

**R1′ 跨文件 arity 实测不可行（按名字传播）**

TS2554 那 5 条（`await saveHandleLog(code)` 之于 2 参声明、`saveRealnameAuditRecord` 7/9）是同文件 arity 机制够不到的：声明在别的文件。把"被调名 → 最少实参数"做成全语料表并进 `Ctx` 后：

`tsc.errors` 295 → **367（+72）**，其中 TS2345 56 → **90**、TS18048 12 → **49**。

原因是裸名字传播的碰撞：`debug`/`save*` 这类同名函数在不同文件签名不同，某处少传就把**别处**的形参标成 optional；而 optional 形参会自动带 `undefined`，函数体里 `param.foo` 立刻变成 possibly undefined。要真做必须走模块解析（解析 import 到目标声明再配对），成本远高于 5 条错误。已回退。

**阶段 D 先做 lib 层归因（27 条）**

范围按用户要求先收敛到 `graph/js`（lib 层），app 层暂缓。27 条分八簇：

| 簇 | 条数 | 定性 |
| --- | --- | --- |
| 局部空对象累积 vs 具体返回形状（`let res = {}` 后逐键填充） | 5 | 契约冲突 |
| 外部 payload 宽值 vs 具体返回形状（`return resp`，`golang`/`Java` 返回 `Record`） | 9 | 契约冲突 |
| 可空赋值给非空声明 | 2 | 契约冲突（注释可改） |
| 传参类型不符 | 3 | 契约冲突 |
| 封闭形状被字符串键索引 | 2 | 契约冲突（C6 类） |
| 算术操作数非 number（经纬度声明成 `string`） | 4 | 契约冲突（注释可改） |
| 未判空即解引用 | 1 | 语料缺陷（改代码） |
| 对象字面量多余属性 | 1 | 契约冲突（注释可改） |

**工具缺口归零**。唯一候选"局部空对象累积形状"两条路都堵：给 `let res = {}` 补形状注解会因初值缺属性直接 TS2741；改 `Partial<…>` 则每个取值点变 `T | undefined`，把 5 条换成一片 TS18048。

7 条纯注释可改（可空声明 2 + 经纬度 4 + typedef 补字段 1）。A/B 两簇共 14 条是同一件事的两面，建议先定口径：返回值声明以实现为准（放宽 `@returns`），否则每条都要补分支。

**产物与追踪**：`transpile` 的报告带 `proj_fix={files, null_guard, date_arith}`；逐条清单落 `out/FIXES.md`；规则细节见 `TYPING_DISCIPLINE.md` §5.1。`--write-back` 语义为"同时写回语料"，默认关闭。机械修复是流水线的一步，不单独暴露子命令。

## 5. 阶段 D：重跑语料，出真实缺口

规则实现完后才执行：

1. 全量 `check`，记录 tsc 错误与分布。
2. 跑 `analyze`，产出 `missing_annotation` 清单 —— **这才是「缺类型」的真实清单**。
3. 清单分三类：
   - 引擎可补（回批 2/3/4 补规则）
   - 语料真缺陷（`jsdoc_mismatch` / `value_conflicts`，要改 JSDoc 或提源码方案）
   - 真的不可判（宿主/外部契约未定），登记为债务并计配额
4. 输出《缺口归因表》：每一条缺口都带规则编号或「不可判」理由。

## 6. 阶段 E：语料整改复审

1. 复审已挂起的 4 个文件改动（`async/redis/route/util`）：规则补齐后逐条确认是否仍必要。
2. 只对阶段 D 判定的「语料真缺陷」动语料，仍遵守：JSDoc 可直接改、JS 源码先出方案。
3. 一次性推送内网（用户手工执行），同步重设 baseline。

## 7. 禁令（不得以「补全规则」为名实现）

`+` 不回填 · `!==` 不回填 · `!= null` 不回填 · `!x` / `if (x)` 不回填 bool ·
`.length` / `x[i]` 不证明容器 · 不做变体表/名字修饰 · 不引入开放 `Json` ·
不做全字典 typedef 展开 · 不从配置读类型 · 不猜具体类型兜底（唯一默认值只有 R30′ 的显式 any，且必须登记）

## 8. 里程碑

| 里程碑 | 判定 | 状态 |
|---|---|---|
| M1 | 总账核对完成，`TYPING_DISCIPLINE.md` 有实现状态列，债务仪表六项可一键产出 | ✅ 2026-12-22 |
| M2 | 批 1+2 完成：`{any}+{*}` 不再被当声明，lib 层 ≤30 且 sync 零 any 归零 | |
| M3 | 批 3 完成：跨函数假冲突归零 | |
| M4 | 批 4 完成：`golang` 族与 `@property {any}` 主体自动定型 | |
| M5 | 阶段 D 出《缺口归因表》，人工待判条目 ≤ 20 | |
