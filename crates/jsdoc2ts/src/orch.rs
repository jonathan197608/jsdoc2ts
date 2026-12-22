//! `check` 编排：apply → `bun fmt` → `bun x tsc`。
//!
//! 本工具只负责两件事：**转 TS** 和**类型验收**。入口注册表（ROUTES）与可执行
//! 二进制（`--compile [--aot]`）由入口项目生成，不在本工具职责内。
//!
//! 类型验收的唯一口径是 `tsc`（`tsc` 在真实语料上比 `bun build --aot` 多报约 21%，
//! 是后者的严超集）。`--aot` 只作终局验收，不进编排。
//!
//! bun 1.5.0 实测下来的命令口径（与官网 `bun.com/docs/format` 一致）：
//!
//! - `bun fmt` 会跳过 `.gitignore` / `.git/info/exclude` 里的文件，而 `out/ts` 是
//!   纯中间产物、必然被忽略 —— 必须显式传 `--ignore-path <空文件>` 才格式化得到。
//!   同时要 `--no-script`：仓库里一旦有 `package.json` 的 `fmt` 脚本，`bun fmt`
//!   会转去跑那个脚本。
//! - `bun fmt --check` 的退出码是硬契约：`0` 干净、`1` 有文件要格式化、`2` 出错；
//!   写模式的退出码不作判据（历史上观测到过 2），所以"格式化 + 幂等校验"分两步跑。

use crate::config::Config;
use std::path::{Path, PathBuf};
use std::process::Command;

/// 一步编排的结果。
pub struct Step {
    pub name: &'static str,
    pub ok: bool,
    pub detail: String,
}

pub struct OrchReport {
    pub steps: Vec<Step>,
    /// 恒为 `None`：二进制由入口项目产出，本工具不再落 bin。
    pub bin: Option<PathBuf>,
}

impl OrchReport {
    pub fn ok(&self) -> bool {
        self.steps.iter().all(|s| s.ok)
    }

    pub fn failed(&self) -> Option<&Step> {
        self.steps.iter().find(|s| !s.ok)
    }
}

/// `transpile`：fix → `bun fmt` → `bun x tsc`（类型验收）。
///
/// `only` 给定时只按该文件的 tsc 结果定性（输出目录内相对路径，如 `js/sync`），
/// 用于逐文件清零：单文件 0 错即视作这一步通过。
pub fn transpile(
    config_path: &Path,
    out_override: Option<&Path>,
    write_back: bool,
    only: Option<&str>,
) -> Result<OrchReport, String> {
    run(config_path, out_override, write_back, only)
}

fn run(
    config_path: &Path,
    out_override: Option<&Path>,
    write_back: bool,
    only: Option<&str>,
) -> Result<OrchReport, String> {
    let (cfg, base) = Config::load(config_path).map_err(|e| e.to_string())?;
    // 子进程 cwd 就是 `base`，所以传给 bun 的路径必须绝对化，否则 `dev/out/ts` 会解成 `dev/dev/out/ts`
    let base = std::path::absolute(&base).unwrap_or(base);
    let mut steps: Vec<Step> = Vec::new();

    // ① fix
    let rep =
        crate::apply::run(config_path, out_override, write_back).map_err(|e| e.to_string())?;
    steps.push(Step {
        name: "fix",
        ok: rep.errors.is_empty(),
        detail: rep.line(),
    });
    if !rep.errors.is_empty() {
        return Ok(OrchReport { steps, bin: None });
    }

    let ts_dir = match out_override {
        Some(p) => p.to_path_buf(),
        None => base.join(&cfg.apply.out),
    };
    let bun = cfg.gate.bun.clone();

    // ② bun fmt：写入 + `--check`，最多跑 3 轮
    //
    // 1.5.0 实测三条硬事实：
    //   - `out/ts` 落在 `.gitignore` 内，bun fmt 默认整目录跳过（打印
    //     `Formatted 0 files, 0 unchanged`），必须 `--ignore-path <空文件>` 顶掉默认忽略；
    //   - 写模式的退出码不作判据（`0` 正常、`2` 也可能出现），唯一的契约是
    //     `--check`：`0` 干净 / `1` 有文件要格式化 / `2` 出错；
    //   - 目录模式**单轮不收敛**：一轮写完后仍有 3~5 个文件被 `--check` 点名，
    //     第二轮写完才 `All N files are formatted.`。
    let ignore = ts_dir.parent().unwrap_or(&ts_dir).join(".fmtignore");
    if !ignore.exists() {
        let _ = std::fs::write(&ignore, "");
    }
    let ignore_s = ignore.to_string_lossy().to_string();
    let dir_s = ts_dir.to_string_lossy().to_string();
    let mut passes: i32 = 0;
    let mut last = String::new();
    let mut clean = false;
    for _ in 0..3 {
        passes += 1;
        let w = run_cmd(
            &bun,
            &["fmt", "--no-script", "--ignore-path", &ignore_s, &dir_s],
            &base,
        );
        if w.code != 0 {
            last = format!("exit={} {}", w.code, first_line(&w.stderr));
            passes = -passes;
            break;
        }
        let c = run_cmd(
            &bun,
            &[
                "fmt",
                "--no-script",
                "--check",
                "--ignore-path",
                &ignore_s,
                &dir_s,
            ],
            &base,
        );
        last = last_line(&c.stdout)
            .or_else(|| last_line(&c.stderr))
            .unwrap_or_default();
        if c.code == 0 {
            clean = true;
            break;
        }
        if c.code != 1 {
            passes = -passes;
            break;
        }
    }
    steps.push(Step {
        name: "fmt",
        ok: clean,
        detail: format!(
            "{}passes={} {}",
            if passes < 0 { "error " } else { "" },
            passes.abs(),
            last
        ),
    });
    if !clean {
        return Ok(OrchReport { steps, bin: None });
    }

    // ③ bun x tsc：唯一的类型验收口径
    let tsconfig = ts_dir.join("tsconfig.json");
    let config_s = tsconfig.to_string_lossy().to_string();
    let t = run_cmd(
        &bun,
        &["x", "tsc", "-p", &config_s, "--pretty", "false"],
        &base,
    );
    let errors = t.stdout.matches("error TS").count() + t.stderr.matches("error TS").count();
    // `--file`：只按目标文件的错误定性。全量 tsc 只跑 0.3s，不值得为单文件另起一次
    // （单文件 tsc 会丢掉跨文件上下文，误报比全量还多）。
    let (ok, detail) = match only {
        Some(raw) => {
            let needle = normalize_only(raw);
            let lines: Vec<&str> = t
                .stdout
                .lines()
                .chain(t.stderr.lines())
                .filter(|l| l.contains("error TS") && l.contains(&needle))
                .collect();
            if lines.is_empty() {
                (
                    true,
                    format!(
                        "{} 0 errors（全量 {errors}）",
                        needle.trim_start_matches('/')
                    ),
                )
            } else {
                (
                    false,
                    format!(
                        "{} errors={} | {}",
                        needle.trim_start_matches('/'),
                        lines.len(),
                        lines[0].trim()
                    ),
                )
            }
        }
        None => {
            let tsc_ok = t.code == 0 && errors == 0;
            let detail = if tsc_ok {
                "exit=0 类型干净".to_string()
            } else {
                format!(
                    "exit={} errors={} | {}",
                    t.code,
                    errors,
                    first_ts_error(&t.stdout, &t.stderr)
                )
            };
            (tsc_ok, detail)
        }
    };
    steps.push(Step {
        name: "tsc",
        ok,
        detail,
    });

    Ok(OrchReport { steps, bin: None })
}

struct CmdOut {
    code: i32,
    stdout: String,
    stderr: String,
}

fn run_cmd(prog: &str, args: &[&str], cwd: &Path) -> CmdOut {
    // Windows 上 `bun` 常是 `bun.cmd` 垫片：`Command::new("bun")` 不做 PATHEXT 解析，
    // 必须先 `where` 出真实路径，`.cmd/.bat` 还要过一层 `cmd /C`。
    let real = resolve_prog(prog);
    let script = real
        .as_deref()
        .and_then(|p| p.extension())
        .and_then(|e| e.to_str())
        .map(|e| {
            let e = e.to_ascii_lowercase();
            e == "cmd" || e == "bat"
        })
        .unwrap_or(false);
    let out = match real.as_deref() {
        Some(p) if script => {
            let mut c = Command::new("cmd");
            c.arg("/C").arg(p);
            c.args(args);
            c.current_dir(cwd).output()
        }
        Some(p) => Command::new(p).args(args).current_dir(cwd).output(),
        None => Command::new(prog).args(args).current_dir(cwd).output(),
    };
    match out {
        Ok(o) => CmdOut {
            code: o.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&o.stdout).to_string(),
            stderr: String::from_utf8_lossy(&o.stderr).to_string(),
        },
        Err(e) => CmdOut {
            code: -1,
            stdout: String::new(),
            stderr: format!("{prog}: {e}"),
        },
    }
}

/// `where <prog>` 拿真实路径（Windows 才需要；其它平台原样返回 None）。
///
/// `where bun` 的第一行常是无扩展名的 POSIX 垫片（CreateProcess 会报 error 193），
/// 所以按 `exe > cmd > bat` 挑第一个可执行扩展名，挑不到就当没解析到。
fn resolve_prog(prog: &str) -> Option<PathBuf> {
    if !cfg!(windows) || prog.contains('\\') || prog.contains('/') {
        return None;
    }
    let o = Command::new("where").arg(prog).output().ok()?;
    if !o.status.success() {
        return None;
    }
    let lines: Vec<String> = String::from_utf8_lossy(&o.stdout)
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect();
    for want in ["exe", "cmd", "bat"] {
        if let Some(l) = lines.iter().find(|l| {
            Path::new(l)
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case(want))
                .unwrap_or(false)
        }) {
            return Some(PathBuf::from(l));
        }
    }
    None
}

fn first_line(s: &str) -> String {
    s.lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim()
        .to_string()
}

/// `bun fmt --check` 的结论行在最后（`All 437 files are formatted.` /
/// `2 files need formatting. Run bun fmt to fix it.`）。
fn last_line(s: &str) -> Option<String> {
    s.lines()
        .map(|l| l.trim())
        .rfind(|l| !l.is_empty())
        .map(|l| l.to_string())
}

/// tsc 的错误形如 `out/ts/func/ai_gen.ts(140,11): error TS2365: ...`，取第一条当摘要。
fn first_ts_error(stdout: &str, stderr: &str) -> String {
    stdout
        .lines()
        .chain(stderr.lines())
        .map(|l| l.trim())
        .find(|l| l.contains("error TS"))
        .unwrap_or("")
        .to_string()
}

/// `--file` 的输入归一化成 tsc 输出里可匹配的片段（`out/ts/js/sync.ts` → `/js/sync.ts`）。
fn normalize_only(raw: &str) -> String {
    let mut s = raw.replace('\\', "/");
    for pfx in ["out/ts/", "./out/ts/"] {
        if let Some(rest) = s.strip_prefix(pfx) {
            s = rest.to_string();
            break;
        }
    }
    if !s.ends_with(".ts") {
        s.push_str(".ts");
    }
    format!("/{}", s.trim_start_matches('/'))
}
