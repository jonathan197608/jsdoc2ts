//! jsdoc2ts：把 JSDoc + 纯 JS 语料分析成类型证据，并（M3 起）渲染成 TS。
//!
//! 公共 API 只暴露字符串、`u32` 偏移与 DTO；oxc 类型不出 crate。

pub mod apply;
pub mod baseline;
pub mod config;
pub mod corpus;
pub mod error;
pub mod fix;
pub mod gate;
pub mod jsdoc;
pub mod orch;
pub mod project;
pub mod report;
pub mod rules;
pub mod schema;
pub mod slots;
pub mod ty;

use std::collections::BTreeSet;
use std::path::Path;

pub use config::Config;
pub use report::{DebtRow, Metrics, Problem, ProblemKind, Report, SlotMetrics};

/// 具名类型消解上下文：SDL 类型表 + 传输载荷名 + `[types] opaque` + 小写索引。
struct NamedCtx<'a> {
    payload: &'a BTreeSet<String>,
    opaque: &'a BTreeSet<String>,
    schema: Option<&'a schema::Schema>,
    lower: &'a std::collections::BTreeMap<String, String>,
    /// 全语料 @typedef 名 + TS 全局内置类型名
    known: &'a BTreeSet<String>,
}

#[derive(Default)]
struct NamedOut {
    opaque: Vec<String>,
    malformed: Vec<String>,
    case_drift: usize,
    unresolved: bool,
}

impl NamedOut {
    fn merge(&mut self, other: NamedOut) {
        self.opaque.extend(other.opaque);
        self.malformed.extend(other.malformed);
        self.case_drift += other.case_drift;
        self.unresolved |= other.unresolved;
    }
}

/// 递归消解 `Ty` 里所有 `Named`（对象字段、数组、联合都可能藏着具名类型）。
fn resolve_named(t: &mut ty::Ty, c: &NamedCtx<'_>) -> NamedOut {
    let mut out = NamedOut::default();
    match t {
        ty::Ty::Named(n) => {
            if c.payload.contains(n) {
                // 传输层载荷名本来就没有结构，按任意对象处理
                *t = ty::Ty::AnyObj;
            } else if c.opaque.contains(n) && !c.known.contains(n) {
                // 业务侧类型：先按任意对象，M3 生成 interface 再收窄
                out.opaque.push(n.clone());
                *t = ty::Ty::AnyObj;
            } else if c.known.contains(n) {
                // 语料自己的 @typedef / TS 全局内置类型
            } else if ty::is_ts_builtin(n) || ty::is_rendered_generic(n) {
                // TS 内置名（unknown/never/…）与已渲染泛型（Set<string>）无需来源
            } else if !ty::is_type_ident(n) {
                // 压根不是类型名（手写对象写坏了）：不猜，记账要求改注释
                out.malformed.push(n.clone());
                *t = ty::Ty::AnyObj;
            } else if let Some(sc) = c.schema {
                if sc.types.contains_key(n) {
                    // SDL 认得，保持具名类型
                } else if let Some(real) = c.lower.get(&n.to_lowercase()) {
                    let real = real.clone();
                    if real != *n {
                        *t = ty::Ty::Named(real);
                        out.case_drift += 1;
                    }
                } else {
                    out.unresolved = true;
                }
            }
        }
        ty::Ty::Array(inner) | ty::Ty::Opt(inner) | ty::Ty::Rec(inner) => {
            out.merge(resolve_named(inner, c));
        }
        ty::Ty::Obj(fields) => {
            for (_, v) in fields.iter_mut() {
                out.merge(resolve_named(v, c));
            }
        }
        ty::Ty::Union(xs) => {
            for x in xs.iter_mut() {
                out.merge(resolve_named(x, c));
            }
        }
        ty::Ty::Fn(args, ret) => {
            for a in args.iter_mut() {
                out.merge(resolve_named(a, c));
            }
            out.merge(resolve_named(ret, c));
        }
        _ => {}
    }
    out
}

/// 配置里开了 `[gate] baseline` 就与基线比对；没开返回 `Ok(None)`。
///
/// 开了但文件不存在属于配置错误（返回 `Err`），不静默跳过。
pub fn baseline_check(
    config_path: &Path,
    report: &Report,
) -> Result<Option<baseline::Diff>, String> {
    let (cfg, base) = config::Config::load(config_path).map_err(|e| e.to_string())?;
    baseline::check(&cfg, &base, report)
}

/// 把当前报告写成基线文件：`--out` > `[gate] baseline` > 配置目录下 `baseline.json`。
pub fn baseline_write(
    config_path: &Path,
    report: &Report,
    out: Option<&Path>,
) -> Result<std::path::PathBuf, String> {
    let (cfg, base) = config::Config::load(config_path).map_err(|e| e.to_string())?;
    let path = baseline::path_of(&cfg, &base, out);
    baseline::Baseline::of(report).save(&path)?;
    Ok(path)
}

/// ① analyze：解析全语料 → 三条冻结检查 + L0–L3 槽分析，产出报告。
pub fn analyze(config_path: &Path) -> Result<Report, Box<dyn std::error::Error>> {
    let (cfg, base) = Config::load(config_path)?;
    let root = cfg.corpus_root(&base);

    let entries: Vec<(String, String)> = cfg
        .entry
        .iter()
        .map(|e| (e.path.clone(), e.kind.clone()))
        .collect();
    let files = corpus::collect(&root, &entries, &cfg.libs.roots, &cfg.alias);

    let alias_keys: BTreeSet<String> = cfg.alias.keys().cloned().collect();
    let (stats, mut problems) = gate::run(&files, &alias_keys, &cfg.gate.allow_builtin);

    let transport: BTreeSet<String> = cfg.transport.transport_fns.iter().cloned().collect();
    let dsl: BTreeSet<String> = cfg.dsl.ctors.iter().cloned().collect();
    let ctx = slots::Ctx {
        transport_fns: &transport,
        dsl_ctors: &dsl,
    };

    // L4：SDL 只加载一次；解析失败不静默
    let schema_opt = if cfg.projection.schema.is_empty() {
        None
    } else {
        let p = base.join(&cfg.projection.schema);
        match std::fs::read_to_string(&p) {
            Ok(s) => Some(schema::parse(&s)),
            Err(e) => {
                problems.push(Problem {
                    kind: ProblemKind::IoError,
                    file: cfg.projection.schema.clone(),
                    line: 0,
                    col: 0,
                    severity: Default::default(),
                    detail: format!("schema 读取失败: {e}"),
                });
                None
            }
        }
    };
    let mut proj = project::ProjectionReport::default();

    let mut sm = SlotMetrics::default();
    let mut decl_stat = report::ScopeStat::default();
    let mut arrow_stat = report::ScopeStat::default();
    let mut debt: Vec<DebtRow> = Vec::new();

    let mut fns: Vec<slots::FnReport> = Vec::new();
    // R42′ 错误侧：按文件累计
    let mut err_stats = report::ErrorStats::default();
    let mut err_fns: Vec<report::FnErrSummary> = Vec::new();
    let mut err_findings: Vec<(String, report::Finding)> = Vec::new();
    // 全语料 @typedef 名表：跨文件可见，具名类型里出现即算"已声明"
    let mut typedef_names: BTreeSet<String> = BTreeSet::new();
    // `.ts` 里无需声明即可用的全局类型（出现在 JSDoc 里不算"未声明"）
    for g in [
        "Date",
        "RegExp",
        "Error",
        "Route",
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
    ] {
        typedef_names.insert(g.to_string());
    }
    let mut imported: BTreeSet<String> = BTreeSet::new();
    for f in &files {
        let src = match std::fs::read_to_string(&f.abs) {
            Ok(s) => s,
            Err(e) => {
                problems.push(Problem {
                    kind: ProblemKind::IoError,
                    file: f.rel.clone(),
                    line: 0,
                    col: 0,
                    severity: Default::default(),
                    detail: e.to_string(),
                });
                continue;
            }
        };
        let (mut got, errf) = slots::analyze_file(&f.rel, &src, &ctx);
        imported.extend(slots::imported_names(&src, &f.rel));
        errf.merge_into(&mut err_stats, &mut err_fns, &mut err_findings, &f.rel);
        for d in jsdoc::scan(&src) {
            sm.typedefs += d.typedefs.len();
            typedef_names.extend(d.typedefs.keys().cloned());
        }

        // L4：调用点投影（只有配了 schema 才跑）
        if let Some(sc) = &schema_opt {
            let calls = project::collect_calls(&src, &f.rel, &transport);
            proj.calls += calls.len();
            for c in &calls {
                project::project_call(sc, c, &mut proj);
            }
        }
        fns.append(&mut got);
    }

    // JSDoc 里的具名类型：SDL 认得的直接消解；传输层载荷名一律 AnyObj
    let payload_types: BTreeSet<String> = cfg.transport.payload_types.iter().cloned().collect();
    let lower: std::collections::BTreeMap<String, String> = schema_opt
        .as_ref()
        .map(|sc| {
            sc.types
                .keys()
                .map(|k| (k.to_lowercase(), k.clone()))
                .collect()
        })
        .unwrap_or_default();
    let mut case_drift = 0usize;
    let mut opaque_hits = 0usize;
    let opaque: BTreeSet<String> = cfg.types.opaque.iter().cloned().collect();
    let ctx = NamedCtx {
        payload: &payload_types,
        opaque: &opaque,
        schema: schema_opt.as_ref(),
        lower: &lower,
        known: &typedef_names,
    };
    for f in &mut fns {
        for s in &mut f.slots {
            let o = resolve_named(&mut s.ty, &ctx);
            s.unresolved_name = o.unresolved;
            if let Some(first) = o.opaque.first() {
                s.opaque_name = Some(first.clone());
            }
            if let Some(first) = o.malformed.first() {
                s.malformed_type = Some(first.clone());
            }
            opaque_hits += o.opaque.len();
            case_drift += o.case_drift;
        }
    }
    sm.name_case_drift = case_drift;
    sm.opaque_named = opaque_hits;

    fns.sort_by(|a, b| a.file.cmp(&b.file).then(a.line.cmp(&b.line)));

    for f in &fns {
        sm.fns += 1;
        if f.exported {
            sm.fns_exported += 1;
        }
        if f.async_ {
            sm.fns_async += 1;
        }
        if f.sentinel {
            sm.sentinel_idiom += 1;
        }
        let scope = if f.kind == "arrow" {
            &mut arrow_stat
        } else {
            &mut decl_stat
        };
        scope.fns += 1;
        for s in &f.slots {
            scope.add(s);
            sm.slots_total += 1;
            match s.kind {
                slots::SlotKind::Param => {
                    sm.params_total += 1;
                    match s.source {
                        slots::Source::Jsdoc => sm.params_jsdoc += 1,
                        slots::Source::Inferred => sm.params_inferred += 1,
                        slots::Source::Any => sm.params_any += 1,
                    }
                }
                slots::SlotKind::Ret => {
                    sm.rets_total += 1;
                    match s.source {
                        slots::Source::Jsdoc => sm.rets_jsdoc += 1,
                        slots::Source::Inferred => sm.rets_inferred += 1,
                        slots::Source::Any => sm.rets_any += 1,
                    }
                }
                // R1：Field/Local 只作证据载体，不投影、不计入形参/返回统计
                slots::SlotKind::Field | slots::SlotKind::Local => {}
            }
            match s.source {
                slots::Source::Jsdoc => sm.slots_jsdoc += 1,
                slots::Source::Inferred => sm.slots_inferred += 1,
                slots::Source::Any => sm.slots_any += 1,
            }
        }
        rules::check(f, &imported, &mut problems);
        for d in rules::debt_of(f) {
            debt.push(DebtRow {
                file: d.file,
                line: d.line,
                fname: d.fname,
                kind: d.kind.as_str().to_string(),
                slot: d.slot,
                boundary: d.boundary,
            });
        }
    }

    let rev = std::fs::read_to_string(base.join(".corpus-rev"))
        .map(|s| s.trim().to_string())
        .unwrap_or_default();

    // R42′：错误侧发现并入 problems（severity 随发现自带）
    for (file, f) in err_findings {
        problems.push(Problem {
            kind: f.kind,
            file,
            line: f.line,
            col: 0,
            detail: f.detail,
            severity: f.severity,
        });
    }
    err_fns.sort_by(|a, b| a.file.cmp(&b.file).then(a.line.cmp(&b.line)));

    sm.decl = decl_stat;
    sm.arrow = arrow_stat;

    Ok(Report {
        corpus_rev: rev,
        strict: cfg.gate.is_strict(),
        metrics: Metrics {
            files: stats.files,
            parsed_ok: stats.parsed_ok,
            parse_fail: stats.parse_fail,
            specifiers: stats.specifiers,
            bare: stats.bare,
            relative: stats.relative,
            builtin: stats.builtin,
            alias_resolved: stats.alias_resolved,
            require_calls: stats.require_calls,
            emit_decls: stats.emit_decls,
        },
        slots: sm,
        debt,
        projection: proj,
        errors: err_stats,
        error_fns: err_fns,
        problems,
        elapsed_ms: stats.elapsed_ms,
    })
}

/// `MISSING_ANNOTATION.md`：只有边界槽进清单，非边界只计数。
pub fn render_debt_md(report: &Report) -> String {
    let mut s = String::new();
    let sm = &report.slots;
    s.push_str("# MISSING_ANNOTATION\n\n");
    s.push_str("口径：只算声明式函数（导出函数 / 入口 main / 具名函数）的 param+ret 槽。\n");
    s.push_str("箭头函数的形参由调用点上下文定型，不吃 TS7006，单列统计、不进债务清单。\n\n");
    s.push_str(&format!(
        "语料 {} 个文件。声明式函数 {} 个 / {} 个槽：JSDoc 声明 {}（{:.1}%），局部推断 {}，显式 any {}（{:.1}%）。\n\n",
        report.metrics.files,
        sm.decl.fns,
        sm.decl.slots,
        sm.decl.jsdoc,
        pct(sm.decl.jsdoc, sm.decl.slots),
        sm.decl.inferred,
        sm.decl.any,
        pct(sm.decl.any, sm.decl.slots)
    ));
    s.push_str(&format!(
        "对照：箭头函数 {} 个 / {} 个槽，其中 any {}（{:.1}%，上下文定型待 M3 `bun --aot` 复核）。\n\n",
        sm.arrow.fns,
        sm.arrow.slots,
        sm.arrow.any,
        pct(sm.arrow.any, sm.arrow.slots)
    ));
    s.push_str("| 侧（全量，含箭头） | 总 | JSDoc | 推断 | any |\n|---|---|---|---|---|\n");
    s.push_str(&format!(
        "| param | {} | {} | {} | {} |\n",
        sm.params_total, sm.params_jsdoc, sm.params_inferred, sm.params_any
    ));
    s.push_str(&format!(
        "| ret | {} | {} | {} | {} |\n\n",
        sm.rets_total, sm.rets_jsdoc, sm.rets_inferred, sm.rets_any
    ));

    let boundary: Vec<&DebtRow> = report.debt.iter().filter(|d| d.boundary).collect();
    s.push_str(&format!(
        "债务共 {} 处：边界缺口（必须补标注）{} 处，非边界（可留 any，只做配额收敛）{} 处。\n\n",
        report.debt.len(),
        boundary.len(),
        report.debt.len() - boundary.len()
    ));
    s.push_str("## 边界缺口\n\n| 文件:行 | 函数 | 槽 | 侧 |\n|---|---|---|---|\n");
    for d in boundary.iter() {
        s.push_str(&format!(
            "| {}:{} | {} | {} | {} |\n",
            d.file, d.line, d.fname, d.slot, d.kind
        ));
    }
    s.push_str("\n## 非边界（配额项，按文件聚合）\n\n| 文件 | 条数 |\n|---|---|\n");
    let mut by_file: std::collections::BTreeMap<&str, usize> = Default::default();
    for d in report.debt.iter().filter(|d| !d.boundary) {
        *by_file.entry(d.file.as_str()).or_default() += 1;
    }
    for (f, n) in by_file.iter().take(300) {
        s.push_str(&format!("| {f} | {n} |\n"));
    }

    let p = &report.projection;
    s.push_str("\n## L4 投影\n\n");
    s.push_str(&format!(
        "调用点 {} 个，解析成功 {}，形状 {} 张（每张 = 根变量整个对象，别名保留），访问字段 {} 个；动态选择集 {} 个（`${{...}}`，停降）。\n\n",
        p.calls, p.parsed, p.shapes, p.fields, p.dynamic
    ));
    s.push_str(&format!(
        "SDL 漂移字段 {} 个（语料选了 schema 里没有的键，多为 Facet 键袋），示例：\n\n",
        p.missing_fields
    ));
    for u in p.unresolved_samples.iter().take(20) {
        s.push_str(&format!("- {u}\n"));
    }

    let mut shown = 0;
    for sh in &report.projection.samples {
        if shown >= 5 {
            break;
        }
        if sh.dynamic || !sh.unresolved.is_empty() {
            continue;
        }
        if shown == 0 {
            s.push_str("\n已定型形状示例（可直接贴进 `.ts`）：\n\n");
        }
        s.push_str(&format!("- `{}` → `{}`\n", sh.id, sh.render()));
        shown += 1;
    }

    // 具名类型三分类：业务类型（opaque）/ 类型串损坏（malformed）/ 未声明（unresolved）
    let by_kind = |k: ProblemKind| -> Vec<&Problem> {
        report.problems.iter().filter(|p| p.kind == k).collect()
    };
    let opaque = by_kind(ProblemKind::OpaqueNamedType);
    let malformed = by_kind(ProblemKind::MalformedJsdocType);
    let unresolved = by_kind(ProblemKind::UnresolvedNamedType);

    s.push_str("\n## 具名类型\n\n");
    s.push_str(&format!(
        "声明侧 {} 个槽里，具名类型分三类：业务类型（`[types] opaque`，按 `Record<string, any>`）{} 处、JSDoc 类型串损坏 {} 处、真正未声明 {} 处。\n\n",
        sm.decl.slots,
        opaque.len(),
        malformed.len(),
        unresolved.len()
    ));
    if !opaque.is_empty() {
        s.push_str(
            "### 业务类型（M3 生成 interface 后收窄）\n\n| 文件:行 | 函数 | 槽 |\n|---|---|---|\n",
        );
        for p in &opaque {
            s.push_str(&format!(
                "| {}:{} | {} | {} |\n",
                p.file,
                p.line,
                p.detail.split(' ').next().unwrap_or(""),
                p.detail.split(' ').nth(1).unwrap_or("")
            ));
        }
    }
    if !malformed.is_empty() {
        s.push_str("\n### JSDoc 类型串损坏（需改注释）\n\n");
        for p in &malformed {
            s.push_str(&format!("- {}:{} {}\n", p.file, p.line, p.detail));
        }
    }
    if !unresolved.is_empty() {
        s.push_str("\n### 未声明类型（需 @typedef 或改注释）\n\n");
        for p in &unresolved {
            s.push_str(&format!("- {}:{} {}\n", p.file, p.line, p.detail));
        }
    }

    // R42′ 错误侧
    let e = &report.errors;
    s.push_str("\n## 错误侧（R42′）\n\n");
    s.push_str(&format!(
        "`throw` {} 处（Error {} / 非 Error {}），`catch` {} 处；可抛函数 {} 个，其中无 `catch` 承接 {} 个。含 `throw` 文件 {} 个，含 `catch` 文件 {} 个。\n\n",
        e.throws,
        e.throw_error,
        e.throw_string,
        e.catches,
        e.fns_throwable,
        e.fns_uncaught,
        e.files_with_throw,
        e.files_with_catch
    ));
    let unnorm: Vec<&Problem> = report
        .problems
        .iter()
        .filter(|p| p.kind == ProblemKind::UnnormalizedBoundary)
        .collect();
    let proto: Vec<&Problem> = report
        .problems
        .iter()
        .filter(|p| p.kind == ProblemKind::ErrorProtocolCompare)
        .collect();
    s.push_str(&format!(
        "### ① 边界归一化（阻断）—— {} 处\n\n",
        unnorm.len()
    ));
    s.push_str("`catch` 里读 `.message`/`.code` 前没有 `instanceof Error` 归一；抛字符串时这些字段恒 `undefined`。\n\n");
    if !unnorm.is_empty() {
        s.push_str("| 文件:行 | 说明 |\n|---|---|\n");
        for p in unnorm.iter().take(80) {
            s.push_str(&format!("| {}:{} | {} |\n", p.file, p.line, p.detail));
        }
        if unnorm.len() > 80 {
            s.push_str(&format!(
                "\n（其余 {} 处见 `report.json`）\n",
                unnorm.len() - 80
            ));
        }
    }
    s.push_str(&format!(
        "\n### ② 协议消费点（阻断）—— {} 处\n\n",
        proto.len()
    ));
    s.push_str("迁移到 `Error` 后这些判断会静默失效（`typeof` 恒 false / `\"x\"` → `\"Error: x\"`），必须人判改写。\n\n");
    for p in proto.iter().take(80) {
        s.push_str(&format!("- {}:{} {}\n", p.file, p.line, p.detail));
    }
    s.push_str(&format!(
            "\n### ③ 非 Error 抛出分级 —— 阻断 {} 处 / 警告 {} 处\n\n",
            report.count_blocking(ProblemKind::NonErrorThrow),
            report
                .problems
                .iter()
                .filter(|p| p.kind == ProblemKind::NonErrorThrow
                    && p.severity == report::Severity::Warn)
                .count()
        ));
    s.push_str("边界可达（`main`／导出函数／模块顶层）为阻断；同文件封闭为警告，随重构收敛。\n\n");
    s.push_str("### ④ 可抛函数摘要（ErrorSummary，多站点位图 OR）\n\n");
    s.push_str(
        "| 文件:行 | 函数 | throws | caught | families | hasMessage |\n|---|---|---|---|---|---|\n",
    );
    for f in report.error_fns.iter().take(40) {
        s.push_str(&format!(
            "| {}:{} | {} | {} | {} | {} | {} |\n",
            f.file,
            f.line,
            if f.name.is_empty() {
                "<箭头/匿名>"
            } else {
                &f.name
            },
            f.throws,
            if f.caught { "是" } else { "否" },
            f.families,
            if f.has_message { "是" } else { "否" }
        ));
    }
    s
}

fn pct(a: usize, b: usize) -> f64 {
    if b == 0 {
        0.0
    } else {
        (a as f64) * 1000.0 / (b as f64) / 10.0
    }
}
