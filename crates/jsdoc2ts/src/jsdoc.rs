//! L0：JSDoc 证据提取。按字节扫注释块，不做正则回溯，也不依赖 AST 注释表。

use crate::ty::{self, parse_jsdoc, Ty};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Default)]
pub struct ParamDoc {
    pub name: String,
    pub ty: Ty,
    pub typed: bool,
    pub optional: bool,
    pub default: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct JsDoc {
    /// 注释块起始偏移
    pub start: u32,
    /// 注释块结束偏移（`*/` 之后）
    pub end: u32,
    pub function_name: Option<String>,
    pub params: Vec<ParamDoc>,
    pub returns: Option<Ty>,
    pub returns_typed: bool,
    pub throws: Vec<String>,
    /// `@template T` / `@template T, U` 声明的类型参数（R60′）
    pub type_params: Vec<String>,
    pub typedefs: BTreeMap<String, Ty>,
    /// `@type {T}`：标在变量声明上（`/** @type {X} */ const a = ...`），不跟 `@typedef` 混用
    pub var_type: Option<Ty>,
}

impl JsDoc {
    pub fn param(&self, name: &str) -> Option<&ParamDoc> {
        self.params.iter().find(|p| p.name == name)
    }
}

/// 扫源文件里所有 `/** ... */` 块并解析。
pub fn scan(src: &str) -> Vec<JsDoc> {
    let bytes = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i + 3 < bytes.len() {
        if &bytes[i..i + 3] == b"/**" && bytes.get(i + 3) != Some(&b'/') {
            let start = i;
            let mut j = i + 3;
            while j + 1 < bytes.len() && !(bytes[j] == b'*' && bytes[j + 1] == b'/') {
                j += 1;
            }
            let end = (j + 2).min(bytes.len());
            let body = &src[start..end];
            out.push(parse_block(body, start as u32, end as u32));
            i = end;
        } else {
            i += 1;
        }
    }
    out
}

fn clean_line(line: &str) -> &str {
    let l = line.trim();
    let l = l.strip_prefix("/**").unwrap_or(l);
    let l = l.strip_suffix("*/").unwrap_or(l);
    let l = l.strip_prefix('*').unwrap_or(l);
    l.trim()
}

fn parse_block(body: &str, start: u32, end: u32) -> JsDoc {
    let mut doc = JsDoc {
        start,
        end,
        ..Default::default()
    };
    let mut pending_typedef: Option<String> = None;
    // `@callback name` 后跟 `@param`/`@return`：这不是被说明函数的形参，而是回调自身的签名，
    // 必须收进 typedef，否则 `{scriptCallback}` 会被当成未声明的命名类型。
    let mut pending_callback: Option<(String, Vec<Ty>, Ty)> = None;

    for raw in body.lines() {
        let line = clean_line(raw);
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("@callback") {
            let name = rest
                .split_whitespace()
                .find(|w| !w.starts_with('{'))
                .unwrap_or("")
                .to_string();
            if !name.is_empty() && ty::is_type_ident(&name) {
                pending_callback = Some((name.clone(), Vec::new(), Ty::Unknown));
                doc.typedefs.insert(name, Ty::Unknown);
            }
        } else if let Some(rest) = line.strip_prefix("@param") {
            let (ty, typed, name, optional, default) = parse_param_tag(rest);
            if let Some((_, args, _)) = pending_callback.as_mut() {
                if typed {
                    args.push(ty);
                }
            } else if !name.is_empty() {
                doc.params.push(ParamDoc {
                    name,
                    ty,
                    typed,
                    optional,
                    default,
                });
            }
        } else if let Some(rest) = line
            .strip_prefix("@returns")
            .or_else(|| line.strip_prefix("@return"))
        {
            let (ty, typed) = parse_type_head(rest);
            if let Some((_, _, ret)) = pending_callback.as_mut() {
                if typed {
                    *ret = ty;
                }
            } else {
                doc.returns = Some(ty);
                doc.returns_typed = typed;
            }
        } else if let Some(rest) = line
            .strip_prefix("@throws")
            .or_else(|| line.strip_prefix("@throw"))
        {
            let (ty, typed) = parse_type_head(rest);
            doc.throws.push(if typed {
                ty.render()
            } else {
                rest.trim().to_string()
            });
        } else if let Some(rest) = line.strip_prefix("@template") {
            // `@template T` / `@template T,U` / `@template {Object} T`
            let names = match rest.find('}') {
                Some(i) => &rest[i + 1..],
                None => rest,
            };
            for n in names.split(',') {
                let n = n.trim();
                if !n.is_empty() && ty::is_type_ident(n) && !doc.type_params.iter().any(|x| x == n)
                {
                    doc.type_params.push(n.to_string());
                }
            }
        } else if let Some(rest) = line.strip_prefix("@typedef") {
            let (ty, _) = parse_type_head(rest);
            let name = rest
                .split_whitespace()
                .find(|w| !w.starts_with('{'))
                .unwrap_or("")
                .to_string();
            if !name.is_empty() {
                doc.typedefs.insert(name.clone(), ty);
                pending_typedef = Some(name);
            }
        } else if let Some(rest) = line.strip_prefix("@type") {
            // 顺序上必须排在 `@typedef` 之后：`@typedef ...` 也以 `@type` 开头，
            // 让 `@type` 先匹配的话，`else if` 链就再也不会走到 typedef 分支。
            // `@typedef X` 后面那份 `@type {object}` 是本块已解析出 typedef 时的底类型声明，
            // 不当变量的 `@type`。
            // `{any}` 也要认：`parse_type_head` 对 any 的 typed 标志是 false（它表示"没写类型"），
            // 但 `/** @type {any} */` 是作者显式要求的宽松，不能当没写。
            if doc.typedefs.is_empty() && doc.var_type.is_none() {
                let (raw, _) = take_type_prefix(rest);
                if !raw.is_empty() {
                    let (ty, _) = parse_type_head(rest);
                    doc.var_type = Some(ty);
                }
            }
        } else if let Some(rest) = line
            .strip_prefix("@property")
            .or_else(|| line.strip_prefix("@prop"))
        {
            if let Some(td) = &pending_typedef {
                let (ty, _typed, mut name, mut optional, _default) = parse_param_tag(rest);
                // `@property {string|undefined} x` 是"字段可能缺席"：语料里这是主要写法，
                // 必须发成可选属性 `x?: string`，否则每个只构造部分字段的调用点都报 TS2740。
                if !optional {
                    // `take_type_prefix` 会连花括号一起返回，先剥掉再按 `|` 切联合臂。
                    let (raw_ty, _) = take_type_prefix(rest);
                    let norm = raw_ty.trim().trim_matches(|c| c == '{' || c == '}');
                    if norm
                        .split('|')
                        .any(|a| a.trim().eq_ignore_ascii_case("undefined"))
                    {
                        optional = true;
                    }
                }
                if optional {
                    name = format!("[{name}]");
                }
                if !name.is_empty() {
                    if let Some(Ty::AnyObj) | Some(Ty::Unknown) = doc.typedefs.get(td) {
                        doc.typedefs
                            .insert(td.clone(), Ty::Obj(vec![(name.clone(), ty)]));
                    } else if let Some(Ty::Obj(fields)) = doc.typedefs.get_mut(td) {
                        fields.push((name, ty));
                    }
                }
            }
        } else if let Some(rest) = line
            .strip_prefix("@function")
            .or_else(|| line.strip_prefix("@func"))
        {
            doc.function_name = rest.split_whitespace().next().map(|s| s.to_string());
            if let Some(n) = &doc.function_name {
                if n.chars().all(|c| c.is_ascii_digit()) {
                    doc.function_name = None;
                }
            }
        } else if line.starts_with('@') {
            // 其余标签（@description/@example/@author…）不参与定型
        }
    }
    if let Some((name, args, ret)) = pending_callback {
        doc.typedefs.insert(name, Ty::Fn(args, Box::new(ret)));
    }
    doc
}

/// `{type} name` / `name` / `{type} [name=default]`
fn parse_param_tag(rest: &str) -> (Ty, bool, String, bool, Option<String>) {
    let (raw_ty, tail) = take_type_prefix(rest);
    let typed = !raw_ty.is_empty();
    let ty = if typed {
        parse_jsdoc(&raw_ty)
    } else {
        Ty::Unknown
    };
    let typed = typed && !ty.is_unknown();
    let mut name_raw = tail.split_whitespace().next().unwrap_or("").to_string();
    let mut optional = false;
    let mut default = None;
    if name_raw.starts_with('[') {
        optional = true;
        let inner = name_raw
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_string();
        match inner.split_once('=') {
            Some((n, d)) => {
                name_raw = n.trim().to_string();
                default = Some(d.trim().to_string());
            }
            None => name_raw = inner.trim().to_string(),
        }
    }
    let name = name_raw.trim_end_matches('?').to_string();
    (ty, typed, name, optional, default)
}

/// 取出 `{...}` 里的类型文本，并把紧跟其后的 `|null` / `|undefined` / `[]` 并进类型。
fn take_type_prefix(rest: &str) -> (String, &str) {
    let t = rest.trim();
    if !t.starts_with('{') {
        return (String::new(), t);
    }
    let mut depth = 0i32;
    let mut end = 0usize;
    for (i, c) in t.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    end = i + 1;
                    break;
                }
            }
            _ => {}
        }
    }
    if end == 0 {
        return (String::new(), t);
    }
    let mut ty = t[1..end - 1].to_string();
    let mut tail = &t[end..];
    loop {
        let tt = tail.trim_start();
        if let Some(rest) = tt.strip_prefix('|') {
            let seg_end = rest
                .find(|c: char| c.is_whitespace() || c == '{')
                .unwrap_or(rest.len());
            ty.push('|');
            ty.push_str(&rest[..seg_end]);
            tail = &rest[seg_end..];
        } else if let Some(rest) = tt.strip_prefix("[]") {
            ty.push_str("[]");
            tail = rest;
        } else {
            tail = tt;
            break;
        }
    }
    (ty, tail)
}

fn parse_type_head(rest: &str) -> (Ty, bool) {
    let (raw, _) = take_type_prefix(rest);
    if raw.is_empty() {
        return (Ty::Unknown, false);
    }
    let ty = parse_jsdoc(&raw);
    let typed = !ty.is_unknown();
    (ty, typed)
}

/// 取距离 `offset` 最近、且紧邻（中间只有空白/换行）的 JSDoc 块。
pub fn nearest_before(docs: &[JsDoc], src: &str, offset: u32) -> Option<usize> {
    let mut best: Option<usize> = None;
    for (i, d) in docs.iter().enumerate() {
        if d.end <= offset {
            best = match best {
                Some(b) if docs[b].end > d.end => Some(b),
                _ => Some(i),
            };
        }
    }
    let i = best?;
    let gap = &src[docs[i].end as usize..(offset as usize).min(src.len())];
    // 允许中间有 export/async 之类的关键字，但栈溢出式长间隔不算（>200B 视为不相关）
    if gap.trim_end().len() > 200 {
        return None;
    }
    Some(i)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_tag_declares_type_params() {
        let src =
            "/**\n * @template T\n * @param {T} obj\n * @returns {T}\n */\nfunction f(obj) {}\n";
        let docs = scan(src);
        assert_eq!(docs[0].type_params, vec!["T".to_string()]);
    }

    #[test]
    fn template_tag_supports_multiple_and_constraint() {
        let src = "/**\n * @template T, U\n * @template {Object} V\n */\nfunction f(a, b, c) {}\n";
        let docs = scan(src);
        assert_eq!(
            docs[0].type_params,
            vec!["T".to_string(), "U".to_string(), "V".to_string()]
        );
        // 没有 @template 的块不能凭空多出参数
        let none = scan("/**\n * @param {string} a\n */\nfunction g(a) {}\n");
        assert!(none[0].type_params.is_empty());
    }
}
