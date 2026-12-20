//! `[gate] baseline` 端到端：配置 → 落地路径 → 缺文件即错 → 只许降 → 落盘可复读。
//!
//! 只覆盖库侧（`baseline::check` / `baseline_write` / `baseline_check`）；
//! 退出码由 `crates/cargo-jsdoc2ts/tests/cli.rs` 用真二进制覆盖。

use std::fs;
use std::path::{Path, PathBuf};

use jsdoc2ts::baseline::{self, Baseline, Verdict, SCHEMA};
use jsdoc2ts::config::Config;
use jsdoc2ts::report::{Problem, ProblemKind, Report, Severity};

fn tmp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("jsdoc2ts-baseline-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn cfg_with(dir: &Path, baseline_rel: &str) -> PathBuf {
    let p = dir.join("jsdoc2ts.toml");
    fs::write(
        &p,
        format!("[corpus]\nroot = \".\"\n\n[gate]\nbaseline = \"{baseline_rel}\"\n"),
    )
    .unwrap();
    p
}

fn report_with_problems(n: usize) -> Report {
    report_mixed(n, 0)
}

/// `block` 条阻断 + `warn` 条警告，用来看「总数 / 阻断数」两个键的记法。
fn report_mixed(block: usize, warn: usize) -> Report {
    let mk = |i: usize, sev: Severity| Problem {
        kind: ProblemKind::NonErrorThrow,
        file: "a.js".to_string(),
        line: i as u32 + 1,
        col: 1,
        detail: "throw non-error".to_string(),
        severity: sev,
    };
    Report {
        corpus_rev: "rev1234".to_string(),
        problems: (0..block)
            .map(|i| mk(i, Severity::Block))
            .chain((block..block + warn).map(|i| mk(i, Severity::Warn)))
            .collect(),
        ..Report::default()
    }
}

#[test]
fn gate_off_returns_none() {
    let d = tmp("off");
    let cfg = cfg_with(&d, "");
    let r = report_with_problems(3);
    assert!(baseline::check(&Config::load_ok(&cfg), &d, &r)
        .unwrap()
        .is_none());

    // `baseline_write` 在未配置时落到配置目录下的 baseline.json
    let out = jsdoc2ts::baseline_write(&cfg, &r, None).unwrap();
    assert_eq!(out, d.join("baseline.json"));
    assert!(out.is_file());
}

#[test]
fn missing_file_is_config_error() {
    let d = tmp("missing");
    let cfg = cfg_with(&d, "baseline.json");
    let r = report_with_problems(1);
    let err = baseline::check(&Config::load_ok(&cfg), &d, &r).unwrap_err();
    assert!(err.contains("baseline.json"), "err = {err}");
    // 报错必须给两条出路：生成基线，或把配置置空
    assert!(err.contains("cargo jsdoc2ts baseline"), "err = {err}");
    assert!(err.contains("置空"), "err = {err}");
}

#[test]
fn write_then_check_is_clean() {
    let d = tmp("roundtrip");
    let cfg = cfg_with(&d, "baseline.json");
    let r = report_mixed(4, 1);

    let path = jsdoc2ts::baseline_write(&cfg, &r, None).unwrap();
    let b = Baseline::load(&path).unwrap();
    assert_eq!(b.schema, SCHEMA);
    assert_eq!(b.corpus_rev, "rev1234");
    // 总数额外记一条「其中阻断数」；两者相等时只记总数（warn 在本工具里不挡门禁）
    assert_eq!(b.metrics["problems.non_error_throw"], 5);
    assert_eq!(b.metrics["problems.non_error_throw.block"], 4);
    // 规模类键不进基线：语料正常增长不该判红
    assert!(!b
        .metrics
        .keys()
        .any(|k| k.starts_with("files") || k.starts_with("slots")));

    let diff = jsdoc2ts::baseline_check(&cfg, &r).unwrap().unwrap();
    assert_eq!(diff.verdict, Verdict::Ok);
    assert_eq!(diff.grown().count(), 0);
    assert_eq!(diff.line(), "baseline: up=0 down=0 ok");
}

#[test]
fn growth_is_regression() {
    let d = tmp("growth");
    let cfg = cfg_with(&d, "baseline.json");
    jsdoc2ts::baseline_write(&cfg, &report_with_problems(2), None).unwrap();

    let diff = jsdoc2ts::baseline_check(&cfg, &report_with_problems(4))
        .unwrap()
        .unwrap();
    assert_eq!(diff.verdict, Verdict::Grown);
    let grown: Vec<_> = diff.grown().collect();
    assert_eq!(grown.len(), 1);
    assert_eq!(grown[0].key, "problems.non_error_throw");
    assert_eq!(grown[0].base, 2);
    assert_eq!(grown[0].now, 4);
    assert_eq!(grown[0].delta(), 2);
    assert!(diff.line().contains("REGRESSED"), "line = {}", diff.line());
}

#[test]
fn decrease_is_ok_but_visible() {
    let d = tmp("decrease");
    let cfg = cfg_with(&d, "baseline.json");
    jsdoc2ts::baseline_write(&cfg, &report_with_problems(6), None).unwrap();

    let diff = jsdoc2ts::baseline_check(&cfg, &report_with_problems(4))
        .unwrap()
        .unwrap();
    assert_eq!(diff.verdict, Verdict::Ok);
    assert_eq!(diff.line(), "baseline: up=0 down=1 ok");
}

#[test]
fn rev_mismatch_is_stale_not_red() {
    let d = tmp("stale");
    let cfg = cfg_with(&d, "baseline.json");
    let old = report_with_problems(2);
    jsdoc2ts::baseline_write(&cfg, &old, None).unwrap();

    let mut now = report_with_problems(2);
    now.corpus_rev = "deadbee".to_string();
    let diff = jsdoc2ts::baseline_check(&cfg, &now).unwrap().unwrap();
    assert!(diff.stale);
    assert_eq!(diff.verdict, Verdict::Ok);
    assert!(
        diff.line().contains("[stale: base=rev1234 now=deadbee]"),
        "line = {}",
        diff.line()
    );
}

#[test]
fn path_precedence() {
    let d = tmp("path");
    let cfg = cfg_with(&d, "sub/base.json");
    let c = Config::load_ok(&cfg);
    assert_eq!(baseline::path_of(&c, &d, None), d.join("sub/base.json"));
    let forced = d.join("elsewhere/x.json");
    assert_eq!(baseline::path_of(&c, &d, Some(&forced)), forced);

    let off = cfg_with(&d, "");
    assert_eq!(
        baseline::path_of(&Config::load_ok(&off), &d, None),
        d.join("baseline.json")
    );
}

#[test]
fn future_schema_is_rejected() {
    let d = tmp("schema");
    let p = d.join("baseline.json");
    fs::write(
        &p,
        r#"{"schema":99,"tool_version":"x","corpus_rev":"","metrics":{}}"#,
    )
    .unwrap();
    let err = Baseline::load(&p).unwrap_err();
    assert!(err.contains("schema=99"), "err = {err}");
    assert!(err.contains("请升级工具"), "err = {err}");
}

/// 读配置的小包装：测试里只关心 `[gate] baseline`，读失败即断言失败。
trait LoadOk {
    fn load_ok(path: &Path) -> jsdoc2ts::config::Config;
}

impl LoadOk for jsdoc2ts::config::Config {
    fn load_ok(path: &Path) -> jsdoc2ts::config::Config {
        jsdoc2ts::config::Config::load(path)
            .expect("配置应可解析")
            .0
    }
}
