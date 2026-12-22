//! L2/L3：规则判定。只产 Problem，不改代码。

use crate::report::{Problem, ProblemKind};
use crate::slots::{FnReport, Slot, SlotKind, Source};
use crate::ty::{classify_union, Ty, UnionClass};

pub fn check(f: &FnReport, imported: &std::collections::BTreeSet<String>, out: &mut Vec<Problem>) {
    if f.sentinel {
        out.push(Problem {
            kind: ProblemKind::SentinelIdiom,
            file: f.file.clone(),
            line: f.line,
            col: 0,
            severity: Default::default(),
            detail: format!(
                "{}: `x || false` 的真实类型是 payload | false（R19′，建议改判别式）",
                fname(f)
            ),
        });
    }

    // 对外边界的契约：`export` 函数必须有完整 JSDoc。
    // 文件可以因为 tsc 清不了零而保持 `.js`，但对外类型不能丢——否则消费方
    // 拿到的全是 any，债务只是被挪到 `.ts` 侧，`strict` 等于白开。
    //
    // 只算**对外** export：被本项目其他文件 import 过的算内部 export/import，
    // 两边都在本仓内、类型由本工具统一投影，不强制手写 JSDoc。
    // `main` 是框架入口（apply 侧也按 exported 处理），契约由框架定，不在此列。
    if f.exported && f.name != "main" && !imported.contains(&f.name) {
        let gaps: Vec<String> = f
            .slots
            .iter()
            .filter(|s| s.source == Source::Any)
            .map(|s| format!("{}:{}", s.kind.as_str(), s.name))
            .collect();
        if !gaps.is_empty() {
            out.push(Problem {
                kind: ProblemKind::MissingExportDoc,
                file: f.file.clone(),
                line: f.line,
                col: 0,
                severity: Default::default(),
                detail: format!(
                    "{} 是 export 函数，但 {} 无 JSDoc 声明（逃逸文件必须给全对外契约）",
                    fname(f),
                    gaps.join("、")
                ),
            });
        }
    }

    // 箭头函数不吃 TS7006：实参类型由调用点上下文给出，只有上下文也是 any 时才需要标注。
    // 这类槽只进统计，不进债务清单（M3 由 bun --aot 复核）。
    let contextual = f.kind == "arrow";

    for s in &f.slots {
        if s.source == Source::Any && !contextual {
            out.push(Problem {
                kind: ProblemKind::MissingAnnotation,
                file: f.file.clone(),
                line: f.line,
                col: 0,
                severity: Default::default(),
                detail: format!(
                    "{} {}:{} → 显式 any（R30′ 债务登记）",
                    fname(f),
                    s.kind.as_str(),
                    s.name
                ),
            });
        }
        if s.unresolved_name {
            out.push(Problem {
                kind: ProblemKind::UnresolvedNamedType,
                file: f.file.clone(),
                line: f.line,
                col: 0,
                severity: Default::default(),
                detail: format!(
                    "{} {}:{} 引用了未声明的命名类型 {}",
                    fname(f),
                    s.kind.as_str(),
                    s.name,
                    s.ty.render()
                ),
            });
        }
        if let Some(orig) = &s.opaque_name {
            out.push(Problem {
                kind: ProblemKind::OpaqueNamedType,
                file: f.file.clone(),
                line: f.line,
                col: 0,
                severity: Default::default(),
                detail: format!(
                    "{} {}:{} 业务类型 {orig} → Record<string, any>（M3 生成 interface）",
                    fname(f),
                    s.kind.as_str(),
                    s.name
                ),
            });
        }
        if let Some(raw) = &s.malformed_type {
            let shown: String = raw.chars().take(60).collect();
            out.push(Problem {
                kind: ProblemKind::MalformedJsdocType,
                file: f.file.clone(),
                line: f.line,
                col: 0,
                severity: Default::default(),
                detail: format!(
                    "{} {}:{} 的 JSDoc 类型不是类型名（{}…）→ 记为 any，需改注释",
                    fname(f),
                    s.kind.as_str(),
                    s.name,
                    shown
                ),
            });
        }
        if let Ty::Union(arms) = &s.ty {
            if classify_union(arms) == UnionClass::Incoherent {
                out.push(Problem {
                    kind: ProblemKind::UnionIncoherent,
                    file: f.file.clone(),
                    line: f.line,
                    col: 0,
                    severity: Default::default(),
                    detail: format!(
                        "{} {}:{} = {}（R27′ incoherent，应改判别联合）",
                        fname(f),
                        s.kind.as_str(),
                        s.name,
                        s.ty.render()
                    ),
                });
            }
        }
    }
}

/// MISSING_ANNOTATION 条目（R30′ + R45 清单挑法）。
pub struct DebtEntry {
    pub file: String,
    pub line: u32,
    pub fname: String,
    pub kind: SlotKind,
    pub slot: String,
    pub boundary: bool,
}

pub fn debt_of(f: &FnReport) -> Vec<DebtEntry> {
    if f.kind == "arrow" {
        return Vec::new();
    }
    f.slots
        .iter()
        .filter(|s: &&Slot| s.source == Source::Any)
        .map(|s| DebtEntry {
            file: f.file.clone(),
            line: f.line,
            fname: fname(f),
            kind: s.kind,
            slot: s.name.clone(),
            boundary: f.exported || f.name == "main",
        })
        .collect()
}

pub fn fname(f: &FnReport) -> String {
    if f.name.is_empty() {
        format!("{}#{}", f.kind, f.line)
    } else {
        f.name.clone()
    }
}
