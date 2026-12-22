//! 语义无损的机械化修复（`fix` 子命令的投影侧步骤，`--write-back` 时也写回语料）。
//!
//! 只做两类**运行时等价**的改写，且都只插入、不删除、不重排：
//!
//! - `null-guard`：`const x = await golang(...)` 这类可空调用结果，若在作用域内
//!   没有任何"容忍 null"的用法（`!x` / `x == null` / `x?.` / `x ?` / `x ??`），
//!   就在语句后插 `if (x == null) throw new Error(...)`。今天 null 路径上第一次
//!   解引用本来就会抛 `TypeError`（`isEmptyObject(null)` 也是抛），异常沿同一条链
//!   上抛，改动只涉及错误消息与抛错位置。
//! - `date-arith`：两侧都是 `Date` 的 `-` 运算，两侧各补 `.getTime()`
//!   （`Date.prototype.valueOf` 返回的就是 `[[DateValue]]`，与 `getTime()` 逐位相同）。
//!
//! 两条规则都幂等：守卫本身构成"容忍 null"的用法，`.getTime()` 后的操作数不再是
//! 标识符，因此重复执行不会叠加。

use std::collections::BTreeSet;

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

/// 候选：一个可空调用结果的绑定。
struct Cand {
    scope: u32,
    name: String,
    callee: String,
    stmt_end: u32,
}

#[derive(Default)]
struct FixScan {
    /// 作用域栈，`0` 表示程序顶层，否则是函数 `span.start`
    stack: Vec<u32>,
    /// 作用域内被"容忍"使用的名字（可空判断、可选链等）
    tolerant: BTreeSet<(u32, String)>,
    /// 作用域内被解引用过的名字（`x.y` / `x[...]` / `x()`）——
    /// 只有它们"null 必然抛错"，插守卫才不影响语义
    deref: BTreeSet<(u32, String)>,
    /// 作用域内可证为 `Date` 的名字
    dates: BTreeSet<(u32, String)>,
    cands: Vec<Cand>,
    /// 需要补 `.getTime()` 的操作数结束位置
    operands: Vec<u32>,
}

impl<'a> FixScan {
    fn scope(&self) -> u32 {
        *self.stack.last().unwrap_or(&0)
    }

    fn mark_ident(
        &mut self,
        e: &Expression<'_>,
        set: fn(&mut FixScan) -> &mut BTreeSet<(u32, String)>,
    ) {
        if let Expression::Identifier(id) = e {
            let key = (self.scope(), id.name.as_str().to_string());
            set(self).insert(key);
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
                            });
                        }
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

    fn visit_member_expression(&mut self, it: &MemberExpression<'a>) {
        if it.optional() {
            // `x?.y`：只容忍 `?.` 的**直接左值**。`a.b?.c` 里 `?.` 保护的是 `a.b`，
            // 取 `a.b` 这一步仍要求 `a` 非空——把整条链的根都标成 tolerant 会漏掉真解引用。
            self.mark_ident(it.object(), |s| &mut s.tolerant);
        } else {
            // `x.y` / `x[k]`：null 到根这里必抛
            let mut root = it.object();
            while let Some(m) = root.as_member_expression() {
                root = m.object();
            }
            self.mark_ident(root, |s| &mut s.deref);
        }
        walk::walk_member_expression(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        // `x(...)`：null 到调用点必抛（`x?.()` 除外）
        if !it.optional {
            self.mark_ident(&it.callee, |s| &mut s.deref);
        }
        walk::walk_call_expression(self, it);
    }

    fn visit_if_statement(&mut self, it: &IfStatement<'a>) {
        // `if (x)` / `if (!x)` 之类的真值判断都算"容忍 null"
        self.mark_ident(&it.test, |s| &mut s.tolerant);
        walk::walk_if_statement(self, it);
    }

    fn visit_while_statement(&mut self, it: &WhileStatement<'a>) {
        self.mark_ident(&it.test, |s| &mut s.tolerant);
        walk::walk_while_statement(self, it);
    }

    fn visit_do_while_statement(&mut self, it: &DoWhileStatement<'a>) {
        self.mark_ident(&it.test, |s| &mut s.tolerant);
        walk::walk_do_while_statement(self, it);
    }

    fn visit_unary_expression(&mut self, it: &UnaryExpression<'a>) {
        if it.operator == UnaryOperator::LogicalNot {
            self.mark_ident(&it.argument, |s| &mut s.tolerant);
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
                self.mark_ident(&it.left, |s| &mut s.tolerant);
                self.mark_ident(&it.right, |s| &mut s.tolerant);
            }
        }
        // `Date - Date`：两侧都补 `.getTime()`
        if it.operator == BinaryOperator::Subtraction {
            for side in [&it.left, &it.right] {
                let is_date = match side {
                    Expression::Identifier(_) => {
                        let mut hit = false;
                        if let Expression::Identifier(id) = side {
                            hit = self
                                .dates
                                .contains(&(self.scope(), id.name.as_str().to_string()));
                        }
                        hit
                    }
                    other => is_new_date(other),
                };
                if is_date {
                    self.operands.push(side.span().end);
                }
            }
        }
        walk::walk_binary_expression(self, it);
    }

    fn visit_conditional_expression(&mut self, it: &ConditionalExpression<'a>) {
        self.mark_ident(&it.test, |s| &mut s.tolerant);
        walk::walk_conditional_expression(self, it);
    }

    fn visit_logical_expression(&mut self, it: &LogicalExpression<'a>) {
        // `x ?? y` / `x && y` / `x || y`：都是"容忍 null"的短路写法
        self.mark_ident(&it.left, |s| &mut s.tolerant);
        if it.operator != LogicalOperator::Coalesce {
            self.mark_ident(&it.right, |s| &mut s.tolerant);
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

/// 为一个文件算出修复编辑。`nullable_fns`：`@returns` 含空值臂的函数名。
pub(crate) fn plan(src: &str, nullable_fns: &BTreeSet<String>) -> (Vec<Edit>, FixReport) {
    let alloc = oxc_allocator::Allocator::default();
    let st = oxc_span::SourceType::from_path(std::path::Path::new("x.js")).unwrap_or_default();
    let ret = oxc_parser::Parser::new(&alloc, src, st).parse();
    let mut scan = FixScan::default();
    scan.visit_program(&ret.program);

    if std::env::var("JSDOC2TS_FIX_DEBUG").is_ok() {
        for c in &scan.cands {
            eprintln!(
                "[fix] {} <- {}({}) nullable={} tolerant={}",
                c.name,
                c.callee,
                c.callee,
                nullable_fns.contains(&c.callee),
                scan.tolerant.contains(&(c.scope, c.name.clone()))
            );
        }
    }
    let mut edits: Vec<Edit> = Vec::new();
    let mut rep = FixReport::default();

    // 可空调用结果：只有作用域内"从不判空"的才插守卫
    let mut seen: BTreeSet<(u32, String)> = BTreeSet::new();
    for c in &scan.cands {
        if !nullable_fns.contains(&c.callee) {
            continue;
        }
        if scan.tolerant.contains(&(c.scope, c.name.clone())) {
            continue;
        }
        // 只有"真的被解引用"才插：否则 null 本来不会抛，插了就是改语义
        if !scan.deref.contains(&(c.scope, c.name.clone())) {
            continue;
        }
        if !seen.insert((c.scope, c.name.clone())) {
            continue;
        }
        let indent = line_indent(src, c.stmt_end);
        rep.items.push(format!(
            "L{} `{}` <- `{}()` → 插 null 守卫",
            line_of(src, c.stmt_end),
            c.name,
            c.callee
        ));
        edits.push(Edit {
            start: c.stmt_end,
            end: c.stmt_end,
            text: format!(
                "\n{indent}if ({n} == null) throw new Error(\"[{c}] {n} 返回空\");",
                n = c.name,
                c = c.callee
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
            fixed.contains("if (resp == null) throw new Error(\"[golang] resp 返回空\");"),
            "{fixed}"
        );
        // 幂等：守卫本身构成"容忍 null"的用法
        let (_, again) = plan(&fixed, &names(&["golang"]));
        assert_eq!(again.null_guard, 0, "{fixed}");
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
