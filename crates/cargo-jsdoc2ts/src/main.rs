//! `cargo jsdoc2ts <subcommand>` 入口。
//!
//! 三条硬约束：bin 名固定 `cargo-jsdoc2ts`；入口 strip `argv[1] == "jsdoc2ts"`；
//! `build` 只编排、不做类型判断。

use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "\
用法: cargo jsdoc2ts <子命令> --config <jsdoc2ts.toml>

子命令:
  analyze    解析全语料 + 三条冻结检查，输出 Report
  fix        转译出 out/ts/*.ts，并在投影侧做语义无损的机械修复（--out 可指定目录）
             --write-back：把这些修复也写回语料 JS（默认只落在 out/ts）
  transpile  analyze 门禁 → fix → bun fmt → bun x tsc（类型验收）
             --file <相对路径>：只按该文件的 tsc 结果定性（如 --file js/sync），用于逐文件清零
  report     渲染 MISSING_ANNOTATION.md / PROBLEMS.md
  baseline   按当前报告写基线文件（--out 可指定路径）

本工具只负责转 TS 与类型验收；入口注册表与可执行二进制（--compile --aot）
由入口项目生成，故不提供 build 子命令。
";

struct Args {
    cmd: String,
    config: PathBuf,
    json: Option<PathBuf>,
    md: Option<PathBuf>,
    mode: Option<String>,
    out: Option<PathBuf>,
    /// 把投影侧的机械修复也写回语料 JS（默认只改 `out/ts`）
    write_back: bool,
    file: Option<String>,
}

fn parse_args() -> Result<Args, String> {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    // cargo 调用子命令时 argv[1] 是子命令名本身
    let mut it = raw.into_iter().peekable();
    if it.peek().map(|s| s.as_str()) == Some("jsdoc2ts") {
        it.next();
    }

    let mut cmd = None;
    let mut config = None;
    let mut json = None;
    let mut md = None;
    let mut mode = None;
    let mut out = None;
    let mut write_back = false;
    let mut file: Option<String> = None;

    while let Some(a) = it.next() {
        match a.as_str() {
            "-h" | "--help" => return Err("help".to_string()),
            "--config" | "-c" => config = it.next().map(PathBuf::from),
            "--json" => json = it.next().map(PathBuf::from),
            "--md" => md = it.next().map(PathBuf::from),
            "--mode" => mode = it.next(),
            "--out" | "-o" => out = it.next().map(PathBuf::from),
            "--write-back" => write_back = true,
            "--fix" => return Err("`--fix` 已更名为 `--write-back`".to_string()),
            "--file" => file = it.next(),
            other if other.starts_with("--file=") => {
                file = Some(other["--file=".len()..].to_string())
            }
            other if other.starts_with("--config=") => {
                config = Some(PathBuf::from(&other["--config=".len()..]))
            }
            other if other.starts_with("--json=") => {
                json = Some(PathBuf::from(&other["--json=".len()..]))
            }
            other if other.starts_with("--md=") => {
                md = Some(PathBuf::from(&other["--md=".len()..]))
            }
            other if other.starts_with("--") => {
                // fail-close：`--confg` 这类拼错参数若只 warn，会带着默认值静默跑完
                return Err(format!("未识别的参数 {other}"));
            }
            other => cmd = Some(other.to_string()),
        }
    }

    Ok(Args {
        cmd: cmd.ok_or("缺少子命令")?,
        config: config.ok_or("缺少 --config")?,
        json,
        md,
        mode,
        out,
        write_back,
        file,
    })
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(a) => a,
        Err(msg) => {
            if msg != "help" {
                eprintln!("error: {msg}\n");
            }
            print!("{USAGE}");
            return if msg == "help" {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(2)
            };
        }
    };

    if let Some(m) = &args.mode {
        if m != "loose" {
            eprintln!("error: --mode 只允许 loose（单向降档）");
            return ExitCode::from(2);
        }
        eprintln!("note: --mode loose 生效，冻结检查只报警不阻断");
    }

    match args.cmd.as_str() {
        "analyze" => cmd_analyze(&args),
        "report" => cmd_report(&args),
        "fix" => cmd_fix(&args),
        "transpile" => cmd_transpile(&args),
        "build" => {
            eprintln!("error: 本工具只负责转 TS；可执行二进制（含 --aot）由入口项目生成");
            ExitCode::from(2)
        }
        "apply" | "check" => {
            let new = if args.cmd == "apply" {
                "fix"
            } else {
                "transpile"
            };
            eprintln!(
                "error: 子命令 `{}` 已更名为 `{new}`（`--fix` 改为 `--write-back`）\n",
                args.cmd
            );
            print!("{USAGE}");
            ExitCode::from(2)
        }
        "baseline" => cmd_baseline(&args),
        other => {
            eprintln!("error: 未知子命令 `{other}`\n");
            print!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

/// 基线比对：打印 diff，返回「是否回归」。
fn report_baseline(args: &Args, report: &jsdoc2ts::Report) -> Result<bool, ExitCode> {
    let diff = match jsdoc2ts::baseline_check(&args.config, report) {
        Ok(Some(d)) => d,
        Ok(None) => return Ok(false),
        Err(e) => {
            eprintln!("error: {e}");
            return Err(ExitCode::from(2));
        }
    };
    println!("{}", diff.line());
    for r in diff.grown() {
        println!("  +{} {} {} → {}", r.delta(), r.key, r.base, r.now);
    }
    for r in diff.rows.iter().filter(|r| r.now < r.base).take(5) {
        println!("  -{} {} {} → {}", r.base - r.now, r.key, r.base, r.now);
    }
    if diff.stale {
        eprintln!(
            "warn: 基线与当前语料不是同一快照（base={} now={}），结论只作参考、不挡门禁",
            diff.base_rev, diff.now_rev
        );
    }
    let regressed = diff.rows.iter().any(|r| r.regressed());
    Ok(!diff.stale && regressed)
}

fn cmd_analyze(args: &Args) -> ExitCode {
    let report = match jsdoc2ts::analyze(&args.config) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };

    if !report.corpus_rev.is_empty() {
        println!("corpus_rev={}", report.corpus_rev);
    }
    print!("{}", report.summary());

    for p in report.problems.iter().take(20) {
        println!(
            "  {} {}:{}:{} {}",
            p.kind.code(),
            p.file,
            p.line,
            p.col,
            p.detail
        );
    }
    if report.problems.len() > 20 {
        println!("  ... 其余 {} 条见 JSON", report.problems.len() - 20);
    }

    if let Some(path) = &args.json {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        match serde_json::to_string_pretty(&report) {
            Ok(s) => {
                if let Err(e) = std::fs::write(path, s) {
                    eprintln!("error: 写 {} 失败: {e}", path.display());
                    return ExitCode::from(2);
                }
                println!("report → {}", path.display());
            }
            Err(e) => {
                eprintln!("error: 序列化失败: {e}");
                return ExitCode::from(2);
            }
        }
    }

    if let Some(path) = &args.md {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(e) = std::fs::write(path, jsdoc2ts::render_debt_md(&report)) {
            eprintln!("error: 写 {} 失败: {e}", path.display());
            return ExitCode::from(2);
        }
        println!("debt → {}", path.display());
    }

    let blocking = report.strict && args.mode.is_none() && report.has_blocking();
    // 基线回归：strict 且非 loose 时与阻断同级（stale 不挡门禁）
    let regressed = match report_baseline(args, &report) {
        Ok(r) => r,
        Err(code) => return code,
    };
    let baseline_blocking = report.strict && args.mode.is_none() && regressed;
    if blocking {
        eprintln!("fail-close: strict 模式下冻结检查或错误侧阻断命中，退出码 1");
    }
    if baseline_blocking {
        eprintln!("fail-close: 债务相对 baseline 上涨，退出码 1");
    }
    if blocking || baseline_blocking {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

/// `fix`：把 JSDoc + JS 内联改写成 TS，并在投影侧做语义无损的机械修复。
fn cmd_fix(args: &Args) -> ExitCode {
    let out = args.out.clone();
    match jsdoc2ts::apply::run(&args.config, out.as_deref(), args.write_back) {
        Ok(rep) => {
            println!("{}", rep.line());
            for e in rep.errors.iter().take(10) {
                println!("  error: {e}");
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(2)
        }
    }
}

/// `transpile`：analyze 门禁 → fix → `bun fmt` → `bun x tsc`。
fn cmd_transpile(args: &Args) -> ExitCode {
    // 门禁先行：冻结检查 / 错误侧阻断命中就不进 apply，避免拿废产物去编译
    let report = match jsdoc2ts::analyze(&args.config) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    print!("{}", report.summary());
    if report.strict && args.mode.is_none() && report.has_blocking() {
        eprintln!("fail-close: 门禁命中，不进 fix（--mode loose 可放行）");
        return ExitCode::from(1);
    }
    let regressed = match report_baseline(args, &report) {
        Ok(r) => r,
        Err(code) => return code,
    };
    if regressed && report.strict && args.mode.is_none() {
        eprintln!("fail-close: 债务相对 baseline 上涨，不进 fix");
        return ExitCode::from(1);
    }

    let rep = match jsdoc2ts::orch::transpile(
        &args.config,
        args.out.as_deref(),
        args.write_back,
        args.file.as_deref(),
    ) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    for s in &rep.steps {
        println!(
            "{:<8} {} {}",
            s.name,
            if s.ok { "ok  " } else { "FAIL" },
            s.detail
        );
    }
    if rep.ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

/// `report`：只出 Markdown 账本，不做门禁判定。
fn cmd_report(args: &Args) -> ExitCode {
    let report = match jsdoc2ts::analyze(&args.config) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    print!("{}", report.summary());
    let md = match &args.md {
        Some(p) => p.clone(),
        None => PathBuf::from("MISSING_ANNOTATION.md"),
    };
    if let Some(dir) = md.parent() {
        if !dir.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(dir);
        }
    }
    if let Err(e) = std::fs::write(&md, jsdoc2ts::render_debt_md(&report)) {
        eprintln!("error: 写 {} 失败: {e}", md.display());
        return ExitCode::from(2);
    }
    println!("debt → {}", md.display());
    ExitCode::SUCCESS
}

/// `baseline`：按当前报告写基线文件（不改语料、不改产物）。
fn cmd_baseline(args: &Args) -> ExitCode {
    let report = match jsdoc2ts::analyze(&args.config) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    print!("{}", report.summary());
    match jsdoc2ts::baseline_write(&args.config, &report, args.out.as_deref()) {
        Ok(p) => {
            println!("baseline → {}", p.display());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(2)
        }
    }
}
