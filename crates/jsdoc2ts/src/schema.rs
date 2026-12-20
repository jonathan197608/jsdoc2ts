//! L4 前半：`schema.graphql` SDL 解析（够用就好，不做完整 GraphQL 实现）。
//!
//! 只保留投影需要的三件事：类型名 → 种类、对象/接口的字段 → 类型引用、枚举取值。
//! 字段参数、指令、注释、块字符串一律丢弃。

use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Object,
    Interface,
    Input,
    Enum,
    Scalar,
    Union,
}

/// 类型引用，支持任意层嵌套列表：`[[String!]]!` = 列表(列表(String!))非空。
#[derive(Debug, Clone, PartialEq)]
pub struct TypeRef {
    /// 标量/对象/枚举名；列表节点为空
    pub base: String,
    /// `Some` 表示这是列表，元素类型在里层
    pub elem: Option<Box<TypeRef>>,
    /// 本层非空（`T!` / `[T]!`）
    pub nn: bool,
}

impl TypeRef {
    pub fn nullable(&self) -> bool {
        !self.nn
    }

    pub fn is_list(&self) -> bool {
        self.elem.is_some()
    }

    /// 剥掉所有列表层后剩下的类型名（`[[Facet!]!]!` → `Facet`）。
    pub fn base_name(&self) -> &str {
        match &self.elem {
            Some(e) => e.base_name(),
            None => &self.base,
        }
    }

    pub fn render(&self) -> String {
        let inner = match &self.elem {
            Some(e) => format!("[{}]", e.render()),
            None => self.base.clone(),
        };
        if self.nn {
            format!("{inner}!")
        } else {
            inner
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct TypeDef {
    pub kind: Option<Kind>,
    /// 字段名 → 类型引用（Object / Interface / Input）
    pub fields: BTreeMap<String, TypeRef>,
    /// 字段顺序（渲染时按 SDL 顺序更像人写的）
    pub order: Vec<String>,
    pub values: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Schema {
    pub query_root: String,
    pub mutation_root: String,
    pub types: BTreeMap<String, TypeDef>,
}

impl Schema {
    pub fn kind_of(&self, name: &str) -> Option<Kind> {
        self.types.get(name).and_then(|t| t.kind)
    }

    pub fn field(&self, ty: &str, field: &str) -> Option<&TypeRef> {
        self.types.get(ty).and_then(|t| t.fields.get(field))
    }

    pub fn is_object_like(&self, name: &str) -> bool {
        matches!(
            self.kind_of(name),
            Some(Kind::Object) | Some(Kind::Interface)
        )
    }
}

/// 去掉注释与块字符串，保留行结构。全程按字节搬，避免切坏 UTF-8（语料里有中文）。
fn strip_noise(src: &str) -> String {
    let bytes = src.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    let mut in_block = false;
    while i < bytes.len() {
        if !in_block && bytes[i..].starts_with(b"\"\"\"") {
            in_block = true;
            i += 3;
            continue;
        }
        if in_block {
            if bytes[i..].starts_with(b"\"\"\"") {
                in_block = false;
                i += 3;
                out.push(b'"');
                out.push(b'"');
                continue;
            }
            // 块字符串里的内容整段丢弃（含换行，保持行数不变）
            if bytes[i] == b'\n' {
                out.push(b'\n');
            }
            i += 1;
            continue;
        }
        if bytes[i] == b'#' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn parse(src: &str) -> Schema {
    let clean = strip_noise(src);
    let mut schema = Schema {
        query_root: "QueryRoot".to_string(),
        mutation_root: "MutationRoot".to_string(),
        types: BTreeMap::new(),
    };

    let mut cur: Option<(String, Kind, i32)> = None;
    for raw in clean.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }

        if let Some((name, kind, depth)) = cur.clone() {
            if line.starts_with('}') {
                cur = if depth > 0 {
                    Some((name, kind, depth - 1))
                } else {
                    None
                };
                continue;
            }
            match kind {
                Kind::Enum => {
                    let v = line.split_whitespace().next().unwrap_or("");
                    if !v.is_empty() && !v.starts_with('@') {
                        if let Some(t) = schema.types.get_mut(&name) {
                            t.values.push(v.to_string());
                        }
                    }
                }
                _ => {
                    let mut d = depth;
                    if let Some(f) = parse_field(line) {
                        if let Some(t) = schema.types.get_mut(&name) {
                            if !t.fields.contains_key(&f.0) {
                                t.order.push(f.0.clone());
                            }
                            t.fields.insert(f.0, f.1);
                        }
                    }
                    if line.ends_with('{') {
                        d += 1;
                    }
                    cur = Some((name, kind, d));
                }
            }
            continue;
        }

        // 顶层声明
        let head = line.split_whitespace().next().unwrap_or("");
        match head {
            "extend" => {
                let rest = line.trim_start_matches("extend").trim();
                let mut it = rest.split_whitespace();
                let kw = it.next().unwrap_or("");
                let name = it.next().unwrap_or("").trim_end_matches('{');
                if let Some(kind) = kind_of_kw(kw) {
                    schema.types.entry(name.to_string()).or_default().kind = Some(kind);
                    if line.ends_with('{') {
                        cur = Some((name.to_string(), kind, 0));
                    }
                }
            }
            "type" | "interface" | "input" | "enum" | "union" | "scalar" => {
                let rest = line[head.len()..].trim_start();
                let name = rest
                    .split(|c: char| c.is_whitespace() || c == '{' || c == '=')
                    .next()
                    .unwrap_or("")
                    .to_string();
                if name.is_empty() {
                    continue;
                }
                let kind = kind_of_kw(head).unwrap();
                schema.types.entry(name.clone()).or_default().kind = Some(kind);
                // 一行式声明：`type X { a: String b: Int }` / `enum E { A B }`
                if let (Some(ob), Some(cb)) = (line.find('{'), line.rfind('}')) {
                    if cb > ob {
                        fill_inline(&mut schema, &name, kind, &line[ob + 1..cb]);
                        continue;
                    }
                }
                if line.ends_with('{') {
                    cur = Some((name, kind, 0));
                }
            }
            "schema" if line.ends_with('{') => {
                cur = Some((String::new(), Kind::Object, 0));
            }
            _ => {}
        }
    }

    // schema { query: X mutation: Y } 体：用一次轻量扫描补
    for (k, v) in scan_schema_block(&clean) {
        match k.as_str() {
            "query" => schema.query_root = v,
            "mutation" => schema.mutation_root = v,
            _ => {}
        }
    }
    schema
}

fn scan_schema_block(src: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut in_schema = false;
    for raw in src.lines() {
        let line = raw.trim();
        if line.starts_with("schema") && line.ends_with('{') {
            in_schema = true;
            continue;
        }
        if in_schema {
            if line.starts_with('}') {
                in_schema = false;
                continue;
            }
            if let Some((k, v)) = line.split_once(':') {
                out.push((k.trim().to_string(), v.trim().to_string()));
            }
        }
    }
    out
}

/// 一行式类型体：`type X { a: String b: Int }` 的 `{ ... }` 内部。
fn fill_inline(schema: &mut Schema, name: &str, kind: Kind, body: &str) {
    match kind {
        Kind::Enum => {
            let vals: Vec<String> = body
                .split_whitespace()
                .filter(|v| !v.starts_with('@'))
                .map(|v| v.to_string())
                .collect();
            if let Some(t) = schema.types.get_mut(name) {
                t.values.extend(vals);
            }
        }
        _ => {
            for raw in split_fields(body) {
                if let Some((fname, tref)) = parse_field(&raw) {
                    let t = schema.types.entry(name.to_string()).or_default();
                    if !t.fields.contains_key(&fname) {
                        t.order.push(fname.clone());
                    }
                    t.fields.insert(fname, tref);
                }
            }
        }
    }
}

/// 把一行里的多个字段拆开：字段名[参数]: 类型 [@指令]，字段之间只靠空白分隔。
fn split_fields(body: &str) -> Vec<String> {
    let b = body.as_bytes();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < b.len() {
        while i < b.len() && ((b[i] as char).is_whitespace() || b[i] == b',') {
            i += 1;
        }
        if i >= b.len() {
            break;
        }
        let start = i;
        let mut depth = 0i32;
        let mut seen_colon = false;
        let mut type_seen = false;
        while i < b.len() {
            let c = b[i] as char;
            match c {
                '(' => {
                    depth += 1;
                    i += 1;
                }
                ')' => {
                    depth -= 1;
                    i += 1;
                }
                ':' if depth == 0 && !seen_colon => {
                    seen_colon = true;
                    i += 1;
                }
                // 类型后面继续写 `@指令` 或换字段
                '@' if depth == 0 && type_seen => break,
                c if c.is_whitespace() && depth == 0 => {
                    // `name: Type` 冒号后、类型前的空白不算字段结束
                    if type_seen {
                        break;
                    }
                    i += 1;
                }
                _ => {
                    if seen_colon {
                        type_seen = true;
                    }
                    i += 1;
                }
            }
        }
        let chunk = body[start..i].trim().to_string();
        if !chunk.is_empty() {
            out.push(chunk);
        }
        // 跳过紧跟的指令（`@deprecated(reason: "...")`），它们不参与投影
        while i < b.len() && (b[i] as char).is_whitespace() {
            i += 1;
        }
        while i < b.len() && b[i] == b'@' {
            i += 1;
            while i < b.len() && ((b[i] as char).is_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            if i < b.len() && b[i] == b'(' {
                let mut d = 0i32;
                while i < b.len() {
                    match b[i] {
                        b'(' => d += 1,
                        b')' => {
                            d -= 1;
                            if d == 0 {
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
    }
    out
}

fn kind_of_kw(kw: &str) -> Option<Kind> {
    Some(match kw {
        "type" => Kind::Object,
        "interface" => Kind::Interface,
        "input" => Kind::Input,
        "enum" => Kind::Enum,
        "scalar" => Kind::Scalar,
        "union" => Kind::Union,
        _ => return None,
    })
}

/// `name(args): Ty! @dir` → (name, TypeRef)；参数与指令丢掉。
fn parse_field(line: &str) -> Option<(String, TypeRef)> {
    let mut s = line;
    if s.starts_with('@') {
        return None;
    }
    // 字段名
    let name_end = s
        .find(|c: char| c.is_whitespace() || c == '(' || c == ':')
        .unwrap_or(s.len());
    let name = s[..name_end].to_string();
    if name.is_empty() {
        return None;
    }
    s = &s[name_end..];

    // 跳过参数表（可能跨行，但本 schema 里都在一行）
    let s = s.trim_start();
    let s = if s.starts_with('(') {
        let mut depth = 0i32;
        let mut idx = 0usize;
        for (i, c) in s.char_indices() {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        idx = i + 1;
                        break;
                    }
                }
                _ => {}
            }
        }
        if idx == 0 {
            return None;
        }
        &s[idx..]
    } else {
        s
    };

    let s = s.trim_start().strip_prefix(':')?.trim();
    let type_str = s.split('@').next().unwrap_or("").trim();
    if type_str.is_empty() {
        return None;
    }
    Some((name, parse_type_ref(type_str)))
}

fn parse_type_ref(s: &str) -> TypeRef {
    let t = s.trim();
    let (inner, nn) = match t.strip_suffix('!') {
        Some(x) => (x.trim(), true),
        None => (t, false),
    };
    if inner.starts_with('[') && inner.ends_with(']') {
        let body = &inner[1..inner.len() - 1];
        TypeRef {
            base: String::new(),
            elem: Some(Box::new(parse_type_ref(body))),
            nn,
        }
    } else {
        TypeRef {
            base: inner.trim_end_matches('!').trim().to_string(),
            elem: None,
            nn,
        }
    }
}

/// GraphQL 标量 → Ty 渲染用的 TS 基元；非内置返回 None。
pub fn scalar_ts(name: &str) -> Option<&'static str> {
    Some(match name {
        "String" | "ID" => "string",
        "Int" | "Float" => "number",
        "Boolean" => "boolean",
        "Map" | "JSONObject" => "Record<string, any>",
        _ => return None,
    })
}
