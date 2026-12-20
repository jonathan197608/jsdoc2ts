//! R42′ 错误侧：边界归一化 / ErrorSummary 单一形状 / 协议消费点 / 非 Error 抛出分级。
//!
//! 只做四件能落地的事，不做错误 Union join、不做子类树、不做跨文件传播：
//! - `a` 边界归一化：`catch` 体内读 `.message`/`.code` 前必须先 `instanceof Error` 归一
//! - `b` 每个函数一个 `ErrorSummary`（位图 OR，代价 O(1)）
//! - `c` 协议消费点：`typeof === "string"` / 与字面量比较 / `indexOf` / `String(e)` / 模板插值
//! - `d` `non_error_throw` 分级：边界可达阻断、同文件封闭警告
//!
//! 另有一条声明侧判定：函数 JSDoc 的 `@throws` 与实测抛出族**不相交**时报警
//! （`throws_mismatch`）—— 注释说抛 Error，代码却只抛字符串，比没注释更危险。

use std::collections::BTreeSet;

use oxc_ast::ast::*;
use oxc_ast_visit::{walk, Visit};
use oxc_syntax::operator::{BinaryOperator, UnaryOperator};
use oxc_syntax::scope::ScopeFlags;

use crate::jsdoc::{self, JsDoc};
use crate::report::{ErrorFile, Families, Finding, FnErrSummary, ProblemKind, Severity};

/// `throw` 的发射端分类。全部降级为渲染标签，只用于算 `has_message`。
pub fn classify_throw(e: &Expression<'_>) -> Families {
    let mut f = Families::default();
    match e {
        Expression::NewExpression(ne) => {
            let name = callee_ident(&ne.callee);
            if is_native_error(&name) {
                f.native = true;
            } else {
                // `new BizErr(...)` / `new RouteError(...)`：业务侧错误类
                f.business = true;
            }
        }
        Expression::StringLiteral(_) | Expression::TemplateLiteral(_) => f.other = true,
        Expression::ObjectExpression(_) | Expression::ArrayExpression(_) => f.other = true,
        Expression::Identifier(_) => f.other = true,
        Expression::CallExpression(_) => f.other = true,
        _ => f.other = true,
    }
    f
}

fn callee_ident(e: &Expression<'_>) -> String {
    match e {
        Expression::Identifier(id) => id.name.as_str().to_string(),
        _ => String::new(),
    }
}

fn is_native_error(name: &str) -> bool {
    matches!(
        name,
        "Error"
            | "TypeError"
            | "RangeError"
            | "ReferenceError"
            | "SyntaxError"
            | "URIError"
            | "EvalError"
            | "AggregateError"
    )
}

/// `@throws` 声明的形态：能带 message 的错误类，还是字符串/自由文本。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeclFamily {
    MessageBearing,
    Plain,
}

/// `@throws {Error} 参数错` / `@throws BizError` / `@throws string` 一律取首 token。
fn decl_family(raw: &str) -> DeclFamily {
    let head = raw
        .trim()
        .trim_start_matches('{')
        .trim_end_matches('}')
        .split(|c: char| c.is_whitespace() || c == '|' || c == ',')
        .find(|s| !s.is_empty())
        .unwrap_or("");
    let name = head.trim().trim_end_matches('!').trim_end_matches('?');
    if name.is_empty() {
        return DeclFamily::Plain;
    }
    let ident_like = name
        .chars()
        .next()
        .map(|c| c.is_ascii_alphabetic() || c == '_' || c == '$')
        .unwrap_or(false)
        && name.chars().all(|c| {
            c.is_ascii_alphanumeric() || c == '_' || c == '$' || c == '.' || c == '<' || c == '>'
        });
    if ident_like {
        // `string`/`boolean`/`number` 这类基元同样没有 message
        if matches!(name, "string" | "number" | "boolean" | "object" | "unknown") {
            DeclFamily::Plain
        } else {
            DeclFamily::MessageBearing
        }
    } else {
        DeclFamily::Plain
    }
}

/// 单文件错误侧分析入口：程序已解析好，这里不再 parse。
pub fn analyze_file(src: &str, program: &Program<'_>) -> ErrorFile {
    let mut exported: BTreeSet<String> = BTreeSet::new();
    ExportScan {
        names: &mut exported,
    }
    .visit_program(program);

    let docs = jsdoc::scan(src);
    let mut w = ErrWalker {
        src,
        exported: &exported,
        docs: &docs,
        out: ErrorFile::default(),
        frames: Vec::new(),
        catches: Vec::new(),
        file_catch: false,
        pending_other: Vec::new(),
    };
    w.visit_program(program);
    if w.out.stats.throws > 0 {
        w.out.stats.files_with_throw = 1;
    }
    if w.file_catch {
        w.out.stats.files_with_catch = 1;
    }
    w.finish();
    w.out
}

/// 便捷入口：自己 parse（单测与独立调用用；`analyze` 主流程复用已解析的程序）。
pub fn analyze_source(rel: &str, src: &str) -> ErrorFile {
    let alloc = oxc_allocator::Allocator::default();
    let st = oxc_span::SourceType::from_path(std::path::Path::new(rel)).unwrap_or_default();
    let ret = oxc_parser::Parser::new(&alloc, src, st).parse();
    analyze_file(src, &ret.program)
}

struct Frame {
    name: String,
    line: u32,
    boundary: bool,
    throws: usize,
    caught: bool,
    fam: Families,
    /// 函数 JSDoc 的 `@throws` 原文
    declared: Vec<String>,
    /// 本函数内「非 Error 抛出」的 (行, 摘要)，分级要等整个文件走完才知道有无 catch
    other: Vec<(u32, String)>,
}

struct CatchScope {
    param: Option<String>,
    /// `catch` 体内是否出现过 `instanceof Error` 归一（含 `e = new Error(String(e))`）
    normalized: bool,
    /// 这层 catch 已计过 `unnormalized_boundary` 的次数（每层只报第一处，避免刷屏）
    reported: bool,
}

struct ErrWalker<'a, 'e> {
    src: &'a str,
    exported: &'e BTreeSet<String>,
    docs: &'a [JsDoc],
    out: ErrorFile,
    frames: Vec<Frame>,
    catches: Vec<CatchScope>,
    file_catch: bool,
    /// 待分级：`true` 表示边界可达，`false` 表示仅同文件可达
    pending_other: Vec<(bool, u32, String)>,
}

impl<'a, 'e> ErrWalker<'a, 'e> {
    fn line(&self, offset: u32) -> u32 {
        let off = (offset as usize).min(self.src.len());
        self.src.as_bytes()[..off]
            .iter()
            .filter(|b| **b == b'\n')
            .count() as u32
            + 1
    }

    fn catch_param(&self) -> Option<&str> {
        self.catches.last().and_then(|c| c.param.as_deref())
    }

    fn is_catch_ident(&self, e: &Expression<'_>) -> bool {
        match e {
            Expression::Identifier(id) => self.catch_param() == Some(id.name.as_str()),
            _ => false,
        }
    }

    /// 协议消费点：一处只记一次，且按行去重。
    /// `block=true`：判定会静默失效；`block=false`：只影响输出文案（插值），记警告。
    fn point(&mut self, line: u32, why: &str, block: bool) {
        if self
            .out
            .findings
            .iter()
            .any(|f| f.kind == ProblemKind::ErrorProtocolCompare && f.line == line)
        {
            return;
        }
        self.out.stats.protocol_points += 1;
        if !block {
            self.out.stats.protocol_format_only += 1;
        }
        self.out.findings.push(Finding {
            kind: ProblemKind::ErrorProtocolCompare,
            severity: if block {
                Severity::Block
            } else {
                Severity::Warn
            },
            line,
            detail: if block {
                format!("{why}：迁移到 Error 后判定恒 false 或用例失效，必须改写")
            } else {
                format!("{why}：迁移到 Error 后输出从 \"x\" 变 \"Error: x\"，确认文案未被消费")
            },
        });
    }

    /// 声明侧判定：`@throws` 指向的族与实测抛出的族**不相交**时报警。
    ///
    /// 只认两种情况，避免误报：
    /// - 声明说抛 Error 类（有 message），实测只抛字符串/对象 → `Block`：调用方读 `.message`
    ///   会静默拿到 `undefined`，比不写 `@throws` 更危险；
    /// - 声明说只抛字符串，实测抛的是 Error 类 → `Warn`：注释低调，不会致错。
    ///
    /// 原生 Error 与业务错误类之间的互换不算不相交（都是 message 形态），不报。
    fn judge_declared(&mut self, f: &Frame) {
        if f.declared.is_empty() {
            return;
        }
        let mut decl_message = false;
        let mut decl_plain = false;
        for raw in &f.declared {
            match decl_family(raw) {
                DeclFamily::MessageBearing => decl_message = true,
                DeclFamily::Plain => decl_plain = true,
            }
        }
        let observed_message = f.fam.has_message();
        let shown = f.declared.join(", ");
        if decl_message && !observed_message {
            self.out.findings.push(Finding {
                kind: ProblemKind::ThrowsMismatch,
                severity: Severity::Block,
                line: f.line,
                detail: format!(
                    "@throws 声明 `{shown}`，实测抛出族为 `{}`（无 message）→ 阻断：改 throw new Error(...) 或修正注释",
                    f.fam.label()
                ),
            });
        } else if decl_plain && !decl_message && observed_message && !f.fam.other {
            self.out.findings.push(Finding {
                kind: ProblemKind::ThrowsMismatch,
                severity: Severity::Warn,
                line: f.line,
                detail: format!(
                    "@throws 声明 `{shown}`（非 Error），实测已是 Error 形态 `{}` → 警告：注释需同步",
                    f.fam.label()
                ),
            });
        }
    }

    fn finish(&mut self) {
        for f in &self.out.fns {
            if f.throws > 0 && !f.caught {
                self.out.stats.fns_uncaught += 1;
            }
        }
        // `non_error_throw` 分级：边界可达，或整个文件没有任何 catch → 阻断；否则警告
        let file_catch = self.file_catch;
        let pending = std::mem::take(&mut self.pending_other);
        for (boundary, line, shown) in pending {
            let block = boundary || !file_catch;
            self.out.findings.push(Finding {
                kind: ProblemKind::NonErrorThrow,
                severity: if block { Severity::Block } else { Severity::Warn },
                line,
                detail: if block {
                    format!("抛出非 Error（{shown}）→ 阻断：改 throw new Error(...)（边界可达或本文件无 catch）")
                } else {
                    format!("抛出非 Error（{shown}）→ 警告：同文件有 catch 承接，随重构收敛")
                },
            });
        }
    }
}

impl<'a, 'e> Visit<'a> for ErrWalker<'a, 'e> {
    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        let name = it
            .id
            .as_ref()
            .map(|i| i.name.as_str())
            .unwrap_or("")
            .to_string();
        let boundary = name == "main" || self.exported.contains(&name);
        let declared = jsdoc::nearest_before(self.docs, self.src, it.span.start)
            .map(|i| self.docs[i].throws.clone())
            .unwrap_or_default();
        self.frames.push(Frame {
            name,
            line: self.line(it.span.start),
            boundary,
            throws: 0,
            caught: false,
            fam: Families::default(),
            declared,
            other: Vec::new(),
        });
        walk::walk_function(self, it, flags);
        let f = self.frames.pop().unwrap_or(Frame {
            name: String::new(),
            line: 0,
            boundary: false,
            throws: 0,
            caught: false,
            fam: Families::default(),
            declared: Vec::new(),
            other: Vec::new(),
        });
        for (line, shown) in f.other.iter() {
            self.pending_other.push((f.boundary, *line, shown.clone()));
        }
        if f.throws > 0 {
            self.out.stats.fns_throwable += 1;
            // 声明侧判定要在 push 之前做：`families` 只是渲染标签，判定另走一遍
            self.judge_declared(&f);
            self.out.fns.push(FnErrSummary {
                file: String::new(),
                name: f.name,
                line: f.line,
                boundary: f.boundary,
                throws: f.throws,
                caught: f.caught,
                families: f.fam.label(),
                has_message: f.fam.has_message(),
                declared: f.declared,
            });
        }
    }

    fn visit_throw_statement(&mut self, it: &ThrowStatement<'a>) {
        let line = self.line(it.span.start);
        let fam = classify_throw(&it.argument);
        let st = &mut self.out.stats;
        st.throws += 1;
        if fam.native || fam.business {
            st.throw_error += 1;
        } else {
            st.throw_string += 1;
        }

        let (_, frame_idx) = match self.frames.len() {
            // 模块顶层 throw：等同边界可达
            0 => (true, None),
            n => (self.frames[n - 1].boundary, Some(n - 1)),
        };
        if let Some(i) = frame_idx {
            self.frames[i].throws += 1;
            self.frames[i].fam.merge(&fam);
        }

        if fam.other {
            let shown: String = match &it.argument {
                Expression::StringLiteral(s) => {
                    let v = s.value.as_str().unwrap_or("");
                    v.chars().take(40).collect()
                }
                Expression::TemplateLiteral(_) => "<模板串>".to_string(),
                Expression::Identifier(id) => format!("<变量 {}>", id.name),
                Expression::CallExpression(_) => "<调用结果>".to_string(),
                _ => "<非 Error>".to_string(),
            };
            // 分级推迟到整文件走完：文件里一个 catch 都没有时，全部按边界可达处理
            match frame_idx {
                Some(i) => self.frames[i].other.push((line, shown)),
                None => self.pending_other.push((true, line, shown)),
            }
        }

        walk::walk_throw_statement(self, it);
    }

    fn visit_catch_clause(&mut self, it: &CatchClause<'a>) {
        self.out.stats.catches += 1;
        self.file_catch = true;
        match self.frames.len() {
            0 => {}
            n => self.frames[n - 1].caught = true,
        }
        let param = it
            .param
            .as_ref()
            .and_then(|p| binding_name(&p.pattern).map(|s| s.to_string()));
        let normalized = match &param {
            Some(p) => NormScan::detect(&it.body, p),
            None => true,
        };
        self.catches.push(CatchScope {
            param,
            normalized,
            reported: false,
        });
        walk::walk_catch_clause(self, it);
        self.catches.pop();
    }

    fn visit_static_member_expression(&mut self, it: &StaticMemberExpression<'a>) {
        let prop = it.property.name.as_str();
        let read_err_field = matches!(
            prop,
            "message" | "code" | "stack" | "errMsg" | "errCode" | "errors"
        );
        if read_err_field {
            let obj_is_param = match &it.object {
                Expression::Identifier(id) => self
                    .catch_param()
                    .map(|p| p == id.name.as_str())
                    .unwrap_or(false),
                _ => false,
            };
            if obj_is_param {
                let line = self.line(it.span.start);
                if let Some(c) = self.catches.last_mut() {
                    if !c.normalized && !c.reported {
                        c.reported = true;
                        self.out.stats.catches_unnormalized += 1;
                        self.out.findings.push(Finding {
                            kind: ProblemKind::UnnormalizedBoundary,
                            severity: Severity::Block,
                            line,
                            detail: format!(
                                "catch 未归一就读 .{prop} → 抛字符串时恒 undefined；先 const err = e instanceof Error ? e : new Error(String(e))"
                            ),
                        });
                    }
                }
            }
        }
        walk::walk_static_member_expression(self, it);
    }

    fn visit_binary_expression(&mut self, it: &BinaryExpression<'a>) {
        let eq = matches!(
            it.operator,
            BinaryOperator::StrictEquality
                | BinaryOperator::StrictInequality
                | BinaryOperator::Equality
                | BinaryOperator::Inequality
        );
        if eq {
            let line = self.line(it.span.start);
            // typeof e === "string"
            if let Expression::UnaryExpression(u) = &it.left {
                if u.operator == UnaryOperator::Typeof
                    && self.is_catch_ident(&u.argument)
                    && is_string_literal(&it.right)
                {
                    self.point(line, "typeof e === \"string\" 守卫", true);
                }
            }
            // e === "某字面量"
            if self.is_catch_ident(&it.left) && is_string_literal(&it.right) {
                self.point(line, "错误对象与字符串字面量比较", true);
            }
            if self.is_catch_ident(&it.right) && is_string_literal(&it.left) {
                self.point(line, "字符串字面量与错误对象比较", true);
            }
        }
        walk::walk_binary_expression(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        let line = self.line(it.span.start);
        // String(e)
        if let Expression::Identifier(id) = &it.callee {
            if id.name.as_str() == "String" {
                if let Some(a) = it.arguments.first() {
                    if let Some(e) = a.as_expression() {
                        if self.is_catch_ident(e) {
                            self.point(line, "String(e)", true);
                        }
                    }
                }
            }
        }
        // e.indexOf("x") / e.includes(...) / e.startsWith(...)
        if let Expression::StaticMemberExpression(m) = &it.callee {
            let prop = m.property.name.as_str();
            if matches!(
                prop,
                "indexOf" | "includes" | "startsWith" | "endsWith" | "search" | "match"
            ) && self.is_catch_ident(&m.object)
            {
                self.point(line, &format!("e.{prop}(...) 按字符串处理错误"), true);
            }
        }
        walk::walk_call_expression(self, it);
    }

    fn visit_template_literal(&mut self, it: &TemplateLiteral<'a>) {
        let line = self.line(it.span.start);
        for e in &it.expressions {
            if self.is_catch_ident(e) {
                self.point(line, "模板插值 ${e}", false);
                break;
            }
        }
        walk::walk_template_literal(self, it);
    }
}

fn is_string_literal(e: &Expression<'_>) -> bool {
    matches!(e, Expression::StringLiteral(_))
}

fn binding_name<'a>(p: &BindingPattern<'a>) -> Option<&'a str> {
    // 0.158：`BindingPattern` 本身就是枚举，没有 `.kind`
    match p {
        BindingPattern::BindingIdentifier(id) => Some(id.name.as_str()),
        _ => None,
    }
}

/// 归一化探测：`catch` 体内只要出现过下面的形态，就认为该 catch 已归一。
struct NormScan<'p> {
    param: &'p str,
    found: bool,
}

impl<'p> NormScan<'p> {
    fn detect(body: &BlockStatement<'_>, param: &str) -> bool {
        let mut s = NormScan {
            param,
            found: false,
        };
        s.visit_block_statement(body);
        s.found
    }
}

impl<'a> Visit<'a> for NormScan<'_> {
    fn visit_conditional_expression(&mut self, it: &ConditionalExpression<'a>) {
        if mentions_instanceof_error(&it.test) {
            self.found = true;
        }
        walk::walk_conditional_expression(self, it);
    }

    fn visit_assignment_expression(&mut self, it: &AssignmentExpression<'a>) {
        if let AssignmentTarget::AssignmentTargetIdentifier(id) = &it.left {
            if id.name.as_str() == self.param && mentions_new_error(&it.right) {
                self.found = true;
            }
        }
        walk::walk_assignment_expression(self, it);
    }
}

fn mentions_new_error(e: &Expression<'_>) -> bool {
    let mut s = NewErrorScan { found: false };
    s.visit_expression(e);
    s.found
}

struct NewErrorScan {
    found: bool,
}

impl<'a> Visit<'a> for NewErrorScan {
    fn visit_new_expression(&mut self, it: &NewExpression<'a>) {
        if callee_ident(&it.callee) == "Error" {
            self.found = true;
        }
        walk::walk_new_expression(self, it);
    }
}

fn mentions_instanceof_error(e: &Expression<'_>) -> bool {
    let mut s = InstanceofScan { found: false };
    s.visit_expression(e);
    s.found
}

struct InstanceofScan {
    found: bool,
}

impl<'a> Visit<'a> for InstanceofScan {
    fn visit_binary_expression(&mut self, it: &BinaryExpression<'a>) {
        if it.operator == BinaryOperator::Instanceof {
            if let Expression::Identifier(id) = &it.right {
                if matches!(
                    id.name.as_str(),
                    "Error" | "TypeError" | "RangeError" | "ReferenceError"
                ) {
                    self.found = true;
                }
            }
        }
        walk::walk_binary_expression(self, it);
    }
}

/// 导出名收集：`export function foo` / `export { a as b }` / `export default`。
struct ExportScan<'e> {
    names: &'e mut BTreeSet<String>,
}

impl<'a> Visit<'a> for ExportScan<'_> {
    fn visit_export_declaration(&mut self, it: &ExportDeclaration<'a>) {
        match &it.declaration {
            Declaration::FunctionDeclaration(f) => {
                if let Some(id) = &f.id {
                    self.names.insert(id.name.as_str().to_string());
                }
            }
            Declaration::VariableDeclaration(v) => {
                for d in &v.declarations {
                    if let Some(n) = binding_name(&d.id) {
                        self.names.insert(n.to_string());
                    }
                }
            }
            _ => {}
        }
        walk::walk_export_declaration(self, it);
    }

    fn visit_export_named_declaration(&mut self, it: &ExportNamedDeclaration<'a>) {
        for s in &it.specifiers {
            self.names.insert(s.local.name().as_str().to_string());
        }
        walk::walk_export_named_declaration(self, it);
    }

    fn visit_export_default_declaration(&mut self, it: &ExportDefaultDeclaration<'a>) {
        if let ExportDefaultDeclarationKind::FunctionDeclaration(f) = &it.declaration {
            if let Some(id) = &f.id {
                self.names.insert(id.name.as_str().to_string());
            }
        }
        walk::walk_export_default_declaration(self, it);
    }
}
