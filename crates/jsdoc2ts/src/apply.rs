//! M3 apply：把「JSDoc + JS」内联改写成 TS，输出到 `out/ts/`（纯中间产物，不改语料源树）。
//!
//! 做法是**文本补丁**而不是 AST 重打印：按 AST 给出的字节偏移，在原文上插入/删除片段。
//! 好处是原格式、注释、字符串全部原样保留，改动可逐条 review；整形交给 `bun fmt`。
//!
//! 四件事：
//! 1. 声明式函数的 param/ret 槽 → 内联类型注解（⊥ 写显式 `any`，R30′）
//! 2. 别名 import → 相对说明符（无扩展名，`out/ts` 自包含，不依赖 tsconfig `paths`）
//! 3. 已内联的 JSDoc 块删除（含 `@typedef`/`@property` 的块保留，留给 interface 生成）
//! 4. 生成 `_host.ts` / `_entry.ts` / `tsconfig.json`

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use oxc_allocator::Allocator;
use oxc_ast::ast::*;
use oxc_ast_visit::{walk, Visit};
use oxc_span::{GetSpan, SourceType};
use oxc_syntax::scope::ScopeFlags;

use crate::config::{Apply, Config};
use crate::corpus;
use crate::jsdoc;
use crate::slots;
use crate::slots::{SlotKind, Source};

#[derive(Debug, Default)]
pub struct ApplyReport {
    pub files: usize,
    pub annotations: usize,
    pub imports: usize,
    pub docs_removed: usize,
    pub entry_files: usize,
    pub kept_typedef_docs: usize,
    /// 引用了但语料/内置都没有的具名类型（`_types.d.ts` 里先按 any 落地）
    pub missing_types: Vec<String>,
    /// L4 投影给调用点变量写上的载荷形状
    pub projected: usize,
    /// 自动补了 `import "./_host"` 的文件数
    pub host_imports: usize,
    /// `--write-back` 写回语料的文件数 / 插入的守卫数 / Date 相移数
    pub fix_files: usize,
    pub fixed_null_guard: usize,
    pub fixed_date_arith: usize,
    /// 只体现在 `out/ts` 的机械修复（语料 JS 一字不动）
    pub projected_fix_files: usize,
    pub projected_null_guard: usize,
    pub projected_date_arith: usize,
    /// 逐条机械修复清单（`rel: L12 ...`），落进 `out/FIXES.md`
    pub fix_items: Vec<String>,
    pub errors: Vec<String>,
}

impl ApplyReport {
    pub fn line(&self) -> String {
        let fix = if self.fix_files > 0 {
            format!(
                " fix={{files={} null_guard={} date_arith={}}}",
                self.fix_files, self.fixed_null_guard, self.fixed_date_arith
            )
        } else {
            String::new()
        };
        let pf = if self.projected_fix_files > 0 {
            format!(
                " proj_fix={{files={} null_guard={} date_arith={}}}",
                self.projected_fix_files, self.projected_null_guard, self.projected_date_arith
            )
        } else {
            String::new()
        };
        let fix = format!("{fix}{pf}");
        format!(
            "apply: files={} annotations={} imports={} jsdoc_removed={} typedef_docs_kept={} entry={} projected={} host_imports={} missing_types={} errors={}{fix}",
            self.files,
            self.annotations,
            self.imports,
            self.docs_removed,
            self.kept_typedef_docs,
            self.entry_files,
            self.projected,
            self.host_imports,
            self.missing_types.len(),
            self.errors.len()
        )
    }
}

/// 一条文本编辑：`at` 处插入 `text`，或删除 `[start, end)`。
pub(crate) struct Edit {
    pub(crate) start: u32,
    pub(crate) end: u32,
    pub(crate) text: String,
}

/// 应用编辑（按起点逆序，避免偏移漂移）。
pub(crate) fn apply_edits(src: &str, mut edits: Vec<Edit>) -> String {
    edits.sort_by(|a, b| b.start.cmp(&a.start).then(b.end.cmp(&a.end)));
    let mut out = src.to_string();
    for e in edits {
        let s = (e.start as usize).min(out.len());
        let t = (e.end as usize).min(out.len());
        out.replace_range(s..t.max(s), &e.text);
    }
    out
}

/// 单文件改写：输入原文 + 该文件的槽报告，输出 `.ts` 文本。
#[allow(clippy::too_many_arguments)]
pub fn render(
    rel: &str,
    src: &str,
    fns: &[slots::FnReport],
    alias: &BTreeMap<String, String>,
    typedefs: &std::collections::BTreeSet<String>,
    opaque: &std::collections::BTreeSet<String>,
    transport: &std::collections::BTreeSet<String>,
    ret_types: &BTreeMap<String, String>,
    schema: Option<&crate::schema::Schema>,
) -> (String, usize, usize, usize, usize, usize) {
    let mut edits: Vec<Edit> = Vec::new();
    let mut annotations = 0usize;
    // AST 提前解析：① 里的「被动态索引的形参」与 ② 的各扫描都要用
    let alloc = Allocator::default();
    let st = SourceType::from_path(Path::new(rel)).unwrap_or_default();
    let ret = oxc_parser::Parser::new(&alloc, src, st).parse();
    let mut computed_scopes = LocalComputedScan::default();
    computed_scopes.visit_program(&ret.program);

    // ① 类型注解：声明式函数写 JSDoc/推断出来的类型；箭头形参默认一律 `any`
    //    （R30′ 不给箭头记债，但 `.ts` 里留空会吃 TS7006，所以必须显式写出来）——
    //    例外：JSDoc 把这个箭头函数的**全部**形参都声明了、且形参表带括号，就按声明渲染，
    //    并把这几处位置从下面 ArrowScan 的 `any` 列表里摘掉（否则同一位置会插两次注解）。
    let mut arrow_skip: std::collections::BTreeSet<u32> = std::collections::BTreeSet::new();
    for f in fns {
        let arrow_typed = f.kind == "arrow"
            && src.as_bytes().get(f.params_at as usize).copied() == Some(b'(')
            && f.slots.iter().any(|s| s.kind == SlotKind::Param)
            && f.slots
                .iter()
                .filter(|s| s.kind == SlotKind::Param)
                .all(|s| s.source == Source::Jsdoc);
        if f.kind == "arrow" && !arrow_typed {
            continue;
        }
        // R1″：`?` 一旦出现，其后无默认值的形参也必须标 `?`（TS1016：
        // 「A required parameter cannot follow an optional parameter」）。
        // 语义不变——JS 少传就是 undefined，标 `?` 只是把这件事写进类型。
        let mut q_seen = false;
        for s in &f.slots {
            if s.insert_at == 0 {
                continue;
            }
            if f.kind == "arrow" && s.kind != SlotKind::Param {
                continue;
            }
            let ty_ty = sanitize(&s.ty, typedefs, opaque);
            let mut ty = ty_ty.render();
            // R34：形参在本函数体内被 `x[expr]` 动态索引过 → 打开键位。
            // 断言只加在**声明**上（纯类型信息，不动逻辑），原形状一字不改地保留在交叉里。
            // R34′：形参声明不再「打开键位」。`Order & Record<string, any>` 要求两侧同时满足，
            // 调用点传 `Order` 或裸 `Record` 都报 TS2345（app 层 10 条同源）。改为在体内每个
            // `x[k]` 就地 cast：签名保持原类型，索引照旧放行；cast 只落在确实被动态索引的那几处，
            // 不外推成「这个函数里 x 随便索引」。
            if s.kind == SlotKind::Param
                && !s.index_spans.is_empty()
                && ty != "any"
                && ty != "unknown"
                && ty != "{}"
                && !ty.contains("Record<string, any>")
                // 数组本来就能被索引（数字键），cast 到 Record 反而把元素类型擦掉
                && !ty.starts_with('[')
                && !ty.starts_with("Array<")
                && !ty.ends_with("[]")
                // 原始值同样能按数字索引：`code[10]` 在 string 上返回 string，是合法用法。
                // 插成 `(code as Record<string, any>)[10]` 反而造 TS2352（string 与 Record 无重叠）。
                && ty != "string"
                && ty != "number"
                && ty != "boolean"
            {
                for sp in &s.index_spans {
                    edits.push(Edit {
                        start: sp.start,
                        end: sp.start,
                        text: "(".to_string(),
                    });
                    edits.push(Edit {
                        start: sp.end,
                        end: sp.end,
                        text: " as Record<string, any>)".to_string(),
                    });
                }
            }
            if s.kind == SlotKind::Ret && transport.contains(&f.name) {
                // 传输边界不做类型：`graphql()` 的返回形状由 L4 在每个调用点投影，
                // 这里写 `Record<string, any>` 会挡住投影出来的形状（TS2741）
                ty = "any".to_string();
            }
            if s.kind == SlotKind::Ret && f.async_ {
                // `async` 函数的返回标注必须是 `Promise<T>`（JSDoc 里的 `Promise<X>` 已被剥掉）
                if ty == "undefined" {
                    ty = "Promise<void>".to_string();
                } else if !ty.starts_with("Promise<") {
                    ty = format!("Promise<{ty}>");
                }
            }
            annotations += 1;
            // R1：`@param {T} [x]` 的 `[x]` 是可省略形参，应发 `x?: T`。
            // 此前只有宿主桩路径（`scan_host_stubs`）用了 optional，函数定义渲染漏了，
            // 于是 `send531Msg(wxNum)` / `redisDel(keys)` 一族报 TS2345（`string|undefined` 传 `string`）。
            // R1′：形参自带默认值（`f(x = 1)`）时不能再发 `?` —— `?` 与初值共存是非法语法（TS1015），
            // 且默认值本身就使实参可省略，语义等价。
            let base_q = s.kind == SlotKind::Param
                && s.optional
                && !s.has_default
                && !ty.contains("undefined");
            let mark_q = base_q
                || (s.kind == SlotKind::Param
                    && q_seen
                    && !s.has_default
                    && !ty.contains("undefined"));
            let sep = if mark_q { "?: " } else { ": " };
            edits.push(Edit {
                start: s.insert_at,
                end: s.insert_at,
                text: format!("{sep}{ty}"),
            });
            if f.kind == "arrow" {
                arrow_skip.insert(s.insert_at);
            }
            if s.kind == SlotKind::Param && (base_q || s.has_default) {
                q_seen = true;
            }
        }
    }

    // ①′ 泛型参数（R60′）：`@template T` → `function f<T>(...)`
    for f in fns {
        if f.type_params.is_empty() || f.params_at == 0 || f.kind == "arrow" {
            continue;
        }
        annotations += 1;
        edits.push(Edit {
            start: f.params_at,
            end: f.params_at,
            text: format!("<{}>", f.type_params.join(", ")),
        });
    }

    // ② import 归一：别名 → 相对路径（无扩展名）
    let mut imps = ImportScan { out: Vec::new() };
    imps.visit_program(&ret.program);
    let mut arrows = ArrowScan {
        src,
        out: Vec::new(),
    };
    arrows.visit_program(&ret.program);
    let mut empties: Vec<(u32, String)> = Vec::new();
    EmptyInitScan { out: &mut empties }.visit_program(&ret.program);
    let mut catches = CatchScan { out: Vec::new() };
    catches.visit_program(&ret.program);
    for at in catches.out {
        annotations += 1;
        edits.push(Edit {
            start: at,
            end: at,
            text: ": any".to_string(),
        });
    }
    let mut class_fields = ClassFieldScan { out: Vec::new() };
    class_fields.visit_program(&ret.program);
    for (at, text) in class_fields.out {
        annotations += 1;
        edits.push(Edit {
            start: at,
            end: at,
            text,
        });
    }
    let mut callvars = CallVarScan {
        scan: &computed_scopes,
        ret_types,
        typedefs,
        out: Vec::new(),
    };
    callvars.visit_program(&ret.program);
    for (at, text) in callvars.out {
        annotations += 1;
        edits.push(Edit {
            start: at,
            end: at,
            text,
        });
    }
    let mut widens = WidenScan { out: Vec::new() };
    widens.out.extend(scan_widen_program(&ret.program));
    widens.visit_program(&ret.program);
    for (at, text) in widens.out {
        annotations += 1;
        edits.push(Edit {
            start: at,
            end: at,
            text,
        });
    }
    // ②′ `Object.entries/values/keys(<any>)`：元素会退化成 `{}`，在实参上就地 cast
    let mut any_like: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for f in fns {
        for s in &f.slots {
            if s.kind != SlotKind::Param {
                continue;
            }
            let t = sanitize(&s.ty, typedefs, opaque).render();
            if t == "any" || t == "unknown" || t.contains("Record<string, any>") {
                any_like.insert(s.name.clone());
            }
        }
    }
    let mut objiter = ObjIterScan {
        any_like: &mut any_like,
        out: Vec::new(),
    };
    objiter.visit_program(&ret.program);
    for at in objiter.out {
        annotations += 1;
        edits.push(Edit {
            start: at,
            end: at,
            text: " as Record<string, any>".to_string(),
        });
    }
    for (at, text) in empties {
        annotations += 1;
        edits.push(Edit {
            start: at,
            end: at,
            text,
        });
    }
    for (start, end, wrap) in &arrows.out {
        // 该形参已按 JSDoc 写过注解（见 ①），这里不再补 `any`
        if arrow_skip.contains(end) {
            continue;
        }
        if *wrap {
            edits.push(Edit {
                start: *start,
                end: *start,
                text: "(".to_string(),
            });
            annotations += 1;
            edits.push(Edit {
                start: *end,
                end: *end,
                text: ": any)".to_string(),
            });
        } else {
            annotations += 1;
            edits.push(Edit {
                start: *end,
                end: *end,
                text: ": any".to_string(),
            });
        }
    }
    // ② L4 投影：`const resp = await graphql(`...`)` 的变量直接拿 SDL 展开出来的形状
    let mut projected = 0usize;
    if let Some(schema) = schema {
        for site in crate::project::collect_calls(src, rel, transport) {
            if site.var_end == 0 || site.has_annotation {
                continue;
            }
            // 传输层返回 JSON 字符串，SDL 形状只对 `JSON.parse` 之后的值成立；
            // 被 `JSON.parse(await gql(...))` 包着的点，形状归 parse 的结果，这里不贴。
            if site.json_parse {
                continue;
            }
            let Ok((sh, _)) = crate::project::shape_of(schema, &site) else {
                continue;
            };
            // 动态选择集、SDL 里查不到的字段、空形状 → 交回 `any`（保守：宁可不注解）
            if sh.dynamic || !sh.unresolved.is_empty() || sh.fields.is_empty() {
                continue;
            }
            let text = sh.render();
            // 内联超过 600 字符就放弃：读不动，也容易在深嵌套处翻车
            if text.len() > 600 {
                continue;
            }
            projected += 1;
            edits.push(Edit {
                start: site.var_end,
                end: site.var_end,
                text: format!(": {text}"),
            });
        }
    }

    let mut imports = 0usize;
    for (span, spec) in &imps.out {
        if let Some(target) = alias.get(spec.as_str()) {
            let r = relative_spec(rel, target);
            imports += 1;
            edits.push(Edit {
                start: span.0,
                end: span.1,
                text: format!("\"{r}\""),
            });
        }
    }

    // ③ 删除已内联的 JSDoc（保留带 @typedef/@property 的块）
    let docs = jsdoc::scan(src);
    let mut docs_removed = 0usize;
    let mut kept_typedef_docs = 0usize;
    let doc_spans: Vec<(u32, u32)> = docs.iter().map(|d| (d.start, d.end)).collect();
    for (i, d) in docs.iter().enumerate() {
        if d.typedefs.is_empty() {
            let (start, end) = doc_spans[i];
            // 连同其后的空白/换行一起删，避免留下空行堆
            edits.push(Edit {
                start,
                end,
                text: String::new(),
            });
            docs_removed += 1;
        } else {
            kept_typedef_docs += 1;
        }
    }

    // 变量级 `/** @type {T} */ const x = ...`：JSDoc 说了类型就按它来，压过工具推断
    // （`const res = {}` 的 `Record<string, any>`、动态索引对象的开放键位都让位）
    let mut var_types: BTreeMap<u32, String> = BTreeMap::new();
    for d in docs.iter() {
        let Some(ty) = &d.var_type else { continue };
        let tail = &src[d.end as usize..];
        let trimmed = tail.trim_start();
        let off = d.end as usize + (tail.len() - trimmed.len());
        for kw in ["const ", "let ", "var "] {
            let Some(rest) = trimmed.strip_prefix(kw) else {
                continue;
            };
            let n = rest
                .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
                .unwrap_or(rest.len());
            if n > 0 {
                let at = (off + kw.len() + n) as u32;
                var_types.insert(at, sanitize(ty, typedefs, opaque).render());
            }
            break;
        }
    }
    if !var_types.is_empty() {
        // 同一位置的其他注解（两处都往变量名后插 `: T`）先让位，再由 @type 定稿
        edits.retain(|e| !(e.start == e.end && var_types.contains_key(&e.start)));
        for (at, text) in &var_types {
            edits.push(Edit {
                start: *at,
                end: *at,
                text: format!(": {text}"),
            });
        }
    }

    // 表达式级 JSDoc cast：`/** @type {T} */ (expr)` → `(expr as T)`。
    // 注释本身已由 ③ 段删掉，这里只把「我说了算的类型」写进表达式末尾。
    // 用途：函数实现返回的其实是 `Record<string, any>`（外部接口透传/动态拼装），
    // 而对外契约是具体形状——把信任点显式记在代码上，别用 any 兜底，也别放宽契约。
    for d in docs.iter() {
        let Some(ty) = &d.var_type else { continue };
        let tail = &src[d.end as usize..];
        let trimmed = tail.trim_start();
        if !trimmed.starts_with('(') {
            continue;
        }
        let open = d.end as usize + (tail.len() - trimmed.len());
        let Some(close) = find_matching_paren(src, open) else {
            continue;
        };
        if close <= open + 1 {
            continue;
        }
        let ty_text = sanitize(ty, typedefs, opaque).render();
        annotations += 1;
        edits.push(Edit {
            start: close as u32,
            end: close as u32,
            // JSDoc cast 本身是无条件断言，`.ts` 里的 `as T` 却带 overlap 检查
            // （`Java` → 具体形状会报 TS2352）。双重断言才等价于「我说的算」。
            text: format!(" as unknown as {ty_text}"),
        });
    }

    let out = apply_edits(src, edits);
    (
        out,
        annotations,
        imports,
        docs_removed,
        kept_typedef_docs,
        projected,
    )
}

/// 箭头函数形参：`(a, b) =>` 直接加 `: any`；`x =>` 这种必须先补括号。
struct ArrowScan<'a> {
    src: &'a str,
    /// (参数表起点, 参数表终点, 是否需要包括号)
    out: Vec<(u32, u32, bool)>,
}

impl<'a, 'b> Visit<'b> for ArrowScan<'a> {
    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'b>) {
        let ps = &it.params;
        if !ps.items.is_empty() || ps.rest.is_some() {
            let start = ps.span.start;
            let end = ps.span.end;
            let paren = self.src.as_bytes().get(start as usize).copied() == Some(b'(');
            // 单参数无括号：`x =>`，插在标识符后要补 `(` `)`
            let wrap = !paren;
            if wrap && ps.items.len() == 1 && ps.rest.is_none() {
                self.out.push((start, end, true));
            } else if !wrap {
                // 有括号：每个形参都要自己的注解，这里用一个整体标记（逐个由 items 处理）
                for p in &ps.items {
                    let e = match &p.pattern {
                        BindingPattern::AssignmentPattern(ap) => ap.left.span().end,
                        other => other.span().end,
                    };
                    self.out.push((e, e, false));
                }
            }
        }
        walk::walk_arrow_function_expression(self, it);
    }
}

/// `Object.entries/values/keys(x)` 的元素类型陷阱。
///
/// `x` 是 `any` 时 TS 选 `entries<T>(o: {[s: string]: T})` 这个重载，
/// `any` 让 `T` 退化成 `{}`：`for (const [k, v] of Object.entries(x)) v.trim()`
/// 于是报 TS2339「Property 'trim' does not exist on type '{}'」。
/// 在实参上就地 cast 到 `Record<string, any>`，元素回到 `any`。
///
/// 只对「已判定为 any 型」的变量下手：形参里 `any` / `unknown` / `Record<string, any>`，
/// 以及由它们索引/取值派生的局部变量（`const a = p["k"]`）。
/// `any` 断言成任何类型都合法，不会引入 TS2352。
struct ObjIterScan<'a> {
    any_like: &'a mut std::collections::BTreeSet<String>,
    out: Vec<u32>,
}

impl<'a> Visit<'a> for ObjIterScan<'_> {
    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        if let (BindingPattern::BindingIdentifier(bi), Some(init)) = (&it.id, &it.init) {
            let root = match init {
                Expression::StaticMemberExpression(m) => ident_name(&m.object),
                Expression::ComputedMemberExpression(c) => ident_name(&c.object),
                Expression::Identifier(id) => Some(id.name.as_str().to_string()),
                _ => None,
            };
            if root.is_some_and(|r| self.any_like.contains(&r)) {
                self.any_like.insert(bi.name.as_str().to_string());
            }
        }
        walk::walk_variable_declarator(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        let obj_iter = match &it.callee {
            Expression::StaticMemberExpression(m) => {
                ident_name(&m.object).is_some_and(|n| n == "Object")
                    && matches!(m.property.name.as_str(), "entries" | "values" | "keys")
            }
            _ => false,
        };
        if obj_iter {
            if let Some(Argument::Identifier(id)) = it.arguments.first() {
                if self.any_like.contains(id.name.as_str()) {
                    self.out.push(id.span.end);
                }
            }
        }
        walk::walk_call_expression(self, it);
    }
}

/// "先占位后填充"的初值补类型（R48′）：
/// `let list = []` → `any[]`、`let m = {}` → `Record<string, any>`、
/// `let x = null` → `any`（`let`/`var` 才有意义；`const x = null` 就是 null）。
///
/// 不补会在 tsc 里吃 TS7034 / TS7005 / TS2322：`let x = null` 被定成 `null`，
/// 之后任何赋值都是"string 不能赋给 null"。
struct EmptyInitScan<'a> {
    out: &'a mut Vec<(u32, String)>,
}

impl<'b> Visit<'b> for EmptyInitScan<'_> {
    fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'b>) {
        // `const` 的 null 初值是"真的就是 null"，只有可复赋值的 let/var 才需要放宽
        let mutable = !matches!(it.kind, VariableDeclarationKind::Const);
        for d in &it.declarations {
            if d.type_annotation.is_some() {
                continue;
            }
            let (BindingPattern::BindingIdentifier(bi), Some(init)) = (&d.id, &d.init) else {
                continue;
            };
            match init {
                Expression::ArrayExpression(a) if a.elements.is_empty() => {
                    self.out.push((bi.span.end, ": any[]".to_string()));
                }
                Expression::ObjectExpression(o) if o.properties.is_empty() => {
                    self.out
                        .push((bi.span.end, ": Record<string, any>".to_string()));
                }
                Expression::NullLiteral(_) if mutable => {
                    self.out.push((bi.span.end, ": any".to_string()));
                }
                Expression::Identifier(id) if mutable && id.name.as_str() == "undefined" => {
                    self.out.push((bi.span.end, ": any".to_string()));
                }
                _ => {}
            }
        }
        walk::walk_variable_declaration(self, it);
    }

    /// 对象字面量里的空值同样会被定成 `never[]` / `{}`：
    /// `const r = { list: [], info: {} }` 之后 `r.list = rows` 就是 TS2322。
    /// 属性值位置可以用 `as` 消解，语义不变（空数组/空对象本来就是任意元素）。
    fn visit_object_property(&mut self, it: &ObjectProperty<'b>) {
        if matches!(it.kind, PropertyKind::Init) {
            match &it.value {
                Expression::ArrayExpression(a) if a.elements.is_empty() => {
                    self.out.push((a.span.end, " as any[]".to_string()));
                }
                Expression::ObjectExpression(o) if o.properties.is_empty() => {
                    self.out
                        .push((o.span.end, " as Record<string, any>".to_string()));
                }
                _ => {}
            }
        }
        walk::walk_object_property(self, it);
    }
}

/// `from "AliasA"` 的字面量跨度与内容。
struct ImportScan {
    out: Vec<((u32, u32), String)>,
}
impl<'a> Visit<'a> for ImportScan {
    fn visit_import_declaration(&mut self, it: &ImportDeclaration<'a>) {
        let v = it.source.value.as_str().unwrap_or("").to_string();
        self.out
            .push(((it.source.span.start, it.source.span.end), v));
        walk::walk_import_declaration(self, it);
    }

    // 0.158：`export … from "m"` 是独立节点
    fn visit_export_from_declaration(&mut self, it: &ExportFromDeclaration<'a>) {
        let src = &it.source;
        let v = src.value.as_str().unwrap_or("").to_string();
        self.out.push(((src.span.start, src.span.end), v));
        walk::walk_export_from_declaration(self, it);
    }
}

/// 从 `open`（必须是 `(`）起找配对的 `)`，跳过字符串、模板串（含 `${}`）与注释。
/// JSDoc cast 的括号匹配用：只认括号结构，不解析表达式内容。
fn find_matching_paren(src: &str, open: usize) -> Option<usize> {
    let b = src.as_bytes();
    if b.get(open) != Some(&b'(') {
        return None;
    }
    let mut i = open + 1;
    let mut depth = 1i32;
    while i < b.len() {
        match b[i] {
            b'(' => {
                depth += 1;
                i += 1;
            }
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
                i += 1;
            }
            b'\'' | b'"' => {
                let q = b[i];
                i += 1;
                while i < b.len() {
                    if b[i] == b'\\' {
                        i += 2;
                        continue;
                    }
                    if b[i] == q {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
            }
            b'`' => i = skip_template(src, i)?,
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(b.len());
            }
            _ => i += 1,
        }
    }
    None
}

/// 从反引号处跳过整个模板串（含 `${...}` 里可能出现的引号、括号与嵌套模板）。
fn skip_template(src: &str, start: usize) -> Option<usize> {
    let b = src.as_bytes();
    let mut i = start + 1;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'`' => return Some(i + 1),
            b'$' if b.get(i + 1) == Some(&b'{') => {
                i += 2;
                let mut d = 1i32;
                while i < b.len() && d > 0 {
                    match b[i] {
                        b'{' => {
                            d += 1;
                            i += 1;
                        }
                        b'}' => {
                            d -= 1;
                            i += 1;
                        }
                        b'\'' | b'"' => {
                            let q = b[i];
                            i += 1;
                            while i < b.len() {
                                if b[i] == b'\\' {
                                    i += 2;
                                    continue;
                                }
                                if b[i] == q {
                                    i += 1;
                                    break;
                                }
                                i += 1;
                            }
                        }
                        b'`' => i = skip_template(src, i)?,
                        _ => i += 1,
                    }
                }
            }
            _ => i += 1,
        }
    }
    None
}

/// `routes/72.js` + `js/lib_a.js` → `../js/lib_a`
fn relative_spec(from: &str, target: &str) -> String {
    let from_dir: Vec<&str> = from.split('/').collect::<Vec<_>>()[..]
        .split_last()
        .map(|(_, d)| d.to_vec())
        .unwrap_or_default();
    let to: Vec<&str> = target.split('/').collect();
    let to_file = to.last().copied().unwrap_or(target);
    let to_stem = to_file.rsplit_once('.').map(|(a, _)| a).unwrap_or(to_file);
    let to_dirs = &to[..to.len().saturating_sub(1)];

    // 公共前缀
    let mut i = 0;
    while i < from_dir.len() && i < to_dirs.len() && from_dir[i] == to_dirs[i] {
        i += 1;
    }
    let mut parts: Vec<String> = Vec::new();
    for _ in i..from_dir.len() {
        parts.push("..".to_string());
    }
    for d in &to_dirs[i..] {
        parts.push((*d).to_string());
    }
    parts.push(to_stem.to_string());
    let joined = parts.join("/");
    if joined.starts_with("..") {
        joined
    } else {
        format!("./{joined}")
    }
}

/// `catch (e)` → `catch (e: any)`。
/// JS 的 catch 参数本来就能装任何值，TS 却默认 `unknown`（TS18046 全是这一条）；
/// 发 `any` 是"照实描述"，且一处插入就覆盖整个语料的 catch 面。
struct CatchScan {
    out: Vec<u32>,
}

impl<'a> Visit<'a> for CatchScan {
    fn visit_catch_clause(&mut self, it: &CatchClause<'a>) {
        if let Some(p) = &it.param {
            if p.type_annotation.is_none() {
                if let BindingPattern::BindingIdentifier(id) = &p.pattern {
                    self.out.push(id.span.end);
                }
            }
        }
        walk::walk_catch_clause(self, it);
    }
}

/// 本地对象字面量被"事后改造"的补类型（R47′）。
///
/// `const r = { code, msg }` 之后再 `r.data = ...` / `r[key]`，tsc 给 `r` 定的是构造当时的字面量类型，
/// 后面每一次写/动态读都是 TS2339 / TS7053。JS 里这就是"先占位后填充"的常见写法，
/// 类型上唯一诚实的表达是给它一个开放键位：`Record<string, any>`。
///
/// 只处理"同一函数体内、顶层 const/let、非空字面量初值、且被成员赋值或动态索引"的绑定；
/// 空字面量已由 `EmptyInitScan` 覆盖。
struct WidenScan {
    out: Vec<(u32, String)>,
}

impl<'a> Visit<'a> for WidenScan {
    fn visit_function(&mut self, it: &Function<'a>, _flags: ScopeFlags) {
        if let Some(b) = &it.body {
            self.out.extend(scan_widen(&b.statements));
        }
        walk::walk_function(self, it, _flags);
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        if let ArrowFunctionBody::FunctionBody(b) = &it.body {
            self.out.extend(scan_widen(&b.statements));
        }
        walk::walk_arrow_function_expression(self, it);
    }
}

/// 单个函数体（或程序顶层）的一次扫描：先收候选字面量绑定，再看谁被成员写入/动态索引。
fn scan_widen(body: &[Statement<'_>]) -> Vec<(u32, String)> {
    let mut decls = DeclScan { out: Vec::new() };
    for s in body {
        decls.visit_statement(s);
    }
    if decls.out.is_empty() {
        return Vec::new();
    }
    let mut used = UsedScan {
        assigned_keys: std::collections::BTreeMap::new(),
        computed: std::collections::BTreeSet::new(),
        deep: true,
    };
    for s in body {
        used.visit_statement(s);
    }
    let mut out = Vec::new();
    for (name, at, lits) in decls.out {
        // 动态索引一定需要开放键位；静态写入只在**字面量没有的键**上才需要：
        // `r.a = 2`（a 已在字面量里）由字面量形状自己接受，压成 Record 反而会把
        // 已知形状丢掉，让 `return r` 撞上 `@returns` 里的具体形状（TS2739/TS2740）。
        let new_key = used
            .assigned_keys
            .get(&name)
            .map(|ks| ks.iter().any(|k| !lits.contains(k)))
            .unwrap_or(false);
        if new_key || used.computed.contains(&name) {
            out.push((at, ": Record<string, any>".to_string()));
        }
    }
    out
}

/// 程序顶层的一次扫描：模块级 `const MAP = {…}` 在整个文件（含各函数体内）可见，
/// 所以"声明"取顶层语句、"使用"取全程序，比逐条语句扫更贴近语义。
fn scan_widen_program(program: &Program<'_>) -> Vec<(u32, String)> {
    let mut decls = DeclScan { out: Vec::new() };
    for s in &program.body {
        decls.visit_statement(s);
    }
    if decls.out.is_empty() {
        return Vec::new();
    }
    let mut used = UsedScan {
        assigned_keys: std::collections::BTreeMap::new(),
        computed: std::collections::BTreeSet::new(),
        deep: true,
    };
    used.visit_program(program);
    let mut out = Vec::new();
    for (name, at, lits) in decls.out {
        // 动态索引一定需要开放键位；静态写入只在**字面量没有的键**上才需要：
        // `r.a = 2`（a 已在字面量里）由字面量形状自己接受，压成 Record 反而会把
        // 已知形状丢掉，让 `return r` 撞上 `@returns` 里的具体形状（TS2739/TS2740）。
        let new_key = used
            .assigned_keys
            .get(&name)
            .map(|ks| ks.iter().any(|k| !lits.contains(k)))
            .unwrap_or(false);
        if new_key || used.computed.contains(&name) {
            out.push((at, ": Record<string, any>".to_string()));
        }
    }
    out
}

/// 候选：函数体顶层、`const/let/var NAME = {…}` 的非空对象字面量。
/// 同时记下字面量的静态键集合：只在这些键上复写不需要开放键位。
struct DeclScan {
    out: Vec<(String, u32, std::collections::BTreeSet<String>)>,
}

/// 对象字面量的静态键（`{ a: 1, "b": 2, 3: x }`；computed 键跳过）。
fn literal_keys(o: &ObjectExpression<'_>) -> std::collections::BTreeSet<String> {
    let mut keys = std::collections::BTreeSet::new();
    for p in &o.properties {
        if let ObjectPropertyKind::ObjectProperty(op) = p {
            let key = match &op.key {
                PropertyKey::StaticIdentifier(i) => Some(i.name.as_str().to_string()),
                PropertyKey::StringLiteral(s) => Some(s.value.as_str().unwrap_or("?").to_string()),
                PropertyKey::NumericLiteral(n) => Some(n.value.to_string()),
                _ => None,
            };
            if let Some(k) = key {
                keys.insert(k);
            }
        }
    }
    keys
}

impl<'a> Visit<'a> for DeclScan {
    // 不下钻嵌套函数：各自的 body 由 WidenScan 单独扫
    fn visit_function(&mut self, _it: &Function<'a>, _flags: ScopeFlags) {}
    fn visit_arrow_function_expression(&mut self, _it: &ArrowFunctionExpression<'a>) {}

    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        if it.type_annotation.is_none() {
            if let (BindingPattern::BindingIdentifier(bi), Some(Expression::ObjectExpression(o))) =
                (&it.id, &it.init)
            {
                if !o.properties.is_empty() {
                    self.out
                        .push((bi.name.as_str().to_string(), bi.span.end, literal_keys(o)));
                }
            }
        }
        walk::walk_variable_declarator(self, it);
    }
}

/// 谁被 `x.k = …` 写过哪些静态键，谁被 `x[expr]` 动态取过。
struct UsedScan {
    /// 名字 → 被写过的静态键。只在字面量**已有**的键上复写，不需要开放键位：
    /// 字面量推断出的形状本来就能接受这些写入。
    assigned_keys: std::collections::BTreeMap<String, std::collections::BTreeSet<String>>,
    computed: std::collections::BTreeSet<String>,
    /// 是否下钻嵌套函数。**必须为 true**：`const MAP = {…}` 在顶层（或外层函数）声明、
    /// 被内层函数 `MAP[k]` 取用，是语料里最常见的形状（`EOP019_CERT_TYPE_MAP`）。
    /// 此前这里和 `DeclScan` 一样不下钻，导致 `scan_widen_program` 的"顶层声明 × 全程序使用"
    /// 实际只看顶层语句，CHANGELOG 里"R47′ 扩到程序顶层贡献 0"就是这么来的。
    deep: bool,
}

fn ident_name(e: &Expression<'_>) -> Option<String> {
    match e {
        Expression::Identifier(id) => Some(id.name.as_str().to_string()),
        _ => None,
    }
}

impl<'a> Visit<'a> for UsedScan {
    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        if self.deep {
            walk::walk_function(self, it, flags);
        }
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        if self.deep {
            walk::walk_arrow_function_expression(self, it);
        }
    }

    fn visit_assignment_expression(&mut self, it: &AssignmentExpression<'a>) {
        if let Some(m) = it.left.as_member_expression() {
            if let Some(n) = ident_name(m.object()) {
                if !m.is_computed() {
                    if let Some(k) = m.static_property_name() {
                        self.assigned_keys
                            .entry(n)
                            .or_default()
                            .insert(k.as_str().unwrap_or("?").to_string());
                    }
                }
            }
        }
        walk::walk_assignment_expression(self, it);
    }

    fn visit_update_expression(&mut self, it: &UpdateExpression<'a>) {
        if let Some(m) = it.argument.as_member_expression() {
            if let Some(n) = ident_name(m.object()) {
                if !m.is_computed() {
                    if let Some(k) = m.static_property_name() {
                        self.assigned_keys
                            .entry(n)
                            .or_default()
                            .insert(k.as_str().unwrap_or("?").to_string());
                    }
                }
            }
        }
        walk::walk_update_expression(self, it);
    }

    fn visit_member_expression(&mut self, it: &MemberExpression<'a>) {
        if it.is_computed() {
            if let Some(n) = ident_name(it.object()) {
                self.computed.insert(n);
            }
        }
        walk::walk_member_expression(self, it);
    }
}

/// 程序顶层的函数声明名（含 `export`），供 R53′ 传播遍历。
pub fn top_functions(program: &Program<'_>) -> Vec<(String, u32)> {
    let mut out = Vec::new();
    for st in &program.body {
        let f = match st {
            Statement::FunctionDeclaration(f) => Some(f.as_ref()),
            Statement::ExportDeclaration(e) => match &e.declaration {
                Declaration::FunctionDeclaration(f) => Some(f.as_ref()),
                _ => None,
            },
            _ => None,
        };
        if let Some(f) = f {
            if let Some(id) = &f.id {
                out.push((id.name.as_str().to_string(), f.span.start));
            }
        }
    }
    out
}

/// 谁被当作 `x[expr]` 的对象取过（文件级，仅供单测做对照）。
#[cfg(test)]
struct ComputedScan<'a> {
    out: &'a mut std::collections::BTreeSet<String>,
}

#[cfg(test)]
impl<'a> Visit<'a> for ComputedScan<'_> {
    fn visit_member_expression(&mut self, it: &MemberExpression<'a>) {
        if it.is_computed() {
            if let Expression::Identifier(id) = it.object() {
                self.out.insert(id.name.as_str().to_string());
            }
        }
        walk::walk_member_expression(self, it);
    }
}

/// 按函数体分组的 `x[expr]` 索引证据（R34）。
///
/// 文件级名字集合会串味：`result`、`data` 这类高频名字在别处被索引，就把无关函数里的
/// 同名声明也打开了键位（实测多写 17 处 `Record<string, any>` 只换 2 条错误）。
/// 但只认"最内层函数体"又会漏掉闭包：`const m = getMap()` 在外层声明、`m[k]` 在内层回调里
/// 取用（实测漏认会让 TS7053 从 20 涨到 55）。
///
/// 所以按颜色语义判定：索引点要落在**声明所在的那个函数体**之内，且在声明之后。
/// 这样内层闭包算数、别的函数不算。
#[derive(Default)]
struct LocalComputedScan {
    stack: Vec<(u32, u32)>,
    intervals: Vec<(u32, u32)>,
    /// (索引名, `x[` 的起始偏移)
    sites: Vec<(String, u32)>,
}

impl LocalComputedScan {
    fn enter(&mut self, start: u32, end: u32) {
        self.stack.push((start, end));
    }

    fn leave(&mut self) {
        if let Some(s) = self.stack.pop() {
            self.intervals.push(s);
        }
    }

    /// `at`（声明点）所在的最内层函数体里，`name` 是否在声明之后被 `name[...]` 取过。
    fn indexed_after(&self, at: u32, name: &str) -> bool {
        let func = self
            .intervals
            .iter()
            .filter(|(s, e)| *s <= at && at < *e)
            .min_by_key(|(s, e)| e - s);
        let Some((_, fe)) = func else { return false };
        self.sites
            .iter()
            .any(|(n, p)| n == name && *p >= at && *p < *fe)
    }
}

impl<'a> Visit<'a> for LocalComputedScan {
    fn visit_program(&mut self, it: &Program<'a>) {
        self.enter(0, u32::MAX);
        walk::walk_program(self, it);
        self.leave();
    }

    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        match &it.body {
            Some(b) => {
                self.enter(b.span.start, b.span.end);
                walk::walk_function(self, it, flags);
                self.leave();
            }
            None => walk::walk_function(self, it, flags),
        }
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        self.enter(it.span.start, it.span.end);
        walk::walk_arrow_function_expression(self, it);
        self.leave();
    }

    fn visit_member_expression(&mut self, it: &MemberExpression<'a>) {
        if it.is_computed() {
            if let Expression::Identifier(id) = it.object() {
                self.sites
                    .push((id.name.as_str().to_string(), it.span().start));
            }
        }
        walk::walk_member_expression(self, it);
    }
}

/// 调用结果的开放键位（R55′）：`const m = getMap()` 后被 `m[key]` 取用。
///
/// 这类绑定的类型来自被调函数的 `@returns`，词法上是"有形状的对象"，
/// 但代码自己按字符串键取它 —— 唯一诚实的发射是 `形状 & Record<string, any>`。
struct CallVarScan<'a> {
    scan: &'a LocalComputedScan,
    ret_types: &'a BTreeMap<String, String>,
    typedefs: &'a std::collections::BTreeSet<String>,
    out: Vec<(u32, String)>,
}

impl<'a> Visit<'a> for CallVarScan<'_> {
    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        if it.type_annotation.is_none() {
            if let (BindingPattern::BindingIdentifier(bi), Some(init)) = (&it.id, &it.init) {
                let name = bi.name.as_str();
                if self.scan.indexed_after(bi.span.end, name) {
                    let call = match init {
                        Expression::CallExpression(c) => Some(c),
                        Expression::AwaitExpression(a) => match &a.argument {
                            Expression::CallExpression(c) => Some(c),
                            _ => None,
                        },
                        _ => None,
                    };
                    if let Some(c) = call {
                        if let Expression::Identifier(callee) = &c.callee {
                            if let Some(ty) = self.ret_types.get(callee.name.as_str()) {
                                if let Some(w) = widen_shape(ty, self.typedefs) {
                                    self.out.push((bi.span.end, format!(": {w}")));
                                }
                            }
                        }
                    }
                }
            }
        }
        walk::walk_variable_declarator(self, it);
    }
}

/// 把"有形状的类型"打开键位（R55′）。
///
/// 只接结构形状或语料里真有的 typedef（裸名字会变 TS2304）；数组/多臂联合一律不接
/// —— `A | null & Record<…>` 的优先级会把 `null` 吃掉（等于偷偷把可空抹平）。
/// 顶层（括号/花括号外）是否存在 `|`：`{a: string|null}` 没有，`{a: string} | null` 有。
///
/// `widen_shape` 只需要拒绝"整体是联合"的形状；结构**字段内部**的 `|` 被花括号包住，
/// 参与 `& Record<…>` 不会产生优先级错误。按字符扫 depth 判断，比 `contains(" | ")` 准。
fn top_level_union(s: &str) -> bool {
    let mut depth = 0usize;
    for c in s.chars() {
        match c {
            '{' | '(' | '[' | '<' => depth += 1,
            '}' | ')' | ']' | '>' => depth = depth.saturating_sub(1),
            '|' if depth == 0 => return true,
            _ => {}
        }
    }
    false
}

fn widen_shape(ty: &str, typedefs: &std::collections::BTreeSet<String>) -> Option<String> {
    let (base, tail) = match ty.rsplit_once(" | ") {
        Some((b, t)) if t == "null" || t == "undefined" => (b, format!(" | {t}")),
        _ => (ty, String::new()),
    };
    if top_level_union(base) || base.ends_with(']') || base.starts_with("Array<") {
        return None;
    }
    if base == "any" || base == "unknown" || base.contains("Record<string, any>") {
        return None;
    }
    if !(base.starts_with('{') || typedefs.contains(base)) {
        return None;
    }
    Some(format!("({base} & Record<string, any>){tail}"))
}

/// 类字段声明（R52′）：构造函数里 `this.x = …` 赋的字段，TS 必须先声明。
///
/// JS 里 `class E extends Error { constructor(c){ super(); this.code = c } }` 是标准写法，
/// TS 却要求先在类体里写出 `code: any;`，否则 `this.code` 与所有 `e.code` 都是 TS2339。
/// 字段类型取 `any`：构造函数赋值的证据只证明"有这个字段"，证不出类型。
struct ClassFieldScan {
    out: Vec<(u32, String)>,
}

impl<'a> Visit<'a> for ClassFieldScan {
    fn visit_class(&mut self, it: &Class<'a>) {
        let mut props: Vec<String> = Vec::new();
        let mut declared: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        for el in &it.body.body {
            match el {
                ClassElement::PropertyDefinition(pd) => {
                    if let PropertyKey::StaticIdentifier(id) = &pd.key {
                        declared.insert(id.name.to_string());
                    }
                }
                ClassElement::MethodDefinition(md) => {
                    if md.kind != MethodDefinitionKind::Constructor {
                        continue;
                    }
                    let FunctionBody { statements, .. } = match &md.value.body {
                        Some(b) => b.as_ref(),
                        None => continue,
                    };
                    for st in statements {
                        let Statement::ExpressionStatement(es) = st else {
                            continue;
                        };
                        let Expression::AssignmentExpression(asg) = &es.expression else {
                            continue;
                        };
                        let AssignmentTarget::AssignmentTargetIdentifier(_) = &asg.left else {
                            let MemberExpression::StaticMemberExpression(m) =
                                &asg.left.to_member_expression()
                            else {
                                continue;
                            };
                            if !matches!(m.object, Expression::ThisExpression(_)) {
                                continue;
                            }
                            let n = m.property.name.to_string();
                            if !declared.contains(&n) && !props.contains(&n) && n != "name" {
                                props.push(n);
                            }
                            continue;
                        };
                    }
                }
                _ => {}
            }
        }
        if !props.is_empty() {
            let mut text = String::new();
            for p in &props {
                let _ = write!(text, "\n  {p}: any;");
            }
            self.out.push((it.body.span.start + 1, text));
        }
        walk::walk_class(self, it);
    }
}

/// `@function` 桩：只有 JSDoc、后面没有函数体的声明（语料 `js/rust.js` 那种）。
///
/// 这些名字在语料里当全局直接调用，AST 里却什么都没有 —— 不补声明就是 TS2304。
/// 它们的参数/返回在 JSDoc 里已经写全了，直接翻译成 `declare function` 即可。
fn scan_host_stubs(src: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for d in jsdoc::scan(src) {
        let Some(name) = d.function_name.clone() else {
            continue;
        };
        // 后面紧跟声明的，是正常函数（槽由 slots 出），不是桩
        let tail = src[d.end as usize..].trim_start();
        let declared = [
            "function ",
            "async ",
            "const ",
            "let ",
            "var ",
            "export ",
            "class ",
        ]
        .iter()
        .any(|k| tail.starts_with(k));
        if declared || tail.is_empty() {
            continue;
        }
        let is_async = src[d.start as usize..d.end as usize].contains("Promise<");
        let params: Vec<String> = d
            .params
            .iter()
            .map(|p| {
                let ty = p.ty.render();
                let mark = if p.optional { "?" } else { "" };
                format!("{}{mark}: {ty}", p.name)
            })
            .collect();
        let ret = d.returns.clone().unwrap_or(crate::ty::Ty::Unknown).render();
        let ret = if is_async && !ret.starts_with("Promise<") {
            format!("Promise<{ret}>")
        } else {
            ret
        };
        out.push((
            name.clone(),
            format!("declare function {name}({}): {ret};", params.join(", ")),
        ));
    }
    out
}

/// JSDoc 契约类型 → TS 类型（只服务宿主声明，认不出的落 any）。
fn jsdoc_to_ts(raw: &str) -> String {
    let t = raw
        .trim()
        .trim_start_matches('{')
        .trim_end_matches('}')
        .trim()
        .trim_start_matches('?')
        .trim();
    if t.is_empty() || t == "*" || t == "?" {
        return "any".into();
    }
    if let Some(inner) = t.strip_prefix("Promise<").and_then(|v| v.strip_suffix('>')) {
        let inner = inner.trim();
        if inner.is_empty() {
            return "Promise<any>".into();
        }
        return format!("Promise<{}>", jsdoc_to_ts(inner));
    }
    match t {
        "string" => "string".into(),
        "number" | "int" | "integer" | "float" | "double" | "long" => "number".into(),
        "boolean" | "bool" => "boolean".into(),
        "void" | "undefined" | "null" => "void".into(),
        _ => "any".into(),
    }
}

struct HostFn {
    name: String,
    params: Vec<(String, String)>,
    ret: String,
}

/// 解析宿主声明文件：`@function NAME` 起头，`@param {T} n` / `@return {T}` 收口。
fn parse_host_decl(path: &Path) -> Vec<HostFn> {
    let Ok(src) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut out: Vec<HostFn> = Vec::new();
    for line in src.lines() {
        let l = line
            .trim()
            .trim_start_matches("/**")
            .trim_start_matches('*')
            .trim()
            .trim_end_matches("*/")
            .trim();
        if let Some(rest) = l.strip_prefix("@function") {
            let name = rest.trim().to_string();
            if !name.is_empty() {
                out.push(HostFn {
                    name,
                    params: Vec::new(),
                    ret: "any".into(),
                });
            }
        } else if let Some(rest) = l.strip_prefix("@param") {
            let rest = rest.trim();
            let Some(close) = rest.find('}') else {
                continue;
            };
            let ty = jsdoc_to_ts(&rest[..close]);
            let nm = rest[close + 1..]
                .trim()
                .trim_start_matches('[')
                .trim_end_matches(']');
            let nm = nm.split('=').next().unwrap_or(nm).trim().to_string();
            if let Some(f) = out.last_mut() {
                if !nm.is_empty() {
                    f.params.push((nm, ty));
                }
            }
        } else if let Some(rest) = l.strip_prefix("@return") {
            let rest = rest.trim_start_matches('s').trim();
            if let Some(close) = rest.find('}') {
                let ty = jsdoc_to_ts(&rest[..close]);
                if let Some(f) = out.last_mut() {
                    f.ret = ty;
                }
            }
        }
    }
    out
}

/// 宿主全局的函数名全集：声明文件里的 `@function` + 手工补充的 `host_globals`。
fn host_names(cfg: &Apply, root: &Path) -> std::collections::BTreeSet<String> {
    let mut s: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    if let Some(rel) = &cfg.host_decl {
        for f in parse_host_decl(&root.join(rel)) {
            s.insert(f.name);
        }
    }
    for g in &cfg.host_globals {
        s.insert(g.clone());
    }
    s
}

/// 顶部 import 区里被导入的本地名（用于排除"其实是 import 来的同名函数"）。
/// 只扫顶部连续 import 区：语料里 GraphQL 查询串里满地是 `import{ code rule_name }`，
/// 一旦往后扫就会把函数体吞进来。
fn imported_names(src: &str) -> std::collections::BTreeSet<String> {
    let mut s: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut in_import = false;
    for line in src.lines() {
        let t = line.trim();
        if !in_import {
            if t.is_empty() || t.starts_with("//") || t.starts_with("/*") || t.starts_with('*') {
                continue;
            }
            let is_import = t.starts_with("import ") || t.starts_with("import{") || t == "import";
            if !is_import {
                break;
            }
            in_import = true;
        }
        for w in t.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$')) {
            if !w.is_empty() && w != "import" && w != "from" && w != "as" && w != "type" {
                s.insert(w.to_string());
            }
        }
        if t.contains(';') || (t.contains("from") && (t.contains('"') || t.contains('\''))) {
            in_import = false;
        }
    }
    s
}

/// 这个文件是否真的在调宿主全局：未 import、未本地声明、且出现裸调用 `name(`。
fn uses_host(src: &str, host: &std::collections::BTreeSet<String>) -> bool {
    let imported = imported_names(src);
    for n in host {
        if imported.contains(n) {
            continue;
        }
        if src.contains(&format!("function {n}"))
            || src.contains(&format!("const {n} "))
            || src.contains(&format!("let {n} "))
            || src.contains(&format!("var {n} "))
        {
            continue;
        }
        for pat in [format!("{n}("), format!("{n} (")] {
            let mut from = 0usize;
            while let Some(p) = src[from..].find(&pat) {
                let at = from + p;
                let prev = src
                    .as_bytes()
                    .get(at.wrapping_sub(1))
                    .copied()
                    .unwrap_or(b' ');
                if !(prev.is_ascii_alphanumeric() || prev == b'_' || prev == b'$' || prev == b'.') {
                    return true;
                }
                from = at + 1;
            }
        }
    }
    false
}

/// 生成 `_host.ts`：宿主层的唯一落点。签名优先取 `apply.host_decl` 指向的声明文件，
/// `apply.host_globals` 里没有的再按内置签名兜底。
fn render_host(cfg: &Apply, root: &Path) -> String {
    let mut fns: Vec<HostFn> = match &cfg.host_decl {
        Some(rel) => parse_host_decl(&root.join(rel)),
        None => Vec::new(),
    };
    // 值型全局（如 `isPreview` 是布尔）不能按函数声明，否则 `x ? a : b` 恒真（TS2774）
    let values: Vec<(String, String)> = cfg
        .host_values
        .iter()
        .map(|v| (v.clone(), value_ty(v).to_string()))
        .collect();
    for g in &cfg.host_globals {
        if values.iter().any(|(n, _)| n == g) {
            continue;
        }
        if !fns.iter().any(|f| &f.name == g) {
            let ret = match g.as_str() {
                "uuid" | "code" => "string",
                "isPreview" => "boolean",
                _ => "any",
            };
            fns.push(HostFn {
                name: g.clone(),
                params: Vec::new(),
                ret: ret.to_string(),
            });
        }
    }
    let mut s = String::new();
    s.push_str(
        "// 由 jsdoc2ts 生成，勿手改。\n\
         // 宿主层的唯一落点：语料里那些「没 import 却直接调用」的全局，实现都在这里。\n\
         // 子进程/`--aot` 入口只要在最早处 `import \"./_host\"`，全局就已挂好。\n\n",
    );
    s.push_str("declare global {\n");
    for f in &fns {
        let ps: Vec<String> = f.params.iter().map(|(n, t)| format!("{n}: {t}")).collect();
        // 尾部收 `..._rest: any[]`：宿主函数的调用点形态不受本工具控制，参数个数不做硬约束。
        let sig = if ps.is_empty() {
            "..._args: any[]".to_string()
        } else {
            format!("{}, ..._rest: any[]", ps.join(", "))
        };
        let _ = writeln!(s, "  var {}: ({}) => {};", f.name, sig, f.ret);
    }
    for (n, t) in &values {
        let _ = writeln!(s, "  var {n}: {t};");
    }
    s.push_str("}\n\nexport {};\n\n");
    s.push_str("const g = globalThis as any;\n");
    for f in &fns {
        let _ = writeln!(
            s,
            "g.{} ??= (..._args: any[]) => {{ throw new Error(\"{} 未由宿主注入\"); }};",
            f.name, f.name
        );
    }
    // 值型全局同样「未注入即报错」：用 getter 兜底，读取时抛，写入由宿主覆盖
    for (n, _) in &values {
        let _ = writeln!(
            s,
            "if (!Object.prototype.hasOwnProperty.call(g, \"{n}\")) {{\n  Object.defineProperty(g, \"{n}\", {{ configurable: true, get() {{ throw new Error(\"{n} 未由宿主注入\"); }} }});\n}}"
        );
    }
    s
}

/// 值型宿主全局的 TS 类型。只覆盖已知的值型全局，其余按 `any` 兜底。
fn value_ty(name: &str) -> &'static str {
    match name {
        "isPreview" => "boolean",
        _ => "any",
    }
}

/// 从源码里认顶层导出名（只认 `export [async] function|const|let|class NAME` 与 `export default`）。
/// 不依赖 AST 的 `exported` 标记——那个会把嵌套函数也算进来。
fn exported_names(src: &str) -> Vec<String> {
    let mut out = Vec::new();
    let b = src.as_bytes();
    let mut i = 0usize;
    while let Some(p) = src[i..].find("export ") {
        let mut j = i + p + 7;
        i = j;
        for kw in ["async ", "default ", "declare ", "abstract "] {
            if src[j..].starts_with(kw) {
                j += kw.len();
            }
        }
        let mut kind = "";
        for kw in [
            "function ",
            "const ",
            "let ",
            "var ",
            "class ",
            "interface ",
            "type ",
        ] {
            if src[j..].starts_with(kw) {
                kind = kw;
                break;
            }
        }
        if kind.is_empty() {
            continue;
        }
        j += kind.len();
        // `function* name`、`async function main`
        while j < b.len() && (b[j] == b'*' || b[j] == b' ') {
            j += 1;
        }
        let start = j;
        while j < b.len() {
            let c = b[j];
            if c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c >= 0x80 {
                j += 1;
            } else {
                break;
            }
        }
        if j > start {
            out.push(src[start..j].to_string());
        }
    }
    out
}

/// 把不能作为 TS 类型名的 `Named` 洗成 `Record<string, any>`，并让 `opaque` 类型也落到 AnyObj。
/// apply 直接读原始槽（没跑 analyze 的具名消解），这一步是它自己的守卫。
fn sanitize(
    t: &crate::ty::Ty,
    typedefs: &std::collections::BTreeSet<String>,
    opaque: &std::collections::BTreeSet<String>,
) -> crate::ty::Ty {
    use crate::ty::Ty;
    match t {
        Ty::Named(n) => {
            if crate::ty::is_rendered_generic(n) {
                // `Set<string>` 这类已经渲染好的泛型串：直接落地，别洗成 AnyObj
                Ty::Named(n.clone())
            } else if !crate::ty::is_type_ident(n) {
                Ty::AnyObj
            } else if opaque.contains(n) && !typedefs.contains(n) {
                // `opaque` 与传输层载荷（Graphql/Golang/Json）都没有可用结构 → Record<string, any>
                Ty::AnyObj
            } else {
                Ty::Named(n.clone())
            }
        }
        Ty::Array(x) => Ty::Array(Box::new(sanitize(x, typedefs, opaque))),
        Ty::Opt(x) => Ty::Opt(Box::new(sanitize(x, typedefs, opaque))),
        Ty::Rec(x) => Ty::Rec(Box::new(sanitize(x, typedefs, opaque))),
        Ty::Obj(fs) => Ty::Obj(
            fs.iter()
                .map(|(k, v)| (k.clone(), sanitize(v, typedefs, opaque)))
                .collect(),
        ),
        Ty::Union(xs) => Ty::Union(xs.iter().map(|x| sanitize(x, typedefs, opaque)).collect()),
        Ty::Fn(args, ret) => Ty::Fn(
            args.iter().map(|a| sanitize(a, typedefs, opaque)).collect(),
            Box::new(sanitize(ret, typedefs, opaque)),
        ),
        other => other.clone(),
    }
}

/// 收集 `Ty` 里出现的所有具名类型（`Array<Order>`、`{a: Route}` 都要能挖出来）。
pub fn named_types(t: &crate::ty::Ty, out: &mut std::collections::BTreeSet<String>) {
    use crate::ty::Ty;
    match t {
        Ty::Named(n) => {
            out.insert(n.clone());
        }
        Ty::Array(x) | Ty::Opt(x) | Ty::Rec(x) => named_types(x, out),
        Ty::Obj(fs) => {
            for (_, v) in fs {
                named_types(v, out);
            }
        }
        Ty::Union(xs) => {
            for x in xs {
                named_types(x, out);
            }
        }
        Ty::Fn(args, ret) => {
            for a in args {
                named_types(a, out);
            }
            named_types(ret, out);
        }
        _ => {}
    }
}

/// 语料 `@typedef`/`@property` → 全局声明。`_types.d.ts` 是脚本级文件，不需要 import。
fn render_types_dts(
    typedefs: &BTreeMap<String, crate::ty::Ty>,
    missing: &std::collections::BTreeSet<String>,
) -> String {
    use crate::ty::Ty;
    let tnames: std::collections::BTreeSet<String> = typedefs.keys().cloned().collect();
    let none: std::collections::BTreeSet<String> = Default::default();
    let mut s = String::from(
        "// 由 jsdoc2ts 生成，勿手改。\n\
         // 语料里所有 @typedef/@property 的全局声明，供 out/ts 里各处具名类型引用。\n\n",
    );
    for (name, ty) in typedefs {
        match ty {
            Ty::Obj(fields) if !fields.is_empty() => {
                // JSDoc 的 `@property {string} profile.name` 记的是**扁平路径**，代码访问却是嵌套的
                // （`user.profile.name`）。所以带点的键要还原成嵌套对象，否则每个访问点都报 TS2339。
                let mut tree: BTreeMap<String, Node> = BTreeMap::new();
                for (k, v) in fields {
                    let (key, opt) = if k.starts_with('[') && k.ends_with(']') {
                        (k.trim_matches(|c| c == '[' || c == ']'), true)
                    } else {
                        (k.as_str(), false)
                    };
                    let vt = sanitize(v, &tnames, &none);
                    // 可选属性的 `|undefined` 已由 `?` 表达，再叠一个 `| null` / `| undefined` 只是噪音。
                    let rendered = if opt {
                        render_optional(&vt)
                    } else {
                        vt.render()
                    };
                    insert_dotted(&mut tree, key, opt, rendered);
                }
                let _ = writeln!(s, "declare interface {name} {{");
                render_nodes(&mut s, &tree, 1);
                s.push_str("}\n");
            }
            _ => {
                let vt = sanitize(ty, &tnames, &none);
                let _ = writeln!(s, "declare type {name} = {};", vt.render());
            }
        }
    }
    if !missing.is_empty() {
        s.push_str("\n// 下面这些名字在语料里既没有 @typedef、也不在内置表里：先按 any 落地，M3 后续补形状。\n");
        for name in missing {
            let _ = writeln!(s, "declare type {name} = any;");
        }
    }
    s
}

/// 可选属性的类型渲染：`?` 已经表达了"可能缺席"，把 `undefined` 臂去掉，`Opt` 拆一层。
fn render_optional(t: &crate::ty::Ty) -> String {
    use crate::ty::Ty;
    match t {
        Ty::Opt(inner) => inner.render(),
        Ty::Union(xs) => {
            let kept: Vec<String> = xs
                .iter()
                .filter(|x| !matches!(x, Ty::Undefined))
                .map(|x| x.render())
                .collect();
            if kept.is_empty() {
                "any".to_string()
            } else {
                kept.join(" | ")
            }
        }
        other => other.render(),
    }
}

/// `_types.d.ts` 里一个键节点：叶子带类型，分支是嵌套对象。
enum Node {
    /// 叶子。键尾 `[]` 已在 `insert_dotted` 里就地包成 `Array<T>`。
    Leaf { ty: String, opt: bool },
    /// 嵌套对象。`arr` 表示这一层是数组：`a[].b` → `a: { b: … }[]`
    /// （SDL 里 `[Facet!]` 这类列表，扁平路径本身表达不了，只能靠 `[]` 标）。
    Obj {
        fields: BTreeMap<String, Node>,
        arr: bool,
    },
}

impl Node {
    /// 该字段是否可以缺席：叶子看 `opt`；嵌套对象在**所有**子字段都可选时才可缺席
    /// （`@property {string} [taskInfo.total]` 全可选的容器，本身就表示"可能不传这个容器"）。
    fn is_optional(&self) -> bool {
        match self {
            Node::Leaf { opt, .. } => *opt,
            Node::Obj { fields, .. } => {
                !fields.is_empty() && fields.values().all(|n| n.is_optional())
            }
        }
    }
}

/// 按 `.` 切开的键插进树里（`profile.name` → `profile: { name }`）。
fn insert_dotted(root: &mut BTreeMap<String, Node>, key: &str, opt: bool, ty: String) {
    let mut parts = key.split('.').filter(|p| !p.is_empty()).peekable();
    let mut cur = root;
    loop {
        let Some(raw) = parts.next() else { return };
        // `a[]` = 这一层是数组。扁平路径只有 `.`，表达不了 SDL 的 `[T!]`，
        // 靠键尾这两个字符补上：`a[].b` → `a: { b: … }[]`。
        let (seg, arr) = match raw.strip_suffix("[]") {
            Some(stripped) => (stripped, true),
            None => (raw, false),
        };
        if parts.peek().is_none() {
            let ty = if arr { format!("Array<{ty}>") } else { ty };
            cur.insert(seg.to_string(), Node::Leaf { ty, opt });
            return;
        }
        let e = cur.entry(seg.to_string()).or_insert_with(|| Node::Obj {
            fields: BTreeMap::new(),
            arr,
        });
        if !matches!(e, Node::Obj { .. }) {
            *e = Node::Obj {
                fields: BTreeMap::new(),
                arr,
            };
        }
        match e {
            Node::Obj { fields, arr: a } => {
                // 任一处标了 `[]`，这一层就是数组（同一字段在不同路径里重复出现）
                *a |= arr;
                cur = fields;
            }
            Node::Leaf { .. } => return,
        }
    }
}

fn render_nodes(s: &mut String, m: &BTreeMap<String, Node>, depth: usize) {
    let pad = "  ".repeat(depth);
    for (k, v) in m {
        let key = crate::project::key(k);
        match v {
            Node::Leaf { ty, opt, .. } => {
                let _ = writeln!(s, "{pad}{key}{}: {ty};", if *opt { "?" } else { "" });
            }
            Node::Obj { fields, arr } => {
                let q = if v.is_optional() { "?" } else { "" };
                let _ = writeln!(s, "{pad}{key}{q}: {{");
                render_nodes(s, fields, depth + 1);
                let _ = writeln!(s, "{pad}}}{};", if *arr { "[]" } else { "" });
            }
        }
    }
}

/// `out/FIXES.md`：投影侧机械修复的逐条清单（语料 JS 不动，只改 `out/ts`）。
fn render_fixes_md(rep: &ApplyReport) -> String {
    let mut s = String::new();
    s.push_str("# 投影侧机械修复清单\n\n");
    s.push_str(
        "这些改写**只出现在 `out/ts`**，语料 JS 一字未动。每条都是运行时等价的插入式改写：\n\n",
    );
    s.push_str("- `null-guard`：可空调用结果在作用域内从不判空却直接被解引用时，语句后插 `if (x == null) throw`。原本 null 走到解引用就会抛 `TypeError`，改动只涉及抛错点与消息。\n");
    s.push_str(
        "- `date-arith`：两侧都是 `Date` 的 `-` 各补 `.getTime()`（与 `valueOf()` 逐位相同）。\n\n",
    );
    s.push_str(&format!(
        "本轮：文件 **{}** / null 守卫 **{}** / Date 操作数 **{}**\n\n",
        rep.projected_fix_files, rep.projected_null_guard, rep.projected_date_arith
    ));
    if rep.fix_items.is_empty() {
        s.push_str("（本轮没有需要修复的位置）\n");
        return s;
    }
    for it in &rep.fix_items {
        s.push_str(&format!("- {it}\n"));
    }
    s
}

/// 生成 `_compat.d.ts`：把 `lib.es5` 里过窄的全局签名补成 JS 规范的实际语义。
///
/// `parseInt` / `parseFloat` 的形参在 lib 里写的是 `string`，但规范第一步是
/// `ToString(string)` —— 传 number 完全合法，`parseInt(1.5 * 100)` 这类写法在语料里很常见。
/// 这里补一条放行的重载（与 lib 的签名合并成重载列表，原签名继续生效），
/// **只放宽类型，不产生 any，也不改任何运行时代码**。
fn render_compat_dts() -> String {
    "// 由 jsdoc2ts 生成：补 lib.es5 里过窄的全局签名，只放宽类型、不改运行时。\n\
     // parseInt/parseFloat 规范第一步是 ToString(string)，传 number 是合法的。\n\
     declare function parseInt(string: string | number, radix?: number): number;\n\
     declare function parseFloat(string: string | number): number;\n"
        .to_string()
}

fn render_tsconfig() -> String {
    "{\n\
     \x20 // 由 jsdoc2ts 生成：out/ts 是纯中间产物，只用来做类型检查/编译\n\
     \x20 \"compilerOptions\": {\n\
     \x20   \"target\": \"ESNext\",\n\
     \x20   \"module\": \"ESNext\",\n\
     \x20   \"moduleResolution\": \"bundler\",\n\
     \x20   \"strict\": true,\n\
     \x20   \"noEmit\": true,\n\
     \x20   \"skipLibCheck\": true,\n\
     \x20   \"allowJs\": false,\n\
     \x20   \"types\": []\n\
     \x20 },\n\
     \x20 \"include\": [\"**/*.ts\"]\n\
     }\n"
    .to_string()
}

/// 转译步骤的实现（`transpile` 流水线里的 fix 步）：读配置 → 逐文件改写 → 写 `out/ts` + 三个生成物。
///
/// `write_back` 为真时，投影侧的机械修复额外写回语料 JS；默认只落在 `out/ts`。
pub fn run(
    config_path: &Path,
    out_dir: Option<&Path>,
    write_back: bool,
) -> Result<ApplyReport, Box<dyn std::error::Error>> {
    let (cfg, base) = Config::load(config_path)?;
    let root = cfg.corpus_root(&base);
    let entries: Vec<(String, String)> = cfg
        .entry
        .iter()
        .map(|e| (e.path.clone(), e.kind.clone()))
        .collect();
    let files = corpus::collect(&root, &entries, &cfg.libs.roots, &cfg.alias);

    let out = match out_dir {
        Some(p) => p.to_path_buf(),
        None => base.join(&cfg.apply.out),
    };
    std::fs::create_dir_all(&out)?;

    let transport: std::collections::BTreeSet<String> =
        cfg.transport.transport_fns.iter().cloned().collect();
    let dsl: std::collections::BTreeSet<String> = cfg.dsl.ctors.iter().cloned().collect();
    let ctx = slots::Ctx {
        transport_fns: &transport,
        dsl_ctors: &dsl,
    };

    let mut rep = ApplyReport::default();
    let mut exported: BTreeMap<String, Vec<String>> = BTreeMap::new();

    // 第一遍：读全部源文件 + 收集 @typedef（跨文件可见：声明在某个 js/*.js 里，别处也在用）
    let mut all: Vec<(String, String)> = Vec::new();
    let mut typedefs: BTreeMap<String, crate::ty::Ty> = BTreeMap::new();
    let mut raw_rets: BTreeMap<String, crate::ty::Ty> = BTreeMap::new();
    for f in &files {
        match std::fs::read_to_string(&f.abs) {
            Ok(s) => {
                for d in jsdoc::scan(&s) {
                    for (k, v) in d.typedefs.iter() {
                        typedefs.entry(k.clone()).or_insert_with(|| v.clone());
                    }
                    if let (Some(n), Some(r)) = (d.function_name.clone(), d.returns.clone()) {
                        raw_rets.entry(n).or_insert(r);
                    }
                }
                all.push((f.rel.clone(), s));
            }
            Err(e) => rep.errors.push(format!("{}: {e}", f.rel)),
        }
    }

    // 载荷类型（Graphql/Golang/Json）即便语料里写了 `@typedef {Object}`，也不该当结构用：
    // 它们的真实形状来自 SDL 投影，投影接进来之前一律 `Record<string, any>`。
    for p in &cfg.transport.payload_types {
        typedefs.remove(p);
    }
    let typedef_names: std::collections::BTreeSet<String> = typedefs.keys().cloned().collect();
    // `opaque` 之外，传输层载荷也一律洗成 `Record<string, any>`。
    let opaque: std::collections::BTreeSet<String> = cfg
        .types
        .opaque
        .iter()
        .chain(cfg.transport.payload_types.iter())
        .cloned()
        .collect();

    // 被调函数的返回形状（R55′）：`const m = getMap()` 要按它的 `@returns` 打开键位。
    // 名字取自函数声明本身（Ret 槽），不依赖 `@function` 标签——语料里大量函数只有
    // `@returns` 没有 `@function`，靠标签取会整片漏掉（`getBanknameMap` 就是一例）。
    let mut ret_types: BTreeMap<String, String> = BTreeMap::new();
    for (rel, src) in &all {
        let (fns, _) = slots::analyze_file(rel, src, &ctx);
        for f in &fns {
            if f.name.is_empty() {
                continue;
            }
            for s in &f.slots {
                if s.kind == SlotKind::Ret && s.source != crate::slots::Source::Any {
                    ret_types
                        .entry(f.name.clone())
                        .or_insert_with(|| s.ty.render());
                    break;
                }
            }
        }
    }
    for (n, t) in raw_rets.iter() {
        ret_types
            .entry(n.clone())
            .or_insert_with(|| sanitize(t, &typedef_names, &opaque).render());
    }

    // 机械修复的两层含义：
    //   ① 恒做（投影侧）：语义无损的机械修复只应用到**内存中的源码**，只体现在 `out/ts`；
    //   ② `write_back=true`：额外把修复写回语料 JS 本身。
    // 语料一字不动也能让 `out/ts` 过 strict —— 这是"最终产物只有 TS"路线的默认形态。
    {
        // 可空被调者：按每个函数的 Ret 槽（而不是 JSDoc 的 `@function` 标签）取，
        // 语料里 `golang()` 这类函数只有 `@returns {Promise<Object|null>}`，没有 `@function`
        let mut nullable_fns: std::collections::BTreeSet<String> =
            std::collections::BTreeSet::new();
        for (rel, src) in &all {
            let (fns, _) = slots::analyze_file(rel, src, &ctx);
            for f in &fns {
                for s in &f.slots {
                    if s.kind == SlotKind::Ret && crate::fix::ty_nullable(&s.ty) {
                        nullable_fns.insert(f.name.clone());
                    }
                }
            }
        }
        for (rel, src) in all.iter_mut() {
            let (edits, f) = crate::fix::plan(src, &nullable_fns);
            if edits.is_empty() {
                continue;
            }
            let new_src = crate::fix::apply(src, edits);
            if write_back {
                if let Some(x) = files.iter().find(|x| &x.rel == rel) {
                    std::fs::write(&x.abs, &new_src)?;
                }
                rep.fix_files += 1;
                rep.fixed_null_guard += f.null_guard;
                rep.fixed_date_arith += f.date_arith;
            }
            rep.projected_fix_files += 1;
            rep.projected_null_guard += f.null_guard;
            rep.projected_date_arith += f.date_arith;
            for it in &f.items {
                rep.fix_items.push(format!("{rel} {it}"));
            }
            *src = new_src;
        }
    }

    // L4 投影要 SDL：没有就退化成"不投影"（`graphql()` 返回值仍是 `Record<string, any>`）
    let schema = if cfg.projection.schema.is_empty() {
        None
    } else {
        let p = base.join(&cfg.projection.schema);
        match std::fs::read_to_string(&p) {
            Ok(s) => Some(crate::schema::parse(&s)),
            Err(e) => {
                rep.errors
                    .push(format!("projection.schema {}: {e}", p.display()));
                None
            }
        }
    };

    // 第二遍：改写并落盘
    let host_names = host_names(&cfg.apply, &root);
    let mut referenced: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut stubs: BTreeMap<String, String> = BTreeMap::new();
    for (rel, src) in &all {
        let (fns, _errf) = slots::analyze_file(rel, src, &ctx);
        // lib 里只有 JSDoc 的宿主桩（`@function gql` 这种）→ 落 `_globals.d.ts`
        if cfg
            .libs
            .roots
            .iter()
            .any(|r| rel.starts_with(&format!("{r}/")) || rel == r)
        {
            for (n, decl) in scan_host_stubs(src) {
                // `_host.ts` 已经为这些名字发过 `declare global`，再落一份就是 TS2300
                if host_names.contains(&n) {
                    continue;
                }
                stubs.entry(n).or_insert(decl);
            }
        }
        exported.insert(rel.clone(), exported_names(src));
        for f in &fns {
            let mut local: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
            for s in &f.slots {
                if s.kind == SlotKind::Param || s.kind == SlotKind::Ret {
                    named_types(&sanitize(&s.ty, &typedef_names, &opaque), &mut local);
                }
            }
            // `@template T` 的 T 由函数自己声明，不该落成全局 `type T`
            for tp in &f.type_params {
                local.remove(tp);
            }
            referenced.extend(local);
        }
        let (mut text, ann, imp, docs, kept, proj_n) = render(
            rel,
            src,
            &fns,
            &cfg.alias,
            &typedef_names,
            &opaque,
            &transport,
            &ret_types,
            schema.as_ref(),
        );
        rep.annotations += ann;
        rep.imports += imp;
        rep.docs_removed += docs;
        rep.kept_typedef_docs += kept;
        rep.projected += proj_n;
        rep.files += 1;

        let rel_ts = rel
            .rsplit_once('.')
            .map(|(a, _)| format!("{a}.ts"))
            .unwrap_or_else(|| format!("{rel}.ts"));
        let dst = out.join(rel_ts.replace('/', std::path::MAIN_SEPARATOR_STR));
        if let Some(p) = dst.parent() {
            std::fs::create_dir_all(p)?;
        }
        // 调了宿主全局的文件，必须自己把 `_host` 挂上（类型靠 declare global，运行期靠这条 import）
        if uses_host(src, &host_names) && !text.contains("_host\"") {
            text.insert_str(0, &format!("import \"{}\";\n", relative_spec(rel, "_host")));
            rep.host_imports += 1;
        }
        std::fs::write(&dst, text)?;
    }

    // 名字解析：语料 typedef + TS 全局内置 + `[types] opaque` 之外的一律算缺
    let known: std::collections::BTreeSet<String> = [
        "Date",
        "RegExp",
        "Error",
        "Partial",
        "Required",
        "Readonly",
        "Pick",
        "Omit",
        "NonNullable",
        "ReturnType",
        "Awaited",
        "Uint8Array",
        "ArrayBuffer",
        "Blob",
        "Promise",
        "Array",
        "Record",
        "Map",
        "Set",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let missing: std::collections::BTreeSet<String> = referenced
        .into_iter()
        .filter(|n| !typedefs.contains_key(n) && !known.contains(n) && crate::ty::is_type_ident(n))
        .collect();
    rep.missing_types = missing.iter().cloned().collect();

    // 宿主桩：已经列在 `[apply] host_globals` 里的不重复声明（`_host.ts` 已发）
    for g in &cfg.apply.host_globals {
        stubs.remove(g);
    }
    let mut globals = String::from(
        "// 由 jsdoc2ts 生成，勿手改。\n\
         // 只在 JSDoc 里声明过、AST 里没有函数体的宿主函数（`js/rust.js` 那种）。\n\
         // 运行时由宿主注入，这里只负责让类型系统看得见它们。\n\n",
    );
    for decl in stubs.values() {
        globals.push_str(decl);
        globals.push('\n');
    }
    std::fs::write(out.join("_globals.d.ts"), globals)?;

    std::fs::write(
        out.join("_types.d.ts"),
        render_types_dts(&typedefs, &missing),
    )?;
    std::fs::write(out.join("_host.ts"), render_host(&cfg.apply, &root))?;
    std::fs::write(out.join("_compat.d.ts"), render_compat_dts())?;
    // 入口注册表（`_entry.ts` / ROUTES）由入口项目负责生成，本工具只负责转 TS。
    std::fs::write(out.join("tsconfig.json"), render_tsconfig())?;
    // 机械修复清单：与 `ts/` 同级的 `FIXES.md`（只投影、语料不动），供逐条审阅与回归比对
    let fixes_dir = out
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| out.clone());
    std::fs::write(fixes_dir.join("FIXES.md"), render_fixes_md(&rep))?;
    rep.entry_files = files
        .iter()
        .filter(|f| {
            entries
                .iter()
                .any(|(p, _)| f.rel.starts_with(&format!("{p}/")) || f.rel == *p)
        })
        .filter(|f| exported.get(&f.rel).map(|v| !v.is_empty()).unwrap_or(false))
        .count();
    Ok(rep)
}

/// 供测试：把生成物目录算出来（与 `run` 一致）。
pub fn resolve_out(cfg: &Config, base: &Path) -> PathBuf {
    base.join(&cfg.apply.out)
}

/// 供测试：单文件改写但不需要 corpus。
pub fn render_for_test(src: &str, rel: &str, fns: &[slots::FnReport]) -> String {
    render(
        rel,
        src,
        fns,
        &BTreeMap::new(),
        &Default::default(),
        &Default::default(),
        &Default::default(),
        &BTreeMap::new(),
        None,
    )
    .0
}

/// 让 `SlotKind`/`Source` 的导入不被优化掉（apply 只读 `Slot.ty`）。
const _: fn(SlotKind, Source) = |_, _| {};

#[cfg(test)]
mod tests {
    use super::*;

    /// 值型宿主全局（`isPreview` 是布尔）不能按函数声明，
    /// 否则语料里 `isPreview ? a : b` 会被 TS 判成恒真（TS2774）。
    #[test]
    fn host_values_declared_as_variables_not_functions() {
        let cfg = Apply {
            host_values: vec!["isPreview".to_string()],
            ..Apply::default()
        };
        let out = render_host(&cfg, Path::new("."));
        assert!(
            out.contains("var isPreview: boolean;"),
            "值型全局应声明成变量：{out}"
        );
        assert!(
            !out.contains("var isPreview: ("),
            "值型全局不该是函数签名：{out}"
        );
        assert!(
            !out.contains("g.isPreview ??="),
            "值型全局不该走函数桩：{out}"
        );
        assert!(
            out.contains("hasOwnProperty.call(g, \"isPreview\")"),
            "值型全局要有未注入即报错的兜底：{out}"
        );
    }

    /// 未列入 `host_values` 的仍是函数，语义不变。
    #[test]
    fn host_globals_stay_functions() {
        let cfg = Apply::default();
        let out = render_host(&cfg, Path::new("."));
        assert!(out.contains("var debug: ("), "{out}");
        assert!(out.contains("g.debug ??="), "{out}");
    }

    /// R34′：形参被 `x[expr]` 动态索引时，不再把签名改成 `T & Record<string, any>`
    /// （交叉要求两侧同时满足，调用点传 `Order`/裸 `Record` 都报 TS2345），
    /// 改为在索引点就地 cast——签名不动，索引照旧放行。
    #[test]
    fn index_site_casts_instead_of_widening_param() {
        let src = "/**\n * @param {Order} o\n */\nfunction f(o) { return o[k]; }\n";
        let (fns, _) = slots::analyze_file(
            "a.js",
            src,
            &slots::Ctx {
                transport_fns: &Default::default(),
                dsl_ctors: &Default::default(),
            },
        );
        let out = render_for_test(src, "a.js", &fns);
        assert!(
            out.contains("(o as Record<string, any>)[k]"),
            "索引点应就地 cast：{out}"
        );
        assert!(
            !out.contains("& Record<string, any>) {") && !out.contains(": Order & "),
            "签名不该再被交叉打开：{out}"
        );
    }

    #[test]
    fn object_entries_on_any_arg_casts_it() {
        // `Object.entries(any)` 的元素会被 TS 推成 `{}`，`v.trim()` 于是报 TS2339。
        // 实参就地 cast，元素回到 `any`。
        let src = "/**\n * @param {Object} p\n */\nfunction f(p) {\n  const m = p[\"k\"];\n  for (const [k, v] of Object.entries(m)) { if (!v || v.trim() === \"\") { throw k; } }\n}\n";
        let (fns, _) = slots::analyze_file(
            "a.js",
            src,
            &slots::Ctx {
                transport_fns: &Default::default(),
                dsl_ctors: &Default::default(),
            },
        );
        let out = render_for_test(src, "a.js", &fns);
        assert!(
            out.contains("Object.entries(m as Record<string, any>)"),
            "any 实参应就地 cast：{out}"
        );
    }

    #[test]
    fn object_entries_on_typed_collection_not_cast() {
        // 已知类型的实参不动：`Object.entries` 对数组/具名形状本来就成立
        let src = "/**\n * @param {Array} list\n */\nfunction f(list) {\n  return Object.entries(list).length;\n}\n";
        let (fns, _) = slots::analyze_file(
            "a.js",
            src,
            &slots::Ctx {
                transport_fns: &Default::default(),
                dsl_ctors: &Default::default(),
            },
        );
        let out = render_for_test(src, "a.js", &fns);
        assert!(
            !out.contains("as Record<string, any>)"),
            "已知类型不该被 cast：{out}"
        );
    }

    #[test]
    fn dotted_keys_nest_into_objects() {
        // `@property {string} profile.name` → `profile: { name: string }`
        let mut tree: BTreeMap<String, Node> = BTreeMap::new();
        insert_dotted(&mut tree, "profile.name", false, "string".to_string());
        insert_dotted(&mut tree, "profile.id", true, "string".to_string());
        insert_dotted(&mut tree, "account.code", false, "string".to_string());
        let mut out = String::new();
        render_nodes(&mut out, &tree, 1);
        assert!(out.contains("profile: {"), "{out}");
        assert!(out.contains("name: string;"), "{out}");
        assert!(out.contains("id?: string;"), "{out}");
        assert!(out.contains("account: {"), "{out}");
        assert!(!out.contains("profile.name"), "扁平键必须被拆开: {out}");
    }

    #[test]
    fn non_identifier_keys_are_quoted() {
        let mut tree: BTreeMap<String, Node> = BTreeMap::new();
        insert_dotted(&mut tree, "订单-编码", false, "string".to_string());
        let mut out = String::new();
        render_nodes(&mut out, &tree, 1);
        assert!(out.contains("\"订单-编码\": string;"), "{out}");
    }

    #[test]
    fn undefined_union_property_is_optional() {
        // `@property {string|undefined} task_center_user_pk` 是"字段可能缺席"的语料主写法，
        // 落成 `task_center_user_pk?: string`——而不是必填的 `string | null`。
        let src = "/**\n\
                   * @typedef CancelExtra\n\
                   * @type {object}\n\
                   * @property {string} cancel_reason\n\
                   * @property {string|undefined} task_center_user_pk\n\
                   * @property {string} [acc_name]\n\
                   */\n\
                   function f() {}\n";
        let docs = crate::jsdoc::scan(src);
        let mut typedefs: BTreeMap<String, crate::ty::Ty> = BTreeMap::new();
        for d in &docs {
            for (k, v) in &d.typedefs {
                typedefs.insert(k.clone(), v.clone());
            }
        }
        let out = render_types_dts(&typedefs, &Default::default());
        assert!(out.contains("cancel_reason: string;"), "{out}");
        assert!(out.contains("task_center_user_pk?: string;"), "{out}");
        assert!(out.contains("acc_name?: string;"), "{out}");
        assert!(!out.contains("string | null"), "{out}");
    }

    #[test]
    fn dotted_path_with_brackets_marks_array() {
        // 扁平路径只有 `.`，表达不了 SDL 的 `[Facet!]`：`a[].b` 必须落成 `a: { b: … }[]`，
        // 否则代码里的 `a.length` / `a[0]` 全被当成"对对象取 length"。
        let mut tree: BTreeMap<String, Node> = BTreeMap::new();
        insert_dotted(&mut tree, "waybill.recv[].at", false, "string".to_string());
        insert_dotted(
            &mut tree,
            "waybill.recv[].operator",
            false,
            "string".to_string(),
        );
        insert_dotted(&mut tree, "waybill.plain.at", false, "string".to_string());
        let mut out = String::new();
        render_nodes(&mut out, &tree, 1);
        assert!(out.contains("}[];"), "{out}");
        assert!(out.contains("recv: {"), "{out}");
    }

    #[test]
    fn leaf_bracket_becomes_array_type() {
        let mut tree: BTreeMap<String, Node> = BTreeMap::new();
        insert_dotted(&mut tree, "tags[]", false, "string".to_string());
        let mut out = String::new();
        render_nodes(&mut out, &tree, 1);
        assert!(out.contains("tags: Array<string>;"), "{out}");
    }

    #[test]
    fn nested_object_with_all_optional_children_is_optional() {
        // `@property {string} [taskInfo.total]` 全可选的容器：容器本身也应可缺席，
        // 否则 `Record<string, any>` 实参（外部 HTTP 请求体）过不了 arity/形状检查。
        let src = "/**\n\
                   * @typedef AINotifyParams\n\
                   * @type {object}\n\
                   * @property {string} [appid]\n\
                   * @property {string} [taskInfo.name]\n\
                   * @property {string} [taskInfo.seqNo]\n\
                   * @property {string} top\n\
                   */\n\
                   function f() {}\n";
        let docs = crate::jsdoc::scan(src);
        let mut typedefs: BTreeMap<String, crate::ty::Ty> = BTreeMap::new();
        for d in &docs {
            for (k, v) in &d.typedefs {
                typedefs.insert(k.clone(), v.clone());
            }
        }
        let out = render_types_dts(&typedefs, &Default::default());
        assert!(out.contains("taskInfo?: {"), "{out}");
        assert!(out.contains("name?: string;"), "{out}");
        // 必填叶子让容器保持必填（不能因为"有可选子字段"就把容器放松）
        let src2 = "/**\n\
                    * @typedef P\n\
                    * @type {object}\n\
                    * @property {string} [a.b]\n\
                    * @property {string} a.c\n\
                    */\n\
                    function g() {}\n";
        let mut t2: BTreeMap<String, crate::ty::Ty> = BTreeMap::new();
        for d in &crate::jsdoc::scan(src2) {
            for (k, v) in &d.typedefs {
                t2.insert(k.clone(), v.clone());
            }
        }
        let out2 = render_types_dts(&t2, &Default::default());
        assert!(out2.contains("a: {"), "{out2}");
        assert!(!out2.contains("a?: {"), "{out2}");
    }

    fn parse_js(src: &str) -> &'static oxc_ast::ast::Program<'static> {
        // 测试里泄漏 allocator，让 AST 活到进程结束
        let alloc: &'static Allocator = Box::leak(Box::new(Allocator::default()));
        let src: &'static str = Box::leak(src.to_string().into_boxed_str());
        let ret = oxc_parser::Parser::new(alloc, src, SourceType::mjs()).parse();
        Box::leak(Box::new(ret.program))
    }

    #[test]
    fn template_tag_emits_generic_parameters() {
        // `@template T` 必须落成 `function f<T>(obj: T): T`，
        // 否则 T 会被当成未声明的命名类型（`type T = any`），泛型白写。
        let src = "/**\n * @template T\n * @param {T} obj\n * @returns {T}\n */\nfunction ident(obj) {\n  return obj;\n}\n";
        let fns = crate::slots::analyze_file(
            "a.js",
            src,
            &crate::slots::Ctx {
                transport_fns: &Default::default(),
                dsl_ctors: &Default::default(),
            },
        )
        .0;
        let (text, ..) = render(
            "a.js",
            src,
            &fns,
            &Default::default(),
            &Default::default(),
            &Default::default(),
            &Default::default(),
            &Default::default(),
            None,
        );
        assert!(text.contains("function ident<T>(obj: T)"), "{text}");
        assert!(text.contains(": T"), "返回类型要保住 T: {text}");
        assert!(!text.contains(": any"), "T 不能被当 any: {text}");
    }

    #[test]
    fn jsdoc_cast_becomes_as_expression() {
        // 表达式级 JSDoc cast：实现返回 `Record<string, any>`，对外契约是具体形状时，
        // 把信任点写进代码（`(resp as X)`），既不用 any 兜底，也不放宽 @returns。
        let src = "/**\n * @param {string} a\n * @returns {GZCTPayResp}\n */\nfunction f(a) {\n  const resp = golang(\"x\", {});\n  return /** @type {GZCTPayResp} */ (resp);\n}\n";
        let fns = crate::slots::analyze_file(
            "a.js",
            src,
            &crate::slots::Ctx {
                transport_fns: &Default::default(),
                dsl_ctors: &Default::default(),
            },
        )
        .0;
        let (text, ..) = render(
            "a.js",
            src,
            &fns,
            &Default::default(),
            &Default::default(),
            &Default::default(),
            &Default::default(),
            &Default::default(),
            None,
        );
        assert!(text.contains("(resp as unknown as GZCTPayResp)"), "{text}");
        assert!(!text.contains("@type"), "cast 注释本身要被吃掉: {text}");
    }

    #[test]
    fn cast_paren_matcher_skips_strings_and_templates() {
        let s = r#"(a + ")" + `t${ f(")") }` + b)"#;
        let close = find_matching_paren(s, 0).expect("括号要能配平");
        assert_eq!(close, s.len() - 1, "字符串/模板串里的括号不能算数");
        assert!(find_matching_paren("(unterminated", 0).is_none());
    }

    #[test]
    fn catch_param_gets_any() {
        let program = parse_js("try { f() } catch (e) { g(e) }");
        let mut scan = CatchScan { out: Vec::new() };
        scan.visit_program(program);
        assert_eq!(scan.out.len(), 1, "catch (e) 必须补 : any");
    }

    #[test]
    fn typed_catch_param_is_left_alone() {
        let program = parse_js("try { f() } catch (e: any) { g(e) }");
        let mut scan = CatchScan { out: Vec::new() };
        scan.visit_program(program);
        assert!(scan.out.is_empty());
    }

    #[test]
    fn mutated_object_literal_is_widened() {
        let program = parse_js("const r = { code: 1 }; r.data = 2; r[key] = 3;");
        let got = scan_widen(&program.body);
        assert_eq!(got.len(), 1, "成员写入/动态索引都要触发放宽: {got:?}");
        assert!(got[0].1.contains("Record<string, any>"));
    }

    #[test]
    fn untouched_object_literal_is_not_widened() {
        let program = parse_js("const r = { code: 1 }; f(r.code);");
        assert!(scan_widen(&program.body).is_empty());
    }

    #[test]
    fn literal_key_write_keeps_literal_shape() {
        // 只在字面量已有的键上复写：字面量形状自己就接受，压成 Record 会丢掉
        // 已知形状，让 `return r` 撞上 `@returns` 的具体形状（TS2739/TS2740）。
        let program = parse_js("const r = { a: 1 }; r.a = 2;");
        assert!(scan_widen(&program.body).is_empty());
    }

    #[test]
    fn unknown_key_write_is_still_widened() {
        let program = parse_js("const r = { a: 1 }; r.b = 2;");
        let got = scan_widen(&program.body);
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(got[0].1.contains("Record<string, any>"));
    }

    #[test]
    fn empty_init_only_relaxes_mutable_bindings() {
        let program = parse_js("let a = null; var b = {}; let d = []; const c = null;");
        let mut out = Vec::new();
        EmptyInitScan { out: &mut out }.visit_program(program);
        let marks: Vec<&str> = out.iter().map(|(_, t)| t.as_str()).collect();
        assert!(marks.contains(&": any"), "let x = null 要放宽: {marks:?}");
        assert!(marks.contains(&": Record<string, any>"));
        assert!(marks.contains(&": any[]"));
        assert_eq!(out.len(), 3, "const x = null 不动: {marks:?}");
    }

    #[test]
    fn string_param_index_is_not_cast() {
        // 原始值按数字索引是合法用法（`code[10]` 返回 string），不能当成「把形参当 map」
        let src =
            "/**\n * @param {string} code\n */\nfunction f(code) { return code[10] === \"2\"; }\n";
        let (fns, _) = slots::analyze_file(
            "a.js",
            src,
            &slots::Ctx {
                transport_fns: &Default::default(),
                dsl_ctors: &Default::default(),
            },
        );
        let out = render_for_test(src, "a.js", &fns);
        assert!(!out.contains("as Record<string, any>"), "{out}");
        assert!(out.contains("code[10]"), "{out}");
    }

    #[test]
    fn arrow_params_use_jsdoc_when_all_declared() {
        // 全声明 → 按 JSDoc 渲染（含 `?`），ArrowScan 不再补 `any`
        let src = "/**\n * @param {string} [index] 索引名\n */\nconst f = async (index) => {\n  return index ? index : \"order\";\n};\n";
        let (fns, _) = slots::analyze_file(
            "a.js",
            src,
            &slots::Ctx {
                transport_fns: &Default::default(),
                dsl_ctors: &Default::default(),
            },
        );
        let out = render_for_test(src, "a.js", &fns);
        assert!(out.contains("(index?: string)"), "{out}");
        assert!(!out.contains("index?: any"), "不能同时插 any: {out}");
    }

    #[test]
    fn arrow_params_stay_any_without_jsdoc() {
        // 无声明 → 保持 `any`（不写死类型，留给调用点上下文推断）
        let src = "const f = (x, y = 1) => x + y;\n";
        let (fns, _) = slots::analyze_file(
            "a.js",
            src,
            &slots::Ctx {
                transport_fns: &Default::default(),
                dsl_ctors: &Default::default(),
            },
        );
        let out = render_for_test(src, "a.js", &fns);
        assert!(out.contains("(x: any, y: any = 1)"), "{out}");
    }

    #[test]
    fn empty_init_in_object_literal_gets_cast() {
        let program =
            parse_js("const r = { list: [], info: {}, keep: [1] }; let o = { nested: { a: [] } };");
        let mut out = Vec::new();
        EmptyInitScan { out: &mut out }.visit_program(program);
        let marks: Vec<&str> = out.iter().map(|(_, t)| t.as_str()).collect();
        assert_eq!(
            marks.iter().filter(|m| **m == " as any[]").count(),
            2,
            "{marks:?}"
        );
        assert_eq!(
            marks
                .iter()
                .filter(|m| **m == " as Record<string, any>")
                .count(),
            1,
            "{marks:?}"
        );
        assert_eq!(out.len(), 3, "非空数组不动: {marks:?}");
    }

    #[test]
    fn jsdoc_only_stub_becomes_declare_function() {
        let src = "\n/**\n * 调宿主。\n * @function gql\n * @param {string} query\n * @returns {Promise<Golang>} 结果\n */\n\n// 实现由宿主提供\nconst y = 1;\n";
        let got = scan_host_stubs(src);
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(
            got[0].1.starts_with("declare function gql(query: string)"),
            "{:?}",
            got[0].1
        );
    }

    #[test]
    fn widen_shape_only_takes_shapes() {
        let none = std::collections::BTreeSet::new();
        assert_eq!(
            widen_shape("{a: string}", &none).as_deref(),
            Some("({a: string} & Record<string, any>)")
        );
        assert_eq!(
            widen_shape("{a: string} | null", &none).as_deref(),
            Some("({a: string} & Record<string, any>) | null")
        );
        // typedef 名算形状
        let mut td = std::collections::BTreeSet::new();
        td.insert("Order".to_string());
        assert!(widen_shape("Order", &td).is_some());
        // 数组、多臂联合、any 一律不收
        assert_eq!(widen_shape("string[]", &none), None);
        assert_eq!(widen_shape("Array<{a: string}>", &none), None);
        assert_eq!(widen_shape("{a} | {b}", &none), None);
        assert_eq!(widen_shape("any", &none), None);
        assert_eq!(widen_shape("Record<string, any>", &none), None);
    }

    /// R47′/R34：顶层 `const MAP = {…}` 被**内层函数** `MAP[k]` 取用时，必须打开键位。
    /// 此前 `UsedScan` 不下钻嵌套函数，"顶层声明 × 全程序使用"实际只看顶层语句。
    #[test]
    fn computed_use_inside_nested_function_is_seen() {
        let src = "const MAP = { a: \"1\", b: \"2\" };\nfunction f(k) { return MAP[k]; }\n";
        let alloc = Allocator::default();
        let ret = oxc_parser::Parser::new(&alloc, src, SourceType::default()).parse();
        let got = scan_widen_program(&ret.program);
        assert!(
            got.iter().any(|(_, t)| t.contains("Record<string, any>")),
            "顶层声明被内层函数动态索引时必须打开键位: {got:?}"
        );
    }

    #[test]
    fn computed_binding_is_widened() {
        let src = "\nasync function go() {\n  const order = await load(code, fields);\n  const v = order[\"x\"];\n  return v;\n}\n";
        let program = parse_js(src);
        let mut computed = std::collections::BTreeSet::new();
        ComputedScan { out: &mut computed }.visit_program(program);
        assert!(computed.contains("order"));
        let text = render(
            "x.js",
            src,
            &[],
            &BTreeMap::new(),
            &Default::default(),
            &Default::default(),
            &Default::default(),
            &BTreeMap::from([("load".to_string(), "{code: string}".to_string())]),
            None,
        )
        .0;
        assert!(
            text.contains("const order: ({code: string} & Record<string, any>)"),
            "{text}"
        );
    }

    /// R34′：索引证据按函数体归属判定 —— 内层闭包算，别的函数不算。
    ///
    /// 前者决定 `const m = getMap()` 会不会被打开键位（漏认会让 TS7053 从 20 涨到 55）；
    /// 后者决定会不会被同名变量串味（误认会白写一批 `Record<string, any>`）。
    #[test]
    fn computed_scope_respects_function_bounds() {
        // 闭包：声明在外层，`m[x]` 在内层箭头里
        let src = "function go(k) { const m = load(k); return [1].map(x => m[x]); }";
        let mut scan = LocalComputedScan::default();
        scan.visit_program(parse_js(src));
        let decl = src.find("const m").unwrap() as u32 + "const m".len() as u32;
        assert!(scan.indexed_after(decl, "m"), "内层闭包里的索引必须算");

        // 串味：两个函数各有一个 `m`，只有后者被索引
        let src2 = "function a(k) { const m = load(k); return m; }\nfunction b(k) { const m = load(k); m[x]; return m; }";
        let mut scan2 = LocalComputedScan::default();
        scan2.visit_program(parse_js(src2));
        let first = src2.find("const m").unwrap() as u32 + "const m".len() as u32;
        assert!(
            !scan2.indexed_after(first, "m"),
            "别的函数里的索引不能算到本函数"
        );
    }

    #[test]
    fn declared_function_is_not_a_stub() {
        let src = "\n/**\n * @function debug\n * @param {string} a\n */\nfunction debug(a) {}\n";
        assert!(scan_host_stubs(src).is_empty());
    }

    #[test]
    fn constructor_assignments_become_class_fields() {
        let program = parse_js(
            "class E extends Error { constructor(code, scene) { super(); this.code = code; this.scene = scene; this.name = \"E\"; } }",
        );
        let mut scan = ClassFieldScan { out: Vec::new() };
        scan.visit_program(program);
        assert_eq!(scan.out.len(), 1, "一个类一次插入");
        let text = &scan.out[0].1;
        assert!(text.contains("code: any;"), "{text}");
        assert!(text.contains("scene: any;"), "{text}");
        assert!(
            !text.contains("name: any;"),
            "name 由 Error 基类声明: {text}"
        );
    }

    #[test]
    fn class_with_declared_field_is_not_duplicated() {
        let program = parse_js("class E { code: any = 1; constructor(c) { this.code = c; } }");
        let mut scan = ClassFieldScan { out: Vec::new() };
        scan.visit_program(program);
        assert!(scan.out.is_empty(), "{:?}", scan.out);
    }
}
