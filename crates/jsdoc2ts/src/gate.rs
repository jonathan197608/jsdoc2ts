//! ① 阶段的三条冻结检查（fail-close）。全部基于 AST，不用正则。
//!
//! | 检查 | ProblemKind | 判定 |
//! |---|---|---|
//! | Node 内建模块 | `node_builtin_import` | `node:` 前缀或命中内建名单 |
//! | 别名解析不到 | `unresolved_import` | 非相对、非内建、不在 `[alias]` 表内 |
//! | 模块语法混用 | `mixed_module_syntax` | 同文件既有 ESM 声明又有 `require(` |

use crate::corpus::SourceFile;
use crate::report::{Problem, ProblemKind};
use oxc_allocator::Allocator;
use oxc_ast::ast::*;
use oxc_ast_visit::{walk, Visit};
use oxc_parser::Parser;
use oxc_span::{SourceType, Span};
use std::collections::BTreeSet;

const BUILTINS: &[&str] = &[
    "assert",
    "async_hooks",
    "buffer",
    "child_process",
    "cluster",
    "console",
    "constants",
    "crypto",
    "dgram",
    "diagnostics_channel",
    "dns",
    "domain",
    "events",
    "fs",
    "http",
    "http2",
    "https",
    "inspector",
    "module",
    "net",
    "os",
    "path",
    "perf_hooks",
    "process",
    "punycode",
    "querystring",
    "readline",
    "repl",
    "stream",
    "string_decoder",
    "sys",
    "timers",
    "tls",
    "trace_events",
    "tty",
    "url",
    "util",
    "v8",
    "vm",
    "wasi",
    "worker_threads",
    "zlib",
];

#[derive(Debug, Default)]
pub struct GateStats {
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
    pub elapsed_ms: u128,
}

/// 逐文件跑三条冻结检查，同时产出可做基线的统计量。
pub fn run(
    files: &[SourceFile],
    alias_keys: &BTreeSet<String>,
    allow_builtin: &[String],
) -> (GateStats, Vec<Problem>) {
    let t0 = std::time::Instant::now();
    let mut stats = GateStats {
        files: files.len(),
        ..Default::default()
    };
    let mut problems = Vec::new();

    for f in files {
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
        let st = SourceType::from_path(&f.abs).unwrap_or_default();
        let alloc = Allocator::default();
        let ret = Parser::new(&alloc, &src, st).parse();

        if !ret.diagnostics.is_empty() {
            stats.parse_fail += 1;
            for d in ret.diagnostics.iter().take(3) {
                let (line, col) = locate(&src, d.labels.first().map(|l| l.offset()).unwrap_or(0));
                problems.push(Problem {
                    kind: ProblemKind::ParseError,
                    file: f.rel.clone(),
                    line,
                    col,
                    severity: Default::default(),
                    detail: d.to_string(),
                });
            }
            continue;
        }
        stats.parsed_ok += 1;

        let mut c = Collector {
            src: &src,
            file: &f.rel,
            alias_keys,
            allow_builtin,
            problems: Vec::new(),
            specifiers: 0,
            bare: 0,
            relative: 0,
            builtin: 0,
            alias_resolved: 0,
            require_calls: 0,
            emit_decls: 0,
        };
        c.visit_program(&ret.program);

        stats.specifiers += c.specifiers;
        stats.bare += c.bare;
        stats.relative += c.relative;
        stats.builtin += c.builtin;
        stats.alias_resolved += c.alias_resolved;
        stats.require_calls += c.require_calls;
        stats.emit_decls += c.emit_decls;

        if c.emit_decls > 0 && c.require_calls > 0 {
            problems.push(Problem {
                kind: ProblemKind::MixedModuleSyntax,
                file: f.rel.clone(),
                line: 0,
                col: 0,
                severity: Default::default(),
                detail: format!(
                    "既有 {} 条 ESM 声明又有 {} 处 require()",
                    c.emit_decls, c.require_calls
                ),
            });
        }

        problems.extend(c.problems);
    }

    stats.elapsed_ms = t0.elapsed().as_millis();
    (stats, problems)
}

fn locate(src: &str, offset: u32) -> (u32, u32) {
    let upto = &src[..(offset as usize).min(src.len())];
    let line = upto.matches('\n').count() as u32 + 1;
    let col = upto
        .rsplit('\n')
        .next()
        .map(|s| s.chars().count() as u32 + 1)
        .unwrap_or(1);
    (line, col)
}

struct Collector<'a> {
    src: &'a str,
    file: &'a str,
    alias_keys: &'a BTreeSet<String>,
    allow_builtin: &'a [String],
    problems: Vec<Problem>,
    specifiers: usize,
    bare: usize,
    relative: usize,
    builtin: usize,
    alias_resolved: usize,
    require_calls: usize,
    emit_decls: usize,
}

impl<'a> Collector<'a> {
    fn record(&mut self, kind: ProblemKind, span: Span, detail: String) {
        let (line, col) = locate(self.src, span.start);
        self.problems.push(Problem {
            kind,
            file: self.file.to_string(),
            line,
            col,
            severity: Default::default(),
            detail,
        });
    }

    fn spec(&mut self, spec: &str, span: Span) {
        self.specifiers += 1;
        let s = spec.trim();
        if let Some(name) = s.strip_prefix("node:") {
            self.builtin += 1;
            if !self.allow_builtin.iter().any(|a| a == name) {
                self.record(
                    ProblemKind::NodeBuiltinImport,
                    span,
                    format!("`{s}` 是 Node 内建模块"),
                );
            }
            return;
        }
        if BUILTINS.contains(&s) {
            self.builtin += 1;
            if !self.allow_builtin.iter().any(|a| a == s) {
                self.record(
                    ProblemKind::NodeBuiltinImport,
                    span,
                    format!("`{s}` 是 Node 内建模块"),
                );
            }
            return;
        }
        if s.starts_with('.') || s.starts_with('/') {
            self.relative += 1;
            return;
        }
        self.bare += 1;
        if self.alias_keys.contains(s) {
            self.alias_resolved += 1;
        } else {
            self.record(
                ProblemKind::UnresolvedImport,
                span,
                format!("`{s}` 既不是相对路径、也不是 [alias] 表里的别名"),
            );
        }
    }
}

fn lit<'a>(s: &StringLiteral<'a>) -> &'a str {
    // 0.158 起 StringLiteral::value 是 WTF-8 的 JSStr，as_str() 返回 Option
    s.value.as_str().unwrap_or("")
}

impl<'a> Visit<'a> for Collector<'a> {
    fn visit_import_declaration(&mut self, it: &ImportDeclaration<'a>) {
        self.emit_decls += 1;
        self.spec(lit(&it.source), it.source.span);
        walk::walk_import_declaration(self, it);
    }

    fn visit_export_all_declaration(&mut self, it: &ExportAllDeclaration<'a>) {
        self.emit_decls += 1;
        self.spec(lit(&it.source), it.source.span);
        walk::walk_export_all_declaration(self, it);
    }

    // 0.158 起 `export ... from "m"` 由独立的 ExportFromDeclaration 承载
    fn visit_export_from_declaration(&mut self, it: &ExportFromDeclaration<'a>) {
        self.emit_decls += 1;
        self.spec(lit(&it.source), it.source.span);
        walk::walk_export_from_declaration(self, it);
    }

    fn visit_export_named_declaration(&mut self, it: &ExportNamedDeclaration<'a>) {
        self.emit_decls += 1;
        walk::walk_export_named_declaration(self, it);
    }

    fn visit_export_declaration(&mut self, it: &ExportDeclaration<'a>) {
        self.emit_decls += 1;
        walk::walk_export_declaration(self, it);
    }

    fn visit_import_expression(&mut self, it: &ImportExpression<'a>) {
        match &it.source {
            Expression::StringLiteral(s) => self.spec(lit(s), s.span),
            _ => self.record(
                ProblemKind::DynamicImport,
                it.span,
                "动态 import(<表达式>) 无法静态确认".to_string(),
            ),
        }
        walk::walk_import_expression(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        if let Expression::Identifier(id) = &it.callee {
            if id.name.as_str() == "require" {
                self.require_calls += 1;
                match it.arguments.first() {
                    Some(Argument::StringLiteral(s)) => self.spec(lit(s), s.span),
                    _ => self.record(
                        ProblemKind::DynamicRequire,
                        it.span,
                        "require(<非字面量>) 无法静态确认".to_string(),
                    ),
                }
            }
        }
        walk::walk_call_expression(self, it);
    }
}
