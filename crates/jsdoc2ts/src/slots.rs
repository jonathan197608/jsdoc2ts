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
    /// 形参带默认值（`f(x = 1)`）。`?` 与 `= 初值` 不能共存（TS1015），
    /// 渲染时必须让位：默认值本身已经使实参可省略。
    pub has_default: bool,
    /// 该槽在本函数体里被 `x[expr]` 动态索引过（R34）。旧行为是渲染时打开键位
    /// `T & Record<string, any>`，但交叉类型要求两侧同时满足，`Order`、`Record` 都赋不进去，
    /// 调用点会成片 TS2345（R34′ 改法见 `index_spans`）。此字段只作诊断留档。
    pub widen_keys: bool,
    /// R34′：本函数体内 `x[expr]` 里 `x` 的每个出现位置。渲染时在这些位置就地插入
    /// `(x as Record<string, any>)`，签名保持原类型——交叉不变形，索引也放行。
    pub index_spans: Vec<Span>,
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

/// R1/R3：一个函数的名字环境 + 文件级 `@typedef` 表。
///
/// 路径槽（`root.seg[].seg`）要能解析，必须先知道 `root` 是什么：形参的类型来自 JSDoc
/// 声明（R25 契约），局部绑定来自初始化式证据。两者都**单向写入、按出现顺序生效**，
/// 不做不动点回填（回填是批 3 的调用流，不在这里）。
pub struct Scope<'a> {
    vars: BTreeMap<String, Ty>,
    typedefs: &'a BTreeMap<String, Ty>,
}

static EMPTY_TYPEDEFS: BTreeMap<String, Ty> = BTreeMap::new();

impl<'a> Scope<'a> {
    pub fn new(typedefs: &'a BTreeMap<String, Ty>) -> Self {
        Scope {
            vars: BTreeMap::new(),
            typedefs,
        }
    }

    fn empty() -> Scope<'a> {
        Scope {
            vars: BTreeMap::new(),
            typedefs: &EMPTY_TYPEDEFS,
        }
    }

    pub fn set(&mut self, name: &str, ty: Ty) {
        self.vars.insert(name.to_string(), ty);
    }

    pub fn get(&self, name: &str) -> Option<&Ty> {
        self.vars.get(name)
    }

    /// R3：按路径取字段。`?.` 的可空化在调用点补，普通访问不补。
    /// `@property {string|undefined} x` 解析成字段名 `[x]`，取用时即带 `Opt`。
    pub fn field(&self, ty: &Ty, prop: &str) -> Ty {
        self.field_at(ty, prop, 0)
    }

    fn field_at(&self, ty: &Ty, prop: &str, depth: u8) -> Ty {
        if depth > 4 {
            return Ty::Unknown;
        }
        match ty {
            Ty::Obj(fields) => {
                let opt_key = format!("[{prop}]");
                for (k, v) in fields {
                    if k == prop {
                        return v.clone();
                    }
                    if *k == opt_key {
                        return ty::opt_of(v);
                    }
                }
                Ty::Unknown
            }
            Ty::Partial(t) => match self.field_at(t, prop, depth + 1) {
                Ty::Unknown => Ty::Unknown,
                other => ty::opt_of(&other),
            },
            Ty::Named(n) => match self.typedefs.get(n.as_str()) {
                Some(t) => self.field_at(t, prop, depth + 1),
                None => Ty::Unknown,
            },
            Ty::Opt(t) => self.field_at(t, prop, depth + 1),
            _ => Ty::Unknown,
        }
    }
}

/// 上下文：来自配置的词汇。
pub struct Ctx<'a> {
    pub transport_fns: &'a BTreeSet<String>,
    pub dsl_ctors: &'a BTreeSet<String>,
}

impl<'a> Ctx<'a> {
    /// 无环境的定型：只看表达式自身（哨兵判定、默认值、字面量）。
    pub fn type_of(&self, e: &Expression<'_>) -> Ty {
        self.type_of_in(&Scope::empty(), e)
    }

    /// L1：表达式 → Ty。推不出就 ⊥，不猜。
    pub fn type_of_in(&self, scope: &Scope<'_>, e: &Expression<'_>) -> Ty {
        match e {
            Expression::StringLiteral(_) | Expression::TemplateLiteral(_) => Ty::Str,
            Expression::NumericLiteral(_) | Expression::BigIntLiteral(_) => Ty::Num,
            Expression::BooleanLiteral(_) => Ty::Bool,
            Expression::NullLiteral(_) => Ty::Null,
            Expression::Identifier(id) => match id.name.as_str() {
                "undefined" => Ty::Undefined,
                "NaN" | "Infinity" => Ty::Num,
                _ => scope.get(id.name.as_str()).cloned().unwrap_or(Ty::Unknown),
            },
            // R3：成员路径 `root.seg`。字段只能沿已定型的根往下走；
            // `?.` 把结果标可空（R11），普通访问不加——可空性不外推。
            Expression::StaticMemberExpression(m) => self.static_member(scope, m),
            Expression::ComputedMemberExpression(c) => self.computed_member(scope, c),
            // R11：可选链整体是 `ChainExpression`，`?.` 的信息在内部节点上
            Expression::ChainExpression(c) => match &c.expression {
                ChainElement::StaticMemberExpression(m) => self.static_member(scope, m),
                ChainElement::ComputedMemberExpression(m) => self.computed_member(scope, m),
                ChainElement::CallExpression(call) => {
                    self.type_of_call_call(call).unwrap_or(Ty::Unknown)
                }
                _ => Ty::Unknown,
            },
            Expression::ArrayExpression(arr) => {
                let mut tys = Vec::new();
                for el in &arr.elements {
                    if let ArrayExpressionElement::SpreadElement(_) = el {
                        continue;
                    }
                    if let Some(expr) = el.as_expression() {
                        tys.push(self.type_of_in(scope, expr));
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
                        fields.push((key, self.type_of_in(scope, &op.value)));
                    }
                }
                Ty::Obj(fields)
            }
            Expression::AwaitExpression(a) => self.type_of_call(&a.argument).unwrap_or(Ty::Unknown),
            Expression::CallExpression(c) => self.type_of_call_call(c).unwrap_or(Ty::Unknown),
            Expression::ConditionalExpression(c) => ty::join(
                &self.type_of_in(scope, &c.consequent),
                &self.type_of_in(scope, &c.alternate),
            ),
            Expression::LogicalExpression(l) => {
                let left = self.type_of_in(scope, &l.left);
                let right = self.type_of_in(scope, &l.right);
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
                    let l = self.type_of_in(scope, &b.left);
                    let r = self.type_of_in(scope, &b.right);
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
            Expression::ParenthesizedExpression(p) => self.type_of_in(scope, &p.expression),
            Expression::SequenceExpression(s) => s
                .expressions
                .last()
                .map(|e| self.type_of_in(scope, e))
                .unwrap_or(Ty::Unknown),
            Expression::FunctionExpression(_) | Expression::ArrowFunctionExpression(_) => {
                Ty::Fn(Vec::new(), Box::new(Ty::Unknown))
            }
            _ => Ty::Unknown,
        }
    }

    /// R3/R11：`root.seg`。`?.` 包可空，普通访问不加。
    fn static_member(&self, scope: &Scope<'_>, m: &StaticMemberExpression<'_>) -> Ty {
        let obj = self.type_of_in(scope, &m.object);
        let base = scope.field(&obj, m.property.name.as_str());
        if m.optional {
            ty::opt_of(&base)
        } else {
            base
        }
    }

    /// R3：`root[expr]`。只有下标是数值且容器是数组时才取元素，其余不猜。
    fn computed_member(&self, scope: &Scope<'_>, c: &ComputedMemberExpression<'_>) -> Ty {
        let obj = self.type_of_in(scope, &c.object);
        let key = self.type_of_in(scope, &c.expression);
        match (strip_opt(&obj), key) {
            (Ty::Array(t), Ty::Num) => (**t).clone(),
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

/// 形参可空性证据（R62′）：JSDoc 不对「是否可空」下结论，由函数体里的用法定。
///
/// - 首处使用就是判空（`if (!x)` / `x == null` / `x?.y`）→ 代码容忍 null
/// - 首处使用就是解引用（`x.y` / `x[i]` / `x()`）→ 代码要求非空
/// - 没用过 → 不下结论，保留 JSDoc 原样
///
/// 只看位置先后，不做控制流分析：`if (!x) return; x.a` 判空在前 → 可空；
/// `x.a; if (!x)` 解引用在前 → 非空，后者正是 `x.a` 会崩的形态。
#[derive(Default)]
struct ParamNullScan {
    tolerant: BTreeMap<String, u32>,
    deref: BTreeMap<String, u32>,
}

impl ParamNullScan {
    fn mark(&mut self, e: &Expression<'_>, pos: u32, tolerant: bool) {
        if let Expression::Identifier(id) = e {
            let map = if tolerant {
                &mut self.tolerant
            } else {
                &mut self.deref
            };
            map.entry(id.name.as_str().to_string())
                .and_modify(|p| *p = (*p).min(pos))
                .or_insert(pos);
        }
    }

    /// `Some(true)` 可空、`Some(false)` 非空、`None` 不下结论。
    fn nullness(&self, name: &str) -> Option<bool> {
        match (self.tolerant.get(name), self.deref.get(name)) {
            (Some(t), Some(d)) => Some(d > t),
            (Some(_), None) => Some(true),
            (None, Some(_)) => Some(false),
            (None, None) => None,
        }
    }
}

impl<'a> Visit<'a> for ParamNullScan {
    // 只看本函数体：嵌套函数各自有独立的形参表
    fn visit_function(&mut self, _it: &Function<'a>, _flags: ScopeFlags) {}
    fn visit_arrow_function_expression(&mut self, _it: &ArrowFunctionExpression<'a>) {}

    fn visit_if_statement(&mut self, it: &IfStatement<'a>) {
        self.mark(&it.test, it.span.start, true);
        walk::walk_if_statement(self, it);
    }

    fn visit_while_statement(&mut self, it: &WhileStatement<'a>) {
        self.mark(&it.test, it.span.start, true);
        walk::walk_while_statement(self, it);
    }

    fn visit_conditional_expression(&mut self, it: &ConditionalExpression<'a>) {
        self.mark(&it.test, it.span.start, true);
        walk::walk_conditional_expression(self, it);
    }

    fn visit_unary_expression(&mut self, it: &UnaryExpression<'a>) {
        if it.operator == UnaryOperator::LogicalNot {
            self.mark(&it.argument, it.span.start, true);
        }
        walk::walk_unary_expression(self, it);
    }

    fn visit_binary_expression(&mut self, it: &BinaryExpression<'a>) {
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
                self.mark(&it.left, it.span.start, true);
                self.mark(&it.right, it.span.start, true);
            }
        }
        walk::walk_binary_expression(self, it);
    }

    fn visit_member_expression(&mut self, it: &MemberExpression<'a>) {
        if it.optional() {
            // `x?.y`：容忍这一处，算"代码预期 x 可能为空"
            self.mark(it.object(), it.span().start, true);
        } else {
            let mut root = it.object();
            while let Some(m) = root.as_member_expression() {
                root = m.object();
            }
            self.mark(root, it.object().span().start, false);
        }
        walk::walk_member_expression(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if !it.optional {
            self.mark(&it.callee, it.span.start, false);
        }
        walk::walk_call_expression(self, it);
    }
}

/// 收集一个函数体内的 return 表达式类型（不下降进嵌套函数）。
///
/// 带 `Scope`：`return resp.data.list` 这类路径要先解出 `resp` 是什么（R3），
/// `const x = ...; return x` 也靠它把局部绑定记进环境（R1 Local 槽的最小形态）。
struct ReturnCollector<'c, 'a> {
    ctx: &'c Ctx<'a>,
    out: Vec<Ty>,
    sentinel: bool,
    /// 存在 `return {}` 这类空字面量早退（与全形状 return 并存时需要 Partial 化）。
    empty_obj: bool,
    /// R39：`return null` / `return undefined` 只作可空信号，不进证据列表。
    nullable: bool,
    scope: Scope<'a>,
}

impl<'c, 'a> Visit<'a> for ReturnCollector<'c, 'a> {
    fn visit_function(&mut self, _it: &Function<'a>, _flags: ScopeFlags) {}
    fn visit_arrow_function_expression(&mut self, _it: &ArrowFunctionExpression<'a>) {}

    /// R1 Local 槽：`const x = <expr>` 把 x 记进环境，供后续 `return x` / `x.f` 使用。
    /// 单向、按出现顺序生效；推不出（⊥）就不记，不留 any。`null`/`undefined` 也不记（R39）。
    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        if let (BindingPattern::BindingIdentifier(id), Some(init)) = (&it.id, it.init.as_ref()) {
            let t = self.ctx.type_of_in(&self.scope, init);
            if t.is_resolved() && !matches!(t, Ty::Null | Ty::Undefined) {
                self.scope.set(id.name.as_str(), t);
            }
        }
        walk::walk_variable_declarator(self, it);
    }

    fn visit_return_statement(&mut self, it: &ReturnStatement<'a>) {
        if let Some(arg) = &it.argument {
            if is_empty_shape(arg) {
                self.empty_obj = true;
            }
            let t = self.ctx.type_of_in(&self.scope, arg);
            // R19′ 触发器：`x || false` / `cond ? p : false`
            if t == Ty::Bool
                && matches!(
                    arg,
                    Expression::LogicalExpression(_) | Expression::ConditionalExpression(_)
                )
            {
                self.sentinel = true;
            }
            // R39：null/undefined 不入证据列表。`return null` 独占时槽保持 ⊥（→ R30′ 显式 any），
            // 与其它证据并存时由可空标记包 `Opt`，不把 `null` 渲染成类型。
            if matches!(t, Ty::Null | Ty::Undefined) {
                self.nullable = true;
            } else {
                self.out.push(t);
            }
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
    out: &'a mut BTreeMap<String, Vec<Span>>,
}

impl<'a> Visit<'a> for LocalIndexScan<'_> {
    fn visit_member_expression(&mut self, it: &MemberExpression<'a>) {
        if it.is_computed() {
            if let Expression::Identifier(id) = it.object() {
                self.out
                    .entry(id.name.as_str().to_string())
                    .or_default()
                    .push(it.object().span());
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
    /// 文件级 `@typedef` 表（R3 路径解析的字段来源）
    typedefs: &'c BTreeMap<String, Ty>,
    /// 构造器函数体 span.start（R1′：构造器不发 `: T` 返回注解，TS1093）
    ctor_spans: BTreeSet<u32>,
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
        // R1/R3：名字环境。形参类型先注入（契约在前），局部绑定由 return 收集器按顺序补。
        let mut scope = Scope::new(self.typedefs);

        // R34′：本函数体内被 `x[expr]` 动态索引的形参 → 记下每个索引点，渲染时就地 cast
        let mut index_sites: BTreeMap<String, Vec<Span>> = BTreeMap::new();
        if let Some(b) = block {
            LocalIndexScan {
                out: &mut index_sites,
            }
            .visit_function_body(b);
        }
        // R62′：形参是否可空，以体内用法为准（JSDoc 只给形状）
        let mut param_null = ParamNullScan::default();
        if let Some(b) = block {
            param_null.visit_function_body(b);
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
                // R39：`f(x = null)` / `f(x = undefined)` 的默认值只是可空信号，不作证据型。
                let init_ty = default_expr.map(|init| self.ctx.type_of(init));
                // R62′：可空性以代码为准，但只做「收窄」不做「放宽」——
                // JSDoc 声明了 `|null`、体内却首处就解引用（body_null=false）→ 去掉 null 臂；
                // JSDoc 没写 null 时，即便体内先判空也不主动加（会给调用点造新错误）。
                let body_null = param_null.nullness(&pname);
                let declared_has_null = declared.as_ref().is_some_and(ty::has_nullish);
                let nullable = matches!(init_ty, Some(Ty::Null | Ty::Undefined))
                    || (declared_has_null && body_null != Some(false));
                let evidence: Vec<Ty> = match init_ty {
                    Some(t) if t.is_resolved() && !matches!(t, Ty::Null | Ty::Undefined) => vec![t],
                    _ => Vec::new(),
                };
                let (ty, source, unresolved) = match &declared {
                    Some(t) => {
                        // R62′：形状听 JSDoc，可空性听代码——只做「删」不重建：
                        // 体内首处就解引用（body_null=false）说明代码要求非空，去掉空值臂；
                        // 其余情形保留 JSDoc 原样（不把 null 换成 undefined 或反之）。
                        let ty = if body_null == Some(false) {
                            ty::strip_nullish(t)
                        } else {
                            t.clone()
                        };
                        (ty, Source::Jsdoc, false)
                    }
                    None => match evidence.first() {
                        Some(t) => (t.clone(), Source::Inferred, false),
                        None => (Ty::Unknown, Source::Any, false),
                    },
                };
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
                    has_default: default_expr.is_some(),
                    // 本函数体里被 `x[expr]` 动态索引：形参渲染时还要打开键位（R34）
                    widen_keys: index_sites.contains_key(&pname),
                    index_spans: index_sites.get(&pname).cloned().unwrap_or_default(),
                    unresolved_name: unresolved,
                    opaque_name: None,
                    malformed_type: None,
                    insert_at: ins,
                    insert_before: false,
                });
                // R1：只有单个绑定名的形参会进名字环境（解构名 `{a,b}` 不是可引用标识符）。
                if matches!(&p.pattern, BindingPattern::BindingIdentifier(_)) {
                    let t = slots.last().map(|s| s.ty.clone()).unwrap_or(Ty::Unknown);
                    if t.is_resolved() {
                        scope.set(&pname, t);
                    }
                }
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
                    has_default: false,
                    widen_keys: false,
                    index_spans: Vec::new(),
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
        let mut ret_null = false;
        if block.is_some() || expr.is_some() {
            let mut rc = ReturnCollector {
                ctx: self.ctx,
                out: Vec::new(),
                sentinel: false,
                empty_obj: false,
                nullable: false,
                scope,
            };
            if let Some(b) = block {
                for s in b.statements.iter() {
                    rc.visit_statement(s);
                }
            }
            if let Some(e) = expr {
                // R3：箭头函数的表达式体同样带环境
                let t = self.ctx.type_of_in(&rc.scope, e);
                // R39：表达式体也可能直接是 `null`（`() => null`）
                if matches!(t, Ty::Null | Ty::Undefined) {
                    rc.nullable = true;
                } else {
                    rc.out.push(t);
                }
            }
            ret_tys = rc.out;
            empty_obj_ret = rc.empty_obj;
            ret_null = rc.nullable;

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
        // R39：`return null` / `return undefined` 只作可空信号（已从证据里剔除），
        // 存不存在类型仍由格（R16）决定：证据非空才包 `Opt`，只有 null 就落 ⊥ → R30′ 显式 any。
        let ret_nullable = ret_null;
        let ret_evidence = ret_tys.clone();
        let (ret_ty, ret_src, ret_unresolved) = match &ret_declared {
            Some(t) => {
                let unresolved = matches!(t, Ty::Named(_));
                // R62′：返回位不做收窄。形参有「体内首处就解引用」这种强否证，
                // 返回位没有对等证据——`return await f()` 里的 null 臂会在证据链上丢，
                // 看着"全非空"其实是没观察到，据此收窄会让函数体自己报 TS2322。
                let ty = t.clone();
                (ty, Source::Jsdoc, unresolved)
            }
            None => {
                // 有一条 return 推不出类型（⊥）时，join 会把它当"没有证据"丢掉，
                // 于是 `return null` + `return someAnyChain` 只剩 `null`（TS 里就是 `never`
                // 的来源）。可空侧被 ⊥ 收窄，是"把不知道写成确定"，必须退回 `any`。
                let has_unknown = ret_tys.iter().any(|t| t.is_unknown());
                let mut joined = ty::join_all(ret_tys.clone());
                // 早退空形状（`return {}` / `return [{}, {}]`）与全形状 return 并存：发 Partial，
                // 否则工具拿自己另一条分支的证据去驳自己（TS2741/TS2740）。
                if empty_obj_ret {
                    joined = soften_by_empty_ret(joined);
                }
                // R39：有 null/undefined 分支而主体有型 → 包一层可空（`T | null`）
                if ret_nullable && joined.is_resolved() {
                    joined = ty::opt_of(&joined);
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
        // 构造器不能带返回类型注解（TS1093）：`constructor(...): undefined {` 是非法语法。
        // 只丢 Ret 槽，形参槽与函数本身照发——提前 return 会让整个函数从 fns 里消失，
        // 形参注解会连带丢失（TS7006 ×4）。
        if !self.ctor_spans.contains(&span.start) {
            slots.push(Slot {
                kind: SlotKind::Ret,
                name: "$ret".to_string(),
                ty: ret_ty,
                declared: ret_declared,
                evidence: ret_evidence,
                nullable: ret_nullable,
                source: ret_src,
                optional: false,
                has_default: false,
                widen_keys: false,
                index_spans: Vec::new(),
                unresolved_name: ret_unresolved,
                opaque_name: None,
                malformed_type: None,
                insert_at: ret_ins,
                insert_before: true,
            });
        }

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

/// 剥掉所有 `Opt` 层：`?.` 与 `| null` 已并进可空层，取元素时要看底类型。
fn strip_opt(t: &Ty) -> &Ty {
    match t {
        Ty::Opt(inner) => strip_opt(inner),
        other => other,
    }
}

/// 早退用的空形状：`return {}` 与 `return [{}, {}]`。
///
/// 这类 return 是"这条分支什么都没给"的证据，与全形状 return 并存时不能把形状判成必填，
/// 否则工具拿自己另一条分支的证据去驳自己（TS2741/TS2740）。
fn is_empty_shape(e: &Expression<'_>) -> bool {
    match e {
        Expression::ObjectExpression(o) => o.properties.is_empty(),
        Expression::ArrayExpression(a) => {
            !a.elements.is_empty()
                && a.elements.iter().all(|el| {
                    matches!(
                        el.as_expression(),
                        Some(Expression::ObjectExpression(o)) if o.properties.is_empty()
                    )
                })
        }
        _ => false,
    }
}

/// 早退空形状对结果的影响：`Obj` → `Partial<Obj>`，`Array<Obj>` → `Array<Partial<Obj>>`。
fn soften_by_empty_ret(t: Ty) -> Ty {
    match &t {
        Ty::Obj(f) if !f.is_empty() => Ty::Partial(Box::new(t.clone())),
        Ty::Array(inner) => match inner.as_ref() {
            Ty::Obj(f) if !f.is_empty() => Ty::Array(Box::new(Ty::Partial(inner.clone()))),
            _ => t.clone(),
        },
        _ => t.clone(),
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

    fn visit_method_definition(&mut self, it: &MethodDefinition<'a>) {
        if it.kind == MethodDefinitionKind::Constructor {
            self.ctor_spans.insert(it.value.span.start);
        }
        walk::walk_method_definition(self, it);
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

    // R3：文件级 typedef 表（跨块合并，后定义覆盖先定义）。路径解析用它把 `Named` 落到字段。
    let mut typedefs: BTreeMap<String, Ty> = BTreeMap::new();
    for d in &docs {
        for (k, v) in &d.typedefs {
            typedefs.insert(k.clone(), v.clone());
        }
    }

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
        typedefs: &typedefs,
        ctor_spans: BTreeSet::new(),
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

    /// R1′：形参带默认值时 `has_default` 必须为真，渲染层据此不发 `?`（`?` 与初值共存是 TS1015）。
    #[test]
    fn param_with_default_is_flagged() {
        let src = "/**\n * @param {number|null} [seconds]\n */\nfunction f(seconds = null) {}\n";
        let empty = BTreeSet::new();
        let ctx = empty_ctx(&empty);
        let (fns, _) = analyze_file("a.js", src, &ctx);
        let s = &fns[0].slots[0];
        assert!(s.optional, "`[seconds]` 应标 optional");
        assert!(s.has_default, "`= null` 必须被记为有默认值");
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

    fn analyze_one(src: &str) -> Vec<Slot> {
        let empty = BTreeSet::new();
        let ctx = empty_ctx(&empty);
        let (fns, _) = analyze_file("a.js", src, &ctx);
        fns[0].slots.clone()
    }

    /// R5：声明与证据分字段。声明（JSDoc）不参与 join，但 `declared` 必须留原值，
    /// 证据（默认值）另存，出账才能判「声明是否覆盖证据」。
    #[test]
    fn declared_and_evidence_are_separate() {
        let src = "/**\n * @param {string} [x]\n */\nfunction f(x = 1) {}\n";
        let slots = analyze_one(src);
        let s = &slots[0];
        assert_eq!(s.declared, Some(Ty::Str), "声明应原样留档");
        assert_eq!(s.evidence, vec![Ty::Num], "默认值是证据，不是声明");
        assert_eq!(s.ty, Ty::Str, "R31：声明覆盖证据，结果按声明");
        assert_eq!(s.source, Source::Jsdoc);
    }

    /// R3：路径槽 `o.f` 沿 `@typedef` 落到字段类型，而不是 ⊥。
    #[test]
    fn path_slot_resolves_typedef_field() {
        let src = concat!(
            "/**\n * @typedef {Object} T\n * @property {string} f\n */\n",
            "/**\n * @param {T} o\n */\nfunction g(o) { return o.f; }\n"
        );
        let slots = analyze_one(src);
        let ret = slots.iter().find(|s| s.kind == SlotKind::Ret).unwrap();
        assert_eq!(ret.ty, Ty::Str, "`o.f` 应是 string");
        assert_eq!(ret.source, Source::Inferred);
    }

    /// R62′：可空性以代码为准，且只做「收窄」——JSDoc 声明 `|null`、体内首处就解引用，
    /// 说明代码要求非空，渲染时去掉空值臂；`declared` 原值仍留档供 R31 出账。
    #[test]
    fn jsdoc_null_narrowed_when_body_derefs_first() {
        let src = "/**\n * @param {Object|null} o\n */\nfunction f(o) { return o.a; }\n";
        let s = &analyze_one(src)[0];
        assert!(
            ty::has_nullish(&s.declared.clone().unwrap()),
            "声明原值必须留档"
        );
        assert!(!ty::has_nullish(&s.ty), "首处解引用 → 收窄成非空");
        assert_eq!(s.source, Source::Jsdoc);
    }

    /// R62′：体内先判空（`if (!o)`）→ 代码确实容忍 null，JSDoc 的 `|null` 保留。
    #[test]
    fn jsdoc_null_kept_when_body_guards_first() {
        let src = "/**\n * @param {Object|null} o\n */\nfunction f(o) { if (!o) return 1; return o.a; }\n";
        let s = &analyze_one(src)[0];
        assert!(ty::has_nullish(&s.ty), "判空在前 → 可空保留");
    }

    /// R62′：JSDoc 没写 null 时，体内先判空也不主动放宽（放宽会给调用点造新错误）。
    #[test]
    fn jsdoc_null_not_added_when_body_only_guards() {
        let src = "/**\n * @param {Object} o\n */\nfunction f(o) { if (!o) return 1; return 2; }\n";
        let s = &analyze_one(src)[0];
        assert!(!ty::has_nullish(&s.ty), "不得凭空加可空");
    }

    /// R62′：形参没被用过 → 没有证据，JSDoc 原样保留。
    #[test]
    fn jsdoc_null_kept_when_param_unused() {
        let src = "/**\n * @param {Object|null} o\n */\nfunction f(o) { return 1; }\n";
        let s = &analyze_one(src)[0];
        assert!(ty::has_nullish(&s.ty));
    }

    /// R11/R39：`o?.f` 把结果标可空，但不发明类型。
    #[test]
    fn optional_chain_marks_nullable() {
        let src = concat!(
            "/**\n * @typedef {Object} T\n * @property {string} f\n */\n",
            "/**\n * @param {T} o\n */\nfunction g(o) { return o?.f; }\n"
        );
        let slots = analyze_one(src);
        let ret = slots.iter().find(|s| s.kind == SlotKind::Ret).unwrap();
        assert_eq!(ret.ty, Ty::Opt(Box::new(Ty::Str)), "`?.` 应包一层可空");
    }

    /// R39：`return null` 只作可空信号。与有型分支并存 → `T | null`；
    /// 只有 null → 槽保持 ⊥ 交 R30′（显式 any），绝不把 `null` 当类型发出去。
    #[test]
    fn null_return_is_nullable_signal_not_type() {
        let mixed = "function f(c) { if (c) return \"x\"; return null; }\n";
        let slots = analyze_one(mixed);
        let ret = slots.iter().find(|s| s.kind == SlotKind::Ret).unwrap();
        assert_eq!(ret.ty, Ty::Opt(Box::new(Ty::Str)));
        assert!(ret.nullable);
        assert!(ret.evidence.iter().all(|t| !matches!(t, Ty::Null)));

        let only_null = "function f() { return null; }\n";
        let slots = analyze_one(only_null);
        let ret = slots.iter().find(|s| s.kind == SlotKind::Ret).unwrap();
        assert!(ret.nullable);
        assert_eq!(ret.source, Source::Any, "只有 null 证据 → ⊥ → 显式 any");
        assert_ne!(ret.ty, Ty::Null, "`null` 不能成为类型");
    }

    /// 早退空形状：`return [{}, {}]` 与全形状并存时，数组元素要 Partial 化，
    /// 否则工具拿自己另一条分支的证据驳自己（TS2741）。
    #[test]
    fn empty_array_element_softens_shape() {
        let src = "function f(c) { if (!c) return [{}, {}]; return [{ a: 1 }]; }\n";
        let slots = analyze_one(src);
        let ret = slots.iter().find(|s| s.kind == SlotKind::Ret).unwrap();
        assert_eq!(
            ret.ty,
            Ty::Array(Box::new(Ty::Partial(Box::new(Ty::Obj(vec![(
                "[a]".to_string(),
                Ty::Num
            )])))))
        );
    }
}
