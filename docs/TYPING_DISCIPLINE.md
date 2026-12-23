# jsdoc2ts 类型纪律（TS 目标，v2.5）

> **定位**：规则书，不是方案。只规定"按什么证据、什么格、什么门槛定型与判定"。
> **来源**：一套内部类型推断规则（R1–R46）的复用与改造；改造过的以 `′` 标记。
> **范围**：目标产物只有 TypeScript。`.js` 迁移期的双轨规则已删除（见文末变更）。

## 0. 前提

1. **`strict: true` 是前置条件**。没有它，隐式 `any` 不报错，整套判定失效。
2. **fail-closed**：推不出就报 `undetermined` 或 `missing_annotation`；唯一的默认值是 R30′ 的**显式 `any`**，且它必须被登记、被计数、只准减少——不存在"猜一个具体类型"的兜底。
3. **只做函数粒度 + 投影粒度**，旁路运行，不修改源码。
4. 基线语料（2026-12-17 的一次快照）：433 个 JS / 75,530 行 / 1,249 函数；JSDoc 2,052 个带类型 `@param`、987 个带类型 `@returns`；投影表 901 struct / 4,316 字段；推断可补注解缺口 178 个槽。

## 1. 三条不变量

1. **强证据优先，弱默认垫底**：弱默认只剩一条——R30′ 的显式 `any`，且它是**债务不是结论**，每出现一次就登记一次、只准清零。
2. **近似可填空、不指控**：投影猜测只填 ⊥ 槽，与真实证据相抵时让位。
3. **同源才可比**：同名路径不等于同一数据源，跨源同名最多作近似。

任何提高召回的实现若破坏其中一条，必须登记并给出基线对比。

### 1.1 逃逸文件的对外契约（2026-12-22 新增）

tsc 清不了零的文件保持 `.js`（`.js + allowJs:true + checkJs:false`）是允许的逃逸，但**逃逸只到文件内部为止，边界上的契约不能一起逃**。

- **硬规则**：凡以 `.js` 交付（未清零）的文件，其**对外 export 函数**必须有完整 JSDoc——每个形参有 `@param {T}`，有返回值的函数有 `@returns {T}`；类型不得是 `any` 或 `*`。
- **只算对外 export**：一个 export 若被本项目任一文件 `import` 过，就是**内部 export/import**（两边都在本仓内，类型由本工具统一投影），**不**纳入本条；没有任何文件 import 它（框架按目录扫描的入口、宿主直接调用的）才算对外。
- **理由**：`.ts` 调用方只能从 JSDoc 取类型。export 函数缺注解，调用点就全落 `any`，`strict` 在边界上形同关闭，债务只是被搬到 `.ts` 侧，而那里看起来是"零错误"。
- **豁免**：`main`（框架入口，契约由框架定）。
- **落点**：`ProblemKind::MissingExportDoc` / `problems.missing_export_doc`，逐 export 函数一条，detail 列出具体缺口槽位。
- **口径**：只算落 `Source::Any` 的槽；有默认值推出的 `Source::Inferred` 暂不算缺口（有类型，只是没写进注释）。
- **实测**：563 个 export 函数中 17 个缺（2026-12-22），全部是单点缺参或缺返回。

## 2. R1–R50 处置

**35 条原样沿用**：R2–R5、R7–R16、R18、R21–R26、R31–R35、R37–R41、R43–R46；R47′–R50′ 为 0.1.3 新增（见 §3.5）。删去所有发射端细节（`Arc<Mutex>`、`Arc<Mutex<T>>`、Rust 错误变体）。

**11 条需改造**（无弃用条目）：

| 规则 | 处置 | 改造点 |
|---|---|---|
| R1 槽类 | 改 | 四类 Param/Ret/Field/Local 之外**新增 `Thrown`**（错误类型槽，见 §3.4） |
| R6 字面量分档 | 改 | TS 只有一个 `number`：整数值/真分数一律 `Num`，`i64⊔f64` 分支消失 |
| R17 内置返回表 | 简 | 标准库交给 `lib.d.ts`；只留 JS 语义项（`JSON.parse→AnyObj`、`Number/parseInt→Num`） |
| **R19 哨兵** | **改（反向）** | 见 §3.1。`Bool ⊔ payload` 产出 `payload \| false`，**不是** `Option` |
| R20 结构合并 | 改 | 保留子集取富者/并集，**删除派生名**（TS 可内联） |
| **R27 联合禁令** | **改** | 见 §3.2。联合合法化，读作"判别/可空/混杂"三分类 |
| R28 null 不作类型 | 改 | 机制留、语义改：`null`/`undefined` 只贡献**可空性**，不参与 join 宽度；渲染保拼写（`T\|null` ≠ `T\|undefined`） |
| R29 入口签名 | 改 | 来源从旧工程的清单文件换成质检配置 `[[entry]]` |
| **R30 弱默认** | **改（只换默认值）** | 见 §3.3。**规则保留**，默认值由 `Option<String>` 换成**显式 `any`** |
| R36 传输族 | 改 | `TRANSPORT_FNS` 常量化 → 配置项 `transport_fns`（语料词汇不是规则） |
| **R42 错误变体** | **改（升级）** | 见 §3.4。`error` 参与推断，但落点是 `ErrorSummary`（`hasMessage` 一位）+ 边界归一化，不 join 成类型 |

**明令不做**：`+`/`!==`/`!=null`/`!x` 不回填；`.length`/`x[i]` 不证明容器；不做变体表/名字修饰；不引入开放 `Json`；局部不建类型要求；不做全字典 typedef 展开；不读配置里的类型。

### 2.1 实现状态总账（2026-12-22 按代码核对）

旧引擎（上一代 JS→Rust 实现）的 ✅ **不等于**新引擎继承。`jsdoc2ts` 是从零写的 Rust + oxc 实现，本节逐条核对。

| 标记 | 含义 |
|---|---|
| ✅ | 实现且语义符合 |
| 🔶 | 半实现（缺的那半见"缺口"列） |
| ❌ | 未实现 |
| ⛔ | 评估后不启用 / 已被替代 |

**一句话结构诊断**：新引擎 = 完整的**格运算**（`ty.rs`，621 行）+ 极薄的**证据采集**（`slots.rs`，只有一个表达式求值器 `Ctx::type_of`）+ 丰富的**发射规则**（`apply.rs`，1841 行）。缺的是中间一层：**槽图**。

| 编号 | 规则 | 旧 | 新 | 代码证据 / 缺口 |
|---|---|---|---|---|
| R1 | 四类槽 + `Thrown` | ✅ | 🔶 | `SlotKind` 已含 `Param`/`Ret`/`Field`/`Local`；产出仍是 `Param`/`Ret`，`Field`/`Local` 以名字环境（`Scope`）形态存在；`Thrown` 由 R42′ 覆盖。形参渲染按 R1′：`@param {T} [x]` → `x?: T`，但形参自带默认值时**不发 `?`**（`?` 与初值共存是 TS1015，默认值本身已使实参可省略） |
| R2 | 等式类（并查集） | ✅ | ❌ | 无并查集、无等式边；`type_of` 是单向求值 |
| R3 | 路径槽 `root.seg[]` | ✅ | 🔶 | `Scope::field` 沿 `@typedef` 落字段，`x[i]` 取数组元素（`static_member`/`computed_member`）；Field 尚未独立成槽出账 |
| R4 | 来源记录 | ✅ | 🔶 | `Source` 只有 jsdoc/inferred/any，不记 `await:`/`literal:*`/`for-of` |
| R5 | 声明与证据分离 | ✅ | ✅ | `Slot.declared` / `Slot.evidence` / `Slot.nullable` 三字段分离；`ty` 由声明优先求解，声明不参与 join |
| R6 | 字面量定型 | ✅ | ✅ | `type_of` 各字面量分支（`slots.rs:106–114`）；单一 `Num`，符合 §3 |
| R7 | 赋值 / 返回边 | ✅ | 🔶 | `return` 有 `ReturnCollector`；`const x = <expr>` 单向注入名字环境；`x = e` 赋值仍无边 |
| R8 | 实参有向候选 | ✅ | ❌ | 无 `param_args` 候选登记 |
| R9 | 调用结果单向注入 | ✅ | ❌ | 无 `flows` |
| R10 | 结构信号 | ✅ | 🔶 | 表达式侧已实现：`- * / % ** << >> >>> \| ^ &` → `Num`（`slots.rs:199–209`）、比较 → `Bool`（`177–187`）；**缺操作数回填**（`x * 2` 不回填 `x`）与 `x === "s"/123` 的字面量信号 |
| R11 | 可空信号 | ✅ | 🔶 | `??` 与 `?.` 都标可空（`ChainExpression` → `Opt`）；`== null` 仍只当 `Bool` |
| R12 | 对象字面量 → 字段（单向） | ✅ | ✅ | `ObjectExpression` 建 `Obj(fields)`（`127–142`） |
| R13 | 迭代绑定 | ✅ | ❌ | 无 `ForOfStatement` |
| R16 | join 格 | ✅ | ✅ | `ty::join`（`ty.rs:80–171`）：⊥ 吸收、可空不双包、`Bool ⊔ payload = payload \| false`（`101`）、具体侧压 `AnyObj`（`104–105`） |
| R17 | struct 维 | ✅ | ✅ | 子集取富者 / 否则字段并（`130–151`）；不注册派生名（§3 已删） |
| R18 | 同形归一 | ✅ | ❌ | 无 canonical 注册表；`Obj` 内联即名 |
| R20 | schema 投影 | 🔶 | 🔶 | 根层全字段展开 ✅、SDL 自定义标量落 `any` ✅；嵌套选择集缺 |
| R21 | host 反向推断 | 🔶 | ❌ | 只有 R50′ 发 `declare function`，无调用点用法反推 |
| R22 | 全局变量定型 | ✅ | ❌ | 顶层 `const` / 导入常量不入图 |
| R23 | 不读配置里的类型 | ✅ | ✅ | `config.rs` 只读定位与词汇（`transport_fns`/`dsl_ctors`/`opaque`） |
| R24 | 动态边界 D7 | ✅ | ❌ | 无边界函数抑制 |
| R25 | 声明是契约不是证据 | ✅ | ✅ | `{*}`/`{any}` 视为无声明（`parse_param_tag` 的 `typed` 已剔除），落 `Source::Any` 进债务 |
| R27 | 点号式声明 | ✅ | ❌ | 无 Field 槽 |
| R28 | `@typedef` 只做匹配 | ✅ | 🔶 | 全量展开成 `_types.d.ts`（3722 行别名），不是 "matched roots only" |
| R29 | 判定类别 | ✅ | 🔶 | 16 类 `ProblemKind` 齐；`undetermined`/`value_conflicts` 未产 |
| R30 | 局部免标注 | ✅ | ⛔ | 被 R30′ 取代（局部无槽） |
| R30′ | 显式 `any` + 债务登记 | — | ✅ | `Source::Any` + `rules::debt_of`（`rules.rs:121–137`） |
| R31 | 缺陷口径与互斥 | ✅ | 🔶 | `decl_covers` 按**类型类别**判声明是否覆盖证据（不比对象形状），超出记 `jsdoc_mismatch`；`value_conflicts` 未产 |
| R32 | 错误模型 | ✅ | ⛔ | 由 R42′ 取代 |
| R33 | 可选链供形状 | ✅ | 🔶 | `ChainExpression` 已解成员路径，尚未把形状回供给根槽 |
| R34 | 动态键的对象性 | ✅ | 🔶 | 数值下标取数组元素；键集封闭/对象键位靠 `widen_keys`（形参）与 `LocalComputedScan`（`const m = call()` 后被索引，按函数体归属判定，内层闭包算数、别的函数不算） |
| R35 | 同源可比 / 近似不指控 | ✅ | ❌ | 无 `data_source_groups`、无 `approx_ev` |
| R36 | `Object.keys(x)` 证明对象性 | ✅ | ❌ | `type_of_call_call` 只认 transport / dsl 构造 / `JSON.parse`（`241–263`） |
| R38 | 联合只允许 `T \| null` | ✅ | 🔶 | `classify_union` 只分类（R27′），非法联合不阻断 |
| R39 | null 只作可空信号 | ✅ | ✅ | `return null` 不入证据、只置 `nullable`；独占时落 ⊥ → R30′ 显式 `any`；`Opt` 由格生成 |
| R41 | 弱字符串唯一默认 | ✅ | ⛔ | 被 R30′ 取代 |
| R42′ | 错误侧四件 | — | ✅ | `error.rs` 655 行：`ErrorSummary` + `@throws` 不相交 + 边界归一 |
| R43 | `JSON.parse` / per-caller 根 | ✅ | 🔶 | ① `JSON.parse → AnyObj` ✅（`256`）；② per-caller 只做"跳过注入"（`apply.rs` 的 `json_parse`/`var_end` 判断），没有"按调用点查询文本反向注入" |
| R44′–R52′、R55′–R57′、R60′ | 0.1.x 发射规则（15 条） | — | ✅ | 逐条见 `CHANGELOG.md` `[Unreleased]`，均有对应单测 |
| R53′ / R54′ | — | — | ⛔ | 评估后不启用 |

**统计**：原始 43 条里 ✅ 6 条、🔶 11 条、❌ 22 条、⛔ 4 条；发射侧 15 条全 ✅。

**两个结论**：

1. **短板不在类型格，也不在发射器，而在槽图。** `Slot` 只有 `ty` 一个字段、`SlotKind` 只有两值、属性访问不入图——R5/R25 的"契约不参与 join"在当前数据结构下**无法表达**。必须先扩 `Slot`（`declared: Option<Ty>` + `evidence: Vec<Ty>`）与 `SlotKind`（加 `Field`/`Local`），R3 路径槽才有落点。这是批 1 的前置。
2. **279 处 `{*}`/`{any}` 变成 `any` 债务，不是推断不够聪明，而是这些标注从未进入推断**：`Source::Jsdoc` 一旦命中就直接定案。R25 实现（`{*}`/`{any}` → `declared = None`）后这些槽自动回到 ⊥ 并接受证据，真正填不上的才落 R30′。

## 3. 四条改造规则

### 3.1 R19′ 值或缺席：`payload | false`

```
join_bool_payload(Bool, P) = Union[P, false]      P ∈ {Obj, Array, AnyObj, Str, Num}
sentinel_idiom(slot) ⟺ 证据里同时有 Bool 与 payload ∧ ¬slot.nullable
                     → ProblemKind::SentinelIdiom（建议改显式判别）
```

`x || false` 的真实类型是 `payload | false`，`false` 是判别值不是缺席。按 Rust 侧读成可空会把 `false` 分支洗成 `null`，正好掩盖 bug。原规则"缺席臂必须 `return null`"在 TS 侧**反转**为"缺席臂必须是 `false` 或 `undefined`"。

### 3.2 R27′ 联合分类

```
classify_union(arms) =
  single          len = 1
  nullable        恰一臂非 nullish，其余全为 null/undefined   → 保拼写
  sentinel        恰两臂且其一是 boolean（payload | false）      → R19′ 值或缺席，与 T|null 同价
  discriminated   全为对象，且有同名字段（kind/type/status/code/ok）类型互异
  incoherent      其余 → ProblemKind::UnionIncoherent，**只判返回位**
```

`boolean | T` 先由 R19′ 处理，不重复进本规则（互斥优先）。参数位的 `string | string[]` 是合法 TS，不进本规则（2026-12-22 收敛）。语料实例 `routes/问卷填写.js:16` 的 `string|Object` → `incoherent`，整改方向是改成判别联合，不是收成单一类型。

### 3.3 R30′ 规则保留，只换默认值为显式 `any`

**R30 没有被取消。** `.ts` 里参数不可能"没有类型"（空着就是 `TS7006`），所以每个 ⊥ 槽**必须**落到一个具体类型上。问题不是"要不要默认值"，而是**默认值选谁**：

| 候选默认 | 后果 | 结论 |
|---|---|---|
| `string`（原 R30） | 假类型，全闸绿灯，body 内按 string 检查，number 实参全部误判 | 禁用 |
| `string \| null` | 每个使用点 `TS18047`，被逼加 `!`/`\|\| ""` | 禁用 |
| `unknown` | 每个使用点 `TS18046`，且 `--aot` 直接 exit 1 | 禁用作默认 |
| **`any`（显式写出）** | 编译通过；body 内不再报错（代价）；**可 grep、可计数、可收敛** | **采用** |

```
R30′  default(⊥) = `any`      必须显式写出，禁止留空
登记：每一处默认 any 自动进入 MISSING_ANNOTATION 清单（位置 + 调用点 + 字段/分支）
门禁：any 总数只准下降（配额），新增即失败
```

**为什么不是白名单例外，而是默认**：`.ts` 下 ⊥ 槽没有"缺省"这一态，只有"被写成什么"。把 `any` 定为默认，等于把"不知道"变成一个**显式、可枚举、可清零的债务项**，而不是伪装成 string 的谎言。代价必须写明：`any` 会顺着 `.` 访问继续传染、关闭下游检查——所以配套"禁止新增"的配额是这条规则的一半。

**具名类型必须落到三类之一，否则不算定型**：JSDoc 里写 `{Order}` 这类名字，工具不能"认得字面就算有类型"——M3 生成 `.ts` 时它要么有 `interface`、要么就是 `any`。判定顺序：

| 顺序 | 命中 | 处理 | 计入 |
|---|---|---|---|
| 1 | 传输层载荷名（`[transport] payload_types`） | `Record<string, any>`，结构本来就不定 | 静默 |
| 2 | 语料自己的 `@typedef`（**跨文件收集**）或 TS 全局内置（`Date`/`Error`/`Partial`/`Route`…） | 保持具名，M3 落成 `interface`/直接用 | 静默 |
| 3 | `[types] opaque` 里的名字 | `Record<string, any>`，M3 生成 interface 后逐项删除 | `opaque_named_type` |
| 4 | SDL 里有同名类型 | 保持具名（投影用） | 静默 |
| 5 | 其余合法标识符 | 保持具名但**未声明** | `unresolved_named_type`（阻断） |
| 6 | 不是合法标识符，且不是已渲染泛型/回调签名（截断的 `{certNo:`、`{a: }`） | `Record<string, any>` | `malformed_jsdoc_type`（阻断） |

第 6 条是**收窄后**的口径（2026-12-22）：`Set<string>` 这类已渲染泛型串、`function(a: T): R` 这类回调签名、`[T]` 前缀数组、`{?T}` 前缀可空都是合法 JSDoc，先由 `parse_jsdoc` 落到 `Ty`，落到这里的只剩真正写坏的类型串。`unknown`/`never`/`object`/`symbol`/`bigint`/`void` 归入第 2 类的 TS 内置名，不再算第 5 类。`@callback name` 与 `@typedef` 同为第 2 类的来源。

第 2 步的跨文件收集是硬要求：`@typedef Extra` 声在 `js/lib_a.js`、却在别的文件被引用，按单文件判会误报未声明。第 5 类才是"语料真问题"——把本地函数名当类型写（`@param {localHelper} arg`）就属这类，整改方向是补 `@typedef` 或改注释。

**收敛靠 R45 清单，不靠门禁**：`requires_annotation` 仍按下式挑出该补的槽，产出 `MISSING_ANNOTATION.md`：

```
requires_annotation(slot) ⟺ slot.role ∈ {Param,Ret} ∧ boundary(slot) ∧ ¬resolved(slot)
boundary(slot) ⟺ is_exported ∨ source ∈ {await:<未解析>, import:<未解析>}
                ∨ (root ∈ projection_roots ∧ path ∉ projection(root))
```

### 3.4 R42′ 错误治理：先归一再定型

**定位修正**：R42 不是"给 `throw` 做类型推断"。TS 没有受检异常，`throw` 的类型推出来无处落地；能落地的只有三件事，按价值排序。

**实测前提**（433 文件，v0.2 工具实测）：`throw` 439 处（非 Error **434**、Error 5）；`catch` 141 处；79 个文件有 `throw`、71 个有 `catch`、38 个两者都有；**41 个文件共 89 处 `throw` 完全没有 `catch`**；可抛函数 184 个，其中 **143 个的抛出没有 `catch` 承接**。结论不变且更强：错误几乎全部"冒泡到边界"，配对表不可行，边界归一化才是唯一抓手。

**a) 边界归一化（唯一必须做的）**

```
boundary(fn) ⟺ 进程入口 ∨ route handler 顶层 try ∨ 被 export 且被跨文件 import
规则：catch 体内读 .message/.code 前必须先归一化
      const err = e instanceof Error ? e : new Error(String(e))
判定：unnormalized_boundary（阻断）
```

成本：71 个含 `catch` 的文件、实测 51 处待归一（每层 `catch` 只报第一处）；收益：439 处 `throw` 的 `message` 一次性恢复，51 处裸读 `.message`/`.code` 的潜在 bug 直接消失，**不必先改那 434 处 `throw`**。

**b) 族降维为一位**

```
ErrorSummary { hasMessage: Bool, families: {business,host,native,other}, uncaught: Bool }
```

- 判定只用 `hasMessage`；`families` 仅供 `@throws` 渲染与迁移分组。
- **不做**：Union join、错误子类树、错误侧 `path_conflict`、跨文件传播。传播域 = 同一顶层 `catch` 的支配域，否则 489 处会全染红成"可抛"。
- `rethrow` 不算族，是传播（不改 `hasMessage`）。

**c) 协议消费点（迁移的唯一真实风险）**

`throw "x"` → `new Error("x")` 有三类**静默**行为变化，编译器一概不管：

| 形态 | 实测 | 变化 |
|---|---|---|
| `typeof e === "string"` | 15 | 恒 false（`unknown` 无法负向收窄，守卫失效） |
| `e === "<字面量>"` / `indexOf`/`includes` | 1 | 恒 false（`e` 已归一为 `Error` 时比较无意义） |
| `String(e)` | 2 | `"x"` → `"Error: x"` |
| 模板插值 `${e}`（**降为警告**） | 45 | 只影响日志文案，确认未被消费即可 |

判定 `error_protocol_compare`：前三行阻断（判定静默失效，实测 18 处），第四行警告（只改文案，实测 45 处）。合计 63 处，是全库错误侧唯一必须人判的部分。

**d) 分级阻断**

`non_error_throw` 保留一类、带 severity：**边界可达 → 阻断**（实测 104 处：`main`/导出函数内 + 41 个无 `catch` 文件里的全部）；**同文件有 `catch` 承接 → 警告**（实测 330 处，随文件重构收敛，不阻塞 CI）。避免 434 项一次性把类型信号淹掉。

**e) 迁移顺序（不可倒）**

1. 边界归一化（38 文件）→ 2. 47 处消费点改写 → 3. 427 处 `throw` 换 `Error`（机械、等价）→ 4. `boundary` 函数补 `@throws`（现状仅 1 处，不追溯补）

倒序执行会把 47 处比较静默改成恒 false，且编译全绿——这是本规则书里唯一"改错了也测不出来"的地方。

#### 原五族分类学（保留为渲染标签）

原 R42 的四变体（`JsError`）是发射端产物，丢弃；分类学保留，但**降级为渲染标签**，不参与判定：

```
business      throw new BizErr(code, msg) / 业务错误类构造      hasMessage = true
host          传输族返回码被判错后抛出（依赖 transport_fns）    hasMessage = true
native        内置错误（TypeError、RangeError…）               hasMessage = true
other         字面量 / 裸对象 / 动态构造                        hasMessage = false
rethrow       catch 后原样 throw e —— 不形成族，是传播
```

槽类 `Thrown` 保留（R1 第五类），但**不顺 sites join**：每个函数只产出一个 `ErrorSummary` 摘要，多站点合并只是位图 `OR`，代价 O(1)，不产生联合类型、不进 `path_conflict`。

**判定**：

| 情况 | 结论 |
|---|---|
| 边界 `catch` 未归一化就读 `.message`/`.code` | `unnormalized_boundary`（阻断） |
| `throw` 非 `Error` 且边界可达 | `non_error_throw` / severity=block（阻断） |
| `throw` 非 `Error` 且同文件封闭 | `non_error_throw` / severity=warn（警告） |
| `typeof` / `===` 字面量 / `String(e)` 依赖字符串错误 | `error_protocol_compare`（阻断） |
| `@throws` 声明与 `ErrorSummary.families` 不相交 | `jsdoc_mismatch` |
| 可达抛出但无 `catch` 承接 | `uncaught` 计数进清单，不阻断 |

语料基线（原体系）：128 个可抛函数，`business` 252 处、`rethrow` 22 处、`other` 27 处、`host` 4 处、`business_err` 2 处。注意这套族统计按"抛出点位"算，与本次按 `throw` 文本统计的 489 存在口径差（前者只算被推断到的可抛函数），取数时不要混用。

### 3.5 R44′ / R45′ 发射形态：不制造调用点误报

两条规则都只管**发射**，不改判定、不改债务账本。它们修的是同一类缺陷：工具给出的类型**否证了语料里合法的用法**，于是 `.ts` 闸门报出的错误其实是工具的错，不是语料的错。

```
R44′  签名未知的可调用值 → `(...args: any[]) => any`
      JSDoc `{Function}` / `{function}` 只有"可调用"这一条信息，参数表是 ⊥。

R45′  函数体既有全形状 `return {...}` 又有空字面量 `return {}` → `Partial<{...}>`
      同一函数的两个 return 站点互相否证时，取两者的公共下界，而不是拿全形状去驳早退分支。

R46′  `@property {T|undefined} k` 与 `@property {T} [k]` → `k?: T`
      语料用 `|undefined` 表达"字段可能缺席"；落成必填的 `k: T | null` 会把每个
      "只构造部分字段"的调用点判成 TS2740，而缺席语义本来就该由 `?` 表达。
R47′  函数体顶层 `const/let NAME = {…非空字面量}` 且该绑定被成员写入（`x.k = …`、
      `x.k++`）或动态索引（`x[e]`）→ 绑定处补 `: Record<string, any>`
      "先占位后填充"是 JS 惯例，而字面量类型只描述构造当时的键（TS7053/TS2339）。
R48′  `let/var x = null` → `: any`；`const x = null` 不动（`const` 的 null 就是 null）
      `let x = null` 被 TS 定成 `null` 后，之后每次赋值都是 TS2322/TS7034/TS7005。
R49′  `catch (e)` → `catch (e: any)`
      JS 的 catch 参数装任意值，TS 却默认 `unknown`（TS18046 全部来自此）。
R50′  「只有 JSDoc、后面没有声明」的 `@function` 桩 → 生成 `_globals.d.ts` 的
      `declare function`（已列在 `[apply] host_globals` 的跳过，避免与 `_host.ts` 重复）
      语料 `js/rust.js` 用注释声明宿主函数，AST 里什么都没有（TS2304）。
R51′  选择集里的指令改写了运行时形状 → 该字段发 `any`，不按 SDL 展开
      `@json_parse`：服务端把 JSON 字符串解析成对象（SDL 写 `String`，代码当对象用）
      `@to_flat`：嵌套键被压成 `a__b`（按嵌套结构发类型，每个取用点都错）
      `@nth(pos: N)`：只取第 N 个元素，发单值而不是 `Array<T>`
R52′  类的构造函数里 `this.x = …` 的字段 → 类体首部补 `x: any;`
      TS 要求实例字段先声明；JS 的"构造函数直接挂字段"是标准写法（TS2339 一整族）。
      字段类型只能给 `any`：赋值证据证明"有字段"，证不出类型。`this.name` 跳过（`Error` 已声明）。
R53′  返回字面量证据裁决声明（**已评估，不启用**，见下）
R54′  调用元数证据裁决形参（**已评估，不启用**，见下）
R60′  `@template T` → `function f<T>(...)`；`T` 由函数自己声明，不进 `_types.d.ts`
      没有泛型通道时，`stringify`/`removeEmpty` 这类"同形状进同形状出"只能写 `any`，
      它们就成了下游 40+ 处 any 的**根**。
R56′  内联对象类型里的 `?` 落到 TS 可选属性（`{a: string, b?: number}` → `b?: number`）
      JSDoc 早就这么写，解析器把 `?` 抹平了；抹平的后果是"可能不给"变成"必须给"。
R57′  `{}` 空字面量（`Obj([])`）与有形状分支 join → 键可选
      `return [{}, {}]` 是校验失败早退的证据，不能拿它反过来把形状判成必填（TS2741）。
      与 R46′（`@property {undefined}` → 可选）同向：都在表达"这些字段可能缺席"。
R55′  `const X = callee(...)` 且 X 被 `x[expr]` 取用、X 无注解、callee 有 `@returns`
     → X 的类型发 `(形状 & Record<string, any>)`
     查找表是"函数返回的对象"而不是模块级字面量（R47′ 对这类写法贡献 0，正是此处补上）。
     只打开**有形状**的类型：数组、多臂联合、`any`/`unknown` 一律不收；
     尾部 `| null` / `| undefined` 摘出来再加括号，避免 `A & Record | null` 的优先级把 null 吃掉。
     语料实测 TS7053 132 → 69，其余错误码逐项不变。
```

**为什么 `() => any` 是错的**：它断言"零参数"。语料 `js/util.js` 的 `verifyFuncTemplate(callback, req)` 把回调参数写成 `{Function}`，真实调用是 `verifyFuncTemplate(verify, req)`，`verify` 有形参——`() => any` 于是把每个回调都判成 `TS2345`。`(...args: any[]) => any` 只声明"可被任意参数调用、返回未知"，与 JSDoc 信息量严格相等。

**为什么早退要 `Partial`**：`getGeoInfo` 这类函数在"接口返回空"时 `return {}`，正常路径返回 7 字段对象。join 后如果发成"7 字段必填"，工具就在用自己的一条分支证据去否证另一条分支证据（`TS2740`）。`Partial<{...}>` 表达的是"这些字段可能缺席"，读取端仍需对每个字段取用前判空——**方向与 R11（可空）一致，不是放宽**。

两条规则的判据都可从单文件 AST 直接得到（`Function` 字面量 / `ObjectExpression` 空 `properties`），无跨文件依赖、无猜测成分，因此不进 `undetermined`、不计入 R30′ 债务。

**R46′ 的判据只有 JSDoc 文本本身**：`@property` 的类型原文里出现 `undefined` 联合臂（或不带类型的 `[k]` 方括号名）。`{string|null}` 仍是必填的 `k: string | null`——`null` 是"有值的空"，`undefined` 才是"没这个键"，两者不合并。语料实测该族误报 TS2740 73 → 22（余 16 处是 `Order` 这类"声明全形状、函数体 `|| {}` 兜底"的真实契约冲突，属语料侧待定）。

**R47′ 的两级作用域**：函数体内的字面量按"同一函数体"配对；程序顶层按"顶层声明 × 全程序使用"配对（模块级常量对每个函数都可见）。语料实测：模块级 `const MAP = {…}` 这种写法不存在（查找表多是 `const m = getMap()` 的调用结果），所以两级作用域当前贡献 0，但语义上更正确。

**R47′/R48′ 为什么不是"放宽"**：JS 里"先 `{}` 占位、再逐字段填"和"`let x = null` 之后再赋值"都是主流写法，tsc 对字面量/`null` 初值给出的窄类型描述的是**构造那一刻**，不是绑定的一生。补 `Record<string, any>` / `any` 只是把"这一刻"改回"这一生"，读端拿到的仍是原字段类型，未引入新的断言。二者判据都在单文件 AST 内（顶层声明 + 同函数体内的写/索引），无跨文件依赖。

**R50′ 的边界**：只为"有 `@function` JSDoc、紧跟其后不是声明"的块发 `declare function`；已有实现（`function`/`const`/`class`…）的块仍由槽类发射，绝不重复声明。生成物落在 `_globals.d.ts`，与 `_host.ts`（运行时注入）分工：前者是"编译期已知的宿主声明"，后者是"运行时真实挂载"。

**R53′/R54′ 为什么评估后不启用**：两条规则同属"证据覆盖声明"——用 `return` 字面量或调用实参个数去软化返回类型/形参。实测都不划算：

- R53′（返回字面量 → 键可选）：语料 `@returns` 绝大多数写的是 typedef 名（`@returns {Promise<Route>}`），typedef 是**跨文件共享**的声明，在单点把注解换成内联形状会牵动所有使用点；局部放松只能覆盖内联形状那一小撮（TS2741 37 → 22），而被放松的被调者又让手写 wrapper 的返回不再兼容（TS2322 41 → 58），净收益 0。
- R54′（实参个数 → 形参可选）：按"全语料最大实参数"定阈值时，`Expected 9 arguments, but got 7` 这类站点的同名函数别处仍给满 9 个，阈值取不到 7，目标错误（TS2554 31）一条没动；反而把别处形参改成可选，函数体内每个使用点新增 `possibly undefined`（TS18048 11 → 38）、函数作为回调传入时新增 TS2345（81 → 113）、带默认值的形参被重复标 `?` 触发 TS1015（4），总数 738 → 805。
- 两条规则的共同问题：软化声明只是把"调用点少传/返回少给"的真缺陷从报错变成静默，而语料里这类站点恰恰是待修的真实契约冲突。**结论：只保留 R55′（打开键位，不改契约、只认下"按字符串键取用"这一事实）。**

## 4. 类型格

```rust
enum Ty {
    Unknown,                     // ⊥
    Str, Num, Bool, Null, Undefined,   // Num 合并原 I64/F64
    Array(Box<Ty>), Opt(Box<Ty>),      // Opt 只表可空
    Obj(ShapeId), AnyObj,              // 结构 / "某个对象"
    Partial(Box<Ty>),                  // R45′：早退空字面量 ⇒ 字段可缺席
    Rec(Box<Ty>),                      // 原 Map<String,T> → Record<string,T>
    Fn(Vec<Ty>, Box<Ty>),              // 原 Callback + 返回类型
    Union(Vec<Ty>), Poly(Vec<Ty>),     // 联合升为一等；多态参数
    Conflict(String),
}
```

| a | b | 结果 |
|---|---|---|
| `T` | `Null`/`Undefined` | `Opt<T>`（绝不双包） |
| `Bool` | payload | `Union[payload, false]` |
| `AnyObj` | `Obj(x)` / `Array(t)` | 各自具体侧 |
| `Obj(x)` | `Obj(y)` | 子集取富者，否则字段并就地内联（R20′） |
| `Union(xs)` | y | y 被某 arm `covers` → 保持，否则 `Conflict` |
| 其余 | | `Conflict` |

`covers`：`AnyObj ⊃ Obj/Array`；`Array<Unknown> ⊃ Array`；`Opt(a) ⊃ a/Null/Undefined`；`Union(xs) ⊃ 任一 arm`；`Unknown` 恒被覆盖（⊥ 不是反证）。求解：并查集 → 真实证据先 join、近似后 join 且冲突即弃 → 调用结果单向注入 ≤8 轮 → 声明不参与 join，只做 `union_covers` 裁决。

## 5. 投影展开器

**输入**：`schema.graphql`（SDL）+ 每个调用点的 `{file, fn, line, root_var, doc_text}` + `transport_fns`。
**输出**：`ProjectionTable { roots: root_var@callsite → ShapeId, shapes: ShapeId → [{name, ty, nullable}], unresolved[] }`，其中 `shapes[id].fields` 是**根变量对象**的字段表（顶层键 = 根字段名或别名）。
`ShapeId = <owner>_<root_var>_<path 用 _ 连接>`，**不沿用 SDL 类型名**。

**流程**：取调用点 → 解析 operation + 第一层选择集 → **形状口径 = 根变量拿到的整个对象**：在 `root_type` 上展开**根层全部字段**（根字段/别名都保留为顶层键，`q: items{…}` → `{ q: Array<{…}> }`）→ 递归展开（`[T!]!→Array(T)`、`T!→去可空`）→ 标量/枚举/深度 8 结束 → 产出表。`fields` 指标 = 一次投影实际访问的字段总数（含嵌套），预算 400 字段/调用点。

**两条发射口径**（都是"别让投影自己制造 TS 错误"）：

- **根层多别名全保留**：`{ q1: f(...), q2: f(...), q3: f(...) }` 在语料里极常见（同一接口三种参数一次取回）。只展开第一个根字段，等于把 `q2`/`q3` 从类型里删掉，每个访问点都报 TS2339。
- **自定义标量落 `any`**：SDL 的 `scalar OrderCode` 在 TS 里没有任何声明，照字面发 `OrderCode` 只会得到 TS2304；它的运行时值是不定结构，按 R30′ 显式 `any`（不登记为债务，触发条件由 schema 决定，不随语料增长）。


**四条切断**（缺一条就退化成误报机器）：
1. **per-caller 根**：形状由该调用点的查询文本决定，按调用点展开，不按函数名缓存。
2. **业务包装不作根**：包装函数的应答由被调方定（否则出 `payDetailResp.status` 型假冲突）。
3. **`${fields}` 动态选择集**：停止下降，不猜。
4. **对象不伪造结构名**：schema 名 ≠ 投影名。

**已知缺口**（显式记录）：嵌套别名（语料 0 例）。已补齐（v10.1）：fragment 定义与 `...Spread` / `... on T {}`、一行式 SDL（`type X { a: String b: Int }`）、`input`/`union` 显式化（不再落兜底分支）、多 operation 文档（匿名选择集与具名 operation 都识别；**多于一个时必须由调用点第二个实参的字面量 operationName 指名**，缺名字就记未解析，不猜第一个）。

### 5.1 投影侧机械修复（null-guard / date-arith，2026-12-22）

`transpile` 在投影阶段**恒做一次运行时等价的插入式改写**，只写进 `out/ts`，**语料 JS 一字不动**。这是"最终产物只有 TS"路线下的默认形态：语料保持原样，缺口由投影补齐，因此不需要在语料里逐点补判空。

| 规则 | 触发条件 | 改写 | 等价性 |
|---|---|---|---|
| `null-guard` | 可空调用结果的绑定，`f` 的 Ret 槽含空值臂（`\| null` 之类），且**首次解引用早于任何容忍证据** | 绑定语句后插 `if (x == null) throw new Error("[f] x 返回空")`；`let x; try` 形态的落点是**整条 try 之后** | null 走到解引用本来必抛 `TypeError`，异常沿同一条链上抛，改动只涉及抛错点与消息 |
| `date-arith` | `-` 两侧都是 `Date`（`new Date(...)`，或作用域内可证为 `Date` 的绑定） | 两侧各补 `.getTime()` | `Date.prototype.valueOf` 返回 `[[DateValue]]`，与 `getTime()` 逐位相同 |

`null-guard` 收两种绑定形态：`const x = await f(...)`（声明处带初值）与 `let x; ...; x = await f(...)`（声明处无初值，从赋值语句取被调者）。

判定是三处精度要求，都不是保守后退，而是把"能证的"证到位：

1. **容忍只看解引用之前**。`x.code` 在 31 行、`x?.data` 在 35 行时，35 行的容忍不能替 31 行的解引用作保——那正是"先解引用后判空"的真缺陷形态。容忍证据按位置比较，不按"有没有出现过"。这一处额外拿到 16 条。
2. **同作用域多次绑定各自判**。同一函数作用域里两个分支各有一个 `const resp`，是两次独立绑定，去重键带语句位置，不能只按名字去重（早先只按 `(scope, name)` 去重，第二个分支被静默跳过）。这一处额外拿到 20 条。
3. **数组不套键位交叉类型**（R34 的 `T & Record<string, any>` 只给非数组、非 `{}`）。

一处判定精度要求：`a.b?.c` 的 `?.` 只容忍 `a.b`，**不**容忍 `a`（取 `a.b` 这一步仍要求 `a` 非空）。把整条链的根都当容忍会漏掉大量真解引用——这一处修正在语料上额外拿到 42 条。

**可追踪**：`transpile` 的报告带 `proj_fix={files, null_guard, date_arith}`；逐条清单落 `out/FIXES.md`（与 `ts/` 同级，不进公仓），可直接对照语料行号审阅。`--write-back` 的含义是"把这些改写**也**写回语料 JS"，默认关闭——默认形态只有产物目录变化。

**验证口径**：同一棵树跑 `pwsh tools/debt.ps1 -Regenerate`，看 `tsc.errors` 与 `out/FIXES.md` 条数是否同步变化；若某条修复没带来错误下降，说明该位置的错误另有根因（契约冲突或投影缺口），不是修复失效。

## 6. 门禁（`.ts` 只有一条命令）

| 命令 | `.ts` 实测（bun 1.5.0，strict） |
|---|---|
| **`bun build --compile --aot`** | **首选**：类型错 exit 1（`TS7006`/`TS18046`/`TS2322`/`TS18047`），作用域 = 入口 + import 图，顺手出产物（70.4 MB） |
| `bun build --compile --check` | 备用：exit 1 且**不产出产物**；报错更友好、失败更早 |
| `bun build --compile`（裸） | **不检查**，类型错照出 161 MB 产物 → **禁用为门禁** |
| `bun build --compile --aot --explain=…` | 慢路径分析，**与标注无关**（类型自洽的代码一律 `Nothing to fix`；类型错的代码到不了这一步）→ **不得作判据** |

`QUALITY_GATE=strict|loose` 用环境变量（不入配置，保证同树同结论）。`strict`：`conflict`/`projection_mismatch`/`union_incoherent` 非空即失败；`missing_annotation` 不阻断（它是清单）。产物要求**零漂移**。

## 7. 落地顺序

**P0（15 条）**：`R2 R5 R8 R9 R11 R15 R16 R19′ R22 R24 R34 R40 R41 R43 R46`
其中 R43（投影对齐）+ R11（可空）+ R15（动态键）+ R19′（哨兵）贡献约 80% bug 收益。**R42′ 紧随其后**（第 16 条）：`throw` 非 `Error` 是零成本、零误报的真 bug，语料已有 27 处候选。

**P1**：其余 31 条，每补一条重跑基线并解释指标变化。

**顺序纪律**：规则引擎（只读出结论）→ codemod（只修引擎证明可修的部分）→ `--compile --aot` 复核。不可倒序，否则 codemod 会把猜测固化进代码。

## 附录：判定类别（16 类）

| `ProblemKind` | 判定 | strict 阻断 |
|---|---|---|
| `conflict` | join 失败 | 是 |
| `value_conflict` | 无声明而证据互斥 | 是 |
| `jsdoc_mismatch` | 声明与证据矛盾（含 `@throws` 与族不相交） | 是 |
| `arg_mismatch` | 实参与形参矛盾 | 是 |
| `union_incoherent` | 无共同判别式且非 nullable | 是 |
| `projection_mismatch` | 用了投影里不存在的字段/类型不符 | 是 |
| `non_error_throw` | `throw` 非 `Error`（severity=block/warn，见 §3.4d） | 分级（block 阻断） |
| `unnormalized_boundary` | 边界 `catch` 未归一化就读 `err` 属性 | 是 |
| `error_protocol_compare` | 依赖"错误是字符串"的 `typeof`/比较/`String(e)`/插值 | 分级（插值=warn） |
| `undetermined` | ⊥ 且不属边界 | 否 |
| `missing_annotation` | 默认 `any` 的槽（R30′ 登记项） | 否（清单） |
| `sentinel_idiom` | `Bool ⊔ payload` 且非 nullable | 否 |
| `polymorphic_param` | 参数在不同调用点收不同型 | 否 |
| `path_conflict` | 跨函数同路径异源异型（**仅数据侧**，错误侧不进） | 否 |
| `opaque_named_type` | 命中 `[types] opaque` 的业务类型，按 `Record<string, any>` | 否（M3 生成 interface 后归零） |
| `malformed_jsdoc_type` | JSDoc 类型串本身写坏（截断、花括号不配对），不是合法类型名 | 是（改注释，不许留 `` |

互斥优先级：带声明的只进 `jsdoc_mismatch`；`Bool⊔payload` 只进 `sentinel_idiom`；默认 `any` 只进 `missing_annotation`；错误侧的多族混杂归 `union_incoherent`，不另立类。

`any` 配额与 `--aot` 互补：`--aot` 管"真类型之间是否自洽"，`missing_annotation` 管"有多少地方还没真类型"。两者都不阻断时才算真实通过。

---

**版本**：v2.2（TS-only，2026-12-20）
**相对 v2.1 的变更（R42 优化）**：
- 定位改为**先归一再定型**：边界归一化（`unnormalized_boundary`）替代"给 `throw` 推类型"，1 处/边界换 489 处 `message` 可用
- 族由"五族 join 成类型"降维为 `ErrorSummary{ hasMessage, families, uncaught }`，判定只用 `hasMessage`；不做 Union join、子类树、跨文件传播、错误侧 `path_conflict`
- `non_error_throw` 改为 severity 分级（边界可达 block / 同文件封闭 warn），避免 427 项一次性淹掉类型信号
- 新增 `error_protocol_compare`：`typeof`(11) / 字面量比较(33) / `String(e)`(3)，共 47，是迁移唯一静默风险
- 判定类别 12 → 14
- 补实测证据：489 `throw` / 140 `catch` / 81 文件有 throw 仅 38 有 catch / 43 文件 123 处 throw 无 catch

**相对 v2 的变更**：
- **R30 恢复为"规则保留、只换默认值"**：`⊥ → 显式 any`（不是删除、不是白名单例外），每处自动登记 `missing_annotation`，配额只准下降
- **R42 恢复并升级**（v2.2 再优化，见上）
- 改造条目 10 → 11（R1 因新增 `Thrown` 槽类转为改造），**无弃用条目**

**相对 v1 的变更**：删除全部 `.js` 迁移期双轨内容（"不标注 + 不进 `checkJs`"档位、JSDoc 擦除实验、`.js` 打包对拍）；补充 `.ts` 实测（`--aot` 对 `.ts` 强制类型检查，v1.3 之前误按 `.js` 结论得出）。

**实测项**（bun 1.5.0，`strict: true`）：`--compile --aot` 对 `.ts` 的 `TS7006`/`TS18046`/`TS2322`/`TS18047` 均 exit 1；`strict:false` 下隐式 any 放过；`--aot` 作用域含 import 图；AOT 产物 70.4 MB vs 普通 161 MB。
**未实测项**：本规则改造后的推断指标（问题数、未定数、误报率）未在新引擎上跑过，文中数字均为原体系基线与静态统计。
