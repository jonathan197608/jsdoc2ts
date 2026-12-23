//! 语义无损的机械化修复（`transpile` 流水线里的投影侧步骤，`--write-back` 时也写回语料）。
//!
//! 只做两类**运行时等价**的改写，且都只插入、不删除、不重排：
//!
//! - `null-guard`：可空函数调用的结果（如 `const x = await f(...)`），若在作用域内
//!   没有任何"容忍 null"的用法（`!x` / `x == null` / `x?.` / `x ?` / `x ??`），
//!   就在语句后插 `if (x == null) throw new Error(...)`。今天 null 路径上第一次
//!   解引用本来就会抛 `TypeError`（传给判空工具函数同样会抛），异常沿同一条链
//!   上抛，改动只涉及错误消息与抛错位置。
//! - `date-arith`：两侧都是 `Date` 的 `-` 运算，两侧各补 `.getTime()`
//!   （`Date.prototype.valueOf` 返回的就是 `[[DateValue]]`，与 `getTime()` 逐位相同）。
//!
//! 两条规则都幂等：守卫本身构成"容忍 null"的用法，`.getTime()` 后的操作数不再是
//! 标识符，因此重复执行不会叠加。

use std::collections::{BTreeMap, BTreeSet};

use oxc_ast::ast::*;
use oxc_ast_visit::{walk, Visit};
use oxc_span::GetSpan;
use oxc_syntax::scope::ScopeFlags;

use crate::apply::{apply_edits, Edit};

/// 一次机械修复的结果。
#[derive(Default, Clone)]
pub(crate) struct FixReport {
    /// 插入的空值守卫条数
    pub null_guard: usize,
    /// `Date` 相减改 `.getTime()` 的操作数个数
    pub date_arith: usize,
    /// 逐条清单（`行: 变量 <- 被调者 / 动作`），落进 `out/FIXES.md` 供审阅
    pub items: Vec<String>,
}

/// 标记类别：容忍 null / 解引用。
#[derive(Clone, Copy)]
enum Slot {
    Tolerant,
    Deref,
}

/// 候选：一个可能为空值的绑定。
///
/// 两种来源：可空调用（`const x = golang(...)`，`callee` 在 `nullable_fns` 里），
/// 和可选链（`let x = a?.[k]?.split(",")`——链上任何一环缺失 `x` 就是 `undefined`，
/// 后面 `x[0]` 一样抛，只是抛 `TypeError` 而不是我们插的那句）。
struct Cand {
    scope: u32,
    name: String,
    callee: String,
    stmt_end: u32,
    opt_chain: bool,
}

#[derive(Default)]
struct FixScan {
    /// 作用域栈，`0` 表示程序顶层，否则是函数 `span.start`
    stack: Vec<u32>,
    /// 作用域内被"容忍"使用的名字（可空判断、可选链等）→ 最早的容忍位置。
    ///
    /// 存位置而不是布尔：容忍只看**解引用之前**发生过的那次。`resp.code` 在 31 行、
    /// `resp?.data` 在 35 行时，35 行的容忍不能替 31 行的解引用作保——那正是"先解引用
    /// 后判空"的真缺陷形态，必须仍然插守卫。
    tolerant: BTreeMap<(u32, String), u32>,
    /// 作用域内被解引用过的名字（`x.y` / `x[...]` / `x()`）→ 最早的解引用位置。
    /// 只有它们"null 必然抛错"，插守卫才不影响语义。
    deref: BTreeMap<(u32, String), u32>,
    /// 作用域内可证为 `Date` 的名字
    dates: BTreeSet<(u32, String)>,
    cands: Vec<Cand>,
    /// 作用域内被再次赋值的名字。可选链候选要跳过它们：`let x = a?.b` 之后若 `x = 5`，
    /// 在声明后插守卫会让原本靠重赋值兜底的路径改抛错。
    reassigned: BTreeSet<(u32, String)>,
    /// 需要补 `.getTime()` 的操作数结束位置
    operands: Vec<u32>,
}

impl<'a> FixScan {
    fn scope(&self) -> u32 {
        *self.stack.last().unwrap_or(&0)
    }

    /// 该表达式的值是 `Date`：字面 `new Date(...)`，或作用域内可证为 Date 的名字。
    fn is_date_side(&self, e: &Expression<'_>) -> bool {
        match e {
            Expression::Identifier(id) => self
                .dates
                .contains(&(self.scope(), id.name.as_str().to_string())),
            other => is_new_date(other),
        }
    }

    fn mark_ident_at(&mut self, e: &Expression<'_>, pos: u32, slot: Slot) {
        if let Expression::Identifier(id) = e {
            let key = (self.scope(), id.name.as_str().to_string());
            let map = match slot {
                Slot::Tolerant => &mut self.tolerant,
                Slot::Deref => &mut self.deref,
            };
            map.entry(key)
                .and_modify(|p| *p = (*p).min(pos))
                .or_insert(pos);
        }
    }

    /// `let x; try { x = await f(...) } catch (...)` —— 声明与 try 配对。
    ///
    /// 语料里 12 处，且 `let x;` 与 `try {` 之间常夹一行 `debug(...)`，所以不要求严格相邻，
    /// 只在后继 3 条语句内找 try。守卫的落点是整条 `try` 语句之后：插在 try 内会被自己的
    /// catch 吞掉，改变行为。
    fn scan_let_try(&mut self, stmts: &[Statement<'a>]) {
        for (i, st) in stmts.iter().enumerate() {
            let Statement::VariableDeclaration(vd) = st else {
                continue;
            };
            let Some(ts) = stmts[i + 1..].iter().take(3).find_map(|s| match s {
                Statement::TryStatement(t) => Some(t),
                _ => None,
            }) else {
                continue;
            };
            for d in &vd.declarations {
                if d.init.is_some() {
                    continue;
                }
                let Some(id) = d.id.get_binding_identifier() else {
                    continue;
                };
                let name = id.name.as_str().to_string();
                let callee = {
                    let mut probe = AwaitAssignProbe {
                        name: &name,
                        callee: None,
                    };
                    probe.visit_block_statement(&ts.block);
                    probe.callee
                };
                if let Some(callee) = callee {
                    self.cands.push(Cand {
                        scope: self.scope(),
                        name,
                        callee,
                        stmt_end: ts.span.end,
                        opt_chain: false,
                    });
                }
            }
        }
    }
}

/// `await f(...)` 或 `f(...)` → 取出调用表达式。
fn call_of<'a, 'b>(e: &'b Expression<'a>) -> Option<&'b CallExpression<'a>> {
    match e {
        Expression::CallExpression(c) => Some(c),
        Expression::AwaitExpression(a) => match &a.argument {
            Expression::CallExpression(c) => Some(c),
            _ => None,
        },
        _ => None,
    }
}

/// 表达式是否是可选链（`a?.b`、`a?.[k]`、`a?.b()`、`a?.()`）。
fn is_optional_chain(e: &Expression<'_>) -> bool {
    matches!(e, Expression::ChainExpression(_))
}

fn callee_name<'a, 'b>(c: &'b CallExpression<'a>) -> Option<&'b str> {
    match &c.callee {
        Expression::Identifier(id) => Some(id.name.as_str()),
        _ => None,
    }
}

fn is_new_date(e: &Expression<'_>) -> bool {
    match e {
        Expression::NewExpression(n) => {
            matches!(&n.callee, Expression::Identifier(id) if id.name == "Date")
        }
        _ => false,
    }
}

/// 在 try 块里找 `name = await f(...)`，取出被调者名。
///
/// 对应语料的第二种形态：`let x; try { x = await golang(...) } catch (e) { x = {...} }`。
/// 守卫只能插在**整个 try-catch 之后**——插在 try 内会被自己的 catch 吞掉，改变行为。
struct AwaitAssignProbe<'n> {
    name: &'n str,
    callee: Option<String>,
}

impl<'a> Visit<'a> for AwaitAssignProbe<'_> {
    fn visit_assignment_expression(&mut self, it: &AssignmentExpression<'a>) {
        if let AssignmentTarget::AssignmentTargetIdentifier(id) = &it.left {
            if id.name == self.name {
                if let Some(c) = call_of(&it.right) {
                    if let Some(callee) = callee_name(c) {
                        self.callee = Some(callee.to_string());
                    }
                }
            }
        }
        walk::walk_assignment_expression(self, it);
    }
}

impl<'a> Visit<'a> for FixScan {
    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        self.stack.push(it.span.start);
        walk::walk_function(self, it, flags);
        self.stack.pop();
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        self.stack.push(it.span.start);
        walk::walk_arrow_function_expression(self, it);
        self.stack.pop();
    }

    fn visit_block_statement(&mut self, it: &BlockStatement<'a>) {
        self.scan_let_try(&it.body);
        walk::walk_block_statement(self, it);
    }

    fn visit_function_body(&mut self, it: &FunctionBody<'a>) {
        self.scan_let_try(&it.statements);
        walk::walk_function_body(self, it);
    }

    fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
        if it.declarations.len() == 1 {
            let d = &it.declarations[0];
            if let Some(init) = &d.init {
                if let Some(id) = d.id.get_binding_identifier() {
                    let name = id.name.as_str().to_string();
                    if let Some(c) = call_of(init) {
                        if let Some(callee) = callee_name(c) {
                            self.cands.push(Cand {
                                scope: self.scope(),
                                name: name.clone(),
                                callee: callee.to_string(),
                                stmt_end: it.span.end,
                                opt_chain: false,
                            });
                        }
                    }
                    // `let x = a?.b` / `let x = a?.b?.()`：链上缺环 → `x` 为 undefined
                    if is_optional_chain(init) {
                        self.cands.push(Cand {
                            scope: self.scope(),
                            name: name.clone(),
                            callee: String::new(),
                            stmt_end: it.span.end,
                            opt_chain: true,
                        });
                    }
                    if is_new_date(init) {
                        let key = (self.scope(), name);
                        self.dates.insert(key);
                    }
                }
            }
        }
        walk::walk_variable_declaration(self, it);
    }

    /// `x = await f(...)`：形如 `let x; ...; x = await golang(...)`。
    ///
    /// 语料里这类"先声明后赋值"很常见（`let resp; resp = await golang(...)`），
    /// 声明处没有初始值，只能从赋值语句拿被调者。守卫落在**这条赋值语句之后**：
    /// null 走到后续解引用必抛，插守卫不改语义。
    fn visit_assignment_expression(&mut self, it: &AssignmentExpression<'a>) {
        if let AssignmentTarget::AssignmentTargetIdentifier(id) = &it.left {
            if let Some(c) = call_of(&it.right) {
                if let Some(callee) = callee_name(c) {
                    self.cands.push(Cand {
                        scope: self.scope(),
                        name: id.name.as_str().to_string(),
                        callee: callee.to_string(),
                        stmt_end: it.span.end,
                        opt_chain: false,
                    });
                }
            }
            // 简单标识符赋值一律记下来：可选链候选据此跳过"会被重赋值兜底"的变量
            self.reassigned
                .insert((self.scope(), id.name.as_str().to_string()));
        }
        walk::walk_assignment_expression(self, it);
    }

    /// `x?.y` 只对**这一处**访问容错，不构成"x 已被判空"的证据。
    ///
    /// 早先这里把它标成 `Tolerant`，于是 `if (resp?.err_msg) … else if (!resp.phone_access)`
    /// 里那个 `?.` 把整个 `resp` 判成"已容忍"，else 分支上真实的解引用就漏插守卫了
    /// （语料 `routes/69` 等）。`?.` 命中时走的是"值缺失"，不是"提前退出"，
    /// 后面的解引用一样会崩。真值判断 / `!x` / `x == null` 才提供保护，
    /// 它们由 `visit_if_statement` / `visit_unary_expression` / `visit_binary_expression` 标记。
    ///
    /// `a.b?.c` 里 `?.` 保护的是 `a.b`，取 `a.b` 这一步仍要求 `a` 非空，
    /// 所以这里既不算 tolerant、也不算 deref（`a` 本就没被直接解引用）。
    fn visit_member_expression(&mut self, it: &MemberExpression<'a>) {
        if !it.optional() {
            // `x.y` / `x[k]`：null 到根这里必抛
            let mut root = it.object();
            while let Some(m) = root.as_member_expression() {
                root = m.object();
            }
            self.mark_ident_at(root, it.object().span().start, Slot::Deref);
        }
        walk::walk_member_expression(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        // `x(...)`：null 到调用点必抛（`x?.()` 除外）
        if !it.optional {
            self.mark_ident_at(&it.callee, it.span.start, Slot::Deref);
        }
        walk::walk_call_expression(self, it);
    }

    /// `for (const x of y)`：`y` 为 null 时序列化器要 `y[Symbol.iterator]`，直接抛。
    /// `for (x in y)` 在 ES2015 之后对 null 是空循环、不抛，所以只标 for-of。
    fn visit_for_of_statement(&mut self, it: &ForOfStatement<'a>) {
        self.mark_ident_at(&it.right, it.right.span().start, Slot::Deref);
        walk::walk_for_of_statement(self, it);
    }

    /// `f(...x)` / `[...x]`：展开 null 同样抛。
    fn visit_spread_element(&mut self, it: &SpreadElement<'a>) {
        self.mark_ident_at(&it.argument, it.argument.span().start, Slot::Deref);
        walk::walk_spread_element(self, it);
    }

    fn visit_if_statement(&mut self, it: &IfStatement<'a>) {
        // `if (x)` / `if (!x)` 之类的真值判断都算"容忍 null"
        self.mark_ident_at(&it.test, it.span.start, Slot::Tolerant);
        walk::walk_if_statement(self, it);
    }

    fn visit_while_statement(&mut self, it: &WhileStatement<'a>) {
        self.mark_ident_at(&it.test, it.span.start, Slot::Tolerant);
        walk::walk_while_statement(self, it);
    }

    fn visit_do_while_statement(&mut self, it: &DoWhileStatement<'a>) {
        self.mark_ident_at(&it.test, it.span.start, Slot::Tolerant);
        walk::walk_do_while_statement(self, it);
    }

    fn visit_unary_expression(&mut self, it: &UnaryExpression<'a>) {
        if it.operator == UnaryOperator::LogicalNot {
            self.mark_ident_at(&it.argument, it.span.start, Slot::Tolerant);
        }
        walk::walk_unary_expression(self, it);
    }

    fn visit_binary_expression(&mut self, it: &BinaryExpression<'a>) {
        // `x == null` / `x != null` / 严格版：显式判空
        if matches!(
            it.operator,
            BinaryOperator::Equality
                | BinaryOperator::Inequality
                | BinaryOperator::StrictEquality
                | BinaryOperator::StrictInequality
        ) {
            let null_side = matches!(it.left, Expression::NullLiteral(_))
                || matches!(it.right, Expression::NullLiteral(_));
            if null_side {
                self.mark_ident_at(&it.left, it.span.start, Slot::Tolerant);
                self.mark_ident_at(&it.right, it.span.start, Slot::Tolerant);
            }
        }
        // `Date - Date`：两侧都补 `.getTime()`
        if it.operator == BinaryOperator::Subtraction {
            for side in [&it.left, &it.right] {
                if self.is_date_side(side) {
                    self.operands.push(side.span().end);
                }
            }
        }
        // `Date < number` / `Date > number`：JS 里 Date 隐式转时间戳，TS 不认。
        // 只在另一侧确实不是 Date 时补——`Date < Date` 两边都补没有意义也没有必要。
        if matches!(
            it.operator,
            BinaryOperator::LessThan
                | BinaryOperator::GreaterThan
                | BinaryOperator::LessEqualThan
                | BinaryOperator::GreaterEqualThan
        ) {
            let (l_date, r_date) = (self.is_date_side(&it.left), self.is_date_side(&it.right));
            if l_date && !r_date {
                self.operands.push(it.left.span().end);
            }
            if r_date && !l_date {
                self.operands.push(it.right.span().end);
            }
        }
        walk::walk_binary_expression(self, it);
    }

    fn visit_conditional_expression(&mut self, it: &ConditionalExpression<'a>) {
        self.mark_ident_at(&it.test, it.span.start, Slot::Tolerant);
        walk::walk_conditional_expression(self, it);
    }

    fn visit_logical_expression(&mut self, it: &LogicalExpression<'a>) {
        // `x ?? y` / `x && y` / `x || y`：都是"容忍 null"的短路写法
        self.mark_ident_at(&it.left, it.span.start, Slot::Tolerant);
        if it.operator != LogicalOperator::Coalesce {
            self.mark_ident_at(&it.right, it.span.start, Slot::Tolerant);
        }
        walk::walk_logical_expression(self, it);
    }
}

/// 语句所在行的缩进，用于生成与新行同缩进的守卫。
fn line_indent(src: &str, pos: u32) -> String {
    let pos = (pos as usize).min(src.len());
    let start = src[..pos].rfind('\n').map(|i| i + 1).unwrap_or(0);
    src[start..pos]
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect()
}

/// 1 起算的行号（清单里给人看）。
fn line_of(src: &str, pos: u32) -> usize {
    let pos = (pos as usize).min(src.len());
    src[..pos].bytes().filter(|b| *b == b'\n').count() + 1
}

/// `@returns` 里是否出现空值臂（`Opt` 或 `| null`）。渲染文本会把
/// `Record<string, any> | null` 简化成 `any`，判可空必须看 `Ty` 本身。
pub(crate) fn ty_nullable(t: &crate::ty::Ty) -> bool {
    use crate::ty::Ty;
    match t {
        Ty::Null | Ty::Undefined => true,
        Ty::Opt(_) => true,
        Ty::Array(i) | Ty::Rec(i) | Ty::Partial(i) => ty_nullable(i),
        Ty::Union(arms) | Ty::Poly(arms) => arms.iter().any(ty_nullable),
        Ty::Obj(fields) => fields.iter().any(|(_, v)| ty_nullable(v)),
        _ => false,
    }
}

/// 是否需要在绑定语句后插 null 守卫。
///
/// 只有"被解引用过、且首次解引用早于首次容忍证据"才需要：
/// - 先判空再解引用（`if (!x) return; x.a`）→ 不用插
/// - 先解引用再判空（`x.a; if (!x) ...`）→ 必须插，那正是隐藏缺陷形态
/// - 只有 `x?.a`、从没解引用 → 不用插，null 本来不抛
fn needs_guard(deref_at: Option<u32>, tolerant_at: Option<u32>) -> bool {
    match (deref_at, tolerant_at) {
        (Some(d), Some(t)) => d < t,
        (Some(_), None) => true,
        (None, _) => false,
    }
}

/// 为一个文件算出修复编辑。`nullable_fns`：`@returns` 含空值臂的函数名。
pub(crate) fn plan(src: &str, nullable_fns: &BTreeSet<String>) -> (Vec<Edit>, FixReport) {
    let alloc = oxc_allocator::Allocator::default();
    let st = oxc_span::SourceType::from_path(std::path::Path::new("x.js")).unwrap_or_default();
    let ret = oxc_parser::Parser::new(&alloc, src, st).parse();
    let mut scan = FixScan::default();
    scan.visit_program(&ret.program);

    if std::env::var("JSDOC2TS_FIX_DEBUG").is_ok() {
        for c in &scan.cands {
            let key = (c.scope, c.name.clone());
            let t = scan.tolerant.get(&key).copied();
            let d = scan.deref.get(&key).copied();
            eprintln!(
                "[fix] {} <- {}() nullable={} tolerant_at={:?} deref_at={:?} need_guard={}",
                c.name,
                c.callee,
                nullable_fns.contains(&c.callee),
                t,
                d,
                needs_guard(d, t)
            );
        }
    }
    let mut edits: Vec<Edit> = Vec::new();
    let mut rep = FixReport::default();

    // 可空调用结果：只在"解引用早于任何容忍证据"时插守卫
    // 去重键带语句位置：同一函数作用域里两个分支各有一个 `const resp`，是两次独立绑定，
    // 都要按各自的用法判定（早先只按 (scope,name) 去重，第二个分支被静默跳过）。
    let mut seen: BTreeSet<(u32, String, u32)> = BTreeSet::new();
    for c in &scan.cands {
        let key = (c.scope, c.name.clone());
        let eligible = if c.opt_chain {
            // 可选链：只看有没有重赋值兜底，不看被调者签名
            !scan.reassigned.contains(&key)
        } else {
            nullable_fns.contains(&c.callee)
        };
        if !eligible {
            continue;
        }
        // null 走到解引用必抛；只有"真的被解引用、且早于容忍证据"才插，否则就是改语义
        if !needs_guard(
            scan.deref.get(&key).copied(),
            scan.tolerant.get(&key).copied(),
        ) {
            continue;
        }
        if !seen.insert((c.scope, c.name.clone(), c.stmt_end)) {
            continue;
        }
        let indent = line_indent(src, c.stmt_end);
        let src_desc = if c.opt_chain {
            "可选链".to_string()
        } else {
            format!("`{}()`", c.callee)
        };
        rep.items.push(format!(
            "L{} `{}` <- {} → 插 null 守卫",
            line_of(src, c.stmt_end),
            c.name,
            src_desc
        ));
        edits.push(Edit {
            start: c.stmt_end,
            end: c.stmt_end,
            text: format!(
                "\n{indent}if ({n} == null) throw new Error(\"[{c}] {n} 为空，后续会直接解引用\");",
                n = c.name,
                c = if c.opt_chain {
                    "optional-chain"
                } else {
                    c.callee.as_str()
                }
            ),
        });
        rep.null_guard += 1;
    }

    // Date 相减：两侧补 `.getTime()`（插入式，幂等）
    for end in &scan.operands {
        rep.items
            .push(format!("L{} 操作数 → 补 `.getTime()`", line_of(src, *end)));
        edits.push(Edit {
            start: *end,
            end: *end,
            text: ".getTime()".to_string(),
        });
        rep.date_arith += 1;
    }

    (edits, rep)
}

/// 应用编辑并返回新源码。
pub(crate) fn apply(src: &str, edits: Vec<Edit>) -> String {
    apply_edits(src, edits)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(xs: &[&str]) -> BTreeSet<String> {
        xs.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn guards_nullable_call_without_check() {
        let src = "async function go() {\n  const resp = await golang(\"eop019\", {});\n  return resp.code;\n}\n";
        let (edits, rep) = plan(src, &names(&["golang"]));
        assert_eq!(rep.null_guard, 1);
        let fixed = apply(src, edits);
        assert!(
            fixed.contains(
                "if (resp == null) throw new Error(\"[golang] resp 为空，后续会直接解引用\");"
            ),
            "{fixed}"
        );
        // 幂等：守卫本身构成"容忍 null"的用法
        let (_, again) = plan(&fixed, &names(&["golang"]));
        assert_eq!(again.null_guard, 0, "{fixed}");
    }

    #[test]
    fn guards_deref_before_tolerate() {
        // 先解引用、后判空：35 行的 `resp?.data` 不能替 31 行的 `resp.code` 作保
        let src = "async function go() {\n  const resp = await golang(\"x\", {});\n  if (resp.code === \"EMPTY\") return null;\n  if (!resp?.data) return null;\n  return resp.data;\n}\n";
        let (_, rep) = plan(src, &names(&["golang"]));
        assert_eq!(rep.null_guard, 1);

        // 反过来（先判空、后解引用）不需要守卫
        let ok = "async function go() {\n  const resp = await golang(\"x\", {});\n  if (!resp) return null;\n  return resp.code;\n}\n";
        assert_eq!(plan(ok, &names(&["golang"])).1.null_guard, 0);
    }

    #[test]
    fn guards_assign_form() {
        // `let x; x = await f()`：声明处无初值，只能从赋值语句取被调者
        let src = "async function go() {\n  let resp;\n  resp = await golang(\"x\", {});\n  return resp.code;\n}\n";
        let (edits, rep) = plan(src, &names(&["golang"]));
        assert_eq!(rep.null_guard, 1);
        let fixed = apply(src, edits);
        assert!(fixed.contains("if (resp == null)"), "{fixed}");
    }

    #[test]
    fn two_bindings_in_one_scope_both_guarded() {
        // 同一函数作用域里两个分支各有一个 `resp`，是两次独立绑定，都要判
        let src = "async function go(k) {\n  if (k) {\n    const resp = await golang(\"a\", {});\n    return resp.code;\n  }\n  const resp = await golang(\"b\", {});\n  return resp.code;\n}\n";
        let (_, rep) = plan(src, &names(&["golang"]));
        assert_eq!(rep.null_guard, 2);
    }

    #[test]
    fn skips_tolerant_and_non_nullable_bindings() {
        let tolerant = "async function go() {\n  const resp = await golang(\"x\", {});\n  if (!resp) return null;\n  return resp.code;\n}\n";
        assert_eq!(plan(tolerant, &names(&["golang"])).1.null_guard, 0);

        let optional = "async function go() {\n  const resp = await golang(\"x\", {});\n  return resp?.code;\n}\n";
        assert_eq!(plan(optional, &names(&["golang"])).1.null_guard, 0);

        let non_nullable =
            "async function go() {\n  const resp = await load(1);\n  return resp.code;\n}\n";
        assert_eq!(plan(non_nullable, &names(&["golang"])).1.null_guard, 0);
    }

    #[test]
    fn optional_chain_does_not_excuse_else_branch_deref() {
        // `resp?.err_msg` 只对那一处访问容错，不构成"resp 已判空"的证据：
        // else 分支的 `resp.phone_access` 在 null 时一样会崩，必须插守卫。
        let src = "async function go() {\n  const resp = await golang(\"x\", {});\n  if (resp?.err_msg) {\n    return 1;\n  } else if (!resp.phone_access) {\n    return 2;\n  }\n  return 3;\n}\n";
        let (_, rep) = plan(src, &names(&["golang"]));
        assert_eq!(rep.null_guard, 1, "else 分支的解引用不能被 `?.` 豁免");
    }

    #[test]
    fn date_subtraction_gets_get_time() {
        let src = "function f() {\n  const now = new Date();\n  const tomorrow = new Date(now);\n  return Math.floor((tomorrow - now) / 1000);\n}\n";
        let (edits, rep) = plan(src, &BTreeSet::new());
        assert_eq!(rep.date_arith, 2);
        let fixed = apply(src, edits);
        assert!(
            fixed.contains("tomorrow.getTime() - now.getTime()"),
            "{fixed}"
        );
        // 幂等：操作数已不是标识符
        assert_eq!(plan(&fixed, &BTreeSet::new()).1.date_arith, 0);
    }

    #[test]
    fn non_date_subtraction_is_left_alone() {
        let src = "function f(a, b) {\n  return a - b;\n}\n";
        assert_eq!(plan(src, &BTreeSet::new()).1.date_arith, 0);
    }

    #[test]
    fn ty_nullable_sees_through_containers() {
        use crate::ty::Ty;
        assert!(ty_nullable(&Ty::Opt(Box::new(Ty::AnyObj))));
        assert!(ty_nullable(&Ty::Union(vec![Ty::Str, Ty::Null])));
        assert!(!ty_nullable(&Ty::Str));
        assert!(!ty_nullable(&Ty::Array(Box::new(Ty::Str))));
    }
}
