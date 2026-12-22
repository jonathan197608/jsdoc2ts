//! 报告 DTO：公共 API 不出现任何 oxc 类型，跨边界只有字符串与 u32 偏移。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProblemKind {
    ParseError,
    NodeBuiltinImport,
    UnresolvedImport,
    MixedModuleSyntax,
    DynamicImport,
    DynamicRequire,
    IoError,
    MissingAnnotation,
    /// 逃逸文件（tsc 无法清零、仍以 `.js` 交付）的 export 函数必须有完整 JSDoc：
    /// 否则调用方（`.ts` 侧）拿不到契约，等于把债务藏在边界外。
    MissingExportDoc,
    UnresolvedNamedType,
    UnionIncoherent,
    SentinelIdiom,
    /// JSDoc 用了 `[types] opaque` 里声明的业务类型：按 AnyObj 处理，M3 生成 interface
    OpaqueNamedType,
    /// JSDoc 的类型串根本不是类型名（手写对象被写坏），按 AnyObj 处理并要求改注释
    MalformedJsdocType,
    /// 边界 `catch` 未归一化就直接读 `.message`/`.code`
    UnnormalizedBoundary,
    /// `throw` 非 `Error`；severity=block（边界可达）或 warn（同文件封闭）
    NonErrorThrow,
    /// 依赖"错误是字符串"的 `typeof`/字面量比较/`String(e)`/模板插值
    ErrorProtocolCompare,
    /// 函数 JSDoc 的 `@throws` 与实测抛出族不相交（声明可读 message，实测只抛字符串）
    ThrowsMismatch,
    /// R31：声明是契约，但代码证据超出声明（类型类别不兼容）。
    /// 处置是改声明（纯 JSDoc），不是放宽被调契约。
    JsdocMismatch,
}

impl ProblemKind {
    pub fn code(&self) -> &'static str {
        match self {
            ProblemKind::ParseError => "parse_error",
            ProblemKind::NodeBuiltinImport => "node_builtin_import",
            ProblemKind::UnresolvedImport => "unresolved_import",
            ProblemKind::MixedModuleSyntax => "mixed_module_syntax",
            ProblemKind::DynamicImport => "dynamic_import",
            ProblemKind::DynamicRequire => "dynamic_require",
            ProblemKind::IoError => "io_error",
            ProblemKind::MissingAnnotation => "missing_annotation",
            ProblemKind::MissingExportDoc => "missing_export_doc",
            ProblemKind::UnresolvedNamedType => "unresolved_named_type",
            ProblemKind::UnionIncoherent => "union_incoherent",
            ProblemKind::SentinelIdiom => "sentinel_idiom",
            ProblemKind::OpaqueNamedType => "opaque_named_type",
            ProblemKind::MalformedJsdocType => "malformed_jsdoc_type",
            ProblemKind::UnnormalizedBoundary => "unnormalized_boundary",
            ProblemKind::NonErrorThrow => "non_error_throw",
            ProblemKind::ErrorProtocolCompare => "error_protocol_compare",
            ProblemKind::ThrowsMismatch => "throws_mismatch",
            ProblemKind::JsdocMismatch => "jsdoc_mismatch",
        }
    }

    /// 错误侧三类：按 `Problem.severity` 分级阻断。
    pub fn is_error_side(&self) -> bool {
        matches!(
            self,
            ProblemKind::UnnormalizedBoundary
                | ProblemKind::NonErrorThrow
                | ProblemKind::ErrorProtocolCompare
                | ProblemKind::ThrowsMismatch
        )
    }

    /// 三条冻结检查 + 解析错误是 fail-close；动态写法在 loose 模式下也只报警。
    pub fn is_fail_close(&self) -> bool {
        matches!(
            self,
            ProblemKind::ParseError
                | ProblemKind::NodeBuiltinImport
                | ProblemKind::UnresolvedImport
                | ProblemKind::MixedModuleSyntax
                | ProblemKind::IoError
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Problem {
    pub kind: ProblemKind,
    pub file: String,
    pub line: u32,
    pub col: u32,
    pub detail: String,
    /// 分级用的严重度；旧类别一律 Block，错误侧 `non_error_throw` 同文件封闭时为 Warn
    #[serde(default)]
    pub severity: Severity,
}

/// 阻断级别。`Warn` 只进清单，不挡门禁。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    #[default]
    Block,
    Warn,
}

/// R42′：错误侧分类标签，只用于渲染 `has_message`，不参与判定。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Families {
    pub business: bool,
    pub host: bool,
    pub native: bool,
    pub other: bool,
    pub rethrow: bool,
}

impl Families {
    pub fn merge(&mut self, o: &Families) {
        self.business |= o.business;
        self.host |= o.host;
        self.native |= o.native;
        self.other |= o.other;
        self.rethrow |= o.rethrow;
    }

    /// 判定只用这一位：有 `message` 才算"错误形态正确"。
    pub fn has_message(&self) -> bool {
        self.business || self.host || self.native
    }

    pub fn label(&self) -> String {
        let mut v: Vec<&str> = Vec::new();
        if self.business {
            v.push("business");
        }
        if self.host {
            v.push("host");
        }
        if self.native {
            v.push("native");
        }
        if self.other {
            v.push("other");
        }
        if self.rethrow {
            v.push("rethrow");
        }
        if v.is_empty() {
            "none".to_string()
        } else {
            v.join("|")
        }
    }
}

/// 单文件的错误侧发现（`file` 由聚合层补）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Finding {
    pub kind: ProblemKind,
    pub severity: Severity,
    pub line: u32,
    pub detail: String,
}

/// 每个可抛函数一个 `ErrorSummary`，多站点只做位图 OR。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FnErrSummary {
    #[serde(default)]
    pub file: String,
    pub name: String,
    pub line: u32,
    pub boundary: bool,
    pub throws: usize,
    pub caught: bool,
    pub families: String,
    pub has_message: bool,
    /// 函数 JSDoc 里声明的 `@throws` 类型名（原文，未归一）
    #[serde(default)]
    pub declared: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ErrorStats {
    pub throws: usize,
    pub throw_error: usize,
    pub throw_string: usize,
    pub rethrow: usize,
    pub catches: usize,
    pub catches_unnormalized: usize,
    pub protocol_points: usize,
    /// 其中仅影响输出文案（模板插值）的部分
    pub protocol_format_only: usize,
    pub fns_throwable: usize,
    pub fns_uncaught: usize,
    pub files_with_throw: usize,
    pub files_with_catch: usize,
}

impl ErrorStats {
    pub fn line(&self) -> String {
        format!(
            "throws={} (error={} string={}) catches={} unnormalized={} protocol={} | fns_throwable={} uncaught={} | files: throw={} catch={}",
            self.throws,
            self.throw_error,
            self.throw_string,
            self.catches,
            self.catches_unnormalized,
            self.protocol_points,
            self.fns_throwable,
            self.fns_uncaught,
            self.files_with_throw,
            self.files_with_catch
        )
    }
}

/// 单文件错误侧产出。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ErrorFile {
    pub stats: ErrorStats,
    pub fns: Vec<FnErrSummary>,
    pub findings: Vec<Finding>,
}

impl ErrorFile {
    /// 多文件合并：计数相加，清单拼接。
    pub fn merge_into(
        self,
        stats: &mut ErrorStats,
        fns: &mut Vec<FnErrSummary>,
        out: &mut Vec<(String, Finding)>,
        file: &str,
    ) {
        stats.throws += self.stats.throws;
        stats.throw_error += self.stats.throw_error;
        stats.throw_string += self.stats.throw_string;
        stats.catches += self.stats.catches;
        stats.catches_unnormalized += self.stats.catches_unnormalized;
        stats.protocol_points += self.stats.protocol_points;
        stats.protocol_format_only += self.stats.protocol_format_only;
        stats.fns_throwable += self.stats.fns_throwable;
        stats.fns_uncaught += self.stats.fns_uncaught;
        stats.files_with_throw += self.stats.files_with_throw;
        stats.files_with_catch += self.stats.files_with_catch;
        fns.extend(self.fns.into_iter().map(|mut f| {
            f.file = file.to_string();
            f
        }));
        for f in self.findings {
            out.push((file.to_string(), f));
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Metrics {
    pub files: usize,
    pub parsed_ok: usize,
    pub parse_fail: usize,
    pub specifiers: usize,
    pub bare: usize,
    pub relative: usize,
    pub builtin: usize,
    pub alias_resolved: usize,
    pub require_calls: usize,
    pub emit_decls: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SlotMetrics {
    pub fns: usize,
    pub fns_exported: usize,
    pub fns_async: usize,
    pub params_total: usize,
    pub params_jsdoc: usize,
    pub params_inferred: usize,
    pub params_any: usize,
    pub rets_total: usize,
    pub rets_jsdoc: usize,
    pub rets_inferred: usize,
    pub rets_any: usize,
    pub slots_total: usize,
    pub slots_jsdoc: usize,
    pub slots_inferred: usize,
    pub slots_any: usize,
    pub typedefs: usize,
    pub sentinel_idiom: usize,
    /// JSDoc 名字与 SDL 只差大小写，按 SDL 拼写消解
    pub name_case_drift: usize,
    /// `[types] opaque` 命中的槽数（业务侧类型，按 AnyObj 处理）
    pub opaque_named: usize,
    /// 声明式函数（含对象方法、导出函数、入口 main）
    pub decl: ScopeStat,
    /// 箭头函数（多数由 TS 上下文定型，不吃 TS7006）
    pub arrow: ScopeStat,
}

impl SlotMetrics {
    pub fn resolved(&self) -> usize {
        self.slots_jsdoc + self.slots_inferred
    }

    /// 缺口率（%），保留一位小数。
    pub fn gap_pct(&self) -> f64 {
        if self.slots_total == 0 {
            0.0
        } else {
            (self.slots_any as f64) * 1000.0 / (self.slots_total as f64) / 10.0
        }
    }

    pub fn line(&self) -> String {
        format!(
            "fns={} (exported={} async={}) | slots={} jsdoc={} ({:.1}%) inferred={} any={} ({:.1}%) | params={} [{}/{}/{}] rets={} [{}/{}/{}] | typedefs={} sentinel={}",
            self.fns,
            self.fns_exported,
            self.fns_async,
            self.slots_total,
            self.slots_jsdoc,
            pct(self.slots_jsdoc, self.slots_total),
            self.slots_inferred,
            self.slots_any,
            self.gap_pct(),
            self.params_total,
            self.params_jsdoc,
            self.params_inferred,
            self.params_any,
            self.rets_total,
            self.rets_jsdoc,
            self.rets_inferred,
            self.rets_any,
            self.typedefs,
            self.sentinel_idiom
        ) + "\n"
            + &self.decl.line("  decl ")
            + "\n"
            + &self.arrow.line("  arrow")
    }
}

fn pct(a: usize, b: usize) -> f64 {
    if b == 0 {
        0.0
    } else {
        (a as f64) * 1000.0 / (b as f64) / 10.0
    }
}

/// 按"函数形态"分层的槽账：声明式函数（会真的吃 TS7006）与箭头（多由上下文定型）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ScopeStat {
    pub fns: usize,
    pub slots: usize,
    pub jsdoc: usize,
    pub inferred: usize,
    pub any: usize,
}

impl ScopeStat {
    pub fn add(&mut self, s: &crate::slots::Slot) {
        self.slots += 1;
        match s.source {
            crate::slots::Source::Jsdoc => self.jsdoc += 1,
            crate::slots::Source::Inferred => self.inferred += 1,
            crate::slots::Source::Any => self.any += 1,
        }
    }

    pub fn line(&self, tag: &str) -> String {
        format!(
            "{tag}: fns={} slots={} jsdoc={} ({:.1}%) inferred={} any={} ({:.1}%)",
            self.fns,
            self.slots,
            self.jsdoc,
            pct(self.jsdoc, self.slots),
            self.inferred,
            self.any,
            pct(self.any, self.slots)
        )
    }
}

/// 一行债务：`any` 槽或未解析命名类型。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DebtRow {
    pub file: String,
    pub line: u32,
    pub fname: String,
    pub kind: String,
    pub slot: String,
    pub boundary: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Report {
    /// 语料仓版本标记（`.corpus-rev`），缺省为空
    pub corpus_rev: String,
    pub strict: bool,
    pub metrics: Metrics,
    pub slots: SlotMetrics,
    pub debt: Vec<DebtRow>,
    pub projection: crate::project::ProjectionReport,
    /// R42′ 错误侧统计（先归一再定型）
    #[serde(default)]
    pub errors: ErrorStats,
    /// 可抛函数的 `ErrorSummary` 清单（多站点已做位图 OR）
    #[serde(default)]
    pub error_fns: Vec<FnErrSummary>,
    pub problems: Vec<Problem>,
    pub elapsed_ms: u128,
}

impl Report {
    pub fn count(&self, kind: ProblemKind) -> usize {
        self.problems.iter().filter(|p| p.kind == kind).count()
    }

    pub fn has_fail_close(&self) -> bool {
        self.problems.iter().any(|p| p.kind.is_fail_close())
    }

    /// 冻结检查命中，或错误侧严重度为 Block —— strict 下都退 1。
    pub fn has_blocking(&self) -> bool {
        self.problems.iter().any(|p| {
            p.kind.is_fail_close() || (p.kind.is_error_side() && p.severity == Severity::Block)
        })
    }

    /// 按 kind + severity 计数（`non_error_throw` 需要拆 block/warn）。
    pub fn count_blocking(&self, kind: ProblemKind) -> usize {
        self.problems
            .iter()
            .filter(|p| p.kind == kind && p.severity == Severity::Block)
            .count()
    }

    /// 控制台摘要：一行指标 + 每个 kind 的计数。
    pub fn summary(&self) -> String {
        let m = &self.metrics;
        let mut s = String::new();
        s.push_str(&format!(
            "files={} parsed_ok={} parse_fail={} | specifiers={} bare={} relative={} builtin={} alias_resolved={} | require={} emit_decls={} | {}ms\n",
            m.files,
            m.parsed_ok,
            m.parse_fail,
            m.specifiers,
            m.bare,
            m.relative,
            m.builtin,
            m.alias_resolved,
            m.require_calls,
            m.emit_decls,
            self.elapsed_ms
        ));
        s.push_str(&format!("slots: {}\n", self.slots.line()));
        s.push_str(&format!(
            "projection: calls={} parsed={} shapes={} fields={} dynamic={} unresolved={} (missing_field={})\n",
            self.projection.calls,
            self.projection.parsed,
            self.projection.shapes,
            self.projection.fields,
            self.projection.dynamic,
            self.projection.unresolved,
            self.projection.missing_fields
        ));
        if self.problems.is_empty() {
            s.push_str("problems=0\n");
        } else {
            let mut kinds: Vec<&'static str> = Vec::new();
            for p in &self.problems {
                let c = p.kind.code();
                if !kinds.contains(&c) {
                    kinds.push(c);
                }
            }
            for k in kinds {
                let n = self.problems.iter().filter(|p| p.kind.code() == k).count();
                let warn = self
                    .problems
                    .iter()
                    .filter(|p| p.kind.code() == k && p.severity == Severity::Warn)
                    .count();
                if warn > 0 {
                    s.push_str(&format!(
                        "problems.{k}={n} (block={} warn={warn})\n",
                        n - warn
                    ));
                } else {
                    s.push_str(&format!("problems.{k}={n}\n"));
                }
            }
        }
        s.push_str(&format!("errors: {}\n", self.errors.line()));
        s
    }
}
