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
    pub errors: Vec<String>,
}

impl ApplyReport {
    pub fn line(&self) -> String {
        format!(
            "apply: files={} annotations={} imports={} jsdoc_removed={} typedef_docs_kept={} entry={} projected={} missing_types={} errors={}",
            self.files,
            self.annotations,
            self.imports,
            self.docs_removed,
            self.kept_typedef_docs,
            self.entry_files,
            self.projected,
            self.missing_types.len(),
            self.errors.len()
        )
    }
}

/// 一条文本编辑：`at` 处插入 `text`，或删除 `[start, end)`。
struct Edit {
    start: u32,
    end: u32,
    text: String,
}

/// 应用编辑（按起点逆序，避免偏移漂移）。
fn apply_edits(src: &str, mut edits: Vec<Edit>) -> String {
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
    schema: Option<&crate::schema::Schema>,
) -> (String, usize, usize, usize, usize, usize) {
    let mut edits: Vec<Edit> = Vec::new();
    let mut annotations = 0usize;

    // ① 类型注解：只改声明式函数（箭头由调用点上下文定型，不写 any 刷屏）
    // ① 类型注解：声明式函数写 JSDoc/推断出来的类型；箭头形参一律 `any`
    //    （R30′ 不给箭头记债，但 `.ts` 里留空会吃 TS7006，所以必须显式写出来）
    for f in fns {
        if f.kind == "arrow" {
            continue;
        }
        for s in &f.slots {
            if s.insert_at == 0 {
                continue;
            }
            let mut ty = sanitize(&s.ty, typedefs, opaque).render();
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
            edits.push(Edit {
                start: s.insert_at,
                end: s.insert_at,
                text: format!(": {ty}"),
            });
        }
    }

    // ② import 归一：别名 → 相对路径（无扩展名）
    let alloc = Allocator::default();
    let st = SourceType::from_path(Path::new(rel)).unwrap_or_default();
    let ret = oxc_parser::Parser::new(&alloc, src, st).parse();
    let mut imps = ImportScan { out: Vec::new() };
    imps.visit_program(&ret.program);
    let mut arrows = ArrowScan {
        src,
        out: Vec::new(),
    };
    arrows.visit_program(&ret.program);
    let mut empties: Vec<(u32, String)> = Vec::new();
    EmptyInitScan { out: &mut empties }.visit_program(&ret.program);
    for (at, text) in empties {
        annotations += 1;
        edits.push(Edit {
            start: at,
            end: at,
            text,
        });
    }
    for (start, end, wrap) in &arrows.out {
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

/// 空字面量初值补类型：`let list = []` → `let list: any[] = []`，`let m = {}` → `let m: Record<string, any> = {}`。
/// 不补会在 `tsc` / `bun build --compile` 里吃 TS7034 / TS7005。
struct EmptyInitScan<'a> {
    out: &'a mut Vec<(u32, String)>,
}

impl<'b> Visit<'b> for EmptyInitScan<'_> {
    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'b>) {
        if it.type_annotation.is_some() {
            return walk::walk_variable_declarator(self, it);
        }
        if let (BindingPattern::BindingIdentifier(bi), Some(init)) = (&it.id, &it.init) {
            match init {
                Expression::ArrayExpression(a) if a.elements.is_empty() => {
                    self.out.push((bi.span.end, ": any[]".to_string()));
                }
                Expression::ObjectExpression(o) if o.properties.is_empty() => {
                    self.out
                        .push((bi.span.end, ": Record<string, any>".to_string()));
                }
                _ => {}
            }
        }
        walk::walk_variable_declarator(self, it);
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

/// 生成 `_host.ts`：运行时注入的宿主层（`debug`/`uuid` 等）。类型用 `declare global`。
fn render_host(cfg: &Apply) -> String {
    let mut s = String::new();
    s.push_str(
        "// 由 jsdoc2ts 生成，勿手改。\n\
         // 宿主层的唯一落点：语料里那些「没 import 却直接调用」的全局，实现都在这里。\n\
         // 子进程/`--aot` 入口只要在最早处 `import \"./_host\"`，全局就已挂好。\n\n",
    );
    s.push_str("declare global {\n");
    for g in &cfg.host_globals {
        let ty = match g.as_str() {
            "debug" => "(...args: any[]) => void",
            "uuid" => "() => string",
            "code" => "() => string",
            "isPreview" => "() => boolean",
            "eval" => "(src: string) => any",
            _ => "(...args: any[]) => any",
        };
        let _ = writeln!(s, "  var {g}: {ty};");
    }
    s.push_str("}\n\nexport {};\n\n");
    s.push_str("const g = globalThis as any;\n");
    for g in &cfg.host_globals {
        let _ = writeln!(
            s,
            "g.{g} ??= (...args: any[]) => {{ throw new Error(\"{g} 未由宿主注入\"); }};"
        );
    }
    s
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

/// 生成 `_entry.ts`：入口注册表，key = 文件名 stem。
fn render_entry(entries: &[(String, String)], exported: &BTreeMap<String, Vec<String>>) -> String {
    let mut s = String::from("// 由 jsdoc2ts 生成，勿手改。\nimport \"./_host\";\n");
    let mut map: Vec<(String, String)> = Vec::new();
    for (i, (path, _kind)) in entries.iter().enumerate() {
        // 入口导出的名字不统一：`main` 优先，其次 `route`，再退到第一个导出；
        // 一个导出都没有的文件（纯声明/副作用脚本）不进注册表。
        let pick = match exported.get(path).and_then(|v| {
            if v.iter().any(|n| n == "main") {
                Some("main")
            } else if v.iter().any(|n| n == "route") {
                Some("route")
            } else {
                v.first().map(|s| s.as_str())
            }
        }) {
            Some(p) => p,
            None => continue,
        };
        let stem = Path::new(path)
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| path.clone());
        let rel = path.rsplit_once('.').map(|(a, _)| a).unwrap_or(path);
        let _ = writeln!(s, "import * as m{i} from \"./{rel}\";");
        map.push((stem, format!("m{i}.{pick}")));
    }
    s.push_str("\nexport const ROUTES: Record<string, (...args: any[]) => any> = {\n");
    for (stem, var) in &map {
        let _ = writeln!(s, "  \"{stem}\": {var},");
    }
    s.push_str("};\n");
    s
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
            if !crate::ty::is_type_ident(n) {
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
    Leaf { ty: String, opt: bool },
    Obj(BTreeMap<String, Node>),
}

/// 按 `.` 切开的键插进树里（`profile.name` → `profile: { name }`）。
fn insert_dotted(root: &mut BTreeMap<String, Node>, key: &str, opt: bool, ty: String) {
    let mut parts = key.split('.').filter(|p| !p.is_empty()).peekable();
    let mut cur = root;
    loop {
        let Some(seg) = parts.next() else { return };
        if parts.peek().is_none() {
            cur.insert(seg.to_string(), Node::Leaf { ty, opt });
            return;
        }
        let e = cur
            .entry(seg.to_string())
            .or_insert_with(|| Node::Obj(BTreeMap::new()));
        if !matches!(e, Node::Obj(_)) {
            *e = Node::Obj(BTreeMap::new());
        }
        match e {
            Node::Obj(m) => cur = m,
            Node::Leaf { .. } => return,
        }
    }
}

fn render_nodes(s: &mut String, m: &BTreeMap<String, Node>, depth: usize) {
    let pad = "  ".repeat(depth);
    for (k, v) in m {
        let key = crate::project::key(k);
        match v {
            Node::Leaf { ty, opt } => {
                let _ = writeln!(s, "{pad}{key}{}: {ty};", if *opt { "?" } else { "" });
            }
            Node::Obj(inner) => {
                let _ = writeln!(s, "{pad}{key}: {{");
                render_nodes(s, inner, depth + 1);
                let _ = writeln!(s, "{pad}}};");
            }
        }
    }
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

/// 跑整轮 apply：读配置 → 逐文件改写 → 写 `out/ts` + 三个生成物。
pub fn run(
    config_path: &Path,
    out_dir: Option<&Path>,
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
    for f in &files {
        match std::fs::read_to_string(&f.abs) {
            Ok(s) => {
                for d in jsdoc::scan(&s) {
                    for (k, v) in d.typedefs.iter() {
                        typedefs.entry(k.clone()).or_insert_with(|| v.clone());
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
    let mut referenced: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for (rel, src) in &all {
        let (fns, _errf) = slots::analyze_file(rel, src, &ctx);
        exported.insert(rel.clone(), exported_names(src));
        for f in &fns {
            for s in &f.slots {
                if s.kind == SlotKind::Param || s.kind == SlotKind::Ret {
                    named_types(&sanitize(&s.ty, &typedef_names, &opaque), &mut referenced);
                }
            }
        }
        let (text, ann, imp, docs, kept, proj_n) = render(
            rel,
            src,
            &fns,
            &cfg.alias,
            &typedef_names,
            &opaque,
            &transport,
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

    std::fs::write(
        out.join("_types.d.ts"),
        render_types_dts(&typedefs, &missing),
    )?;
    std::fs::write(out.join("_host.ts"), render_host(&cfg.apply))?;
    // 入口目录 → 实际文件（`[[entry]] path = "routes"` 是目录）
    let entry_files: Vec<(String, String)> = files
        .iter()
        .filter(|f| {
            entries
                .iter()
                .any(|(p, _)| f.rel.starts_with(&format!("{p}/")) || f.rel == *p)
        })
        .map(|f| (f.rel.clone(), String::new()))
        .collect();
    std::fs::write(out.join("_entry.ts"), render_entry(&entry_files, &exported))?;
    std::fs::write(out.join("tsconfig.json"), render_tsconfig())?;
    rep.entry_files = entry_files.len();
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
        None,
    )
    .0
}

/// 让 `SlotKind`/`Source` 的导入不被优化掉（apply 只读 `Slot.ty`）。
const _: fn(SlotKind, Source) = |_, _| {};

#[cfg(test)]
mod tests {
    use super::*;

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
}
