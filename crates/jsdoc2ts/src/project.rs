//! L4 后半：调用点 → 选择集 → 按 SDL 展开成形状表。
//!
//! 四条切断（规则书 §5）：
//! 1. 形状按调用点展开（`ShapeId = <op_root>_<root_var>_<path>`，不缓存按函数名）；
//! 2. 业务包装（`load` 之类）不作根；
//! 3. `${fields}` 动态选择集：停止下降，标 `dynamic`；
//! 4. 不用 SDL 类型名当投影名。

use crate::schema::{self, Schema};
use oxc_allocator::Allocator;
use oxc_ast::ast::*;
use oxc_ast_visit::{walk, Visit};
use oxc_parser::Parser;
use oxc_span::SourceType;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::collections::BTreeSet;

#[derive(Debug, Clone)]
pub struct CallSite {
    pub file: String,
    pub line: u32,
    pub root_var: Option<String>,
    pub op: String,
    pub query: String,
    /// 变量名末尾的字节偏移（0 = 没有可注解的变量名，如解构声明）
    pub var_end: u32,
    /// 声明处已有 TS 类型注解：不再重复写
    pub has_annotation: bool,
}

/// 一个选择集节点：`alias: name(args) { sub }`。
#[derive(Debug, Clone, Default)]
pub struct Node {
    pub name: String,
    pub alias: Option<String>,
    pub sub: Vec<Node>,
    /// 该层出现 `${...}`，不再下降
    pub dynamic: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Shape {
    pub id: String,
    /// 根字段返回的是列表（`[T!]!`）
    pub list: bool,
    /// (字段名, TS 类型, 可空) —— 根变量整个对象的顶层键（根字段名或别名）
    pub fields: Vec<(String, String, bool)>,
    pub unresolved: Vec<String>,
    pub dynamic: bool,
}

impl Shape {
    /// 渲染成可直接贴进 `.ts` 的对象类型文本
    pub fn render(&self) -> String {
        let mut s = String::from("{ ");
        for (i, (n, t, opt)) in self.fields.iter().enumerate() {
            if i > 0 {
                s.push_str("; ");
            }
            s.push_str(&key(n));
            if *opt {
                s.push('?');
            }
            s.push_str(": ");
            s.push_str(t);
        }
        s.push_str(" }");
        if self.list {
            s = format!("Array<{s}>");
        }
        s
    }
}

/// 对象键要能在 TS 里直接写：非标识符（中文、带横线、带括号的别名）加引号。
pub fn key(n: &str) -> String {
    let ok = !n.is_empty()
        && !n.chars().next().unwrap().is_ascii_digit()
        && n.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$');
    if ok {
        n.to_string()
    } else {
        format!("\"{}\"", n.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProjectionReport {
    pub calls: usize,
    pub parsed: usize,
    pub dynamic: usize,
    pub shapes: usize,
    pub fields: usize,
    pub unresolved: usize,
    /// 选择集里出现、但 SDL 里没有的字段（schema 漂移，非语法问题）
    pub missing_fields: usize,
    pub samples: Vec<Shape>,
    pub unresolved_samples: Vec<String>,
}

/// 从文件里抓 `const x = await graphql(...)` 形态。
struct CallScan<'a> {
    src: &'a str,
    rel: &'a str,
    transport: &'a BTreeSet<String>,
    out: Vec<CallSite>,
}

impl<'a> Visit<'a> for CallScan<'a> {
    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        if let Some(Expression::AwaitExpression(aw)) = &it.init {
            if let Expression::CallExpression(call) = &aw.argument {
                if let Expression::Identifier(callee) = &call.callee {
                    if self.transport.contains(callee.name.as_str()) {
                        if let Some(Expression::TemplateLiteral(t)) =
                            call.arguments.first().and_then(|a| a.as_expression())
                        {
                            let raw =
                                self.src[t.span.start as usize..t.span.end as usize].to_string();
                            let var = match &it.id {
                                BindingPattern::BindingIdentifier(b) => {
                                    Some(b.name.as_str().to_string())
                                }
                                _ => None,
                            };
                            let (var_end, has_ann) = match &it.id {
                                BindingPattern::BindingIdentifier(b) => {
                                    (b.span.end, it.type_annotation.is_some())
                                }
                                _ => (0, false),
                            };
                            self.out.push(CallSite {
                                file: self.rel.to_string(),
                                line: line_of(self.src, t.span.start),
                                root_var: var,
                                op: String::new(),
                                query: raw,
                                var_end,
                                has_annotation: has_ann,
                            });
                        }
                    }
                }
            }
        }
        walk::walk_variable_declarator(self, it);
    }
}

pub fn collect_calls(src: &str, rel: &str, transport: &BTreeSet<String>) -> Vec<CallSite> {
    let alloc = Allocator::default();
    let st = SourceType::from_path(std::path::Path::new(rel)).unwrap_or_default();
    let ret = Parser::new(&alloc, src, st).parse();
    let mut s = CallScan {
        src,
        rel,
        transport,
        out: Vec::new(),
    };
    s.visit_program(&ret.program);
    s.out
}

fn line_of(src: &str, offset: u32) -> u32 {
    src[..(offset as usize).min(src.len())]
        .matches('\n')
        .count() as u32
        + 1
}

/// 解析反引号模板文本：去掉反引号，`${...}` 记为动态。按字节搬，避免切坏 UTF-8。
pub fn strip_template(raw: &str) -> (String, bool) {
    let body = raw.trim_start_matches('`').trim_end_matches('`');
    let b = body.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut i = 0usize;
    let mut dynamic = false;
    let mut paren = 0i32;
    while i < b.len() {
        match b[i] {
            b'(' => paren += 1,
            b')' => paren -= 1,
            // `${}` 出现在参数表里（`codes: ["${phone}"]`）不算动态选择集
            _ => {}
        }
        if b[i..].starts_with(b"${") {
            if paren == 0 {
                dynamic = true;
            }
            let mut depth = 0i32;
            while i < b.len() {
                match b[i] {
                    b'{' => depth += 1,
                    b'}' => {
                        depth -= 1;
                        if depth == 0 {
                            i += 1;
                            break;
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
            out.extend_from_slice(b" __DYN__ ");
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    (String::from_utf8_lossy(&out).into_owned(), dynamic)
}

/// 取 operation 关键字与首个选择集。
pub fn parse_query(text: &str) -> Option<(String, Vec<Node>)> {
    let b = text.as_bytes();
    let mut i = 0usize;
    let skip_ws = |i: &mut usize| {
        while *i < b.len() && (b[*i] as char).is_whitespace() {
            *i += 1;
        }
    };
    skip_ws(&mut i);

    let mut op = "query".to_string();
    let word_start = i;
    while i < b.len() && ((b[i] as char).is_alphanumeric() || b[i] == b'_') {
        i += 1;
    }
    let word = &text[word_start..i];
    if matches!(word, "query" | "mutation" | "subscription") {
        op = word.to_string();
        // 跳过 name / 变量定义 / 指令，直到 '{'
        let mut depth = 0i32;
        while i < b.len() {
            match b[i] as char {
                '(' => depth += 1,
                ')' => depth -= 1,
                '{' if depth == 0 => break,
                _ => {}
            }
            i += 1;
        }
    } else {
        i = word_start;
        while i < b.len() && b[i] != b'{' {
            i += 1;
        }
    }
    if i >= b.len() || b[i] != b'{' {
        return None;
    }
    // fragment 定义通常写在 operation 之后，必须先扫一遍再解析选择集
    let frags = scan_fragments(b);
    let (nodes, _) = parse_set(b, i, &frags, 0)?;
    Some((op, nodes))
}

fn is_word(b: u8) -> bool {
    (b as char).is_alphanumeric() || b == b'_'
}

/// `fragment Name on Type { ... }` → 名字 → 体起始 `{` 的字节下标。
fn scan_fragments(b: &[u8]) -> BTreeMap<String, usize> {
    let mut out: BTreeMap<String, usize> = BTreeMap::new();
    let mut i = 0usize;
    while i < b.len() {
        if !b[i..].starts_with(b"fragment") {
            i += 1;
            continue;
        }
        let before_ok = i == 0 || !is_word(b[i - 1]);
        let after = i + b"fragment".len();
        let after_ok = after >= b.len() || !is_word(b[after]);
        if !(before_ok && after_ok) {
            i += 1;
            continue;
        }
        let mut j = after;
        while j < b.len() && (b[j] as char).is_whitespace() {
            j += 1;
        }
        let s = j;
        while j < b.len() && is_word(b[j]) {
            j += 1;
        }
        let name = String::from_utf8_lossy(&b[s..j]).to_string();
        // 跳过 `on Type`（也兼容省略 `on` 的写法）
        let guard = j + 200;
        while j < b.len() && b[j] != b'{' && j < guard {
            j += 1;
        }
        if !name.is_empty() && j < b.len() && b[j] == b'{' {
            out.insert(name, j);
            i = j;
        } else {
            i = after;
        }
    }
    out
}

fn skip_directives(b: &[u8], i: &mut usize) {
    while *i < b.len() && b[*i] == b'@' {
        *i += 1;
        while *i < b.len() && is_word(b[*i]) {
            *i += 1;
        }
        while *i < b.len() && (b[*i] as char).is_whitespace() {
            *i += 1;
        }
        if *i < b.len() && b[*i] == b'(' {
            let mut depth = 0i32;
            while *i < b.len() {
                match b[*i] {
                    b'(' => depth += 1,
                    b')' => {
                        depth -= 1;
                        if depth == 0 {
                            *i += 1;
                            break;
                        }
                    }
                    _ => {}
                }
                *i += 1;
            }
        }
        while *i < b.len() && (b[*i] as char).is_whitespace() {
            *i += 1;
        }
    }
}

fn parse_set(
    b: &[u8],
    start: usize,
    frags: &BTreeMap<String, usize>,
    depth: usize,
) -> Option<(Vec<Node>, usize)> {
    debug_assert_eq!(b[start], b'{');
    let mut i = start + 1;
    let mut nodes: Vec<Node> = Vec::new();

    loop {
        while i < b.len() && ((b[i] as char).is_whitespace() || b[i] == b',') {
            i += 1;
        }
        if i >= b.len() {
            return None;
        }
        // `...` 开头的两种：`... on Type { }` 内联片段、`...Name` 片段展开
        if b[i..].starts_with(b"...") {
            i += 3;
            while i < b.len() && (b[i] as char).is_whitespace() {
                i += 1;
            }
            let s = i;
            while i < b.len() && is_word(b[i]) {
                i += 1;
            }
            let word = String::from_utf8_lossy(&b[s..i]).to_string();
            if word == "on" {
                // 类型条件跳过：字段仍按当前父类型解析，不匹配会落到 missing_field
                while i < b.len() && (b[i] as char).is_whitespace() {
                    i += 1;
                }
                while i < b.len() && is_word(b[i]) {
                    i += 1;
                }
                while i < b.len() && (b[i] as char).is_whitespace() {
                    i += 1;
                }
                skip_directives(b, &mut i);
                if i < b.len() && b[i] == b'{' {
                    let (sub, next) = parse_set(b, i, frags, depth + 1)?;
                    nodes.extend(sub);
                    i = next;
                } else {
                    nodes.push(Node {
                        name: "__dynamic__".to_string(),
                        dynamic: true,
                        ..Default::default()
                    });
                }
            } else if let Some(&body) = frags.get(&word) {
                // 片段体在选择集里展开；循环引用用深度兜住
                if depth < 8 {
                    let (sub, _) = parse_set(b, body, frags, depth + 1)?;
                    nodes.extend(sub);
                } else {
                    nodes.push(Node {
                        name: "__dynamic__".to_string(),
                        dynamic: true,
                        ..Default::default()
                    });
                }
            } else {
                // 未定义的片段：字段集合不可知，按动态处理而不是猜
                nodes.push(Node {
                    name: "__dynamic__".to_string(),
                    dynamic: true,
                    ..Default::default()
                });
            }
            continue;
        }
        match b[i] {
            b'}' => return Some((nodes, i + 1)),
            b'$' => {
                // 选层内插值：整层停降
                nodes.push(Node {
                    name: "__dynamic__".to_string(),
                    dynamic: true,
                    ..Default::default()
                });
                let mut depth = 0i32;
                while i < b.len() {
                    match b[i] {
                        b'{' => depth += 1,
                        b'}' => {
                            depth -= 1;
                            if depth == 0 {
                                i += 1;
                                break;
                            }
                        }
                        _ => {}
                    }
                    i += 1;
                }
                continue;
            }
            _ => {}
        }

        let mut node = Node::default();
        // 第一个名字
        let s0 = i;
        while i < b.len() && (b[i] as char).is_alphanumeric() || b.get(i) == Some(&b'_') {
            i += 1;
        }
        let mut name = String::from_utf8_lossy(&b[s0..i]).to_string();
        // `a:b` 别名
        let save = i;
        while i < b.len() && (b[i] as char).is_whitespace() {
            i += 1;
        }
        if i < b.len() && b[i] == b':' {
            i += 1;
            while i < b.len() && (b[i] as char).is_whitespace() {
                i += 1;
            }
            let s1 = i;
            while i < b.len() && ((b[i] as char).is_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            node.alias = Some(name);
            name = String::from_utf8_lossy(&b[s1..i]).to_string();
        } else {
            i = save;
        }
        node.name = name;
        if node.name.is_empty() {
            return None;
        }

        while i < b.len() && (b[i] as char).is_whitespace() {
            i += 1;
        }
        // 参数表（可能含 `"""` 与 `${}`）
        if i < b.len() && b[i] == b'(' {
            let mut depth = 0i32;
            while i < b.len() {
                match b[i] {
                    b'(' => depth += 1,
                    b')' => {
                        depth -= 1;
                        if depth == 0 {
                            i += 1;
                            break;
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
        }
        while i < b.len() && (b[i] as char).is_whitespace() {
            i += 1;
        }
        // 指令
        while i < b.len() && b[i] == b'@' {
            i += 1;
            while i < b.len() && ((b[i] as char).is_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            while i < b.len() && (b[i] as char).is_whitespace() {
                i += 1;
            }
            if i < b.len() && b[i] == b'(' {
                let mut depth = 0i32;
                while i < b.len() {
                    match b[i] {
                        b'(' => depth += 1,
                        b')' => {
                            depth -= 1;
                            if depth == 0 {
                                i += 1;
                                break;
                            }
                        }
                        _ => {}
                    }
                    i += 1;
                }
            }
            while i < b.len() && (b[i] as char).is_whitespace() {
                i += 1;
            }
        }
        if i < b.len() && b[i] == b'{' {
            let (sub, next) = parse_set(b, i, frags, depth + 1)?;
            node.sub = sub;
            i = next;
        }
        nodes.push(node);
    }
}

/// 按 SDL 展开一层选择集。
pub fn expand(
    schema: &Schema,
    op_root: &str,
    nodes: &[Node],
    depth: usize,
    budget: &mut usize,
) -> (Vec<(String, String, bool)>, Vec<String>, bool) {
    let mut fields = Vec::new();
    let mut unresolved = Vec::new();
    let mut dynamic = false;

    for n in nodes {
        if n.dynamic || n.name == "__dynamic__" || n.name == "__DYN__" {
            dynamic = true;
            continue;
        }
        let Some(r) = schema.field(op_root, &n.name) else {
            // 结构漂移：语料选了 SDL 里没有的字段（多发生在 Facet 这类键袋对象上）
            unresolved.push(format!("missing_field {op_root}.{}", n.name));
            continue;
        };
        if *budget == 0 {
            unresolved.push(format!("budget_exhausted AT {op_root}.{}", n.name));
            break;
        }
        *budget -= 1;
        let (ts, d) = ts_of_ref(schema, r, &n.sub, depth, budget, &mut unresolved);
        dynamic |= d;
        fields.push((
            n.alias.clone().unwrap_or_else(|| n.name.clone()),
            ts,
            r.nullable(),
        ));
    }
    (fields, unresolved, dynamic)
}

fn ts_of_ref(
    schema: &Schema,
    r: &schema::TypeRef,
    sub: &[Node],
    depth: usize,
    budget: &mut usize,
    unresolved: &mut Vec<String>,
) -> (String, bool) {
    // 列表：逐层剥壳，元素走同一套规则
    if let Some(el) = &r.elem {
        let (inner, d) = ts_of_ref(schema, el, sub, depth, budget, unresolved);
        return (format!("Array<{inner}>"), d);
    }
    let name = r.base.as_str();
    let single = |t: String| t;

    match schema.kind_of(name) {
        Some(schema::Kind::Scalar) | None => {
            if let Some(p) = schema::scalar_ts(name) {
                (single(p.to_string()), false)
            } else if schema.types.contains_key(name) {
                (single(name.to_string()), false)
            } else {
                unresolved.push(format!("unknown_scalar {name}"));
                (single("any".to_string()), false)
            }
        }
        Some(schema::Kind::Enum) => {
            let vals = schema
                .types
                .get(name)
                .map(|t| t.values.clone())
                .unwrap_or_default();
            let ts = if !vals.is_empty() && vals.len() <= 12 {
                vals.iter()
                    .map(|v| format!("\"{v}\""))
                    .collect::<Vec<_>>()
                    .join(" | ")
            } else {
                "string".to_string()
            };
            (single(ts), false)
        }
        Some(schema::Kind::Object) | Some(schema::Kind::Interface) => {
            if sub.is_empty() || depth >= 8 {
                return (single("Record<string, any>".to_string()), false);
            }
            let (fields, un, d) = expand(schema, name, sub, depth + 1, budget);
            unresolved.extend(un);
            let body = fields
                .iter()
                .map(|(n, t, nl)| format!("{}{}: {}", n, if *nl { "?" } else { "" }, t))
                .collect::<Vec<_>>()
                .join("; ");
            (single(format!("{{ {body} }}")), d)
        }
        Some(schema::Kind::Input) | Some(schema::Kind::Union) => {
            // input 只出现在变量侧（不进响应）；union 要按 `__typename` 判别才成立。
            // 两者都不做结构投影，显式给"任意对象"，不落进兜底分支。
            (single("Record<string, any>".to_string()), false)
        }
    }
}

/// `routes/91.js` → `Route91`，用于 ShapeId 前缀（owner）。
fn pascal_stem(rel: &str) -> String {
    let stem = std::path::Path::new(rel)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "anon".to_string());
    let mut out = String::new();
    let mut up = true;
    for c in stem.chars() {
        if c.is_ascii_alphanumeric() {
            if up {
                out.extend(c.to_uppercase());
                up = false;
            } else {
                out.push(c);
            }
        } else {
            up = true;
        }
    }
    if out.is_empty() {
        "Anon".to_string()
    } else {
        out
    }
}

/// 一个调用点 → 一张形状（根变量拿到的载荷字段）；第二个返回值是展开消耗的字段预算。
pub fn shape_of(schema: &Schema, site: &CallSite) -> Option<(Shape, usize)> {
    let (text, dyn_hint) = strip_template(&site.query);
    let (op, nodes) = parse_query(&text)?;

    let root_type = match op.as_str() {
        "mutation" => &schema.mutation_root,
        _ => &schema.query_root,
    };
    let first = nodes.first()?;

    let r = schema.field(root_type, &first.name)?;
    let payload_ty = r.base_name().to_string();
    let mut budget = 400usize;
    let start_budget = budget;
    let mut unresolved = Vec::new();

    // 形状 = 根变量拿到的整个对象：`{ q: Array<{...}> }`（别名保留）
    let (fields, dyn_flag) = if schema.is_object_like(&payload_ty) && !first.sub.is_empty() {
        let (fields, un, d) = expand(
            schema,
            root_type,
            std::slice::from_ref(first),
            0,
            &mut budget,
        );
        unresolved.extend(un);
        (fields, d)
    } else if first.sub.is_empty() {
        let (ts, d) = ts_of_ref(schema, r, &[], 0, &mut budget, &mut unresolved);
        (
            vec![(
                first.alias.clone().unwrap_or_else(|| first.name.clone()),
                ts,
                r.nullable(),
            )],
            d,
        )
    } else {
        // 标量但写了选择集（SDL 与查询不一致）：照实记为未解析
        unresolved.push(format!("{payload_ty} 是标量但查询带选择集"));
        (Vec::new(), false)
    };

    let id = format!(
        "{}_{}_L{}",
        pascal_stem(&site.file),
        site.root_var.clone().unwrap_or_else(|| "anon".to_string()),
        site.line
    );
    Some((
        Shape {
            id,
            list: false,
            fields,
            unresolved,
            dynamic: dyn_flag || dyn_hint,
        },
        start_budget - budget,
    ))
}

/// 一个调用点 → 一张形状（根变量拿到的载荷字段）。
pub fn project_call(schema: &Schema, site: &CallSite, shapes: &mut ProjectionReport) {
    let Some((sh, fields_used)) = shape_of(schema, site) else {
        shapes.unresolved_samples.push(format!(
            "L{}:{} parse_query 失败或根字段不在 SDL",
            site.line,
            site.root_var.as_deref().unwrap_or("?")
        ));
        return;
    };
    shapes.parsed += 1;
    let unresolved = sh.unresolved.clone();
    let dynamic = sh.dynamic;
    if dynamic {
        shapes.dynamic += 1;
    }
    shapes.shapes += 1;
    shapes.fields += fields_used;
    shapes.unresolved += unresolved.len();
    shapes.missing_fields += unresolved
        .iter()
        .filter(|u| u.starts_with("missing_field "))
        .count();
    for u in &unresolved {
        if shapes.unresolved_samples.len() < 40 {
            shapes
                .unresolved_samples
                .push(format!("{}:{} {u}", site.file, site.line));
        }
    }
    if shapes.samples.len() < 12 {
        shapes.samples.push(sh);
    }
}
