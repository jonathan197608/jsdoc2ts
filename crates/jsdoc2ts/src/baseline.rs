//! `baseline.json`：债务基线。文件放语料仓，**schema 由工具仓定义**。
//!
//! 语义只有一条：基线里每个键都是「只许降不许升」的债务量，任一项上涨即回归。
//! 语料规模（文件数、槽总数、函数数）**不进基线** —— 语料正常增长不该判红。
//!
//! 基线还记一份「产生它的语料 sha」。当前语料 sha 与它不一致时判 `stale`：
//! 结论只作参考、不挡门禁（手动同步语料最容易犯的错就是拿旧副本比新基线）。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::report::{ProblemKind, Report};

/// 基线文件格式版本。加键不改它；改语义才 +1。
pub const SCHEMA: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Baseline {
    pub schema: u32,
    /// 产生基线的工具版本（`CARGO_PKG_VERSION`）
    pub tool_version: String,
    /// 产生基线的语料 sha（`.corpus-rev`），空表示语料仓没有该文件
    #[serde(default)]
    pub corpus_rev: String,
    /// 债务量：键是稳定的路径式名字，值是只许降的计数
    pub metrics: BTreeMap<String, u64>,
}

impl Baseline {
    /// 从一次 `analyze` 的 Report 取债务量。
    pub fn of(report: &Report) -> Baseline {
        let mut m: BTreeMap<String, u64> = BTreeMap::new();

        // 每个 problem kind：总数 + 其中阻断数（warn 不挡门禁，但要单独看得见）
        for kind in ALL_KINDS {
            let code = kind.code();
            let total = report.count(*kind) as u64;
            if total == 0 {
                continue;
            }
            m.insert(format!("problems.{code}"), total);
            let block = report.count_blocking(*kind) as u64;
            if block != total {
                m.insert(format!("problems.{code}.block"), block);
            }
        }

        m.insert("debt.rows".to_string(), report.debt.len() as u64);
        m.insert(
            "projection.unresolved".to_string(),
            report.projection.unresolved as u64,
        );
        m.insert(
            "projection.dynamic".to_string(),
            report.projection.dynamic as u64,
        );
        m.insert(
            "projection.missing_field".to_string(),
            report.projection.missing_fields as u64,
        );
        m.insert(
            "errors.throw_string".to_string(),
            report.errors.throw_string as u64,
        );
        m.insert(
            "errors.catches_unnormalized".to_string(),
            report.errors.catches_unnormalized as u64,
        );
        m.insert(
            "errors.protocol_points".to_string(),
            report.errors.protocol_points as u64,
        );
        m.insert(
            "errors.fns_uncaught".to_string(),
            report.errors.fns_uncaught as u64,
        );

        Baseline {
            schema: SCHEMA,
            tool_version: env!("CARGO_PKG_VERSION").to_string(),
            corpus_rev: report.corpus_rev.clone(),
            metrics: m,
        }
    }

    pub fn load(path: &Path) -> Result<Baseline, String> {
        let raw = std::fs::read_to_string(path)
            .map_err(|e| format!("读取基线失败 {}: {e}", path.display()))?;
        let b: Baseline = serde_json::from_str(&raw)
            .map_err(|e| format!("解析基线失败 {}: {e}", path.display()))?;
        if b.schema > SCHEMA {
            return Err(format!(
                "基线 schema={} 高于本工具支持的 {SCHEMA}，请升级工具",
                b.schema
            ));
        }
        Ok(b)
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            if !dir.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(dir);
            }
        }
        let mut s =
            serde_json::to_string_pretty(self).map_err(|e| format!("序列化基线失败: {e}"))?;
        s.push('\n');
        std::fs::write(path, s).map_err(|e| format!("写基线失败 {}: {e}", path.display()))
    }
}

/// 报告里可能出现的全部 kind（用于逐类取计数；`count` 不用它也能算，这里只为遍历）。
const ALL_KINDS: &[ProblemKind] = &[
    ProblemKind::ParseError,
    ProblemKind::NodeBuiltinImport,
    ProblemKind::UnresolvedImport,
    ProblemKind::MixedModuleSyntax,
    ProblemKind::DynamicImport,
    ProblemKind::DynamicRequire,
    ProblemKind::IoError,
    ProblemKind::MissingAnnotation,
    ProblemKind::MissingExportDoc,
    ProblemKind::UnresolvedNamedType,
    ProblemKind::UnionIncoherent,
    ProblemKind::SentinelIdiom,
    ProblemKind::OpaqueNamedType,
    ProblemKind::MalformedJsdocType,
    ProblemKind::UnnormalizedBoundary,
    ProblemKind::NonErrorThrow,
    ProblemKind::ErrorProtocolCompare,
    ProblemKind::ThrowsMismatch,
];

/// 一项债务的对比结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub key: String,
    pub base: u64,
    pub now: u64,
}

impl Row {
    pub fn delta(&self) -> i64 {
        self.now as i64 - self.base as i64
    }

    pub fn regressed(&self) -> bool {
        self.now > self.base
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// 没有任何一项上涨
    Ok,
    /// 至少一项上涨
    Grown,
}

#[derive(Debug, Clone)]
pub struct Diff {
    /// 基线记录的是另一份语料快照：结论只作参考，不挡门禁
    pub stale: bool,
    pub base_rev: String,
    pub now_rev: String,
    /// 只在两边不一致时列出（上涨或下降），便于看「降了多少」
    pub rows: Vec<Row>,
    pub verdict: Verdict,
}

impl Diff {
    pub fn grown(&self) -> impl Iterator<Item = &Row> {
        self.rows.iter().filter(|r| r.regressed())
    }

    pub fn line(&self) -> String {
        let up = self.grown().count();
        let down = self.rows.iter().filter(|r| r.now < r.base).count();
        let mut s = format!(
            "baseline: up={up} down={down} {}",
            match self.verdict {
                Verdict::Ok => "ok",
                Verdict::Grown => "REGRESSED",
            }
        );
        if self.stale {
            s.push_str(&format!(
                " [stale: base={} now={}]",
                short(&self.base_rev),
                short(&self.now_rev)
            ));
        }
        s
    }
}

fn short(rev: &str) -> String {
    if rev.is_empty() {
        "?".to_string()
    } else {
        rev.chars().take(7).collect()
    }
}

/// 当前 vs 基线。键的并集：基线有而当前没有 = 归零；当前新增的键 = 从 0 起算。
pub fn compare(now: &Baseline, base: &Baseline) -> Diff {
    let mut rows = Vec::new();
    let mut keys: Vec<&String> = base.metrics.keys().chain(now.metrics.keys()).collect();
    keys.sort();
    keys.dedup();
    for k in keys {
        let b = base.metrics.get(k).copied().unwrap_or(0);
        let n = now.metrics.get(k).copied().unwrap_or(0);
        if b != n {
            rows.push(Row {
                key: k.clone(),
                base: b,
                now: n,
            });
        }
    }
    let grown = rows.iter().any(|r| r.regressed());
    let stale = !base.corpus_rev.is_empty()
        && !now.corpus_rev.is_empty()
        && base.corpus_rev != now.corpus_rev;
    Diff {
        stale,
        base_rev: base.corpus_rev.clone(),
        now_rev: now.corpus_rev.clone(),
        rows,
        verdict: if grown { Verdict::Grown } else { Verdict::Ok },
    }
}

/// 基线文件的落地路径：显式 `--out` > 配置 `[gate] baseline` > 配置目录下的 `baseline.json`。
pub fn path_of(cfg: &Config, base_dir: &Path, out_override: Option<&Path>) -> PathBuf {
    match out_override {
        Some(p) => p.to_path_buf(),
        None if !cfg.gate.baseline.is_empty() => base_dir.join(&cfg.gate.baseline),
        None => base_dir.join("baseline.json"),
    }
}

/// 配置里开了基线才做比对；没开返回 `Ok(None)`。开了但文件不存在 = 配置错误。
pub fn check(cfg: &Config, base_dir: &Path, report: &Report) -> Result<Option<Diff>, String> {
    if cfg.gate.baseline.is_empty() {
        return Ok(None);
    }
    let path = base_dir.join(&cfg.gate.baseline);
    let base = Baseline::load(&path).map_err(|e| {
        format!("{e}\n提示：用 `cargo jsdoc2ts baseline --config <toml>` 生成，或把 [gate] baseline 置空以停用")
    })?;
    Ok(Some(compare(&Baseline::of(report), &base)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::report::Severity;

    fn base_of(pairs: &[(&str, u64)], rev: &str) -> Baseline {
        Baseline {
            schema: SCHEMA,
            tool_version: "test".to_string(),
            corpus_rev: rev.to_string(),
            metrics: pairs.iter().map(|(k, v)| (k.to_string(), *v)).collect(),
        }
    }

    #[test]
    fn compare_flags_growth_only() {
        let base = base_of(
            &[("problems.non_error_throw", 10), ("debt.rows", 5)],
            "abc1234",
        );
        let now = base_of(
            &[("problems.non_error_throw", 11), ("debt.rows", 4)],
            "abc1234",
        );
        let d = compare(&now, &base);
        assert_eq!(d.verdict, Verdict::Grown);
        assert!(!d.stale);
        assert_eq!(d.grown().count(), 1);
        assert_eq!(d.grown().next().unwrap().key, "problems.non_error_throw");
    }

    #[test]
    fn compare_allows_decrease_and_disappearance() {
        let base = base_of(
            &[("problems.non_error_throw", 3), ("errors.throw_string", 7)],
            "r1",
        );
        let now = base_of(&[], "r1");
        let d = compare(&now, &base);
        assert_eq!(d.verdict, Verdict::Ok);
        // 两条都降了，但都列出来（看得到「降了多少」）
        assert_eq!(d.rows.len(), 2);
        assert!(d.rows.iter().all(|r| r.delta() < 0));
    }

    #[test]
    fn new_key_counts_from_zero() {
        let base = base_of(&[], "r1");
        let now = base_of(&[("problems.throws_mismatch", 2)], "r1");
        let d = compare(&now, &base);
        assert_eq!(d.verdict, Verdict::Grown);
        assert_eq!(d.rows[0].base, 0);
    }

    #[test]
    fn rev_mismatch_is_stale_not_failure() {
        let base = base_of(&[("debt.rows", 1)], "old0000");
        let now = base_of(&[("debt.rows", 1)], "new1111");
        let d = compare(&now, &base);
        assert!(d.stale);
        assert_eq!(d.verdict, Verdict::Ok);
        assert!(d.line().contains("stale"));
    }

    #[test]
    fn empty_rev_is_not_stale() {
        let base = base_of(&[], "");
        let now = base_of(&[], "abc");
        assert!(!compare(&now, &base).stale);
    }

    #[test]
    fn of_collects_problem_counts() {
        let r = Report {
            corpus_rev: "rev1234".to_string(),
            problems: vec![
                crate::report::Problem {
                    kind: ProblemKind::NonErrorThrow,
                    file: "a.js".to_string(),
                    line: 1,
                    col: 1,
                    detail: "x".to_string(),
                    severity: Severity::Block,
                },
                crate::report::Problem {
                    kind: ProblemKind::NonErrorThrow,
                    file: "a.js".to_string(),
                    line: 2,
                    col: 1,
                    detail: "y".to_string(),
                    severity: Severity::Warn,
                },
            ],
            ..Report::default()
        };
        let b = Baseline::of(&r);
        assert_eq!(b.metrics["problems.non_error_throw"], 2);
        assert_eq!(b.metrics["problems.non_error_throw.block"], 1);
        assert_eq!(b.metrics["debt.rows"], 0);
        assert_eq!(b.corpus_rev, "rev1234");
        assert_eq!(b.schema, SCHEMA);
    }
}
