//! L1：函数与槽枚举 + 局部表达式定型。
//!
//! 槽 = 形参槽（Param）+ 返回槽（Ret）。每个槽的落点三选一：
//! JSDoc 声明（真类型）/ 局部推断（真类型）/ R30′ 显式 any（登记 missing_annotation）。

use crate::jsdoc::{self, JsDoc};
use crate::ty::{self, Ty};
use oxc_allocator::Allocator;
use oxc_ast::ast::*;
use oxc_ast_visit::{walk, Visit};
use oxc_parser::Parser;
use oxc_span::{GetSpan, SourceType, Span};
use oxc_syntax::scope::ScopeFlags;
use std::collections::{BTreeMap, BTreeSet};

/// R1：四类槽。目前产出并渲染的是 `Param` / `Ret`；`Field`（成员路径 `root.seg[].seg`，R3）
/// 与 `Local`（函数体内的 `let`/`const` 绑定）作为证据载体先建出枚举位，
/// 由 L1 的路径解析（`Env`）与局部定型逐步填上；`Global`（模块级绑定）不投影，按 R1 单列。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotKind {
    Param,
    Ret,
    Field,
    Local,
}

impl SlotKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            SlotKind::Param => "param",
            SlotKind::Ret => "ret",
            SlotKind::Field => "field",
            SlotKind::Local => "local",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// JSDoc 给了能解析的类型
    Jsdoc,
    /// 局部推断
    Inferred,
    /// R30′ 显式 any
    Any,
}

impl Source {
    pub fn as_str(&self) -> &'static str {
        match self {
            Source::Jsdoc => "jsdoc",
            Source::Inferred => "inferred",
            Source::Any => "any",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Slot {
    pub kind: SlotKind,
    /// 形参名；返回槽为 `$ret`
    pub name: String,
    /// 求解结果：渲染到 `.ts` 的那个类型
    pub ty: Ty,
    /// R5：JSDoc 声明（契约）。与证据分字段存放，**不参与 join**。
    /// 保留原样是为了出账时能按 R31 判「声明是否覆盖证据」（`jsdoc_mismatch`），
    /// 也为了改写建议能把声明原串还回去。
    pub declared: Option<Ty>,
    /// R5：代码证据（默认值、`return` 表达式、赋值）。空 = 没有证据。
    /// `ty` 由 `declared` 优先、证据兜底求解，两者都缺才是 R30′ 显式 any。
    pub evidence: Vec<Ty>,
    /// R39：可空信号（`null`/`undefined` 证据、`?.`、`??`、`== null`）。
    /// 只作标记，不单独发明类型；`ty` 里是否带 `null` 仍由格决定。
    pub nullable: bool,
    pub source: Source,
    /// JSDoc 写了 `[x]`（可省略形参）：发成 `x?: T` 而不是 `x: T`
    pub optional: bool,
    /// 该槽在本函数体里被 `x[expr]` 动态索引过（R34）：渲染时打开键位
    /// `T & Record<string, any>`。只用于形参；证据只来自本函数体，不外推。
    pub widen_keys: bool,
    /// JSDoc 声明了但名字解析不了（Named 且无 @typedef）
    pub unresolved_name: bool,
    /// JSDoc 声明的是 `[types] opaque` 里的业务类型：原名留档，类型按 AnyObj 处理
    pub opaque_name: Option<String>,
    /// JSDoc 的类型串不是类型名（手写对象写坏）：原名留档，类型按 AnyObj 处理
    pub malformed_type: Option<String>,
    /// apply 用的插入点：`: Type` 写在这个字节偏移之后（params）或之前（返回值，0=无点）
    pub insert_at: u32,
    /// `true` = 插在 `insert_at` 之前（返回类型），`false` = 之后（参数注解）
    pub insert_before: bool,
}

#[derive(Debug, Clone)]
pub struct FnReport {
    pub file: String,
    pub line: u32,
    pub name: String,
    pub kind: String,
    pub exported: bool,
    pub async_: bool,
    pub slots: Vec<Slot>,
    /// Bool ⊔ payload 的哨兵写法（R19′）
    pub sentinel: bool,
    /// `@template` 声明的类型参数（R60′），按声明顺序
    pub type_params: Vec<String>,
    /// 形参列表 `(` 的字节偏移（0 = 无参数表），发泛型时插在这里
    pub params_at: u32,
}

impl FnReport {
    pub fn count(&self, kind: SlotKind, src: Source) -> usize {
        self.slots
            .iter()
            .filter(|s| s.kind == kind && s.source == src)
            .count()
    }
}

/// 上下文：来自配置的词汇。
pub struct Ctx<'a> {
    pub transport_fns: &'a BTreeSet<String>,
    pub dsl_ctors: &'a BTreeSet<String>,
}

impl<'a> Ctx<'a> {
    /// L1：表达式 → Ty。推不出就 ⊥，不猜。
    pub fn type_of(&self, e: &Expression<'_>) -> Ty {
        match e {
            Expression::StringLiteral(_) | Expression::TemplateLiteral(_) => Ty::Str,
            Expression::NumericLiteral(_) | Expression::BigIntLiteral(_) => Ty::Num,
            Expression::BooleanLiteral(_) => Ty::Bool,
            Expression::NullLiteral(_) => Ty::Null,
            Expression::Identifier(id) => match id.name.as_str() {
                "undefined" => Ty::Undefined,
                "NaN" | "Infinity" => Ty::Num,
                _ => Ty::Unknown,
            },
            Expression::ArrayExpression(arr) => {
                let mut tys = Vec::new();
                for el in &arr.elements {
                    if let ArrayExpressionElement::SpreadElement(_) = el {
                        continue;
                    }
                    if let Some(expr) = el.as_expression() {
                        tys.push(self.type_of(expr));
                    }
                }
                Ty::Array(Box::new(ty::join_all(tys)))
            }
            Expression::ObjectExpression(obj) => {
                let mut fields = Vec::new();
                for p in &obj.properties {
                    if let ObjectPropertyKind::ObjectProperty(op) = p {
                        let key = match &op.key {
                            PropertyKey::StaticIdentifier(i) => i.name.as_str().to_string(),
                            PropertyKey::StringLiteral(s) => {
                                s.value.as_str().unwrap_or("?").to_string()
                            }
                            PropertyKey::NumericLiteral(n) => n.value.to_string(),
                            _ => "?".to_string(),
                        };
                        fields.push((key, self.type_of(&op.value)));
                    }
                }
                Ty::Obj(fields)
            }
            Expression::AwaitExpression(a) => self.type_of_call(&a.argument).unwrap_or(Ty::Unknown),
            Expression::CallExpression(c) => self.type_of_call_call(c).unwrap_or(Ty::Unknown),
            Expression::ConditionalExpression(c) => {
                ty::join(&self.type_of(&c.consequent), &self.type_of(&c.alternate))
            }
            Expression::LogicalExpression(l) => {
                let left = self.type_of(&l.left);
                let right = self.type_of(&l.right);
                match l.operator {
                    LogicalOperator::Or => {
                        // R19′：`x || false` 的真实类型是 payload | false，
                        // 该规则由 `ty::join` 的 Bool 分支统一裁决，这里不重复判定。
                        ty::join(&left, &right)
                    }
                    LogicalOperator::And => ty::join(&left, &right),
                    LogicalOperator::Coalesce => match right {
                        Ty::Unknown => Ty::Unknown,
                        other => ty::join(&other, &Ty::Null),
                    },
                }
            }
            Expression::UnaryExpression(u) => match u.operator {
                UnaryOperator::LogicalNot => Ty::Bool,
                UnaryOperator::Typeof | UnaryOperator::Void => {
                    if u.operator == UnaryOperator::Void {
                        Ty::Undefined
                    } else {
                        Ty::Str
                    }
                }
                UnaryOperator::UnaryNegation | UnaryOperator::UnaryPlus => Ty::Num,
                _ => Ty::Unknown,
            },
            Expression::BinaryExpression(b) => match b.operator {
                BinaryOperator::Equality
                | BinaryOperator::Inequality
                | BinaryOperator::StrictEquality
                | BinaryOperator::StrictInequality
                | BinaryOperator::LessThan
                | BinaryOperator::LessEqualThan
                | BinaryOperator::GreaterThan
                | BinaryOperator::GreaterEqualThan
                | BinaryOperator::In
                | BinaryOperator::Instanceof => Ty::Bool,
                BinaryOperator::Addition => {
                    let l = self.type_of(&b.left);
                    let r = self.type_of(&b.right);
                    if l == Ty::Str || r == Ty::Str {
                        Ty::Str
                    } else if l == Ty::Num || r == Ty::Num {
                        Ty::Num
                    } else {
                        Ty::Unknown
                    }
                }
                BinaryOperator::Subtraction
                | BinaryOperator::Multiplication
                | BinaryOperator::Division
                | BinaryOperator::Remainder
                | BinaryOperator::Exponential
                | BinaryOperator::ShiftLeft
                | BinaryOperator::ShiftRight
                | BinaryOperator::ShiftRightZeroFill
                | BinaryOperator::BitwiseOR
                | BinaryOperator::BitwiseXOR
                | BinaryOperator::BitwiseAnd => Ty::Num,
            },
            Expression::NewExpression(n) => {
                if let Expression::Identifier(id) = &n.callee {
                    let name = id.name.as_str();
                    if name.ends_with("Error") {
                        return Ty::Named("Error".to_string());
                    }
                    return Ty::Named(name.to_string());
                }
                Ty::Unknown
            }
            Expression::ParenthesizedExpression(p) => self.type_of(&p.expression),
            Expression::SequenceExpression(s) => s
                .expressions
                .last()
                .map(|e| self.type_of(e))
                .unwrap_or(Ty::Unknown),
            Expression::FunctionExpression(_) | Expression::ArrowFunctionExpression(_) => {
                Ty::Fn(Vec::new(), Box::new(Ty::Unknown))
            }
            _ => Ty::Unknown,
        }
    }

    fn type_of_call(&self, e: &Expression<'_>) -> Option<Ty> {
        match e {
            Expression::CallExpression(c) => self.type_of_call_call(c),
            _ => None,
        }
    }

    fn type_of_call_call(&self, c: &CallExpression<'_>) -> Option<Ty> {
        if let Expression::Identifier(id) = &c.callee {
            let name = id.name.as_str();
            if self.transport_fns.contains(name) {
                return Some(Ty::AnyObj);
            }
            if self.dsl_ctors.contains(name) {
                return Some(Ty::Named("Route".to_string()));
            }
            return None;
        }
        if let Expression::StaticMemberExpression(m) = &c.callee {
            if let Expression::Identifier(obj) = &m.object {
                if obj.name.as_str() == "JSON" {
                    return match m.property.name.as_str() {
                        "parse" => Some(Ty::AnyObj),
                        "stringify" => Some(Ty::Str),
                        _ => None,
                    };
                }
            }
        }
        None
    }
}

/// 收集一个函数体内的 return 表达式类型（不下降进嵌套函数）。
struct ReturnCollector<'c, 'a> {
    ctx: &'c Ctx<'a>,
    out: Vec<Ty>,
    sentinel: bool,
    /// 存在 `return {}` 这类空字面量早退（与全形状 return 并存时需要 Partial 化）。
    empty_obj: bool,
}

impl<'c, 'a> Visit<'a> for ReturnCollector<'c, 'a> {
    fn visit_function(&mut self, _it: &Function<'a>, _flags: ScopeFlags) {}
    fn visit_arrow_function_expression(&mut self, _it: &ArrowFunctionExpression<'a>) {}

    fn visit_return_statement(&mut self, it: &ReturnStatement<'a>) {
        if let Some(arg) = &it.argument {
            if matches!(arg, Expression::ObjectExpression(o) if o.properties.is_empty()) {
                self.empty_obj = true;
            }
            let t = self.ctx.type_of(arg);
            // R19′ 触发器：`x || false` / `cond ? p : false`
            if t == Ty::Bool
                && matches!(
                    arg,
                    Expression::LogicalExpression(_) | Expression::ConditionalExpression(_)
                )
            {
                self.sentinel = true;
            }
            self.out.push(t);
        }
        walk::walk_return_statement(self, it);
    }
}

/// 收集 `return <x> || false` 之类哨兵写法：LogicalExpression(Or) 右臂为 false 且左臂非 Bool。
struct SentinelScan<'c, 'a> {
    ctx: &'c Ctx<'a>,
    hit: bool,
}

impl<'c, 'a> Visit<'a> for SentinelScan<'c, 'a> {
    fn visit_function(&mut self, _it: &Function<'a>, _flags: ScopeFlags) {}
    fn visit_arrow_function_expression(&mut self, _it: &ArrowFunctionExpression<'a>) {}

    fn visit_logical_expression(&mut self, it: &LogicalExpression<'a>) {
        if it.operator == LogicalOperator::Or {
            let r = self.ctx.type_of(&it.right);
            let l = self.ctx.type_of(&it.left);
            if r == Ty::Bool
                && matches!(&it.right, Expression::BooleanLiteral(b) if !b.value)
                && l.is_resolved()
                && l != Ty::Bool
            {
                self.hit = true;
            }
        }
        walk::walk_logical_expression(self, it);
    }
}

/// 调用点的实参个数（R8 的有向候选）：`f(a, b)` 记下 `f` 最少被传过 2 个。
///
/// 只用来决定「尾部形参是否可省略」。JS 里少传就是 `undefined`；若 `.ts` 把形参全写成必填，
/// 每个少传的调用点都报 TS2554（`createOrder` 9 参被传 7 个，单文件 18 条）。
/// 这里只放宽**真实观测到少传**的那几个位置，不靠猜，也不碰带 spread 的调用（个数不定）。
struct CallArityScan {
    out: BTreeMap<String, usize>,
}

impl<'a> Visit<'a> for CallArityScan {
    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        let spread = it
            .arguments
            .iter()
            .any(|a| matches!(a, Argument::SpreadElement(_)));
        if !spread {
            if let Expression::Identifier(id) = &it.callee {
                let n = it.arguments.len();
                let e = self.out.entry(id.name.as_str().to_string()).or_insert(n);
                if n < *e {
                    *e = n;
                }
            }
        }
        walk::walk_call_expression(self, it);
    }
}

/// 本函数体里被 `x[expr]` 动态索引的标识符（R34）。
///
/// 只收集 `Identifier[expr]`：这正是"把形参当 map 用"的证据。
/// 语料里 `for (const k in order) order[k]` 是常见写法，而 `@param {Order}` 是固定形状，
/// 两者冲突就报 TS7053；打开键位（`Order & Record<string, any>`）是唯一不丢原形状的解。
struct LocalIndexScan<'a> {
    out: &'a mut BTreeSet<String>,
}

impl<'a> Visit<'a> for LocalIndexScan<'_> {
    fn visit_member_expression(&mut self, it: &MemberExpression<'a>) {
        if it.is_computed() {
            if let Expression::Identifier(id) = it.object() {
                self.out.insert(id.name.as_str().to_string());
            }
        }
        walk::walk_member_expression(self, it);
    }
}

struct FnCollector<'c, 'a> {
    src: &'a str,
    docs: &'c [JsDoc],
    ctx: &'c Ctx<'a>,
    arity: &'c BTreeMap<String, usize>,
    out: Vec<FnReport>,
}

impl<'c, 'a> FnCollector<'c, 'a> {
    #[allow(clippy::too_many_arguments)]
    fn push_fn<'b>(
        &mut self,
        span: Span,
        name: String,
        kind: &str,
        async_: bool,
        params: Option<&FormalParameters<'a>>,
        block: Option<&'b FunctionBody<'a>>,
        expr: Option<&'b Expression<'a>>,
    ) {
        let line = line_of(self.src, span.start);
        let doc = jsdoc::nearest_before(self.docs, self.src, span.start).map(|i| &self.docs[i]);

        let mut slots = Vec::new();

        // R34：本函数体内被 `x[expr]` 动态索引的形参 → 渲染时打开键位
        let mut indexed: BTreeSet<String> = BTreeSet::new();
        if let Some(b) = block {
            LocalIndexScan { out: &mut indexed }.visit_function_body(b);
        }

        if let Some(ps) = params {
            for (idx, p) in ps.items.iter().enumerate() {
                let pname = pattern_name(&p.pattern);
                // 0.158：默认值在 `AssignmentPattern.right`，`initializer` 常年为 None
                let default_expr: Option<&Expression<'a>> = match &p.pattern {
                    BindingPattern::AssignmentPattern(ap) => Some(&ap.right),
                    _ => p.initializer.as_deref(),
                };
                let docp = doc.and_then(|d| {
                    d.param(&pname).or_else(|| {
                        // 解构参数常按 `{preview}` 写法取名
                        if pname.contains(',') || pname.contains('{') {
                            d.params.get(idx)
                        } else {
                            None
                        }
                    })
                });
                // R5：声明与证据分字段。声明（契约）不参与 join，求解时优先取用（R31 口径）；
                // 证据（默认值等）只在没有声明时兜底。
                let declared: Option<Ty> = match docp {
                    Some(pd) if pd.typed => Some(pd.ty.clone()),
                    _ => None,
                };
                let evidence: Vec<Ty> = match default_expr {
                    Some(init) => {
                        let t = self.ctx.type_of(init);
                        if t.is_resolved() {
                            vec![t]
                        } else {
                            Vec::new()
                        }
                    }
                    None => Vec::new(),
                };
                let (ty, source, unresolved) = match &declared {
                    Some(t) => (t.clone(), Source::Jsdoc, false),
                    None => match evidence.first() {
                        Some(t) => (t.clone(), Source::Inferred, false),
                        None => (Ty::Unknown, Source::Any, false),
                    },
                };
                // R39：`f(x = null)` / `f(x = undefined)` 的默认值只是可空信号，不作证据型。
                let nullable = evidence
                    .iter()
                    .any(|t| matches!(t, Ty::Null | Ty::Undefined));
                let ins = match &p.pattern {
                    BindingPattern::AssignmentPattern(ap) => ap.left.span().end,
                    other => other.span().end,
                };
                // 解构形参上的标量类型一定是 JSDoc 写错了位置（`@param {string} code` 后面跟 `{a, b}`）：
                // 这种标注过不了 `tsc`/`bun` 的类型检查，按"任意对象"发出去。
                let ty = match &p.pattern {
                    BindingPattern::ObjectPattern(_) if !matches!(ty, Ty::Obj(_) | Ty::AnyObj) => {
                        Ty::AnyObj
                    }
                    BindingPattern::ArrayPattern(_) if !matches!(ty, Ty::Array(_)) => {
                        Ty::Array(Box::new(Ty::Unknown))
                    }
                    _ => ty,
                };
                slots.push(Slot {
                    kind: SlotKind::Param,
                    name: pname.clone(),
                    ty,
                    declared,
                    evidence,
                    nullable,
                    source,
                    optional: docp.map(|d| d.optional).unwrap_or(false)
                        // 观测到少传：调用点最少只给 k 个实参，则第 k 个起的形参可省略
                        || self.arity.get(&name).is_some_and(|&k| idx >= k),
                    // 本函数体里被 `x[expr]` 动态索引：形参渲染时还要打开键位（R34）
                    widen_keys: indexed.contains(&pname),
                    unresolved_name: unresolved,
                    opaque_name: None,
                    malformed_type: None,
                    insert_at: ins,
                    insert_before: false,
                });
            }
            if let Some(rest) = &ps.rest {
                slots.push(Slot {
                    kind: SlotKind::Param,
                    name: format!("...{}", pattern_name(&rest.rest.argument)),
                    ty: Ty::Array(Box::new(Ty::Unknown)),
                    declared: None,
                    evidence: Vec::new(),
                    nullable: false,
                    source: Source::Any,
                    optional: false,
                    widen_keys: false,
                    unresolved_name: false,
                    opaque_name: None,
                    malformed_type: None,
                    insert_at: rest.rest.argument.span().end,
                    insert_before: false,
                });
            }
        }

        // 返回槽
        let mut ret_tys = Vec::new();
        let mut sentinel = false;
        let mut empty_obj_ret = false;
        if block.is_some() || expr.is_some() {
            let mut rc = ReturnCollector {
                ctx: self.ctx,
                out: Vec::new(),
                sentinel: false,
                empty_obj: false,
            };
            if let Some(b) = block {
                for s in b.statements.iter() {
                    rc.visit_statement(s);
                }
            }
            if let Some(e) = expr {
                rc.out.push(self.ctx.type_of(e));
            }
            ret_tys = rc.out;
            empty_obj_ret = rc.empty_obj;

            let mut ss = SentinelScan {
                ctx: self.ctx,
                hit: false,
            };
            if let Some(b) = block {
                for s in b.statements.iter() {
                    ss.visit_statement(s);
                }
            }
            if let Some(e) = expr {
                ss.visit_expression(e);
            }
            sentinel = ss.hit;
        }

        // R5：返回槽同样拆声明/证据。声明（契约）不参与 join（R25），证据只在无声明时兜底。
        let ret_declared: Option<Ty> = match doc {
            Some(d) if d.returns_typed => Some(d.returns.clone().unwrap_or(Ty::Unknown)),
            _ => None,
        };
        // R39：`return null` / `return undefined` 只作可空信号；能否落进类型仍由格（R16）决定。
        let ret_nullable = ret_tys
            .iter()
            .any(|t| matches!(t, Ty::Null | Ty::Undefined));
        let ret_evidence = ret_tys.clone();
        let (ret_ty, ret_src, ret_unresolved) = match &ret_declared {
            Some(t) => {
                let unresolved = matches!(t, Ty::Named(_));
                (t.clone(), Source::Jsdoc, unresolved)
            }
            None => {
                // 有一条 return 推不出类型（⊥）时，join 会把它当"没有证据"丢掉，
                // 于是 `return null` + `return someAnyChain` 只剩 `null`（TS 里就是 `never`
                // 的来源）。可空侧被 ⊥ 收窄，是"把不知道写成确定"，必须退回 `any`。
                let has_unknown = ret_tys.iter().any(|t| t.is_unknown());
                let mut joined = ty::join_all(ret_tys.clone());
                // 早退 `return {}` 与全形状 return 并存：发 Partial，否则调用方拿到的是
                // 一份自己另一条分支都不满足的类型（TS2740）。
                if empty_obj_ret && matches!(&joined, Ty::Obj(f) if !f.is_empty()) {
                    joined = Ty::Partial(Box::new(joined));
                }
                if has_unknown && joined.nullable() {
                    (Ty::Unknown, Source::Any, false)
                } else if joined.is_resolved() {
                    (joined, Source::Inferred, false)
                } else {
                    (Ty::Unknown, Source::Any, false)
                }
            }
        };
        let ret_ins = match (block, expr) {
            (Some(b), _) => b.span.start,
            (None, Some(e)) => e.span().start,
            _ => 0,
        };
        slots.push(Slot {
            kind: SlotKind::Ret,
            name: "$ret".to_string(),
            ty: ret_ty,
            declared: ret_declared,
            evidence: ret_evidence,
            nullable: ret_nullable,
            source: ret_src,
            optional: false,
            widen_keys: false,
            unresolved_name: ret_unresolved,
            opaque_name: None,
            malformed_type: None,
            insert_at: ret_ins,
            insert_before: true,
        });

        self.out.push(FnReport {
            file: String::new(),
            line,
            name,
            kind: kind.to_string(),
            exported: false,
            async_,
            slots,
            sentinel,
            type_params: doc.map(|d| d.type_params.clone()).unwrap_or_default(),
            params_at: params.map(|p| p.span.start).unwrap_or(0),
        });
    }
}

fn pattern_name(p: &BindingPattern<'_>) -> String {
    match p {
        BindingPattern::BindingIdentifier(id) => id.name.as_str().to_string(),
        BindingPattern::ObjectPattern(o) => {
            let names: Vec<String> = o
                .properties
                .iter()
                .map(|prop| pattern_name(&prop.value))
                .collect();
            format!("{{{}}}", names.join(", "))
        }
        BindingPattern::ArrayPattern(a) => {
            let names: Vec<String> = a.elements.iter().flatten().map(pattern_name).collect();
            format!("[{}]", names.join(", "))
        }
        BindingPattern::AssignmentPattern(ap) => pattern_name(&ap.left),
    }
}

fn line_of(src: &str, offset: u32) -> u32 {
    src[..(offset as usize).min(src.len())]
        .matches('\n')
        .count() as u32
        + 1
}

impl<'c, 'a> Visit<'a> for FnCollector<'c, 'a> {
    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        let name = it
            .id
            .as_ref()
            .map(|i| i.name.as_str().to_string())
            .unwrap_or_default();
        let kind = match it.r#type {
            FunctionType::FunctionDeclaration => "decl",
            FunctionType::FunctionExpression => "expr",
            _ => "other",
        };
        let block = it.body.as_deref();
        self.push_fn(
            it.span,
            name,
            kind,
            it.r#async,
            Some(&it.params),
            block,
            None,
        );
        walk::walk_function(self, it, flags);
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        let block = it.body.as_function_body();
        let expr = it.body.as_expression();
        self.push_fn(
            it.span,
            String::new(),
            "arrow",
            it.r#async,
            Some(&it.params),
            block,
            expr,
        );
        walk::walk_arrow_function_expression(self, it);
    }
}

/// 收集导出名（`export {a,b}` / `export function f` / `export default function f`）。
struct ExportNames {
    names: BTreeSet<String>,
}

impl<'a> Visit<'a> for ExportNames {
    fn visit_export_named_declaration(&mut self, it: &ExportNamedDeclaration<'a>) {
        for sp in &it.specifiers {
            self.names.insert(sp.local.name().as_str().to_string());
        }
        walk::walk_export_named_declaration(self, it);
    }

    /// 0.158：`export function f` / `export const f` 走独立节点
    fn visit_export_declaration(&mut self, it: &ExportDeclaration<'a>) {
        collect_decl_names(&it.declaration, &mut self.names);
        walk::walk_export_declaration(self, it);
    }

    fn visit_export_default_declaration(&mut self, it: &ExportDefaultDeclaration<'a>) {
        if let ExportDefaultDeclarationKind::FunctionDeclaration(f) = &it.declaration {
            if let Some(id) = &f.id {
                self.names.insert(id.name.as_str().to_string());
            }
        }
        walk::walk_export_default_declaration(self, it);
    }

    fn visit_export_all_declaration(&mut self, it: &ExportAllDeclaration<'a>) {
        walk::walk_export_all_declaration(self, it);
    }
}

fn collect_decl_names(decl: &Declaration<'_>, names: &mut BTreeSet<String>) {
    match decl {
        Declaration::FunctionDeclaration(f) => {
            if let Some(id) = &f.id {
                names.insert(id.name.as_str().to_string());
            }
        }
        Declaration::VariableDeclaration(v) => {
            for d in &v.declarations {
                names.insert(pattern_name(&d.id));
            }
        }
        _ => {}
    }
}

/// 入口：解析一个文件，产出该文件的函数与槽。
/// 本文件从别处 import 进来的绑定名（`import {a, b as c}` 记 `a`、`b`）。
///
/// 用来划"内部 export"与"对外 export"：一个 export 只要被本项目任一文件 import 过，
/// 它就是内部契约，双方都在本仓内、类型由本工具统一投影，不走对外边界的 JSDoc 强制；
/// 没人 import 的 export（框架按目录扫描入口、宿主直接调用的那些）才是对外契约。
pub fn imported_names(src: &str, rel: &str) -> BTreeSet<String> {
    struct ImportScan {
        out: BTreeSet<String>,
    }
    impl<'a> Visit<'a> for ImportScan {
        fn visit_import_declaration(&mut self, it: &ImportDeclaration<'a>) {
            if let Some(group) = &it.specifiers {
                for sp in group.iter() {
                    match sp {
                        ImportDeclarationSpecifier::ImportSpecifier(s) => {
                            self.out.insert(s.imported.name().as_str().to_string());
                        }
                        ImportDeclarationSpecifier::ImportDefaultSpecifier(s) => {
                            self.out.insert(s.local.name.as_str().to_string());
                        }
                        ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => {}
                    }
                }
            }
            walk::walk_import_declaration(self, it);
        }
    }

    let alloc = Allocator::default();
    let st = SourceType::from_path(std::path::Path::new(rel)).unwrap_or_default();
    let ret = Parser::new(&alloc, src, st).parse();
    let mut s = ImportScan {
        out: BTreeSet::new(),
    };
    s.visit_program(&ret.program);
    s.out
}

pub fn analyze_file(
    rel: &str,
    src: &str,
    ctx: &Ctx<'_>,
) -> (Vec<FnReport>, crate::report::ErrorFile) {
    let alloc = Allocator::default();
    let st = SourceType::from_path(std::path::Path::new(rel)).unwrap_or_default();
    let ret = Parser::new(&alloc, src, st).parse();
    let docs = jsdoc::scan(src);

    // @typedef 名表：让 Named 能被判为已解析
    let typedef_names: BTreeSet<String> = docs
        .iter()
        .flat_map(|d| d.typedefs.keys().cloned())
        .collect();

    let mut en = ExportNames {
        names: BTreeSet::new(),
    };
    en.visit_program(&ret.program);

    let mut ar = CallArityScan {
        out: BTreeMap::new(),
    };
    ar.visit_program(&ret.program);

    let mut c = FnCollector {
        src,
        docs: &docs,
        ctx,
        arity: &ar.out,
        out: Vec::new(),
    };
    c.visit_program(&ret.program);

    let mut fns = c.out;
    for f in &mut fns {
        f.file = rel.to_string();
        f.exported = if f.name == "main" {
            // routes/*.js 的 main 是框架入口，等同于导出的边界函数
            true
        } else {
            en.names.contains(&f.name)
        };
        for s in &mut f.slots {
            if let Ty::Named(n) = &s.ty {
                if typedef_names.contains(n) || n == "Error" || n == "Route" {
                    s.unresolved_name = false;
                }
            }
        }
    }
    (fns, crate::error::analyze_file(src, &ret.program))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_ctx<'a>(t: &'a BTreeSet<String>) -> Ctx<'a> {
        Ctx {
            transport_fns: t,
            dsl_ctors: t,
        }
    }

    /// R1：`@param {T} [x]` 是可省略形参，Slot 必须带上 optional（渲染成 `x?: T`）。
    #[test]
    fn optional_param_is_marked() {
        let src = "/**\n * @param {string} [x]\n * @param {number} y\n */\nfunction f(x, y) {}\n";
        let empty = BTreeSet::new();
        let ctx = empty_ctx(&empty);
        let (fns, _) = analyze_file("a.js", src, &ctx);
        assert!(fns[0].slots[0].optional, "`[x]` 应标 optional");
        assert!(!fns[0].slots[1].optional, "`y` 不是 optional");
    }

    /// R25：`{*}` / `{any}` 视为无声明（不是「作者显式写了 any」），来源必须是 Any（进债务）。
    #[test]
    fn star_param_is_not_a_declaration() {
        let src = "/**\n * @param {*} x\n * @returns {any}\n */\nfunction f(x) {}\n";
        let empty = BTreeSet::new();
        let ctx = empty_ctx(&empty);
        let (fns, _) = analyze_file("a.js", src, &ctx);
        assert_eq!(fns[0].slots[0].source, Source::Any);
        assert_eq!(fns[0].slots[1].source, Source::Any);
    }
}
