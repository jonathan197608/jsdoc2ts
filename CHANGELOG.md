# Changelog

格式按 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)；版本语义按 [SemVer](https://semver.org/)。
`crates.io` 上的正文以 `README.en.md` 为准，这里只记改动本身。

## [Unreleased]

### Changed

- **R62′：可空性以代码为准，JSDoc 只给形状**。`@param {T|null}` 里的 `|null` 不再被无条件采信：
  体内首处使用就是解引用（`o.a` / `o[k]` / `o()`）说明代码要求非空，渲染时去掉空值臂；体内先判空
  （`if (!o)` / `o == null` / `o?.a`）则原样保留。**只收窄、不放宽**——JSDoc 没写 `null` 时即便体内
  先判空也不补，否则调用点会凭空多出 TS18047（实测 +94）。返回位不做收窄：`return await f()` 的
  null 臂会在证据链上丢，"看着全非空"其实是没观察到，据此收窄会让函数体自己报 TS2322。
  语料 tsc 235 → 234（TS18047 -1），无新增错误。
- **R34′：动态索引改成就地 cast，不再「打开键位」**。形参在函数体里被 `x[expr]` 索引时，旧做法是把
  签名改写成 `T & Record<string, any>`。交叉类型要求两侧同时满足，调用点传 `Order` 或裸 `Record`
  都不可赋——app 层 10 条 TS2345/TS2740 全出自这一个机制（同一族的多个跨模块组装函数）。
  改为在每处 `x[expr]` 就地插 `(x as Record<string, any>)[k]`：签名保持原类型，调用点按真实契约走，
  cast 只落在确实被动态索引的位置，不外推成「这个函数里 x 随便索引」。

### Added

- **`apply.host_values`：值型宿主全局**。`host_globals` 过去一律按函数声明（`var isPreview: (..._args: any[]) => boolean`），
  语料里当布尔值用的全局（`isPreview ? a : b`）因此被 TS 判成「条件恒真」（TS2774）。新增 `host_values`
  列出值型全局：`_host.ts` 里声明成 `var isPreview: boolean`，未注入时用 `Object.defineProperty` 的 getter
  抛错（与函数桩的「未注入即报错」语义一致），不进函数桩。类型按内置表（`isPreview` → `boolean`，其余 `any`）。
  语料 app 层 TS2774 -2，无新增错误。

- **`@property` 扁平路径支持数组层标记 `[]`**。SDL 里 `[Facet!]` 这类列表在扁平路径（`a.b.c`）中表达不了，
  于是某个扁平 typedef 把对应的列表字段写成了对象，代码里合法的 `.length` / `[0]` 全被判成
  TS2339。现在键尾加 `[]` 即标数组：`a[].b` → `a: { b: … }[]`，`tags[]` → `Array<string>`；同一字段在
  多条路径里出现时按位或取"是否数组"，不会互相覆盖。语料侧把 4 个 `_values` 前缀的 24 处路径补上 `[]`。

### Fixed

- **`for (const x of y)` / `...y` 也算解引用**。`y` 为 null 时序列化器要取 `y[Symbol.iterator]`，
  一样抛；原先只把 `y.a` / `y[k]` / `y()` 记作解引用，于是 `const list = await 可空查询(); for (const i of list)`
  这类位置漏插守卫（语料 `routes/42配送异常` TS18047）。`for (x in y)` 在 ES2015 之后对 null 是空循环，
  不标。
- **`Date` 与 `number` 比较补 `.getTime()`**。`Date - Date` 早先已处理，但 `<` / `>` / `<=` / `>=`
  没管：JS 把 `Date` 隐式转时间戳，TS 报 TS2365。只在另一侧确实不是 `Date` 时补，`Date` 判定沿用
  `new Date(...)` 初始化名单，不做范围外推测。语料 tsc 139 → 137。
- **可选链绑定的 null 守卫**。`let x = a?.[k]?.split(",")` 之后 `x[0]` / `x.toString()` 这类解引用，
  链上缺环时抛的是 `TypeError: Cannot read properties of undefined`。原先的守卫只覆盖
  "`@returns` 声明了空值臂的本仓调用结果"，可选链不算，于是这类位置在 `tsc` 里报 TS18048、
  生产里靠 `TypeError` 兜底。现在可选链绑定也进候选：只在"解引用早于任何容忍证据"时插守卫，
  且跳过后被重新赋值的变量（`x = 5` 那类兜底会让守卫凭空抛错）。语料 tsc 144 → 140。
- **两条 return 分支的键集不同，合并成全必填**：`@returns {*}` 走证据推断时，`return {data}` 与
  `return {success, message}` 这类多形态返回被 join 成"键并集 + 全必填"，于是每条分支都撞自己的
  `@returns`（TS2739）。改为各自独有的键标可选 `[k]`，共有键仍必填——这是多形态返回的如实形状。
  实测 `func/user_control` 3 条 TS2739 清零，无新增。
- **`_types.d.ts` 里全可选子字段的嵌套容器不带 `?`**：`@property {string} [taskInfo.total]` 只让叶子可选，
  容器 `taskInfo` 仍渲染成必填，于是外部 HTTP 请求体（`Record<string, any>`）传进来报 TS2741「缺 taskInfo」。
  现在"子字段全可选的容器"本身也渲染成 `taskInfo?: {…}`；有任何必填子字段的容器保持必填。
  实测 4 条 TS2741 清零（`routes/25`、`5`、`6`、`71` 的 `AINotifyParams`），无新增。
- **R34′ 误把原始值的数字索引当成「把形参当 map」**：`routes/100` 的 `code[10] !== '2'`（`code` 是
  `string`）被插成 `(code as Record<string, any>)[10]`，反而造出 TS2352「string 与 Record 无重叠」。
  `string`/`number`/`boolean` 上的数字索引本来就合法（返回对应原始值），cast 条件里排除掉。
  语料 tsc 173 → 172。
- **箭头函数的 JSDoc `@param` 原先被整体忽略**。渲染层对所有箭头形参无差别写 `any`（R30′：类型由调用点
  上下文定型，写死会挡住推断），但这也把作者显式写的 `@param` 一起吃掉：`const f = async (index) => {}`
  上方写了 `@param {string} [index]`，产出仍是 `(index: any)` —— 既丢类型也丢可选性，进而挡住
  「少传实参」的检查。现在：当该箭头函数的**全部**形参都有 JSDoc 声明、且形参表带括号时，按声明渲染
  （含 `?`），并从 `ArrowScan` 的 `any` 列表里摘掉这些位置；条件不满足时维持全 `any`，行为不变。
  语料 tsc 174 → 173（TS2554 −1），`(x: any) =>` 由 11 处降到 10 处。
- **新增 `_compat.d.ts`：补 `lib.es5` 里过窄的全局签名**。`parseInt` / `parseFloat` 的形参在 lib 里
  写的是 `string`，规范第一步却是 `ToString(string)` —— `parseInt(1.5 * 100)`、`parseInt(count)`
  这类写法合法，语料里 4 处因此报 TS2345。生成物根目录多一份 `_compat.d.ts`，用一条放行重载
  （`string | number`）与 lib 签名合并，**只放宽类型，不产生 any，不改任何运行时代码**。
  语料 tsc 180 → 176；`number → string` 实参清零。代价是 `create_order:881` 那处真缺陷
  （`string | undefined` 传 `parseInt`）的错误码由 TS2345 变成 TS2769「No overload matches」，
  条数不变、位置不变，仍算存量。
- **对象字面量里的空值会锁死成 `never[]` / `{}`**：`EmptyInitScan`（R48′）原先只认
  `let x = []` 这类独立声明，`const r = { list: [], info: {} }` 里的字面量逃过一劫，
  之后 `r.list = rows` 就是 TS2322「`any[]` 不能赋给 `never[]`」。现在按 `PropertyKind::Init`
  在同一趟扫描里补 ` as any[]` / ` as Record<string, any>`，位置在属性值末尾，语义不变。
  语料 tsc 187 → 182（TS2322 -4、TS2339 -1）。只动空字面量，非空数组/对象不碰。
- **`Object.entries/values/keys(<any>)` 的元素会被推成 `{}`**：`x` 是 `any` 时 TS 选
  `entries<T>(o: {[s: string]: T})` 这个重载，`any` 让 `T` 退化成 `{}`，于是
  `for (const [k, v] of Object.entries(x)) v.trim()` 报 TS2339「Property 'trim' does not exist on
  type '{}'」。现在对「已判定为 any 型」的实参（形参 `any`/`unknown`/`Record<string, any>`，以及由它们
  索引派生的局部变量）就地 cast 到 `Record<string, any>`，元素回到 `any`。`any` 断言成任何类型都合法，
  不引入 TS2352；已知类型的实参（数组、具名形状）一律不动。语料 TS2339 -5。
- **`?.` 不再冒充"已判空"**：`x?.y` 只对那一处访问容错，不再被记为"x 已容忍 null"的证据。
  早前 `if (resp?.err_msg) … else if (!resp.phone_access)` 里那个 `?.` 把整个 `resp` 判成已判空，
  else 分支上真实的解引用就漏插了 null 守卫（语料 `routes/69` 等）。`?.` 命中时是"值缺失"而非
  "提前退出"，后面的解引用一样会崩；真值判断 / `!x` / `x == null` 才提供保护。语料 null 守卫
  91 → 115，TS18047/18048 26 → 16。
- **R47′ 只对字面量没有的键放宽**：`const r = { delay, isTimeout }` 之后 `r.delay = x` 只是复写已有键，
  字面量形状本就接受；旧实现一律压成 `Record<string, any>`，把已知形状丢掉，让 `return r` 撞上
  `@returns` 里的具体形状（TS2739/TS2740）。改为收集被写入的静态键，只有出现字面量外的键
  （或动态索引）才放宽。语料 TS2739 15 → 8。

## [0.2.2] - 2026-12-23

### Added

- **表达式级 JSDoc cast 投影**：`return /** @type {X} */ (resp)` → `return (resp as unknown as X)`。
  用于「实现返回的是外部接口的裸 `Record`／动态拼装对象，而对外契约是具体形状」这类契约冲突：
  把信任点显式写在代码上，既不用 `any` 兜底，也不放宽 `@returns`。双重断言是必须的 ——
  `.ts` 的 `as T` 带 overlap 检查（`Java` → 具体形状会报 TS2352），JSDoc cast 本身不检查。
  括号匹配跳过字符串、模板串（含 `${}`）与注释。

### Fixed

- **顶层交叉 `A & B` 原样保留**：JSDoc 没有交叉语法，但 R34 打开形参键位后形参就是
  `Order & Record<string, any>`，实参只有断到交叉本身才满足；此前 `&` 被丢弃、只剩后半段，
  且交叉串会被 sanitize 当成非法标识符洗成 `Record<string, any>`。
- **R34 可空形参的交叉不再吞掉 `null`**：`(A | null) & Record<string, any>` 会把 `null`
  交叉成 never，`f(code, null)` 这类原本合法的调用会报 TS2345；现在可空分支留在交叉外层。
- **`Record<K, 'a'|'b'>` 的字面量联合原样保留**（TS7053）。此前 JSDoc 里的字符串字面量类型一律降级成
  `string`，于是 `/** @type {Record<string, 'getFullYear'|'getMonth'>} */` 被投影成
  `Record<string, string>`，`date[method]()`、`map[keyOfUnion]` 这类动态取值退回 TS7053。
  现在值位置出现引号字面量时按原文发泛型串（`Ty::Named`），键白名单写进类型。
  只影响 Record/Object/Map 的值位置，其它位置的旧降级行为保持不变。
- **`?` 形参之后的必填形参也标 `?`**（TS1016）。`f(wxNum?: string, message: string)` 是非法 TS
  （「A required parameter cannot follow an optional parameter」）。语义不变 —— JS 少传就是
  `undefined`，标 `?` 只是把这件事写进类型。
- **构造器不再发返回类型注解**（TS1093）。`constructor(...): undefined {` 是非法语法。只丢 `Ret` 槽，
  形参槽与 `FnReport` 照发 —— 最初写成提前 `return`，整个构造器从 `fns` 里消失、形参注解跟着丢
  （TS7006 ×4），改成条件包裹后归零。
- **JSDoc 回调签名的形参补占位名**（TS7051）。`{function(NumberCard,string)}` 曾渲染成
  `(NumberCard, string) => any`，TS 把 `NumberCard` 读成参数名 → `Parameter has a name but no type`。
  现在发 `(arg0: NumberCard, arg1: string) => any`。
- **R1′：形参带默认值时不发 `?`**。`@param {number|null} [seconds]` 配 `f(seconds = null)` 曾投影成
  `seconds?: number | null = null`，`?` 与初值共存是非法 TS（TS1015，4 处）。`Slot` 增 `has_default`，
  `?` 仅在 `optional && !has_default` 时发；默认值本身已使实参可省略，语义等价。`tsc.errors` 299 → **295**。
- **R34′：动态索引证据按函数体归属判定**（`LocalComputedScan`）。
  `const m = getMap()` 被 `m[key]` 取用时补 `& Record<string, any>` 的判定，此前用**文件级**
  名字集合：`result`、`data` 这类高频名在别处被索引，就把无关函数里的同名声明也开了键位。
  现在按"索引点必须落在声明所在函数体之内、且在声明之后"判定 —— 内层闭包算数（漏认会让
  TS7053 从 20 涨到 55），别的函数不算。实测 `tsc.errors` 持平 299，`gen.record_any` 918 → **911**。

## [0.2.1] - 2026-12-22

### Added

- **JSDoc 合法写法补齐**（此前被误判成 `malformed_jsdoc_type` / `unresolved_named_type`，语料实测把这两类清到 0）：
  - 前缀可空 `{?T}` ≡ `{T|null}`（TS 的 JSDoc 解析同义）；
  - 数组前缀简写 `[T]`（`[{a: string}]`），此前只认 `T[]` 后缀；
  - 回调签名 `function(a: T, b: U): R`，含 Closure 风格的 `name:Type` 形参名（顶层冒号切分）；
  - `@callback name` 登记为 typedef（后随的 `@param`/`@return` 归回调自身，不再当成被说明函数的形参/返回）；
  - 已渲染泛型串（`Set<string>`）不再被判 `malformed`，也不再被 `sanitize` 洗成 `Record<string, any>`；
  - `unknown`/`never`/`object`/`symbol`/`bigint`/`void` 视为 TS 内置名，不再要求 typedef 或 SDL 来源。
- **R19′ 哨兵联合**：`classify_union` 新增 `Sentinel` 分类，`payload | boolean`（`return x || false`）判为"值或缺席"，与 `T | null` 同价，不再报 `union_incoherent`。
- `type_parse` 新增 3 条用例（前缀可空与 `[T]`、带形参名的回调签名、哨兵联合分类）。
- **R27′ 只管返回位**：参数位 `string | string[]` 是合法 TS，不再判 `incoherent`。
- **R5 声明与证据分离**：`Slot` 增 `declared`（JSDoc 契约，不参与 join）/ `evidence`（代码证据）/ `nullable`（R39 可空标记）。`ty` 由声明优先、证据兜底求解。
- **R3 路径槽**：新增名字环境 `Scope`（形参类型 + `const` 绑定的单向注入）与文件级 `@typedef` 字段表；`o.f`、`o?.f`、`arr[i]` 能落到字段与元素类型，`ChainExpression` 单独解包。同时建出 `SlotKind::Field` / `SlotKind::Local` 枚举位（R1）。
- **R39 null 只作可空信号**：`return null` / `return undefined` 不再进证据列表，只置 `nullable`；与有型分支并存时包 `Opt`，独占时落 ⊥ 交 R30′ 显式 `any`。
- 早退空形状 `return [{}, {}]` 与全形状 return 并存时，`Array<Obj>` → `Array<Partial<Obj>>`（此前只认顶层 `return {}`）。
- **R31 出账**：新增 `jsdoc_mismatch`（`decl_covers` 按类型类别判声明是否覆盖证据）。语料实测 7 条，全部是"代码用 `false` 表示缺席、声明用 `null`"（`return false` 哨兵被声明成数组、`@returns {undefined}` 却返布尔），已按 `false` → `null` 收敛到 1 条。箭头函数不判（JSDoc 归属不可靠）。

### Changed

- `null-guard` 判定收细三处，语料实测全量 tsc **380 → 344**（守卫 63 → 90 条），
  TS18047 50 → 14、TS18048 11 → 11（未动）、lib 层同步下降：
  - 容忍证据按**位置**比较：`x.code` 早于 `x?.data` 时仍插守卫（"先解引用后判空"是真缺陷形态），+16；
  - 绑定形态补 `let x; ...; x = await f(...)`，从赋值语句取被调者，+20；
  - 去重键带语句位置：同作用域两个分支各有一个 `const resp` 时分别判定，此前第二个被静默跳过。

## [0.2.0] - 2026-12-22

### Changed（破坏性）

- 子命令收敛为四个：`analyze` / `transpile` / `report` / `baseline`。原 `apply`、`check`、`fix`
  全部并入 **`transpile`**（完整转译流水线：analyze 门禁 → 转译 + 投影侧机械修复 → `bun fmt` →
  `bun x tsc`），单独"只转译不验收"不再作为命令暴露。旧的 `--fix` 开关改为 **`--write-back`**
  （把投影侧的机械修复也写回语料 JS），默认关闭。旧名不再接受，调用时直接报错并提示新名。

### Added

- 投影侧机械修复：`transpile` **恒**在投影阶段做 `null-guard` 与 `date-arith`，
  改写只写进产物目录，**语料 JS 一字不动**。`--write-back` 时额外写回语料。
  `null-guard`：可空调用结果（按 Ret 槽判定）在同一函数作用域内从不判空却直接被 `x.y`/`x[k]`/`x()`
  解引用时，在绑定语句后插 `if (x == null) throw`——null 走到解引用本来必抛 `TypeError`，改动只涉及
  抛错点与消息。两种绑定形态都收：`const x = await f()`，以及 `let x; try { x = await f() } catch {}`
  （后者守卫落在整条 try 之后，否则会被自己的 catch 吞掉）。
  另外修掉一处判定过宽：`a.b?.c` 的 `?.` 只容忍 `a.b`，之前把整条链的根 `a` 也算成"容忍 null"，
  导致大量真解引用被漏掉。
  语料实测 63 文件、63 条守卫 + 50 个操作数，`tsc --strict` **637 → 380**（TS18047 246→56、
  TS2362 29→5），lib 52 → 34。
- 修复清单 `out/FIXES.md`（与 `ts/` 同级，不进公仓）：逐条记 `文件 L行 变量 <- 被调者 → 动作`，
  便于对照语料行号审阅；`transpile` 报告同时给出 `proj_fix={files, null_guard, date_arith}`。

- R34（slots/apply）：形参在**本函数体**内被 `x[expr]` 动态索引时，声明处打开键位
  `T & Record<string, any>`（原形状一字不改）。语料里 `for (const k in order) order[k]`
  是常见写法，`@param {Order}` 却是固定形状，两者冲突就报 TS7053；`Order` 是语料级
  typedef，加索引签名会污染所有使用者，改在这里最窄。证据只来自本函数体（不外推、
  不跨函数），因此是"声明侧纯类型信息"，不动逻辑。TS7053 41 → 24，全量 637 → 627。

- R60′（jsdoc/apply）：支持 `@template T` / `@template T, U` / `@template {Object} T`，
  发成 `function f<T>(obj: T): T`。之前没有泛型通道，`@returns {T}` 只能写成 `any`，
  于是"同形状进同形状出"的工具函数（`TemplateFunc.stringify`、`removeEmpty`）成为下游 any 的根。
  类型参数不会漏进 `_types.d.ts`（不会被当成未声明命名类型落成 `type T = any`）。

- R56′（ty）：内联对象类型里的 `?` 不再被丢掉——`@returns {{result: string, errMsg?: string}}`
  发成 `errMsg?: string` 而不是 `errMsg: string`。语料里 19 处 `@returns` 早就写了 `?:`，
  之前全被解析器抹平，导致每个只构造部分字段的 return 报 TS2741（37 → 23）。
- R57′（ty）：`{}` 空字面量（槽里的 `Obj([])`）与有形状的分支 join 时，键改成可选。
  `return [{}, {}]` 这类"校验失败早退"是"这条分支什么都没给"的证据，不能反过来把
  形状判成必填。语料 TS2741 23 → 5；代价是两条 TS2559（弱类型检查），净 −16（724 → 708）。

- `transpile --write-back` / `fix --write-back`：语义无损的机械化修复，直接改写语料 JS（幂等）。
  两条规则：①`null-guard`——可空调用结果（按函数的 Ret 槽判定，不看 `@function` 标签）
  在作用域内没有任何 `!x`/`x == null`/`x?.`/`x ?`/`x ??` 时，语句后插
  `if (x == null) throw new Error("[callee] x 返回空")`；②`date-arith`——两侧都是 `Date`
  的 `-`，两侧各补 `.getTime()`（`valueOf()` 与 `getTime()` 逐位相同）。
  守卫只在"可空 + 作用域内无任何判空/短路 + 真的被解引用（`x.y`/`x[k]`/`x()`）"时插入——
  三者缺一都跳过，保证 null 路径原本就会抛，插守卫只改错误消息与位置。
  语料实测：51 个文件、43 条守卫 + 50 个操作数，`tsc --strict` 738 → 555
  （TS18047 246→114、TS2362/2363 55→5、TS2345 81→80、TS2322 41→40），
  433 个 JS 全部 `node --check` 通过；TS2739/2741 各 +1 是被收窄后暴露出来的既有契约冲突（归 JSDoc 侧）。

- R55′（apply）：`const X = callee(...)` 且 X 被 `x[expr]` 取用、X 无注解、callee 有 `@returns` 时，
  X 的类型发 `(形状 & Record<string, any>)`。只打开有形状的类型（数组/多臂联合/`any` 不收），
  尾部 `| null`、`| undefined` 摘出来整体加括号（避免优先级吃掉 null）。
  语料 TS7053 132 → 69、总错误 816 → 738，其余错误码逐项不变。

### Fixed

- R47′：函数体顶层"非空对象字面量 + 事后成员写入/动态索引"的绑定，补 `: Record<string, any>`。
  语料 TS7053 210 → 135、TS2339 连带 −43。
- R48′：`let/var x = null` 补 `: any`（`const x = null` 不动）。语料 40 处 `let x = null` 的
  TS7034/TS7005/TS2322 归零。
- R49′：`catch (e)` → `catch (e: any)`。语料 TS18046 56 → 0。
- R50′：只有 `@function` JSDoc、后面没有声明的宿主桩，生成 `_globals.d.ts` 的
  `declare function`（与 `[apply] host_globals` 去重）。语料 TS2304 47 → 11。
- `Set<T>` / `ReadonlySet<T>` 不再按数组发射（`T[]` 丢 `.size`/`.add`/`.has`），改发
  `Set<T>`。
- 槽收集器：`return null` 与"含 `any` 的证据"join 时不再把 `any` 丢掉（此前只剩 `null`，
  TS 在 `if (!resp)` 收窄成 `never`，全站 `Property 'x' does not exist on type 'never'`）。
  语料 13 处 `): Promise<null>` 与 22 条 never 系错误归零。
- R52′：类的构造函数里 `this.x = …` 的字段补类体声明（`x: any;`，`this.name` 跳过）。
  语料 `OrderHistoryError` 一族 TS2339 8 → 0。
  新增用例 `apply.rs::{constructor_assignments_become_class_fields,class_with_declared_field_is_not_duplicated}`。
- R51′ 扩展：`@nth(pos: N)` 也按指令改写（发单值而非 `Array<T>`），语料 TS2339 −7。
  新增用例 `tests/projection.rs::nth_field_is_not_a_list`。
- R47′ 作用域扩展到程序顶层（顶层声明 × 全程序使用）；语料实测贡献 0，属语义修正。
- R51′：选择集指令 `@json_parse` / `@to_flat` 改写了运行时形状，被标注字段改发 `any`
  （此前按 SDL 发 `String`/嵌套结构，语料 TS2339 −10、TS7053 −3）。
  新增用例 `tests/projection.rs::{json_parse_field_becomes_any,to_flat_field_becomes_any}`。
- 新增回归用例：`apply.rs` 内 catch / widen / empty-init / host-stub 七条，
  `tests/type_parse.rs::set_is_not_an_array`。

### Fixed

- R44′：`{Function}` / `{function}` 不再渲成 `() => any`（断言"零参数"，把每个真实回调都判成
  `TS2345`），改为 `(...args: any[]) => any`。语料实测该族误报 60 处归零。
- R45′：函数体内既有全形状 `return {...}` 又有空字面量 `return {}` 时，返回类型发
  `Partial<{...}>`；此前发"全字段必填"，等于用工具自己的一条分支证据否证另一条（`TS2740`）。
  新增 `Ty::Partial`，join 保留 Partial 语义，`covers` 视 `Partial<T>` 覆盖同形 `Obj`。
- 新增回归用例：`tests/type_parse.rs::unknown_signature_function_is_callable`。
- 投影展开器：**根层全部字段都展开**。此前只取第一个根字段，`{ q1: f(), q2: f(), q3: f() }` 形式的
  查询会把 `q2`/`q3` 从形状里删掉，每个访问点报 TS2339（语料实测 TS2339 442 → 423、形状字段 1254 → 1447）。
- 投影展开器：SDL 自定义标量（`scalar OrderCode`）落 `any`，不再发裸类型名（TS2304 −7）。
  新增用例 `tests/projection.rs::{all_root_fields_are_kept,custom_scalar_falls_back_to_any}`。
- R46′：`@property {T|undefined} k` / `@property {T} [k]` 现在发成可选属性 `k?: T`（此前发必填
  `k: T | null`，把每个"只构造部分字段"的对象字面量判成 `TS2740`）。`{T|null}` 仍为必填。
  语料实测该族误报 73 → 22。新增用例 `apply::tests::undefined_union_property_is_optional`。

## [0.1.2] - 2026-12-20

### Added

- `baseline` 子命令 + `[gate] baseline` 门禁：债务基线（每个键只许降，只装债务不装规模，
  `corpus_rev` 不一致只标 `stale` 不判红）。格式契约见 `docs/BASELINE.md`。
- `throws_mismatch`：`@throws` 声明与实测 `ErrorSummary` 的不相交判定。
  声明带 message 而实测无 message → 阻断；声明非 `Error` 而实测 `Error` 形 → 警告。
- schema/查询边角：fragment 定义与 `...Spread` / `... on T {}` 内联、一行式 SDL
  （`type X { a: String b: Int }`）、`input` / `union` 显式化。
- 多 operation 文档：`scan_operations`（顶层 operation 扫描，fragment 整块跳过、`#` 注释当空白）与
  `pick_operation`（单 operation 直接用；多 operation 按调用点第二个实参的字面量 `operationName` 选取，
  缺名字或名字不存在都记未解析样本，不再静默取首个）。
- 测试：`tests/baseline_gate.rs`（库侧基线语义）、`tests/cli.rs`（退出码：缺配置 / 基线缺文件 /
  回归 / `--mode loose` / stale / `--out` / 拼错参数）。

### Changed

- CI 与发布流程都加 `cargo fmt --all -- --check` 与 `cargo clippy --all-targets -- -D warnings`。
- 未识别的命令行参数从「warn 后继续」改为 **exit 2**（fail-close，避免 `--confg` 拼错时静默跑完）。
- `.idea/` 不再被跟踪。

## [0.1.1] - 2026-12-20

### Changed

- 文档与样例的版本号同步；发布流水线在索引同步后重试发布子命令包。
- 仓库历史重建为不含内部标识的干净起点，并恢复 public。

## [0.1.0] - 2026-12-20

### Added

- 首个版本：`jsdoc2ts` 库（三条冻结检查 / L0–L3 槽定型 / R19′·R27′·R30′ 债务账本 / L4 投影 /
  R42′ 错误侧四件）+ `cargo-jsdoc2ts` 子命令（`analyze` / `report` / `apply` / `check` / `build`）。

[Unreleased]: https://github.com/jonathan197608/jsdoc2ts/compare/v0.1.2...HEAD
[0.1.2]: https://github.com/jonathan197608/jsdoc2ts/releases/tag/v0.1.2
[0.1.1]: https://github.com/jonathan197608/jsdoc2ts/releases/tag/v0.1.1
