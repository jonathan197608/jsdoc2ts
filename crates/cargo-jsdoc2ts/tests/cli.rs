//! CLI 层：`analyze` 的退出码与 `[gate] baseline` 的联动（库侧语义见 `jsdoc2ts` 的 `baseline_gate.rs`）。
//!
//! 夹具是一个**只产警告**的语料：一个未导出函数里 `throw "boom"`，同文件有 `catch` 承接，
//! 于是 `non_error_throw` 记 warn、`missing_annotation` 记 1 行债务 —— 严格模式下没有任何
//! 阻断项，`analyze` 退出码 0。这样基线上涨导致的退出码 1 才能和「语料本身有阻断」区分开。

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_cargo-jsdoc2ts");

const ROUTE_JS: &str =
    "function go() {\n  try {\n    throw \"boom\";\n  } catch (e) {\n    return e;\n  }\n}\ngo();\n";

struct Case {
    dir: PathBuf,
}

impl Case {
    fn new(tag: &str) -> Case {
        let dir = std::env::temp_dir().join(format!("jsdoc2ts-cli-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("corpus/routes")).unwrap();
        fs::write(dir.join("corpus/routes/1.js"), ROUTE_JS).unwrap();
        Case { dir }
    }

    /// `baseline` 为配置里的 `[gate] baseline`（相对配置文件目录，空 = 停用）。
    fn config(&self, baseline: &str) -> PathBuf {
        let p = self.dir.join("jsdoc2ts.toml");
        fs::write(
            &p,
            format!(
                "[tool]\nversion = \"0.1.2\"\n\n[corpus]\nroot = \"corpus\"\n\n\
                 [[entry]]\npath = \"routes\"\nkind = \"route\"\n\n\
                 [gate]\nmode = \"strict\"\nbaseline = \"{baseline}\"\n"
            ),
        )
        .unwrap();
        p
    }

    fn run(&self, args: &[String]) -> Output {
        let refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        Command::new(BIN)
            .args(refs)
            .current_dir(&self.dir)
            .output()
            .expect("cargo-jsdoc2ts 应可执行")
    }

    fn analyze(&self, cfg: &Path, extra: &[&str]) -> Output {
        let mut a = vec![
            "jsdoc2ts".to_string(),
            "analyze".to_string(),
            "--config".to_string(),
            cfg.to_string_lossy().to_string(),
        ];
        a.extend(extra.iter().map(|s| s.to_string()));
        self.run(&a)
    }

    fn write_baseline(&self, cfg: &Path) -> Output {
        self.run(&[
            "jsdoc2ts".to_string(),
            "baseline".to_string(),
            "--config".to_string(),
            cfg.to_string_lossy().to_string(),
        ])
    }
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn code(o: &Output) -> i32 {
    o.status.code().unwrap_or(-1)
}

/// 把基线里某一项的数值改掉，制造「当前值相对基线上涨」。
fn tamper(path: &Path, from: &str, to: &str) {
    let raw = fs::read_to_string(path).unwrap();
    let hit = raw.replace(from, to);
    assert_ne!(raw, hit, "基线里找不到 `{from}`，夹具已与实现脱节");
    fs::write(path, hit).unwrap();
}

#[test]
fn missing_config_exits_2() {
    let c = Case::new("nocfg");
    let o = c.run(&[
        "jsdoc2ts".to_string(),
        "analyze".to_string(),
        "--config".to_string(),
        "nope.toml".to_string(),
    ]);
    assert_eq!(code(&o), 2, "output = {}", text(&o));
}

#[test]
fn unknown_flag_exits_2() {
    let c = Case::new("badarg");
    let cfg = c.config("");
    // 拼错的参数必须挡住：只 warn 会带着默认值静默跑完
    let o = c.analyze(&cfg, &["--strict"]);
    assert_eq!(code(&o), 2, "output = {}", text(&o));
    assert!(text(&o).contains("未识别的参数"), "output = {}", text(&o));
}

#[test]
fn baseline_file_missing_exits_2_with_hint() {
    let c = Case::new("nobase");
    let cfg = c.config("baseline.json");
    let o = c.analyze(&cfg, &[]);
    assert_eq!(code(&o), 2, "output = {}", text(&o));
    assert!(
        text(&o).contains("cargo jsdoc2ts baseline"),
        "output = {}",
        text(&o)
    );
}

#[test]
fn write_then_analyze_is_green() {
    let c = Case::new("green");
    let cfg = c.config("baseline.json");

    let b = c.write_baseline(&cfg);
    assert_eq!(code(&b), 0, "output = {}", text(&b));
    assert!(c.dir.join("baseline.json").is_file());

    let o = c.analyze(&cfg, &[]);
    assert_eq!(code(&o), 0, "output = {}", text(&o));
    assert!(
        text(&o).contains("baseline: up=0 down=0 ok"),
        "output = {}",
        text(&o)
    );
}

#[test]
fn regression_exits_1() {
    let c = Case::new("regress");
    let cfg = c.config("baseline.json");
    c.write_baseline(&cfg);
    tamper(
        &c.dir.join("baseline.json"),
        "\"errors.throw_string\": 1",
        "\"errors.throw_string\": 0",
    );

    let o = c.analyze(&cfg, &[]);
    assert_eq!(code(&o), 1, "output = {}", text(&o));
    assert!(text(&o).contains("REGRESSED"), "output = {}", text(&o));
    assert!(
        text(&o).contains("债务相对 baseline 上涨"),
        "output = {}",
        text(&o)
    );
}

#[test]
fn regression_ignored_in_loose_mode() {
    let c = Case::new("loose");
    let cfg = c.config("baseline.json");
    c.write_baseline(&cfg);
    tamper(
        &c.dir.join("baseline.json"),
        "\"errors.throw_string\": 1",
        "\"errors.throw_string\": 0",
    );

    // `--mode loose` 是单向降档：只报不挡
    let o = c.analyze(&cfg, &["--mode", "loose"]);
    assert_eq!(code(&o), 0, "output = {}", text(&o));
    assert!(text(&o).contains("REGRESSED"), "output = {}", text(&o));
}

#[test]
fn foreign_corpus_rev_is_stale_but_green() {
    let c = Case::new("stale");
    // stale 判定要求「两边 rev 都非空且不等」；`.corpus-rev` 读的是**配置文件所在目录**
    fs::write(c.dir.join(".corpus-rev"), "abc1234\n").unwrap();
    let cfg = c.config("baseline.json");
    c.write_baseline(&cfg);
    tamper(
        &c.dir.join("baseline.json"),
        "\"corpus_rev\": \"abc1234\"",
        "\"corpus_rev\": \"deadbee\"",
    );

    let o = c.analyze(&cfg, &[]);
    assert_eq!(code(&o), 0, "output = {}", text(&o));
    assert!(text(&o).contains("[stale:"), "output = {}", text(&o));
}

#[test]
fn baseline_out_override() {
    let c = Case::new("out");
    let cfg = c.config("");
    let out = c.dir.join("alt/guarded.json");
    let o = c.run(&[
        "jsdoc2ts".to_string(),
        "baseline".to_string(),
        "--config".to_string(),
        cfg.to_string_lossy().to_string(),
        "--out".to_string(),
        out.to_string_lossy().to_string(),
    ]);
    assert_eq!(code(&o), 0, "output = {}", text(&o));
    assert!(out.is_file(), "--out 应把基线写到指定路径");

    // 未配 `[gate] baseline` 时不动门禁：日志里不该出现 baseline 行
    let a = c.analyze(&cfg, &[]);
    assert_eq!(code(&a), 0, "output = {}", text(&a));
    assert!(!text(&a).contains("baseline:"), "output = {}", text(&a));
}

#[test]
fn report_written_on_request() {
    let c = Case::new("report");
    let cfg = c.config("");
    let json = c.dir.join("out/report.json");
    let md = c.dir.join("out/MISSING_ANNOTATION.md");
    let o = c.analyze(
        &cfg,
        &[
            "--json",
            &json.to_string_lossy(),
            "--md",
            &md.to_string_lossy(),
        ],
    );
    assert_eq!(code(&o), 0, "output = {}", text(&o));
    assert!(json.is_file() && md.is_file());
    let rep = fs::read_to_string(&json).unwrap();
    assert!(rep.contains("\"problems\""), "report 应是完整 JSON");
}
