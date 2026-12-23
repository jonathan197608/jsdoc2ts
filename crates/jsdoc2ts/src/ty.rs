//! 类型格 Ty（规则书 §4）与 JSDoc 类型表达式解析/渲染/join。

use std::fmt;

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Ty {
    /// ⊥
    #[default]
    Unknown,
    Str,
    Num,
    Bool,
    Null,
    Undefined,
    Array(Box<Ty>),
    /// 只表可空
    Opt(Box<Ty>),
    /// 就地内联的结构（R20′：不派生名字）
    Obj(Vec<(String, Ty)>),
    /// `Partial<{...}>`：函数体里既有全形状 return 又有空字面量 `return {}` 早退时，
    /// 唯一自洽的发射形态（否则工具会拿"全字段必填"去驳自己另一条分支的证据）。
    Partial(Box<Ty>),
    /// "某个对象"
    AnyObj,
    Rec(Box<Ty>),
    Fn(Vec<Ty>, Box<Ty>),
    Union(Vec<Ty>),
    Poly(Vec<Ty>),
    /// JSDoc 里出现的具名类型（`Route`、`BizErr`），由 @typedef 或投影裁决
    Named(String),
    Conflict(String),
}

impl Ty {
    pub fn is_unknown(&self) -> bool {
        matches!(self, Ty::Unknown)
    }

    pub fn is_conflict(&self) -> bool {
        matches!(self, Ty::Conflict(_))
    }

    /// ⊥ 之外的都算"有类型"。Named 也算声明，但要不要当真由调用方决定。
    pub fn is_resolved(&self) -> bool {
        !self.is_unknown() && !self.is_conflict()
    }

    pub fn nullable(&self) -> bool {
        match self {
            Ty::Null | Ty::Undefined => true,
            Ty::Opt(_) => true,
            Ty::Partial(t) => t.nullable(),
            Ty::Union(xs) => xs.iter().any(|x| x.nullable()),
            _ => false,
        }
    }
}

/// `covers`（§4）：a 是否覆盖 b。
pub fn covers(a: &Ty, b: &Ty) -> bool {
    if a == b {
        return true;
    }
    match (a, b) {
        // ⊥ 不是反证
        (_, Ty::Unknown) => true,
        (Ty::AnyObj, Ty::Obj(_)) | (Ty::AnyObj, Ty::Array(_)) => true,
        (Ty::Array(t), Ty::Array(u)) if **t == Ty::Unknown => {
            let _ = u;
            true
        }
        (Ty::Opt(t), _) => covers(t, b) || matches!(b, Ty::Null | Ty::Undefined),
        (Ty::Partial(t), Ty::Obj(_)) => t.is_resolved(),
        (Ty::Union(xs), _) => xs.iter().any(|x| covers(x, b)),
        _ => false,
    }
}

/// join（§4 表）。冲突一律 `Conflict`，不猜。
pub fn join(a: &Ty, b: &Ty) -> Ty {
    if a == b {
        return a.clone();
    }
    match (a, b) {
        (Ty::Unknown, x) | (x, Ty::Unknown) => x.clone(),
        (Ty::Conflict(m), _) => Ty::Conflict(m.clone()),
        (_, Ty::Conflict(m)) => Ty::Conflict(m.clone()),

        // 可空：绝不双包
        (x, Ty::Null) | (Ty::Null, x) => opt_of(x),
        (x, Ty::Undefined) | (Ty::Undefined, x) => opt_of(x),
        (Ty::Opt(x), y) | (y, Ty::Opt(x)) => {
            if matches!(y, Ty::Null | Ty::Undefined) || covers(&Ty::Opt(x.clone()), y) {
                Ty::Opt(x.clone())
            } else {
                Ty::Opt(Box::new(join(x, y)))
            }
        }

        // R19′：Bool ⊔ payload = payload | false
        (Ty::Bool, p) | (p, Ty::Bool) if is_payload(p) => Ty::Union(vec![p.clone(), Ty::Bool]),

        // 具体侧优先于 AnyObj
        (Ty::AnyObj, Ty::Obj(f)) | (Ty::Obj(f), Ty::AnyObj) => Ty::Obj(f.clone()),
        (Ty::AnyObj, Ty::Array(t)) | (Ty::Array(t), Ty::AnyObj) => Ty::Array(t.clone()),

        // R20′：子集取富者，否则字段并
        //
        // `{}` 例外：空字面量是"这条分支什么都没给"的证据（`return {}` / `return [{}, {}]`
        // 早退），与有形状的分支 join 时不能把形状判成"必填"，否则工具拿自己的一条分支
        // 去否证另一条（TS2741/TS2739 一整族）。键改成可选 `[k]`。
        (Ty::Obj(x), Ty::Obj(y)) if x.is_empty() != y.is_empty() => {
            let keep = if x.is_empty() { y } else { x };
            let mut fields: Vec<(String, Ty)> = Vec::new();
            for (k, v) in keep {
                let bare = bare_key(k);
                match fields.iter_mut().find(|(fk, _)| bare_key(fk) == bare) {
                    Some((fk, fv)) => {
                        *fv = join(fv, v);
                        *fk = format!("[{bare}]");
                    }
                    None => fields.push((format!("[{bare}]"), v.clone())),
                }
            }
            Ty::Obj(fields)
        }
        (Ty::Obj(x), Ty::Obj(y)) => {
            let xs: std::collections::BTreeSet<&String> = x.iter().map(|(k, _)| k).collect();
            let ys: std::collections::BTreeSet<&String> = y.iter().map(|(k, _)| k).collect();
            if xs.is_subset(&ys) {
                Ty::Obj(y.clone())
            } else if ys.is_subset(&xs) {
                Ty::Obj(x.clone())
            } else {
                // 两条分支的键集互不为子集：各自独有的键在该分支上是缺席的，
                // 合并时必须标成可选 `[k]`，否则工具会拿自己的一条分支去否证另一条
                // （`return {data}` / `return {success, message}` → 全必填 → TS2739）。
                let mut merged: Vec<(String, Ty)> = x
                    .iter()
                    .map(|(k, v)| {
                        if ys.contains(k) {
                            (k.clone(), v.clone())
                        } else {
                            (format!("[{}]", bare_key(k)), v.clone())
                        }
                    })
                    .collect();
                for (k, v) in y {
                    let bare = bare_key(k);
                    let hit = merged.iter().position(|(mk, _)| bare_key(mk) == bare);
                    match hit {
                        Some(i) => {
                            let (mk, mv) = &mut merged[i];
                            *mv = join(mv, v);
                            if k.starts_with('[') {
                                *mk = format!("[{bare}]");
                            }
                        }
                        None => merged.push((format!("[{bare}]"), v.clone())),
                    }
                }
                Ty::Obj(merged)
            }
        }

        (Ty::Array(x), Ty::Array(y)) => Ty::Array(Box::new(join(x, y))),

        // Partial 只来自"早退空字面量"的函数返回，join 时保留 Partial 语义
        (Ty::Partial(x), y) | (y, Ty::Partial(x)) => Ty::Partial(Box::new(join(x, y))),

        (Ty::Union(xs), y) | (y, Ty::Union(xs)) => {
            if xs.iter().any(|x| covers(x, y)) {
                Ty::Union(xs.clone())
            } else if xs.iter().any(|x| covers(y, x)) {
                y.clone()
            } else {
                Ty::Conflict(format!("union 与 {} 互斥", y.render()))
            }
        }

        (x, y) => Ty::Conflict(format!("{} ⊔ {}", x.render(), y.render())),
    }
}

fn is_payload(t: &Ty) -> bool {
    matches!(
        t,
        Ty::Obj(_) | Ty::Array(_) | Ty::AnyObj | Ty::Str | Ty::Num | Ty::Rec(_) | Ty::Named(_)
    )
}

pub fn opt_of(t: &Ty) -> Ty {
    match t {
        Ty::Opt(inner) => Ty::Opt(inner.clone()),
        other => Ty::Opt(Box::new(other.clone())),
    }
}

/// 是否带空值臂（`null`/`undefined`/`Opt` 包装）。
pub fn has_nullish(t: &Ty) -> bool {
    match t {
        Ty::Null | Ty::Undefined | Ty::Opt(_) => true,
        Ty::Union(arms) => arms.iter().any(has_nullish),
        _ => false,
    }
}

/// 去掉顶层的空值臂（`Opt` 包装、`null`/`undefined` 联合成员）。
///
/// R62′ 用：可空性以代码证据为准，JSDoc 里的 `|null` 只是候选——先剥成非空形状，
/// 再由证据决定要不要把可空包回去。
pub fn strip_nullish(t: &Ty) -> Ty {
    match t {
        Ty::Null | Ty::Undefined => Ty::Unknown,
        Ty::Opt(inner) => strip_nullish(inner),
        Ty::Union(arms) => {
            let kept: Vec<Ty> = arms
                .iter()
                .filter(|a| !matches!(a, Ty::Null | Ty::Undefined))
                .map(strip_nullish)
                .collect();
            match kept.len() {
                0 => Ty::Unknown,
                1 => kept.into_iter().next().unwrap_or(Ty::Unknown),
                _ => Ty::Union(kept),
            }
        }
        other => other.clone(),
    }
}

/// R27′：联合分类。
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UnionClass {
    Single,
    Nullable,
    Discriminated,
    /// R19′ 哨兵族：`payload | boolean`（`return x || false`）就是"值或缺席"，
    /// 与 `T | null` 同价，不该按 incoherent 指控。
    Sentinel,
    Incoherent,
}

pub fn classify_union(arms: &[Ty]) -> UnionClass {
    if arms.len() <= 1 {
        return UnionClass::Single;
    }
    let non_nullish: Vec<&Ty> = arms
        .iter()
        .filter(|a| !matches!(a, Ty::Null | Ty::Undefined))
        .collect();
    if non_nullish.len() == 1 {
        return UnionClass::Nullable;
    }
    // 恰好一臂是 boolean 的二元联合 = R19′ 的值或缺席
    if non_nullish.len() == 2 && non_nullish.iter().any(|a| matches!(a, Ty::Bool)) {
        return UnionClass::Sentinel;
    }
    if non_nullish.iter().all(|a| matches!(a, Ty::Obj(_))) {
        const DISCRIMINATORS: &[&str] = &["kind", "type", "status", "code", "ok"];
        let objs: Vec<&Vec<(String, Ty)>> = non_nullish
            .iter()
            .filter_map(|a| match a {
                Ty::Obj(f) => Some(f),
                _ => None,
            })
            .collect();
        for d in DISCRIMINATORS {
            let tys: Vec<&Ty> = objs
                .iter()
                .filter_map(|f| f.iter().find(|(k, _)| k == d).map(|(_, t)| t))
                .collect();
            if tys.len() == objs.len() {
                let first = tys[0];
                if tys.iter().any(|t| *t != first) {
                    return UnionClass::Discriminated;
                }
            }
        }
    }
    UnionClass::Incoherent
}

impl Ty {
    pub fn render(&self) -> String {
        match self {
            Ty::Unknown => "any".to_string(),
            Ty::Str => "string".to_string(),
            Ty::Num => "number".to_string(),
            Ty::Bool => "boolean".to_string(),
            Ty::Null => "null".to_string(),
            Ty::Undefined => "undefined".to_string(),
            Ty::Array(t) => {
                let inner = t.render();
                if inner.contains(' ') && !inner.ends_with('>') && !inner.ends_with(']') {
                    format!("({inner})[]")
                } else {
                    format!("{inner}[]")
                }
            }
            Ty::Opt(t) => format!("{} | null", t.render()),
            Ty::Obj(fields) => {
                if fields.is_empty() {
                    // 空对象字面量 `{}` 在 TS 里几乎没什么能赋值进去（`{}` 只表示"非空"），
                    // 语料里的 `@param {Object}` / `@param {{}}` 本意是"任意键袋"，发成 Record 才对。
                    "Record<string, any>".to_string()
                } else {
                    let body: Vec<String> = fields
                        .iter()
                        .map(
                            |(k, v)| match k.strip_prefix('[').and_then(|x| x.strip_suffix(']')) {
                                // `[k]` = 可选属性（@typedef 与内联对象共用这套编码）
                                Some(inner) => format!("{}?: {}", render_key(inner), v.render()),
                                None => format!("{}: {}", render_key(k), v.render()),
                            },
                        )
                        .collect();
                    format!("{{ {} }}", body.join("; "))
                }
            }
            Ty::AnyObj => "Record<string, any>".to_string(),
            Ty::Partial(t) => format!("Partial<{}>", t.render()),
            Ty::Rec(t) => format!("Record<string, {}>", t.render()),
            Ty::Fn(args, ret) => {
                // 无参 + ⊥ 返回 = JSDoc 里的 `{Function}` / `{function}`，即"签名未知的可调用值"。
                // 不能发成 `() => any`：那等于断言"零参数"，任何传参调用都会 TS2345。
                if args.is_empty() && ret.is_unknown() {
                    return "(...args: any[]) => any".to_string();
                }
                // TS 里 `(NumberCard, string) => any` 会被读成"参数名叫 NumberCard"，
                // 于是报 TS7051「Parameter has a name but no type」。形参一律带占位名。
                let a: Vec<String> = args
                    .iter()
                    .enumerate()
                    .map(|(i, x)| format!("arg{i}: {}", x.render()))
                    .collect();
                format!("({}) => {}", a.join(", "), ret.render())
            }
            Ty::Union(xs) => {
                let mut parts: Vec<String> = Vec::new();
                for x in xs {
                    let r = x.render();
                    if !parts.contains(&r) {
                        parts.push(r);
                    }
                }
                parts.join(" | ")
            }
            Ty::Poly(xs) => {
                let parts: Vec<String> = xs.iter().map(|x| x.render()).collect();
                parts.join(" | ")
            }
            Ty::Named(n) => n.clone(),
            Ty::Conflict(m) => format!("/* conflict: {m} */ unknown"),
        }
    }
}

impl fmt::Display for Ty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.render())
    }
}

/// 解析 JSDoc 类型表达式：`{string}`、`{Array<Object>}`、`{Object|string}`、`{Promise<Route>}`。
pub fn parse_jsdoc(raw: &str) -> Ty {
    let s = raw.trim();
    if s.is_empty() {
        return Ty::Unknown;
    }
    // JSDoc 的类型界定花括号：只剥一层配对（`{{a: string}|null}` 必须保住内层结构，
    // 早先的 trim_matches 会把两侧花括号全部吃掉，把 `|null` 埋进对象字面量里）
    if let Some(inner) = strip_outer_brace(s) {
        return parse_jsdoc(inner);
    }
    // JSDoc 前缀可空写法 `{?T}` ≡ `{T|null}`（TS 的 JSDoc 解析同义）。只认长度 >1，
    // 单独的 `?` 是"任意类型"，留给下面的 match。
    if s.len() > 1 {
        if let Some(rest) = s.strip_prefix('?') {
            return Ty::Opt(Box::new(parse_jsdoc(rest)));
        }
    }
    // `string=` / `string?` 的 JSDoc 可选写法
    let s = s.trim_end_matches('=').trim_end_matches('?').trim();
    // JSDoc 旧式泛型 `Array.<T>` / `Object.<K,V>`
    let normalized;
    let s = if s.contains(".<") {
        normalized = s.replace(".<", "<");
        normalized.as_str()
    } else {
        s
    };

    // 顶层 `|` 必须先于剥壳：`{a: string}|null` 的 `|` 在括号外
    let arms = split_top(s, '|');
    if arms.len() > 1 {
        let mut out = Vec::new();
        for a in arms {
            out.push(parse_jsdoc(&a));
        }
        return normalize_union(out);
    }

    // 顶层交叉 `A & B`：JSDoc 没有交叉语法，但 TS 语义明确。R34 给形参打开键位后
    // 形参类型就是交叉（`Order & Record<string, any>`），实参只有断到交叉本身才满足，
    // 所以这里拆开逐段解析、按 TS 优先级（`&` 高于 `|`）在联合分支之后处理，再原样拼回
    let and_arms = split_top(s, '&');
    if and_arms.len() > 1 {
        let rendered: Vec<String> = and_arms.iter().map(|p| parse_jsdoc(p).render()).collect();
        return Ty::Named(rendered.join(" & "));
    }

    // 只剥一层配对的外层花括号/圆括号（`{{a: string, b?: number}}`）
    if let Some(inner) = strip_outer_brace(s) {
        return parse_jsdoc(inner);
    }
    if let Some(inner) = s.strip_prefix('(').and_then(|x| x.strip_suffix(')')) {
        return parse_jsdoc(inner);
    }
    // 残留的分号/逗号
    let s = s.trim_matches(|c: char| c == ',' || c == ';').trim();

    // 泛型
    if let Some((head, args)) = split_generic(s) {
        let inner: Vec<Ty> = split_top(args, ',')
            .iter()
            .map(|a| parse_jsdoc(a))
            .collect();
        return match head.as_str() {
            "Array" | "array" | "ReadonlyArray" => Ty::Array(Box::new(join_all(inner))),
            "Promise" | "Thenable" => join_all(inner),
            "Record" | "Object" | "Map" => {
                // 值位置是字符串字面量联合（`Record<string, 'a'|'b'>`）时原样保留：
                // 降级成 `string` 会丢掉键白名单，动态索引立刻回退成 TS7053
                let parts = split_top(args, ',');
                let key = parts.first().map(|s| s.trim()).unwrap_or("string");
                let val = parts.get(1).map(|s| s.trim()).unwrap_or("");
                if !val.is_empty() && (val.contains('\'') || val.contains('"')) {
                    Ty::Named(format!(
                        "Record<{}, {}>",
                        if key.is_empty() { "string" } else { key },
                        val
                    ))
                } else {
                    Ty::Rec(Box::new(inner.get(1).cloned().unwrap_or(Ty::Unknown)))
                }
            }
            // `Set` 不是数组：发成 `T[]` 会丢 `.size`/`.add`/`.has`（TS2339），
            // 也把 `new Set(...)` 的返回值按数组对待。真类型比"像数组"更诚实。
            "Set" | "ReadonlySet" => Ty::Named(format!("Set<{}>", join_all(inner).render())),
            _ => Ty::Named(s.to_string()),
        };
    }

    // 数组后缀
    if let Some(base) = s.strip_suffix("[]") {
        return Ty::Array(Box::new(parse_jsdoc(base)));
    }

    // JSDoc 的数组前缀简写 `[T]`（`[{a: string}]`、`[string]`）
    if s.len() >= 2 && s.starts_with('[') && s.ends_with(']') {
        return Ty::Array(Box::new(parse_jsdoc(&s[1..s.len() - 1])));
    }

    // 回调签名 `function(a: T, b: U): R`（Closure 风格，形参名可省）
    if let Some(f) = parse_fn_signature(s) {
        return f;
    }

    // 内联对象字面量：`{{a: string, b?: number}}`
    if s.contains(':') {
        if let Some(obj) = parse_object_literal(s) {
            return obj;
        }
    }

    // 字符串字面量类型（`""`、`'AGENCYCUST'`）：语料里当占位，按 string 处理
    if s.len() >= 2
        && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\'')))
    {
        return Ty::Str;
    }

    match s {
        "string" | "String" | "str" => Ty::Str,
        "number" | "Number" | "int" | "integer" | "float" | "double" | "long" | "i64" | "f64" => {
            Ty::Num
        }
        "boolean" | "Boolean" | "bool" => Ty::Bool,
        "true" | "false" => Ty::Bool,
        "null" => Ty::Null,
        "undefined" | "void" => Ty::Undefined,
        "any" | "*" | "?" | "" => Ty::Unknown,
        "Object" | "object" | "{}" => Ty::AnyObj,
        "Array" | "array" => Ty::Array(Box::new(Ty::Unknown)),
        "Function" | "function" => Ty::Fn(Vec::new(), Box::new(Ty::Unknown)),
        _ => {
            if s.starts_with('{') || s.starts_with("Object<") {
                Ty::AnyObj
            } else {
                Ty::Named(s.to_string())
            }
        }
    }
}

fn normalize_union(arms: Vec<Ty>) -> Ty {
    let mut has_null = false;
    let mut has_undefined = false;
    let mut others: Vec<Ty> = Vec::new();
    for a in arms {
        match a {
            Ty::Null => has_null = true,
            Ty::Undefined => has_undefined = true,
            Ty::Union(inner) => {
                for i in inner {
                    if !others.contains(&i) {
                        others.push(i);
                    }
                }
            }
            other => {
                if !others.contains(&other) {
                    others.push(other);
                }
            }
        }
    }
    if others.is_empty() {
        if has_null && has_undefined {
            return Ty::Union(vec![Ty::Null, Ty::Undefined]);
        }
        return if has_null { Ty::Null } else { Ty::Undefined };
    }
    if others.len() == 1 && (has_null || has_undefined) {
        // 保拼写：T|null ≠ T|undefined
        if has_null && !has_undefined {
            return Ty::Opt(Box::new(others.remove(0)));
        }
        return Ty::Union({
            let mut v = others;
            if has_null {
                v.push(Ty::Null);
            }
            if has_undefined {
                v.push(Ty::Undefined);
            }
            v
        });
    }
    let mut v = others;
    if has_null {
        v.push(Ty::Null);
    }
    if has_undefined {
        v.push(Ty::Undefined);
    }
    if v.len() == 1 {
        v.remove(0)
    } else {
        Ty::Union(v)
    }
}

pub fn join_all(mut tys: Vec<Ty>) -> Ty {
    if tys.is_empty() {
        return Ty::Unknown;
    }
    let mut acc = tys.remove(0);
    for t in tys {
        acc = join(&acc, &t);
    }
    acc
}

/// `function(a: T, b: U): R` / `Function(a)` → `Ty::Fn`。形参写成 `name:Type` 时取类型侧。
fn parse_fn_signature(s: &str) -> Option<Ty> {
    let rest = s
        .strip_prefix("function(")
        .or_else(|| s.strip_prefix("Function("))?;
    let mut depth = 1i32;
    let mut end = None;
    for (i, c) in rest.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    end = Some(i);
                    break;
                }
            }
            _ => {}
        }
    }
    let close = end?;
    let params = &rest[..close];
    let tail = rest[close + 1..].trim();
    let ret = tail
        .strip_prefix(':')
        .map(parse_jsdoc)
        .unwrap_or(Ty::Unknown);
    let args = split_top(params, ',')
        .into_iter()
        .filter(|a| !a.trim().is_empty())
        .map(|a| {
            // 形参名在顶层冒号左侧（`numberCard:NumberCard`）；类型自身带冒号时以左侧名字为准
            match split_param_name(a.trim()) {
                Some((name, ty)) if is_type_ident(name) => parse_jsdoc(ty),
                _ => parse_jsdoc(a.trim()),
            }
        })
        .collect();
    Some(Ty::Fn(args, Box::new(ret)))
}

/// 顶层第一个冒号切成 `(形参名, 类型)`；只在括号/花括号/方括号之外生效。
fn split_param_name(s: &str) -> Option<(&str, &str)> {
    let mut depth = 0i32;
    for (i, c) in s.char_indices() {
        match c {
            '<' | '(' | '[' | '{' => depth += 1,
            '>' | ')' | ']' | '}' => depth -= 1,
            ':' if depth == 0 => {
                return Some((s[..i].trim(), s[i + 1..].trim()));
            }
            _ => {}
        }
    }
    None
}

fn split_top(s: &str, sep: char) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut cur = String::new();
    for c in s.chars() {
        match c {
            '<' | '(' | '[' | '{' => {
                depth += 1;
                cur.push(c);
            }
            '>' | ')' | ']' | '}' => {
                depth -= 1;
                cur.push(c);
            }
            c if c == sep && depth == 0 => {
                out.push(cur.trim().to_string());
                cur = String::new();
            }
            c => cur.push(c),
        }
    }
    if !cur.trim().is_empty() {
        out.push(cur.trim().to_string());
    }
    out
}

/// 是否是合法的 TS 类型名（`Route`、`Policy`）；`{a: string}`、`function(x` 这类不算。
pub fn is_type_ident(s: &str) -> bool {
    let mut cs = s.chars();
    match cs.next() {
        Some(c) if c.is_alphabetic() || c == '_' || c == '$' => {
            cs.all(|c| c.is_alphanumeric() || c == '_' || c == '$')
        }
        _ => false,
    }
}

/// TS 内置、无需 typedef 也没有 SDL 来源的类型名（`unknown` 曾被误判成未声明命名类型）。
pub fn is_ts_builtin(s: &str) -> bool {
    matches!(
        s,
        "unknown" | "never" | "object" | "symbol" | "bigint" | "void"
    )
}

/// 已渲染成泛型形态的类型串（`Set<string>`、`Map<string, any>`）：左侧是标识符、
/// 尖括号配对。它不能当标识符用，但作为 TS 类型串完全合法，不该判 malformed。
pub fn is_rendered_generic(s: &str) -> bool {
    // 交叉串（`Order & Record<string, any>` / `A & B`）是合法 TS 类型串，
    // 但不能当标识符用；不在这里放行就会被 sanitize 洗成 Record<string, any>
    if s.contains(" & ") {
        return true;
    }
    let Some(open) = s.find('<') else {
        return false;
    };
    if !s.ends_with('>') || !is_type_ident(&s[..open]) {
        return false;
    }
    let mut depth = 0i32;
    for c in s.chars() {
        match c {
            '<' => depth += 1,
            '>' => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            _ => {}
        }
    }
    depth == 0
}

/// `{…}` → 去掉一层配对的外层花括号；不配对（如 `{{a}}|null` 已先行拆解）则不动。
fn strip_outer_brace(s: &str) -> Option<&str> {
    let b = s.as_bytes();
    if b.first() != Some(&b'{') || b.last() != Some(&b'}') {
        return None;
    }
    let mut depth = 0i32;
    for (i, c) in s.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    // 配对闭合点必须在末尾，否则外层不是"包一整个表达式"的括号
                    return if i == s.len() - 1 {
                        Some(s[1..s.len() - 1].trim())
                    } else {
                        None
                    };
                }
            }
            _ => {}
        }
    }
    None
}

/// `a: string, b?: number` → `Ty::Obj`；任一段不含冒号就放弃。
fn parse_object_literal(s: &str) -> Option<Ty> {
    if !s.contains(':') {
        return None;
    }
    let parts = split_top(s, ',');
    if parts.is_empty() {
        return None;
    }
    let mut fields = Vec::new();
    for p in parts {
        let (name, ty) = p.split_once(':')?;
        let raw = name.trim();
        // `b?: number` 的可选标记必须留住：丢了就把"可能不给"变成"必须给"，
        // 每个只构造部分字段的 return 都报 TS2741。用 `[k]` 编码，与 @typedef 一致。
        let optional = raw.ends_with('?');
        let raw = raw.strip_suffix('?').unwrap_or(raw).trim();
        // 键可以是带引号的中文/带连字符名（`{"提交下单人修改": T}`），也可以裸写
        let (name, quoted) = if raw.len() >= 2
            && ((raw.starts_with('"') && raw.ends_with('"'))
                || (raw.starts_with('\'') && raw.ends_with('\'')))
        {
            (&raw[1..raw.len() - 1], true)
        } else {
            (raw, false)
        };
        if name.is_empty() || (!quoted && (name.contains(' ') || name.contains('|'))) {
            return None;
        }
        let key = if optional {
            format!("[{name}]")
        } else {
            name.to_string()
        };
        fields.push((key, parse_jsdoc(ty)));
    }
    Some(Ty::Obj(fields))
}

/// 对象字段名的裸键（`[k]` → `k`）。
fn bare_key(k: &str) -> String {
    k.trim_start_matches('[').trim_end_matches(']').to_string()
}

/// TS 对象类型里的键：合法标识符裸写，其余加双引号。
fn render_key(k: &str) -> String {
    let mut cs = k.chars();
    let ok = match cs.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' || c == '$' => {
            cs.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
        }
        _ => false,
    };
    if ok {
        k.to_string()
    } else {
        format!("\"{k}\"")
    }
}

fn split_generic(s: &str) -> Option<(String, &str)> {
    let open = s.find('<')?;
    if !s.ends_with('>') {
        return None;
    }
    let head = s[..open].trim();
    // head 必须是单个标识符（`Array`/`Object`/`Set`）；否则是对象字面量里出现的 `<`，
    // 例如 `{a: Policy,所有策略:Array<Policy>}` 被整串误判成泛型。
    if head.is_empty()
        || !head
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$' || c == '.')
    {
        return None;
    }
    Some((head.to_string(), &s[open + 1..s.len() - 1]))
}

#[cfg(test)]
mod tests_join {
    use super::*;

    fn obj(pairs: &[(&str, Ty)]) -> Ty {
        Ty::Obj(
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect(),
        )
    }

    #[test]
    fn branch_exclusive_keys_become_optional() {
        // `return {data}` 与 `return {success, message}` 合并：各自独有的键必须可缺席，
        // 否则两条分支互否（TS2739）。
        let a = obj(&[("data", Ty::AnyObj)]);
        let b = obj(&[("success", Ty::Bool), ("message", Ty::Str)]);
        let j = join(&a, &b);
        let Ty::Obj(fs) = &j else { panic!("{j:?}") };
        let keys: Vec<&str> = fs.iter().map(|(k, _)| k.as_str()).collect();
        assert!(keys.contains(&"[data]"), "{keys:?}");
        assert!(keys.contains(&"[success]"), "{keys:?}");
        assert!(keys.contains(&"[message]"), "{keys:?}");
    }

    #[test]
    fn common_keys_stay_required() {
        let a = obj(&[("ok", Ty::Bool), ("only_a", Ty::Str)]);
        let b = obj(&[("ok", Ty::Bool), ("only_b", Ty::Num)]);
        let j = join(&a, &b);
        let Ty::Obj(fs) = &j else { panic!("{j:?}") };
        let keys: Vec<&str> = fs.iter().map(|(k, _)| k.as_str()).collect();
        assert!(keys.contains(&"ok"), "{keys:?}");
        assert!(keys.contains(&"[only_a]"), "{keys:?}");
        assert!(keys.contains(&"[only_b]"), "{keys:?}");
    }
}
