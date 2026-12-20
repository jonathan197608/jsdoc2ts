//! L2/L3：规则判定。只产 Problem，不改代码。

use crate::report::{Problem, ProblemKind};
use crate::slots::{FnReport, Slot, SlotKind, Source};
use crate::ty::{classify_union, Ty, UnionClass};

pub fn check(f: &FnReport, out: &mut Vec<Problem>) {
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
